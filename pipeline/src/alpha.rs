use image::{GrayImage, Rgb, RgbImage, Rgba, RgbaImage};

use crate::error::PipelineError;
use crate::geometry::BoundingBox;

pub fn dilate_alpha_rgb(image: &mut RgbaImage, iterations: usize) {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 || iterations == 0 {
        return;
    }

    let mut current = image.clone();

    for _ in 0..iterations {
        let mut modified = false;
        let mut next_pass = current.clone();

        for y in 0..height {
            for x in 0..width {
                let pixel = current.get_pixel(x, y);
                if pixel[3] != 0 {
                    continue;
                }

                let mut red_accum = 0u32;
                let mut green_accum = 0u32;
                let mut blue_accum = 0u32;
                let mut neighbor_count = 0u32;

                for dy in [-1i32, 0, 1] {
                    for dx in [-1i32, 0, 1] {
                        if dx == 0 && dy == 0 {
                            continue;
                        }

                        let nx = x as i32 + dx;
                        let ny = y as i32 + dy;

                        if nx >= 0 && nx < width as i32 && ny >= 0 && ny < height as i32 {
                            let neighbor = current.get_pixel(nx as u32, ny as u32);
                            if neighbor[3] > 0 {
                                red_accum += neighbor[0] as u32;
                                green_accum += neighbor[1] as u32;
                                blue_accum += neighbor[2] as u32;
                                neighbor_count += 1;
                            }
                        }
                    }
                }

                if let (Some(r), Some(g), Some(b)) = (
                    red_accum.checked_div(neighbor_count),
                    green_accum.checked_div(neighbor_count),
                    blue_accum.checked_div(neighbor_count),
                ) {
                    next_pass.put_pixel(x, y, Rgba([r as u8, g as u8, b as u8, 0]));
                    modified = true;
                }
            }
        }

        current = next_pass;
        if !modified {
            break;
        }
    }

    *image = current;
}

#[must_use]
pub fn split_rgba(image: &RgbaImage) -> (RgbImage, GrayImage) {
    let (width, height) = image.dimensions();
    let mut rgb_image = RgbImage::new(width, height);
    let mut alpha_mask = GrayImage::new(width, height);

    for y in 0..height {
        for x in 0..width {
            let pixel = image.get_pixel(x, y);
            rgb_image.put_pixel(x, y, Rgb([pixel[0], pixel[1], pixel[2]]));
            alpha_mask.put_pixel(x, y, image::Luma([pixel[3]]));
        }
    }

    (rgb_image, alpha_mask)
}

#[must_use]
pub fn join_rgba(rgb: &RgbImage, alpha: &GrayImage) -> RgbaImage {
    let (width, height) = rgb.dimensions();
    let mut rgba_image = RgbaImage::new(width, height);

    for y in 0..height {
        for x in 0..width {
            let rgb_pixel = rgb.get_pixel(x, y);
            let alpha_pixel = alpha.get_pixel(x, y);
            rgba_image.put_pixel(
                x,
                y,
                Rgba([rgb_pixel[0], rgb_pixel[1], rgb_pixel[2], alpha_pixel[0]]),
            );
        }
    }

    rgba_image
}

pub fn find_non_empty_alpha_bounds(alpha: &GrayImage) -> Result<BoundingBox, PipelineError> {
    let (width, height) = alpha.dimensions();
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    for y in 0..height {
        for x in 0..width {
            if alpha.get_pixel(x, y)[0] > 0 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                found = true;
            }
        }
    }

    if !found {
        return Err(PipelineError::EmptyAlphaMask);
    }

    let bbox_width = max_x - min_x + 1;
    let bbox_height = max_y - min_y + 1;

    Ok(BoundingBox::new(min_x, min_y, bbox_width, bbox_height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_alpha_dilation_propagates_rgb() {
        let mut image = RgbaImage::new(3, 3);
        image.put_pixel(1, 1, Rgba([200, 100, 50, 255]));

        dilate_alpha_rgb(&mut image, 1);

        assert_eq!(image.get_pixel(1, 1), &Rgba([200, 100, 50, 255]));
        assert_eq!(image.get_pixel(0, 1), &Rgba([200, 100, 50, 0]));
        assert_eq!(image.get_pixel(1, 0), &Rgba([200, 100, 50, 0]));
        assert_eq!(image.get_pixel(2, 1), &Rgba([200, 100, 50, 0]));
        assert_eq!(image.get_pixel(1, 2), &Rgba([200, 100, 50, 0]));
    }

    #[test]
    fn test_split_and_join_rgba() {
        let mut original = RgbaImage::new(2, 2);
        original.put_pixel(0, 0, Rgba([10, 20, 30, 255]));
        original.put_pixel(1, 0, Rgba([40, 50, 60, 128]));
        original.put_pixel(0, 1, Rgba([70, 80, 90, 0]));
        original.put_pixel(1, 1, Rgba([100, 110, 120, 64]));

        let (rgb, alpha) = split_rgba(&original);
        let joined = join_rgba(&rgb, &alpha);

        assert_eq!(original, joined);
    }

    #[test]
    fn test_find_alpha_bounds() {
        let mut alpha = GrayImage::new(10, 10);
        alpha.put_pixel(3, 4, image::Luma([255]));
        alpha.put_pixel(7, 8, image::Luma([128]));

        let bounds = find_non_empty_alpha_bounds(&alpha).expect("bounds should exist");

        assert_eq!(bounds.x, 3);
        assert_eq!(bounds.y, 4);
        assert_eq!(bounds.width, 5);
        assert_eq!(bounds.height, 5);
    }
}
