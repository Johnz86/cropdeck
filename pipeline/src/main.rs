use std::borrow::Cow;
use std::collections::HashSet;
use std::io::IsTerminal;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{ArgGroup, Args, Parser, Subcommand};
use cropdeck_pipeline::assets::{ALL_ASSETS, ModelAsset};
use cropdeck_pipeline::catalog::catalog;
use cropdeck_pipeline::fetch::{FetchEvent, fetch_asset_with};
use cropdeck_pipeline::http::http_agent;
use cropdeck_pipeline::inference::OnnxModelProvider;
use cropdeck_pipeline::llm::HttpChatClient;
use cropdeck_pipeline::runner::{OnExists, Pipeline, RunEvent};
use cropdeck_pipeline::spec::PipelineSpec;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "cropdeck-pipeline", version)]
#[command(about = "Runs JSON described post-processing pipelines on CropDeck exports")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    Describe,
    Validate(ValidateArgs),
    Run(RunArgs),
    Fetch(FetchArgs),
}

#[derive(Debug, Args)]
struct ValidateArgs {
    #[arg(long)]
    pipeline: PathBuf,
}

#[derive(Debug, Args)]
struct ModelsDir {
    #[arg(
        long = "models-dir",
        env = "CROPDECK_PIPELINE_MODELS",
        default_value = "models"
    )]
    path: PathBuf,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("destination").required(true).args(["output", "output_dir"])))]
struct RunArgs {
    #[arg(long)]
    pipeline: PathBuf,
    #[command(flatten)]
    models: ModelsDir,
    #[arg(long)]
    output: Option<PathBuf>,
    #[arg(long)]
    output_dir: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = OnExists::Fail)]
    on_exists: OnExists,
    #[arg(required = true)]
    inputs: Vec<PathBuf>,
}

#[derive(Debug, Args)]
struct FetchArgs {
    #[arg(long)]
    pipeline: Option<PathBuf>,
    #[command(flatten)]
    models: ModelsDir,
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let result = match Cli::parse().command {
        Command::Describe => describe(),
        Command::Validate(args) => return validate(&args),
        Command::Run(args) => {
            let prepared = load_spec(&args.pipeline)
                .and_then(|spec| resolve_jobs(&args).map(|jobs| (spec, jobs)));
            let (spec, jobs) = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    tracing::error!("{error:#}");
                    return ExitCode::from(2);
                }
            };
            run(&args, &spec, &jobs)
        }
        Command::Fetch(args) => {
            let assets = match selected_assets(args.pipeline.as_deref()) {
                Ok(assets) => assets,
                Err(error) => {
                    tracing::error!("{error:#}");
                    return ExitCode::from(2);
                }
            };
            fetch(&args, &assets)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn describe() -> Result<()> {
    println!("{}", serde_json::to_string(&catalog())?);
    Ok(())
}

fn validate(args: &ValidateArgs) -> ExitCode {
    match load_spec(&args.pipeline) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            let message = serde_json::json!({ "error": format!("{error:#}") });
            println!("{message}");
            ExitCode::from(2)
        }
    }
}

fn load_spec(path: &Path) -> Result<PipelineSpec> {
    if path == Path::new("-") {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context("reading pipeline from stdin")?;
        PipelineSpec::from_json(&text).context("invalid pipeline from stdin")
    } else {
        PipelineSpec::from_path(path).map_err(Into::into)
    }
}

fn run(args: &RunArgs, spec: &PipelineSpec, jobs: &[(PathBuf, PathBuf)]) -> Result<()> {
    let mut models = OnnxModelProvider::new(args.models.path.clone());
    let chat = HttpChatClient::new();
    let mut pipeline = Pipeline::new(spec, &mut models, &chat);
    let mut failures = 0usize;
    for (input, output) in jobs {
        let mut emit = |event: RunEvent| {
            if let Ok(line) = serde_json::to_string(&event) {
                println!("{line}");
            }
        };
        match pipeline.run_with(input, output, args.on_exists, &mut emit) {
            Ok(report) => emit(RunEvent::JobFinished {
                input: report.input,
                outputs: report.outputs,
                elapsed_ms: report.elapsed_ms,
            }),
            Err(error) => {
                failures += 1;
                let error = format!("{:#}", anyhow::Error::from(error));
                tracing::error!(input = %input.display(), "{error}");
                emit(RunEvent::JobFailed {
                    input: input.clone(),
                    error,
                });
            }
        }
    }
    if failures > 0 {
        bail!("{failures} of {} inputs failed", jobs.len());
    }
    Ok(())
}

