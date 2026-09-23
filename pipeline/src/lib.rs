pub mod alpha;
pub mod config;
pub mod error;
pub mod geometry;
pub mod models;
pub mod postprocess;
pub mod tiling;

use image::RgbaImage;
use image::imageops::{FilterType, crop_imm, resize};

use crate::alpha::{dilate_alpha_rgb, find_non_empty_alpha_bounds, join_rgba, split_rgba};
use crate::config::{EnhancementRequest, IsolationKind, UpscaleModelKind};
use crate::error::PipelineError;
use crate::models::segmenter::NeuralSegmenter;
use crate::models::upscaler::NeuralUpscaler;
use crate::models::{SegmenterModel, SuperResolutionModel};
use crate::postprocess::fit_target_dimensions;
use crate::tiling::TilingGrid;

pub fn execute_enhancement(request: &EnhancementRequest) -> Result<RgbaImage, PipelineError> {
    let raw_image = image::open(&request.source_path)
        .map_err(|source| PipelineError::OpenInputImage {
            path: request.source_path.clone(),
            source,
        })?
        .to_rgba8();

    let mut current_rgba = if let Some(crop_box) = request.source_crop {
        if crop_box.right() > raw_image.width() || crop_box.bottom() > raw_image.height() {
            return Err(PipelineError::PointOutOfBounds {
                x: crop_box.right(),
                y: crop_box.bottom(),
                width: raw_image.width(),
                height: raw_image.height(),
            });
        }
        let cropped = crop_imm(
            &raw_image,
            crop_box.x,
            crop_box.y,
            crop_box.width,
            crop_box.height,
        );
        cropped.to_image()
    } else {
        raw_image
    };

    match request.isolation.kind {
        IsolationKind::None => {}
        IsolationKind::PointPrompt => {
            if let Some(point) = request.isolation.point {
                let (rgb, _) = split_rgba(&current_rgba);
                let segmenter = NeuralSegmenter::new("models/enc.onnx", "models/dec.onnx");
                let alpha_mask = segmenter.segment_point(&rgb, point)?;
                current_rgba = join_rgba(&rgb, &alpha_mask);
            }
        }
        IsolationKind::Automatic => {
            let (rgb, _) = split_rgba(&current_rgba);
            let segmenter = NeuralSegmenter::new("models/enc.onnx", "models/dec.onnx");
            let alpha_mask = segmenter.segment_auto(&rgb)?;
            current_rgba = join_rgba(&rgb, &alpha_mask);
        }
    }

    if request.tight_bounding_box {
        let (_, alpha) = split_rgba(&current_rgba);
        if let Ok(bbox) = find_non_empty_alpha_bounds(&alpha) {
            let cropped_view = crop_imm(&current_rgba, bbox.x, bbox.y, bbox.width, bbox.height);
            current_rgba = cropped_view.to_image();
        }
    }

    if request.upscale.model != UpscaleModelKind::None {
        dilate_alpha_rgb(&mut current_rgba, 12);

        let (rgb, alpha) = split_rgba(&current_rgba);
        let upscaler = NeuralUpscaler::new("models/upscaler.onnx", 4);

        let upscaled_rgb = if request.upscale.tile_size > 0
            && (rgb.width() > request.upscale.tile_size || rgb.height() > request.upscale.tile_size)
        {
            execute_tiled_upscale(
                &rgb,
                &upscaler,
                request.upscale.tile_size,
                request.upscale.tile_padding,
            )?
        } else {
            upscaler.upscale(&rgb)?
        };

        let upscaled_alpha = resize(
            &alpha,
            upscaled_rgb.width(),
            upscaled_rgb.height(),
            FilterType::Lanczos3,
        );

        current_rgba = join_rgba(&upscaled_rgb, &upscaled_alpha);
    }

    if let Some(target) = request.upscale.target_dimensions {
        current_rgba = fit_target_dimensions(&current_rgba, target);
    }

    if let Some(parent) = request
        .destination_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }

    current_rgba
        .save(&request.destination_path)
        .map_err(|source| PipelineError::SaveOutputImage {
            path: request.destination_path.clone(),
            source,
        })?;

    Ok(current_rgba)
}

fn execute_tiled_upscale(
    image: &image::RgbImage,
    model: &dyn SuperResolutionModel,
    tile_size: u32,
    padding: u32,
) -> Result<image::RgbImage, PipelineError> {
    let scale = model.scale_factor();
    let grid = TilingGrid::new(tile_size, padding, image.width(), image.height())?;
    let tiles = grid.generate_tiles();

    let mut output = image::RgbImage::new(image.width() * scale, image.height() * scale);

    for tile in tiles {
        let sub_view = crop_imm(
            image,
            tile.source.x,
            tile.source.y,
            tile.source.width,
            tile.source.height,
        );
        let sub_image = sub_view.to_image();
        let upscaled_tile = model.upscale(&sub_image)?;

        let offset_x = (tile.core.x - tile.source.x) * scale;
        let offset_y = (tile.core.y - tile.source.y) * scale;
        let core_w = tile.core.width * scale;
        let core_h = tile.core.height * scale;

        for cy in 0..core_h {
            for cx in 0..core_w {
                let pixel = upscaled_tile.get_pixel(offset_x + cx, offset_y + cy);
                output.put_pixel(tile.core.x * scale + cx, tile.core.y * scale + cy, *pixel);
            }
        }
    }

    Ok(output)
}
