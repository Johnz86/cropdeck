use std::num::NonZeroU32;

use fast_image_resize::FilterType;
use image::RgbaImage;
use serde::Deserialize;

use crate::error::PipelineError;
use crate::geometry::Dimensions;
use crate::imaging::{resized, resized_to_fill};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub(crate) enum ResizeStep {
    Fit(FitBounds),
    Fill(ExactSize),
    Stretch(ExactSize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "FitBoundsFields")]
pub(crate) struct FitBounds {
    width: Option<NonZeroU32>,
    height: Option<NonZeroU32>,
    allow_enlarge: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FitBoundsFields {
    width: Option<NonZeroU32>,
    height: Option<NonZeroU32>,
    #[serde(default)]
    allow_enlarge: bool,
}

impl TryFrom<FitBoundsFields> for FitBounds {
    type Error = &'static str;

    fn try_from(fields: FitBoundsFields) -> Result<Self, Self::Error> {
        if fields.width.is_none() && fields.height.is_none() {
            return Err("fit resize requires width, height, or both");
        }
        Ok(Self {
            width: fields.width,
            height: fields.height,
            allow_enlarge: fields.allow_enlarge,
        })
    }
}

impl FitBounds {
    pub(crate) const fn within_square(edge: NonZeroU32) -> Self {
        Self {
            width: Some(edge),
            height: Some(edge),
            allow_enlarge: false,
        }
    }

    pub(crate) fn target(self, source: Dimensions) -> Dimensions {
        let ratio = |limit: Option<NonZeroU32>, extent: u32| {
            limit.map_or(f64::INFINITY, |limit| {
                f64::from(limit.get()) / f64::from(extent)
            })
        };
        let scale = ratio(self.width, source.width).min(ratio(self.height, source.height));
        let scale = if self.allow_enlarge {
            scale
        } else {
            scale.min(1.0)
        };
        let scaled = |extent: u32| ((f64::from(extent) * scale).round() as u32).max(1);
        Dimensions::new(scaled(source.width), scaled(source.height))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExactSize {
    width: NonZeroU32,
    height: NonZeroU32,
}

impl ExactSize {
    const fn dimensions(self) -> Dimensions {
        Dimensions::new(self.width.get(), self.height.get())
    }
}

pub(crate) fn resize(image: RgbaImage, step: &ResizeStep) -> Result<RgbaImage, PipelineError> {
    let source = Dimensions::of(&image);
    match *step {
        ResizeStep::Fit(bounds) if bounds.target(source) == source => Ok(image),
        ResizeStep::Fit(bounds) => resized(&image, bounds.target(source), FilterType::Lanczos3),
        ResizeStep::Fill(size) => resized_to_fill(&image, size.dimensions()),
        ResizeStep::Stretch(size) if size.dimensions() == source => Ok(image),
        ResizeStep::Stretch(size) => resized(&image, size.dimensions(), FilterType::Lanczos3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<ResizeStep, serde_json::Error> {
        serde_json::from_str(json)
    }

    #[test]
    fn fit_preserves_aspect_ratio_and_never_enlarges_by_default() {
        let step = parse(r#"{"mode":"fit","width":50,"height":50}"#).expect("valid");

        let shrunk = resize(RgbaImage::new(100, 200), &step).expect("resize");
        let small = resize(RgbaImage::new(20, 10), &step).expect("resize");

        assert_eq!(shrunk.dimensions(), (25, 50));
        assert_eq!(small.dimensions(), (20, 10));
    }

    #[test]
    fn fit_with_single_edge_and_enlarge() {
        let step = parse(r#"{"mode":"fit","width":40,"allow_enlarge":true}"#).expect("valid");

        let output = resize(RgbaImage::new(20, 10), &step).expect("resize");

        assert_eq!(output.dimensions(), (40, 20));
    }

    #[test]
    fn fill_and_stretch_produce_exact_dimensions() {
        let fill = parse(r#"{"mode":"fill","width":30,"height":30}"#).expect("valid");
        let stretch = parse(r#"{"mode":"stretch","width":7,"height":90}"#).expect("valid");
        let image = RgbaImage::new(100, 40);

        assert_eq!(
            resize(image.clone(), &fill).expect("fill").dimensions(),
            (30, 30)
        );
        assert_eq!(
            resize(image, &stretch).expect("stretch").dimensions(),
            (7, 90)
        );
    }

    #[test]
    fn enlarging_beyond_the_pixel_budget_is_rejected() {
        let step =
            parse(r#"{"mode":"fit","width":4000000000,"allow_enlarge":true}"#).expect("valid");

        let result = resize(RgbaImage::new(20, 10), &step);

        assert!(matches!(result, Err(PipelineError::ImageTooLarge { .. })));
    }

    #[test]
    fn invalid_resize_specifications_are_rejected() {
        assert!(parse(r#"{"mode":"fit"}"#).is_err());
        assert!(parse(r#"{"mode":"fill","width":10}"#).is_err());
        assert!(parse(r#"{"mode":"stretch","width":0,"height":5}"#).is_err());
        assert!(parse(r#"{"mode":"fit","width":10,"depth":3}"#).is_err());
        assert!(parse(r#"{"mode":"crop","width":10}"#).is_err());
    }

    #[test]
    fn within_square_limits_both_axes() {
        let bounds = FitBounds::within_square(NonZeroU32::new(100).expect("non-zero"));

        assert_eq!(
            bounds.target(Dimensions::new(400, 100)),
            Dimensions::new(100, 25)
        );
        assert_eq!(
            bounds.target(Dimensions::new(50, 80)),
            Dimensions::new(50, 80)
        );
    }
}
