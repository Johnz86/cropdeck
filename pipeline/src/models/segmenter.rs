use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use image::{GrayImage, Luma, Rgb, RgbImage};

use crate::error::PipelineError;
use crate::geometry::Point2D;
use crate::models::SegmenterModel;

#[derive(Debug, Clone)]
pub struct NeuralSegmenter {
    model_path: PathBuf,
}

impl NeuralSegmenter {
    pub fn new<P: AsRef<Path>>(encoder_path: P, decoder_path: P) -> Self {
        let path = encoder_path.as_ref();
        let chosen = if path.exists() {
            path.to_path_buf()
        } else {
            let candidates = [
                PathBuf::from("models/segmenters/u2netp.onnx"),
                PathBuf::from("pipeline/models/segmenters/u2netp.onnx"),
                PathBuf::from("../models/segmenters/u2netp.onnx"),
                decoder_path.as_ref().to_path_buf(),
            ];
            candidates
                .into_iter()
                .find(|p| p.exists())
                .unwrap_or_else(|| path.to_path_buf())
        };
        Self { model_path: chosen }
    }

    pub fn with_model_path<P: AsRef<Path>>(path: P) -> Self {
        Self {
            model_path: path.as_ref().to_path_buf(),
        }
    }

    #[must_use]
    pub fn model_path(&self) -> &Path {
        &self.model_path
    }
}

impl SegmenterModel for NeuralSegmenter {
    fn segment_point(&self, input: &RgbImage, point: Point2D) -> Result<GrayImage, PipelineError> {
        let (width, height) = input.dimensions();
        if !crate::geometry::Dimensions::new(width, height).contains(point) {
            return Err(PipelineError::PointOutOfBounds {
                x: point.x,
                y: point.y,
                width,
                height,
            });
        }

        #[cfg(feature = "onnx")]
        if self.model_path.exists() {
            let prob_mask = run_u2netp_inference(&self.model_path, input)?;
            return isolate_point_from_probability_mask(&prob_mask, point);
        }

        fallback_segment_point(input, point)
    }

    fn segment_auto(&self, input: &RgbImage) -> Result<GrayImage, PipelineError> {
        #[cfg(feature = "onnx")]
        if self.model_path.exists() {
            let prob_mask = run_u2netp_inference(&self.model_path, input)?;
            let (width, height) = prob_mask.dimensions();
            let mut binary = vec![false; (width * height) as usize];
            for y in 0..height {
                for x in 0..width {
                    let idx = (y * width + x) as usize;
                    binary[idx] = prob_mask.get_pixel(x, y)[0] >= 64;
                }
            }
            let filled = fill_mask_holes(&binary, width, height);
            let mut mask = GrayImage::new(width, height);
            for y in 0..height {
                for x in 0..width {
                    let idx = (y * width + x) as usize;
                    if filled[idx] {
                        let original_prob = prob_mask.get_pixel(x, y)[0];
                        mask.put_pixel(x, y, Luma([original_prob.max(200)]));
                    }
                }
            }
            return Ok(mask);
        }

        fallback_segment_auto(input)
    }
}

#[cfg(feature = "onnx")]
fn run_u2netp_inference(model_path: &Path, input: &RgbImage) -> Result<GrayImage, PipelineError> {
    use ort::session::Session;
    use ort::value::Tensor;

    let mut session = Session::builder()
        .map_err(|err| PipelineError::OnnxRuntime(err.to_string()))?
        .commit_from_file(model_path)
        .map_err(|err| PipelineError::OnnxRuntime(err.to_string()))?;

    let (orig_width, orig_height) = input.dimensions();
    let resized = image::imageops::resize(input, 320, 320, image::imageops::FilterType::Triangle);

    let mean = [0.485f32, 0.456, 0.406];
    let std = [0.229f32, 0.224, 0.225];

    let plane_size = 320 * 320;
    let mut input_data = vec![0.0f32; 3 * plane_size];

    for y in 0..320 {
        for x in 0..320 {
            let p = resized.get_pixel(x, y);
            let idx = (y * 320 + x) as usize;
            input_data[idx] = ((p[0] as f32 / 255.0) - mean[0]) / std[0];
            input_data[plane_size + idx] = ((p[1] as f32 / 255.0) - mean[1]) / std[1];
            input_data[2 * plane_size + idx] = ((p[2] as f32 / 255.0) - mean[2]) / std[2];
        }
    }

    let input_name = session
        .inputs()
        .first()
        .map(|outlet| outlet.name().to_string())
        .unwrap_or_else(|| "input.1".to_string());

    let tensor = Tensor::from_array(([1, 3, 320, 320], input_data))
        .map_err(|err| PipelineError::OnnxRuntime(err.to_string()))?;

    let outputs = session
        .run(ort::inputs![input_name => tensor])
        .map_err(|err| PipelineError::OnnxRuntime(err.to_string()))?;

    let (_shape, slice) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|err| PipelineError::OnnxRuntime(err.to_string()))?;

    let mut min_val = f32::INFINITY;
    let mut max_val = f32::NEG_INFINITY;
    for &val in slice {
        if val < min_val {
            min_val = val;
        }
        if val > max_val {
            max_val = val;
        }
    }

    let range = (max_val - min_val).max(1e-6);
    let mut mask_320 = GrayImage::new(320, 320);

    for y in 0..320 {
        for x in 0..320 {
            let idx = (y * 320 + x) as usize;
            let norm = (slice[idx] - min_val) / range;
            let val = (norm * 255.0).clamp(0.0, 255.0) as u8;
            mask_320.put_pixel(x, y, Luma([val]));
        }
    }

    Ok(image::imageops::resize(
        &mask_320,
        orig_width,
        orig_height,
        image::imageops::FilterType::Lanczos3,
    ))
}

