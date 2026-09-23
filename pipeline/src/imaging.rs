use std::fs;
use std::io::Cursor;
use std::path::Path;

use fast_image_resize::images::ImageRef;
use fast_image_resize::{
    FilterType, IntoImageView, IntoImageViewMut, ResizeAlg, ResizeOptions, Resizer,
};
use image::{
    DynamicImage, GrayImage, ImageBuffer, ImageFormat, Luma, Pixel, Rgb, RgbImage, RgbaImage,
};

use crate::error::PipelineError;
use crate::geometry::{BoundingBox, Dimensions, neighbor_indices};

pub type Gray16Image = ImageBuffer<Luma<u16>, Vec<u16>>;

const JPEG_BACKGROUND: Rgb<u8> = Rgb([255, 255, 255]);

pub fn load_rgba(path: &Path) -> Result<RgbaImage, PipelineError> {
    let image = image::open(path).map_err(|source| PipelineError::OpenImage {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(image.into_rgba8())
}

pub fn ensure_parent_dir(path: &Path) -> Result<(), PipelineError> {
    match path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        Some(parent) => fs::create_dir_all(parent).map_err(|source| PipelineError::Io {
            path: parent.to_path_buf(),
            source,
        }),
        None => Ok(()),
    }
}

pub fn save_rgba(image: &RgbaImage, path: &Path) -> Result<(), PipelineError> {
    ensure_parent_dir(path)?;
    let result = match ImageFormat::from_path(path) {
        Ok(ImageFormat::Jpeg) => flatten_onto(image, JPEG_BACKGROUND).save(path),
        _ => image.save(path),
    };
    result.map_err(|source| PipelineError::SaveImage {
        path: path.to_path_buf(),
        source,
    })
}

pub fn save_gray16(image: &Gray16Image, path: &Path) -> Result<(), PipelineError> {
    ensure_parent_dir(path)?;
    image
        .save_with_format(path, ImageFormat::Png)
        .map_err(|source| PipelineError::SaveImage {
            path: path.to_path_buf(),
            source,
        })
}

pub fn encode_png(image: &RgbaImage) -> Result<Vec<u8>, PipelineError> {
    let mut encoded = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image.clone())
        .write_to(&mut encoded, ImageFormat::Png)
        .map_err(PipelineError::EncodeImage)?;
    Ok(encoded.into_inner())
}

#[must_use]
pub fn flatten_onto(image: &RgbaImage, background: Rgb<u8>) -> RgbImage {
    let mut flattened = RgbImage::new(image.width(), image.height());
    flattened
        .pixels_mut()
        .zip(image.pixels())
        .for_each(|(target, source)| {
            let alpha = u32::from(source[3]);
            *target = Rgb(std::array::from_fn(|channel| {
                let blended = u32::from(source[channel]) * alpha
                    + u32::from(background[channel]) * (255 - alpha);
                ((blended + 127) / 255) as u8
            }));
        });
    flattened
}

#[must_use]
pub fn is_opaque(image: &RgbaImage) -> bool {
    image.pixels().all(|pixel| pixel[3] == u8::MAX)
}

#[must_use]
pub fn split_alpha(image: &RgbaImage) -> (RgbImage, GrayImage) {
    let (width, height) = image.dimensions();
    let pixel_count = Dimensions::new(width, height).pixel_count();
    let mut rgb = Vec::with_capacity(pixel_count * 3);
    let mut alpha = Vec::with_capacity(pixel_count);
    image.pixels().for_each(|pixel| {
        rgb.extend_from_slice(&pixel.0[..3]);
        alpha.push(pixel[3]);
    });
    (
        RgbImage::from_raw(width, height, rgb).expect("rgb buffer matches dimensions"),
        GrayImage::from_raw(width, height, alpha).expect("alpha buffer matches dimensions"),
    )
}

