use std::num::NonZeroU32;

use fast_image_resize::FilterType;
use image::RgbaImage;
use rayon::prelude::*;
use serde::Deserialize;

use crate::assets::{self, ModelAsset};
use crate::error::PipelineError;
use crate::geometry::Dimensions;
use crate::imaging::{Gray16Image, resized, resized_f32_plane, split_alpha};
use crate::inference::{ModelProvider, Normalization, rgb_to_nchw, value_range};

const PATCH_SIZE: u32 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DepthModel {
    #[default]
    DepthAnythingV2Small,
}

impl DepthModel {
    #[must_use]
    pub const fn asset(self) -> &'static ModelAsset {
        match self {
            Self::DepthAnythingV2Small => &assets::DEPTH_ANYTHING_V2_SMALL,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepthStep {
    #[serde(default)]
    model: DepthModel,
    #[serde(default = "DepthStep::default_resolution")]
    resolution: NonZeroU32,
    #[serde(default = "DepthStep::default_suffix")]
    output_suffix: String,
}

impl Default for DepthStep {
    fn default() -> Self {
        Self {
            model: DepthModel::default(),
            resolution: Self::default_resolution(),
            output_suffix: Self::default_suffix(),
        }
    }
}

impl DepthStep {
    const fn default_resolution() -> NonZeroU32 {
        NonZeroU32::new(518).expect("default resolution is non-zero")
    }

    fn default_suffix() -> String {
        String::from("_depth")
    }

    #[must_use]
    pub const fn model(&self) -> DepthModel {
        self.model
    }

    #[must_use]
    pub fn output_suffix(&self) -> &str {
        &self.output_suffix
    }
}

pub fn estimate_depth(
    image: &RgbaImage,
    step: &DepthStep,
    models: &mut dyn ModelProvider,
) -> Result<Gray16Image, PipelineError> {
    let dimensions = Dimensions::of(image);
    if dimensions.is_empty() {
        return Err(PipelineError::EmptyImage);
    }
    let (rgb, alpha) = split_alpha(image);
    let model_size = model_input_size(dimensions, step.resolution.get());
    let model_input = resized(&rgb, model_size, FilterType::CatmullRom)?;
    let asset = step.model.asset();
    let output = models
        .session(asset)?
        .run(rgb_to_nchw(&model_input, Normalization::IMAGENET))?;
    let expected = (model_size.height as usize, model_size.width as usize);
    let plane = output
        .single_plane()
        .filter(|_| output.spatial_size() == Some(expected))
        .ok_or_else(|| PipelineError::UnexpectedTensorShape {
            model: asset.name,
            expected: "a single disparity plane matching the input size",
            actual: output.shape().to_vec(),
        })?;
    let disparity = resized_f32_plane(plane, model_size, dimensions)?;
    Ok(quantize_visible(&disparity, alpha.as_raw(), dimensions))
}

fn model_input_size(source: Dimensions, resolution: u32) -> Dimensions {
    let scale = f64::from(resolution) / f64::from(source.width.min(source.height));
    let snap = |extent: u32| {
        let patches = (f64::from(extent) * scale / f64::from(PATCH_SIZE)).round() as u32;
        patches.max(1) * PATCH_SIZE
    };
    Dimensions::new(snap(source.width), snap(source.height))
}

fn quantize_visible(disparity: &[f32], alpha: &[u8], dimensions: Dimensions) -> Gray16Image {
    let (min, max) = value_range(
        disparity
            .par_iter()
            .zip(alpha)
            .filter(|(_, coverage)| **coverage > 0)
            .map(|(value, _)| *value),
    );
    let range = (max - min).max(f32::EPSILON);
    let levels = disparity
        .par_iter()
        .zip(alpha)
        .map(|(&value, &coverage)| match coverage {
            0 => 0,
            _ => (((value - min) / range).clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16,
        })
        .collect();
    Gray16Image::from_raw(dimensions.width, dimensions.height, levels)
        .expect("depth buffer matches dimensions")
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::testing::{FakeModels, horizontal_ramp_session};

    #[test]
    fn model_input_snaps_short_side_to_resolution_in_patch_multiples() {
        assert_eq!(
            model_input_size(Dimensions::new(1000, 500), 518),
            Dimensions::new(1036, 518)
        );
        assert_eq!(
            model_input_size(Dimensions::new(30, 40), 518),
            Dimensions::new(518, 686)
        );
        assert_eq!(
            model_input_size(Dimensions::new(1, 1), 1),
            Dimensions::new(14, 14)
        );
    }

    #[test]
    fn depth_is_normalized_to_full_sixteen_bit_range() {
        let image = RgbaImage::from_pixel(60, 30, Rgba([100, 100, 100, 255]));
        let mut models = FakeModels::with_session(horizontal_ramp_session());
        let step = DepthStep {
            resolution: NonZeroU32::new(28).expect("non-zero"),
            ..DepthStep::default()
        };

        let depth = estimate_depth(&image, &step, &mut models).expect("depth");

        assert_eq!(depth.dimensions(), (60, 30));
        assert!(depth.get_pixel(0, 15)[0] < 2000);
        assert!(depth.get_pixel(59, 15)[0] > 63000);
        assert_eq!(models.loaded(), vec!["depth-anything-v2-small"]);
    }

    #[test]
    fn transparent_pixels_have_zero_depth() {
        let mut image = RgbaImage::from_pixel(28, 28, Rgba([100, 100, 100, 255]));
        image.put_pixel(27, 0, Rgba([0, 0, 0, 0]));
        let mut models = FakeModels::with_session(horizontal_ramp_session());
        let step = DepthStep {
            resolution: NonZeroU32::new(28).expect("non-zero"),
            ..DepthStep::default()
        };

        let depth = estimate_depth(&image, &step, &mut models).expect("depth");

        assert_eq!(depth.get_pixel(27, 0)[0], 0);
        assert!(depth.get_pixel(27, 1)[0] > 60000);
    }

    #[test]
    fn default_step_writes_depth_suffix() {
        let step = DepthStep::default();

        assert_eq!(step.output_suffix(), "_depth");
        assert_eq!(step.resolution.get(), 518);
    }
}
