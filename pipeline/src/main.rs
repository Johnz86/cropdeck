use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};
use cropdeck_pipeline::config::{
    EnhancementRequest, IsolationConfig, UpscaleConfig, UpscaleModelKind,
};
use cropdeck_pipeline::execute_enhancement;
use cropdeck_pipeline::geometry::{BoundingBox, Dimensions, Point2D};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliModelChoice {
    AnimeCompact4x,
    GeneralCompact4x,
    SpanPhoto4x,
    None,
}

impl From<CliModelChoice> for UpscaleModelKind {
    fn from(choice: CliModelChoice) -> Self {
        match choice {
            CliModelChoice::AnimeCompact4x => Self::AnimeCompact4x,
            CliModelChoice::GeneralCompact4x => Self::GeneralCompact4x,
            CliModelChoice::SpanPhoto4x => Self::SpanPhoto4x,
            CliModelChoice::None => Self::None,
        }
    }
}

#[derive(Parser, Debug)]
#[command(name = "cropdeck-pipeline")]
#[command(about = "CropDeck post-crop image enhancement pipeline")]
struct CliArgs {
    #[arg(short, long)]
    input: Option<PathBuf>,

    #[arg(short, long)]
    output: Option<PathBuf>,

    #[arg(long)]
    crop_x: Option<u32>,

    #[arg(long)]
    crop_y: Option<u32>,

    #[arg(long)]
    crop_width: Option<u32>,

    #[arg(long)]
    crop_height: Option<u32>,

    #[arg(long)]
    point_x: Option<u32>,

    #[arg(long)]
    point_y: Option<u32>,

    #[arg(long)]
    auto_isolate: bool,

    #[arg(long)]
    tight_crop: bool,

    #[arg(long, value_enum, default_value_t = CliModelChoice::AnimeCompact4x)]
    model: CliModelChoice,

    #[arg(long)]
    target_width: Option<u32>,

    #[arg(long)]
    target_height: Option<u32>,

    #[arg(long, default_value_t = 512)]
    tile_size: u32,

    #[arg(long, default_value_t = 32)]
    tile_padding: u32,

    #[arg(long)]
    batch_manifest: Option<PathBuf>,
}

fn main() -> Result<()> {
    let args = CliArgs::parse();

    if let Some(manifest_path) = args.batch_manifest {
        let file = File::open(&manifest_path)
            .with_context(|| format!("failed to open manifest at {}", manifest_path.display()))?;
        let reader = BufReader::new(file);
        let request: EnhancementRequest = serde_json::from_reader(reader)
            .with_context(|| format!("failed to parse manifest at {}", manifest_path.display()))?;

        execute_enhancement(&request)
            .with_context(|| "failed to execute enhancement from manifest")?;
        return Ok(());
    }

    let input = args
        .input
        .context("either --input or --batch-manifest must be specified")?;
    let output = args
        .output
        .context("either --output or --batch-manifest must be specified")?;

    let isolation = if let (Some(px), Some(py)) = (args.point_x, args.point_y) {
        IsolationConfig::from_point(Point2D::new(px, py))
    } else if args.auto_isolate {
        IsolationConfig::automatic()
    } else {
        IsolationConfig::disabled()
    };

    let target_dimensions = match (args.target_width, args.target_height) {
        (Some(w), Some(h)) => Some(Dimensions::new(w, h)),
        _ => None,
    };

    let source_crop = match (args.crop_x, args.crop_y, args.crop_width, args.crop_height) {
        (Some(x), Some(y), Some(w), Some(h)) => Some(BoundingBox::new(x, y, w, h)),
        _ => None,
    };

    let upscale = UpscaleConfig {
        model: args.model.into(),
        target_dimensions,
        tile_size: args.tile_size,
        tile_padding: args.tile_padding,
    };

    let request = EnhancementRequest {
        source_path: input,
        destination_path: output,
        source_crop,
        isolation,
        upscale,
        tight_bounding_box: args.tight_crop,
    };

    execute_enhancement(&request).context("failed to execute enhancement")?;

    Ok(())
}