#[must_use]
pub fn with_alpha(rgb: &RgbImage, alpha: &GrayImage) -> RgbaImage {
    assert_eq!(
        rgb.dimensions(),
        alpha.dimensions(),
        "color and alpha planes must share dimensions"
    );
    let mut combined = RgbaImage::new(rgb.width(), rgb.height());
    combined
        .pixels_mut()
        .zip(rgb.pixels().zip(alpha.pixels()))
        .for_each(|(target, (color, coverage))| {
            *target = image::Rgba([color[0], color[1], color[2], coverage[0]]);
        });
    combined
}

pub fn crop(image: &RgbaImage, bounds: BoundingBox) -> Result<RgbaImage, PipelineError> {
    let dimensions = Dimensions::of(image);
    if bounds.width == 0 || bounds.height == 0 || !dimensions.encloses(bounds) {
        return Err(PipelineError::CropOutOfBounds {
            crop: bounds,
            bounds: dimensions,
        });
    }
    Ok(
        image::imageops::crop_imm(image, bounds.x, bounds.y, bounds.width, bounds.height)
            .to_image(),
    )
}

#[must_use]
pub fn visible_bounds(image: &RgbaImage) -> Option<BoundingBox> {
    let width = image.width() as usize;
    if width == 0 {
        return None;
    }
    let (pixels, _) = image.as_raw().as_chunks::<4>();
    let is_visible = |pixel: &[u8; 4]| pixel[3] > 0;
    let (left, top, right, bottom) = pixels
        .chunks_exact(width)
        .enumerate()
        .filter_map(|(y, row)| {
            let first = row.iter().position(is_visible)?;
            let last = row.iter().rposition(is_visible)?;
            Some((first, y, last))
        })
        .fold(None, |bounds, (first, y, last)| match bounds {
            None => Some((first, y, last, y)),
            Some((left, top, right, _)) => {
                Some((usize::min(left, first), top, usize::max(right, last), y))
            }
        })?;
    Some(BoundingBox::new(
        left as u32,
        top as u32,
        (right - left + 1) as u32,
        (bottom - top + 1) as u32,
    ))
}

pub fn trim_transparent(image: &RgbaImage, margin: u32) -> Result<RgbaImage, PipelineError> {
    let bounds = visible_bounds(image)
        .ok_or(PipelineError::FullyTransparent)?
        .expanded_within(margin, Dimensions::of(image));
    crop(image, bounds)
}

pub fn bleed_transparent_colors(image: &mut RgbaImage, radius: u32) {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let mut filled: Vec<bool> = image.pixels().map(|pixel| pixel[3] > 0).collect();
    let mut queued = filled.clone();
    let neighbors = |index: usize| neighbor_indices(index, width, height);
    let mut frontier: Vec<usize> = (0..filled.len())
        .filter(|&index| !filled[index] && neighbors(index).any(|neighbor| filled[neighbor]))
        .collect();
    frontier.iter().for_each(|&index| queued[index] = true);

    for _ in 0..radius {
        if frontier.is_empty() {
            break;
        }
        let colors: Vec<[u8; 3]> = frontier
            .iter()
            .map(|&index| {
                let (sum, count) = neighbors(index).filter(|&neighbor| filled[neighbor]).fold(
                    ([0u32; 3], 0u32),
                    |(mut sum, count), neighbor| {
                        let pixel = image.as_raw()[neighbor * 4..neighbor * 4 + 3].iter();
                        sum.iter_mut()
                            .zip(pixel)
                            .for_each(|(acc, &v)| *acc += u32::from(v));
                        (sum, count + 1)
                    },
                );
                sum.map(|channel| ((channel + count / 2) / count) as u8)
            })
            .collect();
        let raw: &mut [u8] = image;
        frontier.iter().zip(&colors).for_each(|(&index, color)| {
            raw[index * 4..index * 4 + 3].copy_from_slice(color);
            filled[index] = true;
        });
        let mut next = Vec::with_capacity(frontier.len() + 8);
        frontier.iter().for_each(|&index| {
            neighbors(index).for_each(|neighbor| {
                if !queued[neighbor] {
                    queued[neighbor] = true;
                    next.push(neighbor);
                }
            });
        });
        frontier = next;
    }
}