#[cfg(feature = "onnx")]
fn isolate_point_from_probability_mask(
    prob_mask: &GrayImage,
    point: Point2D,
) -> Result<GrayImage, PipelineError> {
    let (width, height) = prob_mask.dimensions();
    let total_pixels = (width * height) as usize;
    let mut binary_fg = vec![false; total_pixels];

    for y in 0..height {
        for x in 0..width {
            let idx = (y * width + x) as usize;
            binary_fg[idx] = prob_mask.get_pixel(x, y)[0] >= 64;
        }
    }

    let seed = find_nearest_foreground_seed(&binary_fg, point, width, height).unwrap_or(point);

    let mut selected = vec![false; total_pixels];
    let mut queue = VecDeque::new();
    let start_idx = (seed.y * width + seed.x) as usize;
    selected[start_idx] = true;
    queue.push_back(seed);

    while let Some(current) = queue.pop_front() {
        let neighbors = [
            (current.x.wrapping_sub(1), current.y),
            (current.x + 1, current.y),
            (current.x, current.y.wrapping_sub(1)),
            (current.x, current.y + 1),
        ];

        for (nx, ny) in neighbors {
            if nx < width && ny < height {
                let idx = (ny * width + nx) as usize;
                if !selected[idx] && binary_fg[idx] {
                    selected[idx] = true;
                    queue.push_back(Point2D::new(nx, ny));
                }
            }
        }
    }

    let filled = fill_mask_holes(&selected, width, height);
    let mut output_mask = GrayImage::new(width, height);

    for y in 0..height {
        for x in 0..width {
            let idx = (y * width + x) as usize;
            if filled[idx] {
                let prob = prob_mask.get_pixel(x, y)[0];
                let alpha = if selected[idx] { prob.max(220) } else { 255 };
                output_mask.put_pixel(x, y, Luma([alpha]));
            }
        }
    }

    Ok(output_mask)
}

fn fallback_segment_point(input: &RgbImage, point: Point2D) -> Result<GrayImage, PipelineError> {
    let (width, height) = input.dimensions();
    let bg_color = estimate_background_color(input);
    let exterior_bg = flood_fill_exterior_background(input, bg_color, 16.0, 6.0);
    let mut candidate_fg = vec![false; (width * height) as usize];

    for i in 0..candidate_fg.len() {
        candidate_fg[i] = !exterior_bg[i];
    }

    let filled_candidates = fill_mask_holes(&candidate_fg, width, height);
    let seed = find_nearest_foreground_seed(&filled_candidates, point, width, height);

    let mut selected = vec![false; (width * height) as usize];
    if let Some(start) = seed {
        let mut queue = VecDeque::new();
        let start_idx = (start.y * width + start.x) as usize;
        selected[start_idx] = true;
        queue.push_back(start);

        while let Some(current) = queue.pop_front() {
            let neighbors = [
                (current.x.wrapping_sub(1), current.y),
                (current.x + 1, current.y),
                (current.x, current.y.wrapping_sub(1)),
                (current.x, current.y + 1),
            ];

            for (nx, ny) in neighbors {
                if nx < width && ny < height {
                    let idx = (ny * width + nx) as usize;
                    if !selected[idx] && filled_candidates[idx] {
                        selected[idx] = true;
                        queue.push_back(Point2D::new(nx, ny));
                    }
                }
            }
        }
    }

    let final_mask = fill_mask_holes(&selected, width, height);
    let mut mask = GrayImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let idx = (y * width + x) as usize;
            if final_mask[idx] {
                mask.put_pixel(x, y, Luma([255]));
            }
        }
    }

    Ok(mask)
}

