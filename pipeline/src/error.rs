use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::geometry::{BoundingBox, Dimensions, Point2D};

#[derive(Debug, Error)]
pub enum PipelineError {
    #[error("failed to open image {path}")]
    OpenImage {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },

    #[error("failed to save image {path}")]
    SaveImage {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },

    #[error("failed to encode image")]
    EncodeImage(#[source] image::ImageError),

    #[error("failed to access {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("pipeline description {path} is invalid")]
    InvalidSpec {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("crop {crop:?} exceeds image dimensions {bounds:?}")]
    CropOutOfBounds {
        crop: BoundingBox,
        bounds: Dimensions,
    },

    #[error("point {point:?} lies outside image dimensions {bounds:?}")]
    PointOutOfBounds { point: Point2D, bounds: Dimensions },

    #[error("no foreground was found near point {0:?}")]
    NoForegroundAtPoint(Point2D),

    #[error("image has no visible pixels to trim to")]
    FullyTransparent,

    #[error("image {0} has zero width or height")]
    EmptyImage(PathBuf),

    #[error("image of {dimensions:?} exceeds the limit of {limit} pixels")]
    ImageTooLarge {
        dimensions: Dimensions,
        limit: usize,
    },

    #[error("model file {path} is missing; run `cropdeck-pipeline fetch` to download it")]
    ModelMissing { path: PathBuf },

    #[error("model {model} produced output shape {actual:?}, expected {expected}")]
    UnexpectedTensorShape {
        model: &'static str,
        expected: &'static str,
        actual: Vec<usize>,
    },

    #[error("tensor shape {shape:?} does not describe {elements} elements")]
    InvalidTensor { shape: Vec<i64>, elements: usize },

    #[error("onnx runtime failure")]
    Onnx(#[from] ort::Error),

    #[error("image resampling failure")]
    Resize(#[from] fast_image_resize::ResizeError),

    #[error("http request to {url} failed")]
    Http {
        url: String,
        #[source]
        source: Box<ureq::Error>,
    },

    #[error("http request to {url} returned status {status}: {body}")]
    HttpStatus {
        url: String,
        status: u16,
        body: String,
    },

    #[error("response from {url} is not a valid chat completion")]
    InvalidResponse {
        url: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("language model returned no text (finish reason: {finish_reason})")]
    EmptyCompletion { finish_reason: String },

    #[error("language model reply was cut off by max_tokens: {reply}")]
    TruncatedCompletion { reply: String },

    #[error("language model reply is not valid JSON: {reply}")]
    NonJsonCompletion {
        reply: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("checksum of {path} is {actual}, expected {expected}")]
    ChecksumMismatch {
        path: PathBuf,
        expected: &'static str,
        actual: String,
    },

    #[error("output {0} would replace the input or an existing output")]
    OutputCollision(PathBuf),

    #[error("two steps produce output {0}; give their side outputs distinct suffixes")]
    DuplicateOutput(PathBuf),

    #[error("output {0} needs a file name ending in .png, .jpg, .jpeg, or .webp")]
    UnsupportedOutput(PathBuf),

    #[error("download of {url} failed")]
    Download {
        url: &'static str,
        #[source]
        source: io::Error,
    },
}

impl PipelineError {
    pub(crate) fn io_at(path: &Path) -> impl FnOnce(io::Error) -> Self + '_ {
        move |source| Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}