pub fn resized<P>(
    image: &ImageBuffer<P, Vec<P::Subpixel>>,
    target: Dimensions,
    filter: FilterType,
) -> Result<ImageBuffer<P, Vec<P::Subpixel>>, PipelineError>
where
    P: Pixel,
    ImageBuffer<P, Vec<P::Subpixel>>: IntoImageView + IntoImageViewMut,
{
    resample(
        image,
        target,
        &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter)),
    )
}

pub fn resized_to_fill<P>(
    image: &ImageBuffer<P, Vec<P::Subpixel>>,
    target: Dimensions,
) -> Result<ImageBuffer<P, Vec<P::Subpixel>>, PipelineError>
where
    P: Pixel,
    ImageBuffer<P, Vec<P::Subpixel>>: IntoImageView + IntoImageViewMut,
{
    resample(
        image,
        target,
        &ResizeOptions::new().fit_into_destination(None),
    )
}

fn resample<P>(
    image: &ImageBuffer<P, Vec<P::Subpixel>>,
    target: Dimensions,
    options: &ResizeOptions,
) -> Result<ImageBuffer<P, Vec<P::Subpixel>>, PipelineError>
where
    P: Pixel,
    ImageBuffer<P, Vec<P::Subpixel>>: IntoImageView + IntoImageViewMut,
{
    if Dimensions::of(image).is_empty() || target.is_empty() {
        return Err(PipelineError::EmptyImage);
    }
    if Dimensions::of(image) == target
        && matches!(options.cropping, fast_image_resize::SrcCropping::None)
    {
        return Ok(image.clone());
    }
    let mut output = ImageBuffer::new(target.width, target.height);
    Resizer::new().resize(image, &mut output, options)?;
    Ok(output)
}

