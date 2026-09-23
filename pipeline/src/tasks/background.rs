use fast_image_resize::FilterType;
use image::RgbaImage;
use serde::Deserialize;

use crate::assets::{self, ModelAsset};
use crate::error::PipelineError;
use crate::geometry::{Dimensions, Point2D};
use crate::imaging::{resized, split_alpha, with_alpha};
use crate::inference::{ModelProvider, Normalization, rgb_to_nchw};
use crate::mask::{MaskActivation, isolate_component_at, multiply_alpha, probabilities_to_mask};

const COMPONENT_THRESHOLD: u8 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentationModel {
    #[default]
    BirefnetLite,
    IsnetAnime,
    IsnetGeneral,
    U2netp,
}

struct SegmentationProfile {
    asset: &'static ModelAsset,
    input_side: u32,
    normalization: Normalization,
    activation: MaskActivation,
}

impl SegmentationModel {
    #[must_use]
    pub const fn asset(self) -> &'static ModelAsset {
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
#[serde(deny_unknown_fields)]
pub struct RemoveBackgroundStep {
    #[serde(default)]
    model: SegmentationModel,
    #[serde(default)]
    point: Option<Point2D>,
}

impl RemoveBackgroundStep {
    #[must_use]
    pub const fn model(&self) -> SegmentationModel {
        self.model
    }
}

pub fn remove_background(
    image: &RgbaImage,
    step: &RemoveBackgroundStep,
    models: &mut dyn ModelProvider,
) -> Result<RgbaImage, PipelineError> {
    let dimensions = Dimensions::of(image);
    if dimensions.is_empty() {
        return Err(PipelineError::EmptyImage);
    }
    if let Some(point) = step.point.filter(|&point| !dimensions.contains(point)) {
        return Err(PipelineError::PointOutOfBounds {
            point,
            bounds: dimensions,
        });
    }
    let (rgb, existing_alpha) = split_alpha(image);
    let foreground = predict_foreground(&rgb, dimensions, step.model.profile(), models)?;
    let foreground = match step.point {
        Some(point) => isolate_component_at(&foreground, point, COMPONENT_THRESHOLD)?,
        None => foreground,
    };
    Ok(with_alpha(
        &rgb,
        &multiply_alpha(&existing_alpha, &foreground),
    ))
}

fn predict_foreground(
    rgb: &image::RgbImage,
    dimensions: Dimensions,
    profile: SegmentationProfile,
    models: &mut dyn ModelProvider,
) -> Result<image::GrayImage, PipelineError> {
    let side = profile.input_side;
    let model_input = resized(rgb, Dimensions::new(side, side), FilterType::Lanczos3)?;
    let output = models
        .session(profile.asset)?
        .run(rgb_to_nchw(&model_input, profile.normalization))?;
    let side_len = side as usize;
    let plane = output
        .single_plane()
        .filter(|_| output.spatial_size() == Some((side_len, side_len)))
        .ok_or_else(|| PipelineError::UnexpectedTensorShape {
            model: profile.asset.name,
            expected: "a single mask plane matching the input side",
            actual: output.shape().to_vec(),
        })?;
    let mask = probabilities_to_mask(plane, Dimensions::new(side, side), profile.activation);
    resized(&mask, dimensions, FilterType::Lanczos3)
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

        let output = remove_background(&image, &RemoveBackgroundStep::default(), &mut models)
            .expect("segmentation succeeds");

        assert_eq!(output.dimensions(), (64, 64));
        assert_eq!(output.get_pixel(32, 32), &Rgba([10, 20, 30, 255]));
        assert_eq!(output.get_pixel(1, 1)[3], 0);
        assert_eq!(models.loaded(), vec!["birefnet-lite"]);
    }

    #[test]
    fn remove_background_respects_existing_transparency() {
        let mut image = RgbaImage::from_pixel(64, 64, Rgba([10, 20, 30, 255]));
        image.put_pixel(32, 32, Rgba([10, 20, 30, 0]));
        let mut models = FakeModels::with_session(square_mask_session(1024));

        let output = remove_background(&image, &RemoveBackgroundStep::default(), &mut models)
            .expect("segmentation succeeds");

        assert_eq!(output.get_pixel(32, 32)[3], 0);
    }

    #[test]
    fn remove_background_rejects_point_outside_image() {
        let image = RgbaImage::new(8, 8);
        let step = RemoveBackgroundStep {
            model: SegmentationModel::U2netp,
            point: Some(Point2D::new(9, 1)),
        };
        let mut models = FakeModels::with_session(square_mask_session(320));

        let result = remove_background(&image, &step, &mut models);

        assert!(matches!(
            result,
            Err(PipelineError::PointOutOfBounds { .. })
        ));
        assert!(models.loaded().is_empty());
    }

    #[test]
    fn remove_background_rejects_unexpected_output_shape() {
        let image = RgbaImage::new(8, 8);
        let mut models = FakeModels::with_session(square_mask_session(16));

        let result = remove_background(&image, &RemoveBackgroundStep::default(), &mut models);

        assert!(matches!(
            result,
            Err(PipelineError::UnexpectedTensorShape { .. })
        ));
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
