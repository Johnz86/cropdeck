use std::num::NonZeroU32;

use fast_image_resize::FilterType;
use image::imageops::crop_imm;
use image::{DynamicImage, RgbImage, RgbaImage};
use rayon::prelude::*;
use serde::Deserialize;

use crate::assets::{self, ModelAsset};
use crate::error::PipelineError;
use crate::geometry::{BoundingBox, Dimensions};
use crate::imaging::{bleed_transparent_colors, is_opaque, resized, split_alpha, with_alpha};
use crate::inference::{
    InferenceSession, ModelProvider, Normalization, Tensor, rgb_to_nchw, unit_to_byte,
};
use crate::progress::count_progress;
use crate::tiling::{Tile, tile_grid};

const TRANSPARENT_BLEED_RADIUS: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpscaleModel {
    #[default]
    RealesrAnimevideov3X4,
    RealesrGeneralX4v3,
}

impl UpscaleModel {
    #[must_use]
    pub const fn asset(self) -> &'static ModelAsset {
        match self {
            Self::RealesrAnimevideov3X4 => &assets::REALESR_ANIMEVIDEOV3_X4,
            Self::RealesrGeneralX4v3 => &assets::REALESR_GENERAL_X4V3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpscaleStep {
    #[serde(default)]
    model: UpscaleModel,
    #[serde(default = "UpscaleStep::default_tile_size")]
    tile_size: NonZeroU32,
    #[serde(default = "UpscaleStep::default_tile_overlap")]
    tile_overlap: u32,
}

impl Default for UpscaleStep {
    fn default() -> Self {
        Self {
            model: UpscaleModel::default(),
            tile_size: Self::default_tile_size(),
            tile_overlap: Self::default_tile_overlap(),
        }
    }
}

impl UpscaleStep {
    const fn default_tile_size() -> NonZeroU32 {
        NonZeroU32::new(512).expect("default tile size is non-zero")
    }

    const fn default_tile_overlap() -> u32 {
        24
    }

    #[must_use]
    pub const fn model(&self) -> UpscaleModel {
        self.model
    }
}

pub fn upscale(
    image: &RgbaImage,
    step: &UpscaleStep,
    models: &mut dyn ModelProvider,
) -> Result<RgbaImage, PipelineError> {
    let dimensions = Dimensions::of(image);
    if dimensions.is_empty() {
        return Err(PipelineError::EmptyImage);
    }
    let asset = step.model.asset();
    let session = models.session(asset)?;
    if is_opaque(image) {
        let rgb = DynamicImage::ImageRgba8(image.clone()).into_rgb8();
        let upscaled = upscale_rgb(&rgb, step, session, asset.name)?;
        return Ok(DynamicImage::ImageRgb8(upscaled).into_rgba8());
    }
    let mut bled = image.clone();
    bleed_transparent_colors(&mut bled, TRANSPARENT_BLEED_RADIUS);
    let (rgb, alpha) = split_alpha(&bled);
    let upscaled = upscale_rgb(&rgb, step, session, asset.name)?;
    let alpha = resized(&alpha, Dimensions::of(&upscaled), FilterType::Lanczos3)?;
    Ok(with_alpha(&upscaled, &alpha))
}

fn upscale_rgb(
    rgb: &RgbImage,
    step: &UpscaleStep,
    session: &mut dyn InferenceSession,
    model_name: &'static str,
) -> Result<RgbImage, PipelineError> {
    let dimensions = Dimensions::of(rgb);
    let tiles = tile_grid(dimensions, step.tile_size.get(), step.tile_overlap);
    let progress = count_progress(tiles.len() as u64, format!("upscaling with {model_name}"));
    let mut canvas: Option<(u32, RgbImage)> = None;
    for tile in &tiles {
        let source = crop_imm(
            rgb,
            tile.source.x,
            tile.source.y,
            tile.source.width,
            tile.source.height,
        )
        .to_image();
        let output = session.run(rgb_to_nchw(&source, Normalization::UNIT_RANGE))?;
        let scale = tile_scale(&output, tile.source, model_name)?;
        let (canvas_scale, target) = canvas.get_or_insert_with(|| {
            (
                scale,
                RgbImage::new(dimensions.width * scale, dimensions.height * scale),
            )
        });
        if scale != *canvas_scale {
            return Err(unexpected_shape(&output, model_name));
        }
        blit_tile_core(target, &output, *tile, scale);
        progress.inc(1);
    }
    progress.finish_and_clear();
    let (_, upscaled) = canvas.expect("a non-empty image always yields at least one tile");
    Ok(upscaled)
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
    match output.shape() {
        &[1, 3, height, width]
            if height >= source_height
                && height % source_height == 0
                && width == source_width * (height / source_height) =>
        {
            u32::try_from(height / source_height).map_err(|_| unexpected_shape(output, model_name))
        }
        _ => Err(unexpected_shape(output, model_name)),
    }
}

fn blit_tile_core(canvas: &mut RgbImage, output: &Tensor, tile: Tile, scale: u32) {
    let scale = scale as usize;
    let tile_width = tile.source.width as usize * scale;
    let plane_len = tile_width * tile.source.height as usize * scale;
    let (red, rest) = output.data().split_at(plane_len);
    let (green, blue) = rest.split_at(plane_len);
    let offset_x = (tile.core.x - tile.source.x) as usize * scale;
    let offset_y = (tile.core.y - tile.source.y) as usize * scale;
    let start_x = tile.core.x as usize * scale;
    let columns = tile.core.width as usize * scale;
    let row_stride = canvas.width() as usize * 3;
    let raw: &mut [u8] = canvas;
    raw.par_chunks_exact_mut(row_stride)
        .skip(tile.core.y as usize * scale)
        .take(tile.core.height as usize * scale)
        .enumerate()
        .for_each(|(row, line)| {
            let source_row = (offset_y + row) * tile_width + offset_x;
            line[start_x * 3..(start_x + columns) * 3]
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .enumerate()
                .for_each(|(column, pixel)| {
                    let index = source_row + column;
                    *pixel = [
                        unit_to_byte(red[index]),
                        unit_to_byte(green[index]),
                        unit_to_byte(blue[index]),
                    ];
                });
        });
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::testing::{FakeModels, nearest_upscale_session};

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

        let tiled = upscale(&image, &step(8, 3), &mut models).expect("tiled upscale");
        let single = upscale(&image, &step(512, 0), &mut models).expect("single upscale");

        assert_eq!(tiled.dimensions(), (74, 46));
        assert_eq!(tiled, single);
        assert_eq!(tiled.get_pixel(20, 10), image.get_pixel(10, 5));
        assert_eq!(models.loaded(), vec!["realesr-general-x4v3"]);
    }

    #[test]
    fn transparent_images_keep_scaled_alpha() {
        let mut image = gradient(16, 16, 255);
        (0..16).for_each(|y| (0..4).for_each(|x| image.put_pixel(x, y, Rgba([0, 0, 0, 0]))));
        let mut models = FakeModels::with_session(nearest_upscale_session(4));

        let output = upscale(&image, &step(512, 24), &mut models).expect("upscale");

        assert_eq!(output.dimensions(), (64, 64));
        assert_eq!(output.get_pixel(2, 30)[3], 0);
        assert_eq!(output.get_pixel(40, 30)[3], 255);
        assert_ne!(output.get_pixel(2, 30).0[..3], [0, 0, 0]);
    }

    #[test]
    fn rejects_non_integer_scale_outputs() {
        let output = Tensor::new(vec![1, 3, 5, 5], vec![0.0; 75]);

        let result = tile_scale(&output, BoundingBox::new(0, 0, 2, 2), "test");

        assert!(matches!(
            result,
            Err(PipelineError::UnexpectedTensorShape { .. })
        ));
    }

    #[test]
    fn default_step_uses_anime_model_with_overlap() {
        let step = UpscaleStep::default();

        assert_eq!(step.model(), UpscaleModel::RealesrAnimevideov3X4);
        assert_eq!(step.tile_size.get(), 512);
        assert_eq!(step.tile_overlap, 24);
    }
}
