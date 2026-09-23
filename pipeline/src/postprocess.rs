use image::imageops::{FilterType, resize};
use image::{GrayImage, Luma, RgbaImage};

use crate::geometry::Dimensions;

#[must_use]
pub fn refine_probability_mask(
    probabilities: &[f32],
    width: u32,
    height: u32,
    low_threshold: f32,
    high_threshold: f32,
) -> GrayImage {
    let mut mask = GrayImage::new(width, height);
    let delta = (high_threshold - low_threshold).max(f32::EPSILON);

    for (index, &prob) in probabilities.iter().enumerate() {
        let x = (index as u32) % width;
        let y = (index as u32) / width;

        if y >= height {
            break;
        }

        let alpha_byte = if prob <= low_threshold {
            0u8
        } else if prob >= high_threshold {
            255u8
        } else {
            let t = (prob - low_threshold) / delta;
            let smooth = t * t * (3.0 - 2.0 * t);
            (smooth * 255.0).round() as u8
        };

        mask.put_pixel(x, y, Luma([alpha_byte]));
    }

    mask
}

#[must_use]
pub fn fit_target_dimensions(image: &RgbaImage, target: Dimensions) -> RgbaImage {
    let (src_width, src_height) = image.dimensions();
    if src_width == 0 || src_height == 0 || target.width == 0 || target.height == 0 {
        return image.clone();
    }

    let scale_x = target.width as f64 / src_width as f64;
    let scale_y = target.height as f64 / src_height as f64;
    let scale = scale_x.min(scale_y);

    let dest_width = ((src_width as f64 * scale).round() as u32).max(1);
    let dest_height = ((src_height as f64 * scale).round() as u32).max(1);

    resize(image, dest_width, dest_height, FilterType::Lanczos3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_refine_probability_mask_thresholds() {
        let probs = vec![0.1f32, 0.4f32, 0.5f32, 0.9f32];
        let mask = refine_probability_mask(&probs, 2, 2, 0.3, 0.7);

        assert_eq!(mask.get_pixel(0, 0)[0], 0);
        assert!(mask.get_pixel(1, 0)[0] > 0 && mask.get_pixel(1, 0)[0] < 255);
        assert!(mask.get_pixel(0, 1)[0] > 0 && mask.get_pixel(0, 1)[0] < 255);
        assert_eq!(mask.get_pixel(1, 1)[0], 255);
    }

    #[test]
    fn test_fit_target_dimensions_aspect_ratio() {
        let original = RgbaImage::new(100, 200);
        let target = Dimensions::new(50, 50);

        let fitted = fit_target_dimensions(&original, target);
        assert_eq!(fitted.dimensions(), (25, 50));
    }
}
