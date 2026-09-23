use std::num::NonZeroU32;

use fast_image_resize::FilterType;
use image::RgbaImage;
use rayon::prelude::*;
use serde::Deserialize;

use crate::assets::{self, ModelAsset};
use crate::error::PipelineError;
use crate::geometry::Dimensions;
use crate::imaging::{Gray16Image, resized_color_channels, resized_f32_plane};
use crate::inference::{ModelProvider, Normalization, image_to_nchw, value_range};
use crate::spec::OutputSuffix;

const PATCH_SIZE: u32 = 14;
const MAX_ASPECT_RATIO: u32 = 4;
const DEFAULT_RESOLUTION: NonZeroU32 = NonZeroU32::new(518).expect("resolution is non-zero");
const DEFAULT_OUTPUT_SUFFIX: &str = "_depth";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DepthModel {
    #[default]
    DepthAnythingV2Small,
}

impl DepthModel {
    pub(crate) const fn asset(self) -> &'static ModelAsset {
        match self {
            Self::DepthAnythingV2Small => &assets::DEPTH_ANYTHING_V2_SMALL,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct DepthStep {
    model: DepthModel,
    resolution: NonZeroU32,
    output_suffix: OutputSuffix,
}

impl Default for DepthStep {
    fn default() -> Self {
        Self {
            model: DepthModel::default(),
            resolution: DEFAULT_RESOLUTION,
            output_suffix: OutputSuffix::fixed(DEFAULT_OUTPUT_SUFFIX),
        }
    }
}

impl DepthStep {
    pub(crate) const fn model(&self) -> DepthModel {
        self.model
    }

    pub(crate) fn output_suffix(&self) -> &str {
        match self.output_suffix.as_str() {
            "" => DEFAULT_OUTPUT_SUFFIX,
            suffix => suffix,
        }
    }
}

pub(crate) fn estimate_depth(
    image: &RgbaImage,
    step: &DepthStep,
    models: &mut dyn ModelProvider,
) -> Result<Gray16Image, PipelineError> {
    let dimensions = Dimensions::of(image);
    let model_size = model_input_size(dimensions, step.resolution.get());
    let model_input = resized_color_channels(image, model_size, FilterType::CatmullRom)?;
    let asset = step.model.asset();
    let output = models
        .session(asset)?
        .run(image_to_nchw(&model_input, Normalization::IMAGENET))?;
    let plane = output.plane(
        asset.name,
        model_size.height as usize,
        model_size.width as usize,
    )?;
    let disparity = resized_f32_plane(plane, model_size, dimensions)?;
    Ok(quantize_visible(&disparity, image, dimensions))
}

fn model_input_size(source: Dimensions, resolution: u32) -> Dimensions {
    let short = f64::from(source.width.min(source.height));
    let long = f64::from(source.width.max(source.height));
    let long_limit = f64::from(resolution) * f64::from(MAX_ASPECT_RATIO);
    let scale = (f64::from(resolution) / short).min(long_limit / long);
    let snap = |extent: u32| {
        let patches = (f64::from(extent) * scale / f64::from(PATCH_SIZE)).round() as u32;
        patches.max(1) * PATCH_SIZE
    };
    Dimensions::new(snap(source.width), snap(source.height))
}

fn quantize_visible(disparity: &[f32], image: &RgbaImage, dimensions: Dimensions) -> Gray16Image {
    let coverage = || image.par_chunks_exact(4).map(|pixel| pixel[3]);
    let (min, max) = value_range(
        disparity
            .par_iter()
            .zip(coverage())
            .filter(|(_, alpha)| *alpha > 0)
            .map(|(value, _)| *value),
    );
    let range = (max - min).max(f32::EPSILON);
    let levels = disparity
        .par_iter()
        .zip(coverage())
        .map(|(&value, alpha)| match alpha {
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
            model_input_size(Dimensions::new(10000, 10), 518),
            Dimensions::new(2072, 14)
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
        assert_eq!(models.loaded(), ["depth-anything-v2-small"]);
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

    #[test]
    fn empty_depth_suffix_uses_the_default() {
        let step: DepthStep =
            serde_json::from_str(r#"{"output_suffix":""}"#).expect("depth step parses");

        assert_eq!(step.output_suffix(), DEFAULT_OUTPUT_SUFFIX);
    }
}
