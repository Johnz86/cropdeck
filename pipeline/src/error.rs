use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PipelineError {
    #[error("failed to open input image from {path}: {source}")]
    OpenInputImage {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },

    #[error("failed to save output image to {path}: {source}")]
    SaveOutputImage {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },

    #[error("invalid crop coordinates: point ({x}, {y}) is outside dimensions {width}x{height}")]
    PointOutOfBounds {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },

    #[error("invalid tile parameters: tile size {tile_size} must exceed padding 2*{padding}")]
    InvalidTileParameters { tile_size: u32, padding: u32 },

    #[error("bounding box computation found zero non-empty pixels")]
    EmptyAlphaMask,

    #[error("onnx runtime error: {0}")]
    OnnxRuntime(String),

    #[error("model file not found at {0}")]
    ModelNotFound(PathBuf),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json parsing error: {0}")]
    Json(#[from] serde_json::Error),
}
