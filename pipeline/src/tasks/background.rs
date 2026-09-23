use fast_image_resize::FilterType;
use image::{GrayImage, RgbaImage};
use serde::Deserialize;

use crate::assets::{self, ModelAsset};
use crate::error::PipelineError;
use crate::geometry::{Dimensions, Point2D};
use crate::imaging::{multiply_alpha, resized, resized_color_channels};
use crate::inference::{ModelProvider, Normalization, image_to_nchw};
use crate::mask::{MaskActivation, isolate_component_at, probabilities_to_mask, suppress_below};

const COMPONENT_THRESHOLD: u8 = 32;
const NOISE_FLOOR: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SegmentationModel {
    #[default]
    BirefnetLite,
    IsnetAnime,
    IsnetGeneral,
    U2netp,
}

#[derive(Debug, Clone, Copy)]
struct SegmentationProfile {
    asset: &'static ModelAsset,
    input_side: u32,
    normalization: Normalization,
    activation: MaskActivation,
}

impl SegmentationModel {
    pub(crate) const fn asset(self) -> &'static ModelAsset {
        self.profile().asset
    }

    const fn profile(self) -> SegmentationProfile {
        match self {
            Self::BirefnetLite => SegmentationProfile {
                asset: &assets::BIREFNET_LITE,
                input_side: 1024,
                normalization: Normalization::IMAGENET,
                activation: MaskActivation::Sigmoid,
            },
            Self::IsnetAnime => SegmentationProfile {
                asset: &assets::ISNET_ANIME,
                input_side: 1024,
                normalization: Normalization::IMAGENET_MEAN_ONLY,
                activation: MaskActivation::MinMax,
            },
            Self::IsnetGeneral => SegmentationProfile {
                asset: &assets::ISNET_GENERAL,
                input_side: 1024,
                normalization: Normalization::IMAGENET_MEAN_ONLY,
                activation: MaskActivation::MinMax,
            },
            Self::U2netp => SegmentationProfile {
                asset: &assets::U2NETP,
                input_side: 320,
                normalization: Normalization::IMAGENET,
                activation: MaskActivation::MinMax,
            },
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct RemoveBackgroundStep {
    model: SegmentationModel,
    point: Option<Point2D>,
}

impl RemoveBackgroundStep {
    pub(crate) const fn model(&self) -> SegmentationModel {
        self.model
    }
}

pub(crate) fn remove_background(
    mut image: RgbaImage,
    step: &RemoveBackgroundStep,
    models: &mut dyn ModelProvider,
) -> Result<RgbaImage, PipelineError> {
    let dimensions = Dimensions::of(&image);
    let profile = step.model.profile();
    let model_size = Dimensions::square(profile.input_side);
    let model_point = step
        .point
        .map(|point| scale_point(point, dimensions, model_size))
        .transpose()?;
    let mask = predict_mask(&image, model_size, profile, models)?;
    let mask = match (model_point, step.point) {
        (Some(model_point), Some(point)) => {
            isolate_component_at(&mask, model_point, COMPONENT_THRESHOLD)
                .ok_or(PipelineError::NoForegroundAtPoint(point))?
        }
        _ => mask,
    };
    let mut coverage = resized(&mask, dimensions, FilterType::Lanczos3)?;
    suppress_below(&mut coverage, NOISE_FLOOR);
    multiply_alpha(&mut image, &coverage);
    Ok(image)
}

fn scale_point(
    point: Point2D,
    source: Dimensions,
    target: Dimensions,
) -> Result<Point2D, PipelineError> {
    if !source.contains(point) {
        return Err(PipelineError::PointOutOfBounds {
            point,
            bounds: source,
        });
    }
    let scale = |value: u32, from: u32, to: u32| {
        (u64::from(value) * u64::from(to) / u64::from(from)) as u32
    };
    Ok(Point2D::new(
        scale(point.x, source.width, target.width),
        scale(point.y, source.height, target.height),
    ))
}

fn predict_mask(
    image: &RgbaImage,
    model_size: Dimensions,
    profile: SegmentationProfile,
    models: &mut dyn ModelProvider,
) -> Result<GrayImage, PipelineError> {
    let model_input = resized_color_channels(image, model_size, FilterType::Lanczos3)?;
    let output = models
        .session(profile.asset)?
        .run(image_to_nchw(&model_input, profile.normalization))?;
    let side = profile.input_side as usize;
    let plane = output.plane(profile.asset.name, side, side)?;
    Ok(probabilities_to_mask(plane, model_size, profile.activation))
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::testing::{FakeModels, square_mask_session};

    #[test]
    fn remove_background_applies_predicted_mask() {
        let image = RgbaImage::from_pixel(64, 64, Rgba([10, 20, 30, 255]));
        let mut models = FakeModels::with_session(square_mask_session(1024));

        let output = remove_background(image, &RemoveBackgroundStep::default(), &mut models)
            .expect("segmentation succeeds");

        assert_eq!(output.dimensions(), (64, 64));
        assert_eq!(output.get_pixel(32, 32), &Rgba([10, 20, 30, 255]));
        assert_eq!(output.get_pixel(1, 1)[3], 0);
        assert_eq!(models.loaded(), ["birefnet-lite"]);
    }

    #[test]
    fn remove_background_respects_existing_transparency() {
        let mut image = RgbaImage::from_pixel(64, 64, Rgba([10, 20, 30, 255]));
        image.put_pixel(32, 32, Rgba([10, 20, 30, 0]));
        let mut models = FakeModels::with_session(square_mask_session(1024));

        let output = remove_background(image, &RemoveBackgroundStep::default(), &mut models)
            .expect("segmentation succeeds");

        assert_eq!(output.get_pixel(32, 32)[3], 0);
    }

    #[test]
    fn point_prompt_selects_component_in_model_space() {
        let image = RgbaImage::from_pixel(640, 320, Rgba([10, 20, 30, 255]));
        let step = RemoveBackgroundStep {
            model: SegmentationModel::U2netp,
            point: Some(Point2D::new(320, 160)),
        };
        let mut models = FakeModels::with_session(square_mask_session(320));

        let output = remove_background(image, &step, &mut models).expect("object selected");

        assert_eq!(output.get_pixel(320, 160)[3], 255);
        assert_eq!(output.get_pixel(5, 5)[3], 0);
    }

    #[test]
    fn point_on_empty_background_reports_no_foreground() {
        let image = RgbaImage::from_pixel(320, 320, Rgba([10, 20, 30, 255]));
        let step = RemoveBackgroundStep {
            model: SegmentationModel::U2netp,
            point: Some(Point2D::new(2, 2)),
        };
        let mut models = FakeModels::with_session(square_mask_session(320));

        let result = remove_background(image, &step, &mut models);

        assert!(matches!(
            result,
            Err(PipelineError::NoForegroundAtPoint(point)) if point == Point2D::new(2, 2)
        ));
    }

    #[test]
    fn remove_background_rejects_point_outside_image() {
        let step = RemoveBackgroundStep {
            model: SegmentationModel::U2netp,
            point: Some(Point2D::new(9, 1)),
        };
        let mut models = FakeModels::with_session(square_mask_session(320));

        let result = remove_background(RgbaImage::new(8, 8), &step, &mut models);

        assert!(matches!(
            result,
            Err(PipelineError::PointOutOfBounds { .. })
        ));
        assert!(models.loaded().is_empty());
    }

    #[test]
    fn remove_background_rejects_unexpected_output_shape() {
        let mut models = FakeModels::with_session(square_mask_session(16));

        let result = remove_background(
            RgbaImage::new(8, 8),
            &RemoveBackgroundStep::default(),
            &mut models,
        );

        assert!(matches!(
            result,
            Err(PipelineError::UnexpectedTensorShape { .. })
        ));
    }

    #[test]
    fn scale_point_maps_into_model_space() {
        let scaled = scale_point(
            Point2D::new(3839, 760),
            Dimensions::new(3840, 1520),
            Dimensions::square(1024),
        )
        .expect("inside");

        assert_eq!(scaled, Point2D::new(1023, 512));
    }

    #[test]
    fn profiles_match_model_input_contracts() {
        assert_eq!(SegmentationModel::U2netp.profile().input_side, 320);
        assert_eq!(
            SegmentationModel::BirefnetLite.asset().name,
            "birefnet-lite"
        );
        assert_eq!(
            SegmentationModel::IsnetAnime.profile().activation,
            MaskActivation::MinMax
        );
    }
}
