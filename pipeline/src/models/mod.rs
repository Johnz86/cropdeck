pub mod segmenter;
pub mod upscaler;

use image::{GrayImage, RgbImage};

use crate::error::PipelineError;
use crate::geometry::Point2D;

pub trait SuperResolutionModel: Send + Sync {
    fn upscale(&self, input: &RgbImage) -> Result<RgbImage, PipelineError>;
    fn scale_factor(&self) -> u32;
}

pub trait SegmenterModel: Send + Sync {
    fn segment_point(&self, input: &RgbImage, point: Point2D) -> Result<GrayImage, PipelineError>;
    fn segment_auto(&self, input: &RgbImage) -> Result<GrayImage, PipelineError>;
}
