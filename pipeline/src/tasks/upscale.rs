use std::num::NonZeroU32;

use fast_image_resize::FilterType;
use image::RgbaImage;
use rayon::prelude::*;
use serde::Deserialize;

use crate::assets::{self, ModelAsset};
use crate::error::PipelineError;
use crate::geometry::{BoundingBox, Dimensions};
use crate::imaging::{
    MAX_PIXELS, alpha_plane, bleed_transparent_colors, is_opaque, replace_alpha, resized,
    within_pixel_budget,
};
use crate::inference::{
    InferenceSession, ModelProvider, Normalization, Tensor, region_to_nchw, unit_to_byte,
};
use crate::progress::count_progress;
use crate::tiling::{Tile, tile_grid};

const DEFAULT_TILE_SIZE: NonZeroU32 = NonZeroU32::new(512).expect("tile size is non-zero");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UpscaleModel {
    #[default]
    RealesrAnimevideov3X4,
    RealesrGeneralX4v3,
}

impl UpscaleModel {
    pub(crate) const fn asset(self) -> &'static ModelAsset {
        match self {
            Self::RealesrAnimevideov3X4 => &assets::REALESR_ANIMEVIDEOV3_X4,
            Self::RealesrGeneralX4v3 => &assets::REALESR_GENERAL_X4V3,
        }
    }

    const fn seamless_overlap(self) -> u32 {
        match self {
            Self::RealesrAnimevideov3X4 => 24,
            Self::RealesrGeneralX4v3 => 40,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "UpscaleFields")]
pub(crate) struct UpscaleStep {
    model: UpscaleModel,
    tile_size: NonZeroU32,
    tile_overlap: u32,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct UpscaleFields {
    model: UpscaleModel,
    tile_size: NonZeroU32,
    tile_overlap: Option<u32>,
}

impl Default for UpscaleFields {
    fn default() -> Self {
        Self {
            model: UpscaleModel::default(),
            tile_size: DEFAULT_TILE_SIZE,
            tile_overlap: None,
        }
    }
}

impl TryFrom<UpscaleFields> for UpscaleStep {
    type Error = &'static str;