fn fallback_segment_auto(input: &RgbImage) -> Result<GrayImage, PipelineError> {
    let (width, height) = input.dimensions();
    let bg_color = estimate_background_color(input);
    let exterior_bg = flood_fill_exterior_background(input, bg_color, 16.0, 6.0);
    let mut candidate_fg = vec![false; (width * height) as usize];

    for i in 0..candidate_fg.len() {
        candidate_fg[i] = !exterior_bg[i];
    }

    let final_mask = fill_mask_holes(&candidate_fg, width, height);
    let mut mask = GrayImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let idx = (y * width + x) as usize;
            if final_mask[idx] {
                mask.put_pixel(x, y, Luma([255]));
            }
        }
    }

    Ok(mask)
}

fn estimate_background_color(image: &RgbImage) -> [f32; 3] {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return [0.0, 0.0, 0.0];
    }

    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    let mut count = 0u64;

    for x in 0..width {
        let p1 = image.get_pixel(x, 0);
        let p2 = image.get_pixel(x, height - 1);
        r_sum += p1[0] as u64 + p2[0] as u64;
        g_sum += p1[1] as u64 + p2[1] as u64;
        b_sum += p1[2] as u64 + p2[2] as u64;
        count += 2;
    }

    for y in 1..height.saturating_sub(1) {
        let p1 = image.get_pixel(0, y);
        let p2 = image.get_pixel(width - 1, y);
        r_sum += p1[0] as u64 + p2[0] as u64;
        g_sum += p1[1] as u64 + p2[1] as u64;
        b_sum += p1[2] as u64 + p2[2] as u64;
        count += 2;
    }

    if count == 0 {
        return [0.0, 0.0, 0.0];
    }

    [
        r_sum as f32 / count as f32,
        g_sum as f32 / count as f32,
        b_sum as f32 / count as f32,
    ]
}

fn color_distance(pixel: &Rgb<u8>, bg: [f32; 3]) -> f32 {
    let dr = pixel[0] as f32 - bg[0];
    let dg = pixel[1] as f32 - bg[1];
    let db = pixel[2] as f32 - bg[2];
    (dr * dr + dg * dg + db * db).sqrt()
}

fn compute_gradient_at(image: &RgbImage, x: u32, y: u32, width: u32, height: u32) -> f32 {
    let x_prev = x.saturating_sub(1);
    let x_next = (x + 1).min(width - 1);
    let y_prev = y.saturating_sub(1);
    let y_next = (y + 1).min(height - 1);

    let p_left = image.get_pixel(x_prev, y);
    let p_right = image.get_pixel(x_next, y);
    let p_up = image.get_pixel(x, y_prev);
    let p_down = image.get_pixel(x, y_next);

    let lum_left = 0.299 * p_left[0] as f32 + 0.587 * p_left[1] as f32 + 0.114 * p_left[2] as f32;
    let lum_right =
        0.299 * p_right[0] as f32 + 0.587 * p_right[1] as f32 + 0.114 * p_right[2] as f32;
    let lum_up = 0.299 * p_up[0] as f32 + 0.587 * p_up[1] as f32 + 0.114 * p_up[2] as f32;
    let lum_down = 0.299 * p_down[0] as f32 + 0.587 * p_down[1] as f32 + 0.114 * p_down[2] as f32;

    (lum_right - lum_left).abs() + (lum_down - lum_up).abs()
}

fn flood_fill_exterior_background(
    image: &RgbImage,
    bg_color: [f32; 3],
    bg_tol: f32,
    grad_tol: f32,
) -> Vec<bool> {
    let (width, height) = image.dimensions();
    let total_pixels = (width * height) as usize;
    let mut is_exterior_bg = vec![false; total_pixels];
    let mut queue = VecDeque::new();

    let is_flat_bg = |x: u32, y: u32| -> bool {
        let pixel = image.get_pixel(x, y);
        let dist = color_distance(pixel, bg_color);
        let grad = compute_gradient_at(image, x, y, width, height);
        dist < bg_tol && grad < grad_tol
    };

    for x in 0..width {
        if is_flat_bg(x, 0) {
            let idx = x as usize;
            is_exterior_bg[idx] = true;
            queue.push_back((x, 0));
        }
        if height > 1 && is_flat_bg(x, height - 1) {
            let idx = ((height - 1) * width + x) as usize;
            if !is_exterior_bg[idx] {
                is_exterior_bg[idx] = true;
                queue.push_back((x, height - 1));
            }
        }
    }

    for y in 0..height {
        if is_flat_bg(0, y) {
            let idx = (y * width) as usize;
            if !is_exterior_bg[idx] {
                is_exterior_bg[idx] = true;
                queue.push_back((0, y));
            }
        }
        if width > 1 && is_flat_bg(width - 1, y) {
            let idx = (y * width + (width - 1)) as usize;
            if !is_exterior_bg[idx] {
                is_exterior_bg[idx] = true;
                queue.push_back((width - 1, y));
            }
        }
    }

    while let Some((cx, cy)) = queue.pop_front() {
        let neighbors = [
            (cx.wrapping_sub(1), cy),
            (cx + 1, cy),
            (cx, cy.wrapping_sub(1)),
            (cx, cy + 1),
        ];

        for (nx, ny) in neighbors {
            if nx < width && ny < height {
                let idx = (ny * width + nx) as usize;
                if !is_exterior_bg[idx] && is_flat_bg(nx, ny) {
                    is_exterior_bg[idx] = true;
                    queue.push_back((nx, ny));
                }
            }
        }
    }

    is_exterior_bg
}