pub fn resized_f32_plane(
    plane: &[f32],
    source: Dimensions,
    target: Dimensions,
) -> Result<Vec<f32>, PipelineError> {
    let bytes: Vec<u8> = plane.iter().flat_map(|value| value.to_ne_bytes()).collect();
    let view = ImageRef::new(
        source.width,
        source.height,
        &bytes,
        fast_image_resize::PixelType::F32,
    )
    .expect("disparity plane matches its dimensions");
    let mut output = fast_image_resize::images::Image::new(
        target.width,
        target.height,
        fast_image_resize::PixelType::F32,
    );
    Resizer::new().resize(
        &view,
        &mut output,
        &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom)),
    )?;
    Ok(output
        .buffer()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_ne_bytes(*bytes))
        .collect())
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn bleed_fills_neighbors_without_changing_alpha() {
        let mut image = RgbaImage::new(3, 3);
        image.put_pixel(1, 1, Rgba([200, 100, 50, 255]));

        bleed_transparent_colors(&mut image, 1);

        assert_eq!(image.get_pixel(1, 1), &Rgba([200, 100, 50, 255]));
        assert_eq!(image.get_pixel(0, 0), &Rgba([200, 100, 50, 0]));
        assert_eq!(image.get_pixel(2, 1), &Rgba([200, 100, 50, 0]));
    }

    #[test]
    fn bleed_stops_after_radius() {
        let mut image = RgbaImage::new(5, 1);
        image.put_pixel(0, 0, Rgba([90, 90, 90, 255]));

        bleed_transparent_colors(&mut image, 2);

        assert_eq!(image.get_pixel(2, 0), &Rgba([90, 90, 90, 0]));
        assert_eq!(image.get_pixel(3, 0), &Rgba([0, 0, 0, 0]));
    }

    #[test]
    fn bleed_averages_distinct_neighbors() {
        let mut image = RgbaImage::new(3, 1);
        image.put_pixel(0, 0, Rgba([100, 0, 0, 255]));
        image.put_pixel(2, 0, Rgba([200, 0, 0, 255]));

        bleed_transparent_colors(&mut image, 1);

        assert_eq!(image.get_pixel(1, 0), &Rgba([150, 0, 0, 0]));
    }

    #[test]
    fn split_and_join_roundtrip() {
        let mut original = RgbaImage::new(2, 2);
        original.put_pixel(0, 0, Rgba([10, 20, 30, 255]));
        original.put_pixel(1, 1, Rgba([100, 110, 120, 64]));

        let (rgb, alpha) = split_alpha(&original);

        assert_eq!(with_alpha(&rgb, &alpha), original);
    }

    #[test]
    fn visible_bounds_spans_all_visible_pixels() {
        let mut image = RgbaImage::new(10, 10);
        image.put_pixel(3, 4, Rgba([0, 0, 0, 255]));
        image.put_pixel(7, 8, Rgba([0, 0, 0, 1]));
        image.put_pixel(5, 2, Rgba([0, 0, 0, 9]));

        assert_eq!(visible_bounds(&image), Some(BoundingBox::new(3, 2, 5, 7)));
        assert_eq!(visible_bounds(&RgbaImage::new(4, 4)), None);
    }

    #[test]
    fn trim_keeps_margin_and_rejects_blank_images() {
        let mut image = RgbaImage::new(10, 10);
        image.put_pixel(5, 5, Rgba([1, 2, 3, 255]));

        let trimmed = trim_transparent(&image, 2).expect("visible pixel exists");

        assert_eq!(trimmed.dimensions(), (5, 5));
        assert!(matches!(
            trim_transparent(&RgbaImage::new(3, 3), 0),
            Err(PipelineError::FullyTransparent)
        ));
    }

    #[test]
    fn crop_validates_bounds() {
        let image = RgbaImage::new(10, 10);

        assert_eq!(
            crop(&image, BoundingBox::new(2, 3, 4, 5))
                .expect("inside")
                .dimensions(),
            (4, 5)
        );
        assert!(crop(&image, BoundingBox::new(8, 0, 4, 4)).is_err());
        assert!(crop(&image, BoundingBox::new(0, 0, 0, 4)).is_err());
    }

    #[test]
    fn flatten_blends_with_background() {
        let image = RgbaImage::from_pixel(1, 1, Rgba([0, 0, 0, 128]));

        let flattened = flatten_onto(&image, Rgb([255, 255, 255]));

        assert_eq!(flattened.get_pixel(0, 0), &Rgb([127, 127, 127]));
    }

    #[test]
    fn opacity_detection() {
        let mut image = RgbaImage::from_pixel(2, 2, Rgba([0, 0, 0, 255]));
        assert!(is_opaque(&image));

        image.put_pixel(1, 1, Rgba([0, 0, 0, 254]));
        assert!(!is_opaque(&image));
    }

    #[test]
    fn resized_produces_requested_dimensions() {
        let image = RgbaImage::from_pixel(8, 4, Rgba([10, 20, 30, 255]));

        let output = resized(&image, Dimensions::new(4, 2), FilterType::Lanczos3).expect("resize");

        assert_eq!(output.dimensions(), (4, 2));
        assert_eq!(output.get_pixel(1, 1), &Rgba([10, 20, 30, 255]));
    }

    #[test]
    fn resized_to_fill_crops_to_target_aspect() {
        let image = RgbaImage::from_pixel(20, 10, Rgba([5, 5, 5, 255]));

        let output = resized_to_fill(&image, Dimensions::new(6, 6)).expect("resize");

        assert_eq!(output.dimensions(), (6, 6));
    }

    #[test]
    fn resized_rejects_empty_target() {
        let image = GrayImage::new(3, 3);

        assert!(matches!(
            resized(&image, Dimensions::new(0, 3), FilterType::Bilinear),
            Err(PipelineError::EmptyImage)
        ));
    }

    #[test]
    fn resized_f32_plane_preserves_constant_values() {
        let plane = vec![0.25f32; 16];

        let output = resized_f32_plane(&plane, Dimensions::new(4, 4), Dimensions::new(8, 2))
            .expect("resize");

        assert_eq!(output.len(), 16);
        assert!(output.iter().all(|value| (value - 0.25).abs() < 1e-4));
    }

    #[test]
    fn encode_png_produces_png_signature() {
        let encoded = encode_png(&RgbaImage::new(2, 2)).expect("encode");

        assert_eq!(&encoded[..4], &[0x89, b'P', b'N', b'G']);
    }
}