    fn try_from(fields: UpscaleFields) -> Result<Self, Self::Error> {
        let tile_size = fields.tile_size.get();
        let tile_overlap = match fields.tile_overlap {
            Some(overlap) if overlap > tile_size => {
                return Err("tile_overlap must not exceed tile_size");
            }
            Some(overlap) => overlap,
            None => fields.model.seamless_overlap().min(tile_size),
        };
        Ok(Self {
            model: fields.model,
            tile_size: fields.tile_size,
            tile_overlap,
        })
    }
}

impl Default for UpscaleStep {
    fn default() -> Self {
        Self::try_from(UpscaleFields::default()).expect("default tiling is valid")
    }
}

impl UpscaleStep {
    pub(crate) const fn model(&self) -> UpscaleModel {
        self.model
    }
}

pub(crate) fn upscale(
    mut image: RgbaImage,
    step: &UpscaleStep,
    models: &mut dyn ModelProvider,
) -> Result<RgbaImage, PipelineError> {
    let asset = step.model.asset();
    let session = models.session(asset)?;
    let opaque = is_opaque(&image);
    if !opaque {
        bleed_transparent_colors(&mut image, step.model.seamless_overlap());
    }
    let mut upscaled = upscale_color(&image, step, session, asset.name)?;
    if !opaque {
        let alpha = resized(
            &alpha_plane(&image),
            Dimensions::of(&upscaled),
            FilterType::Lanczos3,
        )?;
        replace_alpha(&mut upscaled, &alpha);
    }
    Ok(upscaled)
}

fn upscale_color(
    image: &RgbaImage,
    step: &UpscaleStep,
    session: &mut dyn InferenceSession,
    model_name: &'static str,
) -> Result<RgbaImage, PipelineError> {
    let dimensions = Dimensions::of(image);
    let tiles = tile_grid(dimensions, step.tile_size, step.tile_overlap);
    let progress = count_progress(tiles.len() as u64, format!("upscaling with {model_name}"));
    let mut canvas: Option<(u32, RgbaImage)> = None;
    for tile in &tiles {
        let output = session.run(region_to_nchw(
            image,
            tile.source,
            Normalization::UNIT_RANGE,
        ))?;
        let scale = tile_scale(&output, tile.source, model_name)?;
        let (canvas_scale, mut target) = match canvas.take() {
            Some(existing) => existing,
            None => (scale, allocate_canvas(dimensions, scale)?),
        };
        if scale != canvas_scale {
            return Err(unexpected_shape(&output, model_name));
        }
        blit_tile_core(&mut target, &output, *tile, scale);
        canvas = Some((canvas_scale, target));
        progress.inc(1);
    }
    progress.finish_and_clear();
    let (_, upscaled) = canvas.expect("a non-empty image always yields at least one tile");
    Ok(upscaled)
}

fn allocate_canvas(source: Dimensions, scale: u32) -> Result<RgbaImage, PipelineError> {
    let target = source
        .scaled(scale)
        .ok_or(PipelineError::ImageTooLarge {
            dimensions: source,
            limit: MAX_PIXELS,
        })
        .and_then(within_pixel_budget)?;
    Ok(RgbaImage::new(target.width, target.height))
}

fn unexpected_shape(output: &Tensor, model_name: &'static str) -> PipelineError {
    PipelineError::UnexpectedTensorShape {
        model: model_name,
        expected: "[1, 3, height * scale, width * scale] with a consistent integer scale",
        actual: output.shape().to_vec(),
    }
}

fn tile_scale(
    output: &Tensor,
    source: BoundingBox,
    model_name: &'static str,
) -> Result<u32, PipelineError> {
    let (source_width, source_height) = (source.width as usize, source.height as usize);
    match *output.shape() {
        [1, 3, height, width]
            if height >= source_height
                && height % source_height == 0
                && width == source_width * (height / source_height) =>
        {
            u32::try_from(height / source_height).map_err(|_| unexpected_shape(output, model_name))
        }
        _ => Err(unexpected_shape(output, model_name)),
    }
}

fn blit_tile_core(canvas: &mut RgbaImage, output: &Tensor, tile: Tile, scale: u32) {
    let scale = scale as usize;
    let tile_width = tile.source.width as usize * scale;
    let plane_len = tile_width * tile.source.height as usize * scale;
    let (red, rest) = output.data().split_at(plane_len);
    let (green, blue) = rest.split_at(plane_len);
    let offset_x = (tile.core.x - tile.source.x) as usize * scale;
    let offset_y = (tile.core.y - tile.source.y) as usize * scale;
    let start_x = tile.core.x as usize * scale;
    let columns = tile.core.width as usize * scale;
    let row_stride = canvas.width() as usize * 4;
    let raw: &mut [u8] = canvas;
    raw.par_chunks_exact_mut(row_stride)
        .skip(tile.core.y as usize * scale)
        .take(tile.core.height as usize * scale)
        .enumerate()
        .for_each(|(row, line)| {
            let source_row = (offset_y + row) * tile_width + offset_x;
            let pixels = line[start_x * 4..(start_x + columns) * 4]
                .as_chunks_mut::<4>()
                .0;
            for (column, pixel) in pixels.iter_mut().enumerate() {
                let index = source_row + column;
                *pixel = [
                    unit_to_byte(red[index]),
                    unit_to_byte(green[index]),
                    unit_to_byte(blue[index]),
                    u8::MAX,
                ];
            }
        });
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::testing::{FakeModels, FnSession, nearest_upscale_session};

    fn gradient(width: u32, height: u32, alpha: u8) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            Rgba([(x * 7 % 256) as u8, (y * 5 % 256) as u8, 90, alpha])
        })
    }

    fn step(tile_size: u32, tile_overlap: u32) -> UpscaleStep {
        UpscaleStep {
            model: UpscaleModel::RealesrGeneralX4v3,
            tile_size: NonZeroU32::new(tile_size).expect("non-zero"),
            tile_overlap,
        }
    }

    #[test]
    fn tiled_upscale_matches_single_pass() {
        let image = gradient(37, 23, 255);
        let mut models = FakeModels::with_session(nearest_upscale_session(2));

        let tiled = upscale(image.clone(), &step(8, 3), &mut models).expect("tiled upscale");
        let single = upscale(image.clone(), &step(512, 0), &mut models).expect("single upscale");

        assert_eq!(tiled.dimensions(), (74, 46));
        assert_eq!(tiled, single);
        assert_eq!(tiled.get_pixel(20, 10), image.get_pixel(10, 5));
        assert_eq!(models.loaded(), ["realesr-general-x4v3"]);
    }

    #[test]
    fn transparent_images_keep_scaled_alpha() {
        let mut image = gradient(16, 16, 255);
        for y in 0..16 {
            for x in 0..4 {
                image.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            }
        }
        let mut models = FakeModels::with_session(nearest_upscale_session(4));

        let output = upscale(image, &step(512, 24), &mut models).expect("upscale");

        assert_eq!(output.dimensions(), (64, 64));
        assert_eq!(output.get_pixel(2, 30)[3], 0);
        assert_eq!(output.get_pixel(40, 30)[3], 255);
        assert_ne!(output.get_pixel(2, 30).0[..3], [0, 0, 0]);
    }

    #[test]
    fn bleed_reaches_as_far_as_the_model_sees() {
        let mut image = RgbaImage::from_pixel(48, 4, Rgba([0, 0, 0, 0]));
        for y in 0..4 {
            image.put_pixel(47, y, Rgba([200, 100, 50, 255]));
        }
        let step: UpscaleStep =
            serde_json::from_str(r#"{"model":"realesr_general_x4v3"}"#).expect("valid");
        let mut models = FakeModels::with_session(nearest_upscale_session(4));

        let output = upscale(image, &step, &mut models).expect("upscale");

        let far_transparent = output.get_pixel(4 * (47 - 36), 8);
        assert_eq!(far_transparent[3], 0);
        assert_eq!(far_transparent.0[..3], [200, 100, 50]);
    }

    #[test]
    fn inconsistent_scale_between_tiles_is_rejected() {
        let mut calls = 0usize;
        let session = FnSession(move |input: Tensor| {
            calls += 1;
            let scale = if calls == 1 { 2 } else { 3 };
            let (height, width) = (input.shape()[2] * scale, input.shape()[3] * scale);
            Tensor::new(vec![1, 3, height, width], vec![0.0; 3 * height * width])
        });
        let mut models = FakeModels::with_session(session);

        let result = upscale(gradient(16, 8, 255), &step(8, 0), &mut models);

        assert!(matches!(
            result,
            Err(PipelineError::UnexpectedTensorShape { .. })
        ));
    }

    #[test]
    fn rejects_non_integer_scale_outputs() {
        let output = Tensor::new(vec![1, 3, 5, 5], vec![0.0; 75]).expect("valid");

        let result = tile_scale(&output, BoundingBox::new(0, 0, 2, 2), "test");

        assert!(matches!(
            result,
            Err(PipelineError::UnexpectedTensorShape { .. })
        ));
    }

    #[test]
    fn overlap_defaults_cover_each_receptive_field() {
        let anime: UpscaleStep = serde_json::from_str("{}").expect("valid");
        let general: UpscaleStep =
            serde_json::from_str(r#"{"model":"realesr_general_x4v3"}"#).expect("valid");

        assert_eq!(anime, UpscaleStep::default());
        assert_eq!(anime.tile_overlap, 24);
        assert_eq!(general.tile_overlap, 40);
        assert_eq!(general.tile_size, DEFAULT_TILE_SIZE);
    }

    #[test]
    fn overlap_larger_than_tile_is_rejected() {
        assert!(
            serde_json::from_str::<UpscaleStep>(r#"{"tile_size":16,"tile_overlap":17}"#).is_err()
        );
        assert!(serde_json::from_str::<UpscaleStep>(r#"{"tile_size":0}"#).is_err());
        let small: UpscaleStep =
            serde_json::from_str(r#"{"model":"realesr_general_x4v3","tile_size":32}"#)
                .expect("default overlap adapts to small tiles");
        assert_eq!(small.tile_overlap, 32);
        assert!(serde_json::from_str::<UpscaleStep>(r#"{"tiles":4}"#).is_err());
    }
}