fn resolve_jobs(args: &RunArgs) -> Result<Vec<(PathBuf, PathBuf)>> {
    let jobs: Vec<(PathBuf, PathBuf)> = match (&args.output, &args.output_dir) {
        (Some(output), None) => match args.inputs.as_slice() {
            [input] => vec![(input.clone(), output.clone())],
            _ => bail!("--output accepts exactly one input; use --output-dir for several"),
        },
        (None, Some(directory)) => args
            .inputs
            .iter()
            .map(|input| Ok((input.clone(), output_in(directory, input)?)))
            .collect::<Result<_>>()?,
        _ => bail!("specify exactly one of --output or --output-dir"),
    };
    let mut destinations = HashSet::with_capacity(jobs.len());
    if let Some((input, output)) = jobs.iter().find(|(_, output)| !destinations.insert(output)) {
        bail!(
            "{} would write {}, which another input already targets",
            input.display(),
            output.display()
        );
    }
    Ok(jobs)
}

fn output_in(directory: &Path, input: &Path) -> Result<PathBuf> {
    let stem = input
        .file_stem()
        .with_context(|| format!("input {} has no file name", input.display()))?;
    Ok(directory.join(format!("{}.png", stem.to_string_lossy())))
}

fn selected_assets(path: Option<&Path>) -> Result<Cow<'static, [&'static ModelAsset]>> {
    match path {
        Some(path) => Ok(Cow::Owned(load_spec(path)?.required_assets())),
        None => Ok(Cow::Borrowed(ALL_ASSETS)),
    }
}

fn fetch(args: &FetchArgs, assets: &[&'static ModelAsset]) -> Result<()> {
    let agent = http_agent();
    for &asset in assets.iter() {
        let outcome = fetch_asset_with(
            &agent,
            &args.models.path,
            asset,
            &mut |event: FetchEvent| {
                if let Ok(line) = serde_json::to_string(&event) {
                    println!("{line}");
                }
            },
        )
        .with_context(|| format!("failed to fetch model {}", asset.name))?;
        tracing::info!(model = asset.name, ?outcome, "model ready");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_args(output: Option<&str>, output_dir: Option<&str>, inputs: &[&str]) -> RunArgs {
        RunArgs {
            pipeline: PathBuf::from("pipeline.json"),
            models: ModelsDir {
                path: PathBuf::from("models"),
            },
            output: output.map(PathBuf::from),
            output_dir: output_dir.map(PathBuf::from),
            on_exists: OnExists::Fail,
            inputs: inputs.iter().map(PathBuf::from).collect(),
        }
    }

    #[test]
    fn single_output_requires_single_input() {
        let single = resolve_jobs(&run_args(Some("out.png"), None, &["a.png"])).expect("valid");

        assert_eq!(
            single,
            vec![(PathBuf::from("a.png"), PathBuf::from("out.png"))]
        );
        assert!(resolve_jobs(&run_args(Some("out.png"), None, &["a.png", "b.png"])).is_err());
    }

    #[test]
    fn output_dir_keeps_full_stems() {
        let jobs = resolve_jobs(&run_args(None, Some("out"), &["in/page.001.webp", "b.jpg"]))
            .expect("valid");

        assert_eq!(jobs[0].1, PathBuf::from("out/page.001.png"));
        assert_eq!(jobs[1].1, PathBuf::from("out/b.png"));
    }

    #[test]
    fn inputs_sharing_a_stem_are_rejected() {
        let result = resolve_jobs(&run_args(None, Some("out"), &["a/page.png", "b/page.jpg"]));

        let message = result.expect_err("duplicate destination").to_string();
        assert!(message.contains("out/page.png"), "{message}");
    }

    #[test]
    fn cli_requires_a_destination() {
        assert!(
            Cli::try_parse_from(["cropdeck-pipeline", "run", "--pipeline", "p.json", "a.png"])
                .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "cropdeck-pipeline",
                "run",
                "--pipeline",
                "p.json",
                "--output-dir",
                "out",
                "a.png"
            ])
            .is_ok()
        );
    }
}
