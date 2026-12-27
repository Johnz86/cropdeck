use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{self, IsTerminal, Read, Write};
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
use serde::Serialize;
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

struct EventLines<W> {
    writer: W,
    failure: Option<io::Error>,
}

impl<W: Write> EventLines<W> {
    const fn new(writer: W) -> Self {
        Self {
            writer,
            failure: None,
        }
    }

    fn emit(&mut self, event: &impl Serialize) {
        if self.failure.is_some() {
            return;
        }
        let written = serde_json::to_vec(event)
            .map_err(io::Error::from)
            .and_then(|mut line| {
                line.push(b'\n');
                self.writer.write_all(&line)
            })
            .and_then(|()| self.writer.flush());
        self.failure = written.err();
    }

    fn ensure_open(&mut self) -> Result<()> {
        self.failure.take().map_or(Ok(()), |error| {
            Err(error).context("standard output is closed")
        })
    }
}

fn describe() -> Result<()> {
    let mut events = EventLines::new(io::stdout());
    events.emit(&catalog());
    events.ensure_open()
}

fn validate(args: &ValidateArgs) -> ExitCode {
    match load_spec(&args.pipeline) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            EventLines::new(io::stdout())
                .emit(&serde_json::json!({ "error": format!("{error:#}") }));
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
    pipeline.protect_inputs(jobs.iter().map(|(input, _)| input.as_path()));
    let mut failures = 0usize;
    let mut events = EventLines::new(io::stdout());
    for (input, output) in jobs {
        let mut emit = |event: RunEvent| events.emit(&event);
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
        events.ensure_open()?;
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
    let mut events = EventLines::new(io::stdout());
    for &asset in assets.iter() {
        let outcome = fetch_asset_with(
            &agent,
            &args.models.path,
            asset,
            &mut |event: FetchEvent| events.emit(&event),
        )
        .with_context(|| format!("failed to fetch model {}", asset.name))?;
        tracing::info!(model = asset.name, ?outcome, "model ready");
        events.ensure_open()?;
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

    struct ClosedPipe {
        attempts: usize,
    }

    impl Write for ClosedPipe {
        fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
            self.attempts += 1;
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn closed_output_is_reported_instead_of_panicking() {
        let mut events = EventLines::new(ClosedPipe { attempts: 0 });

        events.emit(&serde_json::json!({ "event": "job_started" }));
        events.emit(&serde_json::json!({ "event": "job_finished" }));
        let result = events.ensure_open();

        assert!(result.is_err());
        assert_eq!(events.writer.attempts, 1);
        assert!(events.ensure_open().is_ok());
    }

    #[test]
    fn open_output_receives_one_line_per_event() {
        let mut events = EventLines::new(Vec::new());

        events.emit(&serde_json::json!({ "event": "job_started" }));
        events.emit(&serde_json::json!({ "event": "job_finished" }));

        assert!(events.ensure_open().is_ok());
        assert_eq!(
            String::from_utf8(events.writer).expect("utf-8"),
            "{\"event\":\"job_started\"}\n{\"event\":\"job_finished\"}\n"
        );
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