fn fill_mask_holes(mask: &[bool], width: u32, height: u32) -> Vec<bool> {
    let total_pixels = (width * height) as usize;
    let mut outside = vec![false; total_pixels];
    let mut queue = VecDeque::new();

    for x in 0..width {
        let top_idx = x as usize;
        if !mask[top_idx] && !outside[top_idx] {
            outside[top_idx] = true;
            queue.push_back((x, 0));
        }
        if height > 1 {
            let btm_idx = ((height - 1) * width + x) as usize;
            if !mask[btm_idx] && !outside[btm_idx] {
                outside[btm_idx] = true;
                queue.push_back((x, height - 1));
            }
        }
    }

    for y in 0..height {
        let left_idx = (y * width) as usize;
        if !mask[left_idx] && !outside[left_idx] {
            outside[left_idx] = true;
            queue.push_back((0, y));
        }
        if width > 1 {
            let right_idx = (y * width + (width - 1)) as usize;
            if !mask[right_idx] && !outside[right_idx] {
                outside[right_idx] = true;
                queue.push_back((width - 1, y));
            }
        }
    }

    while let Some((cx, cy)) = queue.pop_front() {
        let neighbors = [
            (cx.wrapping_sub(1), cy),
            (cx + 1, cy),
            (cx, cy.wrapping_sub(1)),
            (cx, cy + 1),
        ];

        for (nx, ny) in neighbors {
            if nx < width && ny < height {
                let idx = (ny * width + nx) as usize;
                if !outside[idx] && !mask[idx] {
                    outside[idx] = true;
                    queue.push_back((nx, ny));
                }
            }
        }
    }

    let mut filled = vec![false; total_pixels];
    for i in 0..total_pixels {
        filled[i] = !outside[i];
    }

    filled
}

fn find_nearest_foreground_seed(
    mask: &[bool],
    target: Point2D,
    width: u32,
    height: u32,
) -> Option<Point2D> {
    let initial_idx = (target.y * width + target.x) as usize;
    if mask[initial_idx] {
        return Some(target);
    }

    let search_radius = 50i32;

    for r in 1..=search_radius {
        for dy in -r..=r {
            for dx in -r..=r {
                let nx = target.x as i32 + dx;
                let ny = target.y as i32 + dy;

                if nx >= 0 && nx < width as i32 && ny >= 0 && ny < height as i32 {
                    let idx = (ny as u32 * width + nx as u32) as usize;
                    if mask[idx] {
                        return Some(Point2D::new(nx as u32, ny as u32));
                    }
                }
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_segment_point_inside() {
        let segmenter = NeuralSegmenter::with_model_path("non_existent.onnx");
        let mut input = RgbImage::new(50, 50);

        for y in 20..30 {
            for x in 20..30 {
                input.put_pixel(x, y, image::Rgb([255, 255, 255]));
            }
        }

        let point = Point2D::new(25, 25);
        let mask = segmenter
            .segment_point(&input, point)
            .expect("segmentation succeeded");

        assert_eq!(mask.dimensions(), (50, 50));
        assert_eq!(mask.get_pixel(25, 25)[0], 255);
        assert_eq!(mask.get_pixel(0, 0)[0], 0);
    }

    #[test]
    fn test_segment_point_out_of_bounds() {
        let segmenter = NeuralSegmenter::with_model_path("non_existent.onnx");
        let input = RgbImage::new(50, 50);
        let point = Point2D::new(100, 100);

        let result = segmenter.segment_point(&input, point);
        assert!(result.is_err());
    }

    #[test]
    fn test_fill_mask_holes() {
        let mut mask = vec![false; 25];
        for x in 1..4 {
            mask[1 * 5 + x] = true;
            mask[3 * 5 + x] = true;
        }
        mask[2 * 5 + 1] = true;
        mask[2 * 5 + 3] = true;

        assert!(!mask[2 * 5 + 2]);

        let filled = fill_mask_holes(&mask, 5, 5);
        assert!(filled[2 * 5 + 2]);
    }
}
