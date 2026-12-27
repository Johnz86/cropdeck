use std::fs;
use std::io::Cursor;
use std::path::Path;

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{
    FilterType, IntoImageView, IntoImageViewMut, PixelType, ResizeAlg, ResizeOptions, Resizer,
};
use image::codecs::jpeg::JpegEncoder;
use image::{
    DynamicImage, GrayImage, ImageBuffer, ImageDecoder, ImageFormat, ImageReader, ImageResult,
    Limits, Luma, Pixel, Rgb, RgbImage, RgbaImage,
};
use rayon::prelude::*;

use crate::error::PipelineError;
use crate::geometry::{BoundingBox, Dimensions, neighbor_indices};

pub(crate) type Gray16Image = ImageBuffer<Luma<u16>, Vec<u16>>;

pub(crate) const MAX_PIXELS: usize = 1 << 28;
const MAX_DECODE_BYTES_PER_PIXEL: u64 = 8;
const JPEG_BACKGROUND: Rgb<u8> = Rgb([255, 255, 255]);

pub(crate) fn within_pixel_budget(dimensions: Dimensions) -> Result<Dimensions, PipelineError> {
    if dimensions.pixel_count() > MAX_PIXELS {
        return Err(PipelineError::ImageTooLarge {
            dimensions,
            limit: MAX_PIXELS,
        });
    }
    Ok(dimensions)
}

pub(crate) fn load_rgba(path: &Path) -> Result<RgbaImage, PipelineError> {
    let open_error = |source| PipelineError::OpenImage {
        path: path.to_path_buf(),
        source,
    };
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_PIXELS as u64 * MAX_DECODE_BYTES_PER_PIXEL);
    let mut reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(PipelineError::io_at(path))?;
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(open_error)?;
    let (width, height) = decoder.dimensions();
    let dimensions = Dimensions { width, height };
    if dimensions.is_empty() {
        return Err(PipelineError::EmptyImage(path.to_path_buf()));
    }
    within_pixel_budget(dimensions)?;
    DynamicImage::from_decoder(decoder)
        .map(DynamicImage::into_rgba8)
        .map_err(open_error)
}

pub(crate) fn ensure_parent_dir(path: &Path) -> Result<(), PipelineError> {
    match path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        Some(parent) => fs::create_dir_all(parent).map_err(PipelineError::io_at(parent)),
        None => Ok(()),
    }
}

pub(crate) fn save_rgba(image: &RgbaImage, path: &Path) -> Result<(), PipelineError> {
    save_encoded(path, |encoded| match ImageFormat::from_path(path)? {
        ImageFormat::Jpeg => {
            flatten_onto(image, JPEG_BACKGROUND).write_to(encoded, ImageFormat::Jpeg)
        }
        format => image.write_to(encoded, format),
    })
}

pub(crate) fn save_gray16(image: &Gray16Image, path: &Path) -> Result<(), PipelineError> {
    save_encoded(path, |encoded| image.write_to(encoded, ImageFormat::Png))
}

fn save_encoded(
    path: &Path,
    encode: impl FnOnce(&mut Cursor<Vec<u8>>) -> ImageResult<()>,
) -> Result<(), PipelineError> {
    ensure_parent_dir(path)?;
    let mut encoded = Cursor::new(Vec::new());
    encode(&mut encoded).map_err(|source| PipelineError::SaveImage {
        path: path.to_path_buf(),
        source,
    })?;
    fs::write(path, encoded.into_inner()).map_err(PipelineError::io_at(path))
}

pub(crate) fn encode_jpeg(image: &RgbImage, quality: u8) -> Result<Vec<u8>, PipelineError> {
    let mut encoded = Cursor::new(Vec::new());
    JpegEncoder::new_with_quality(&mut encoded, quality)
        .encode_image(image)
        .map_err(PipelineError::EncodeImage)?;
    Ok(encoded.into_inner())
}

pub(crate) fn flatten_onto(image: &RgbaImage, background: Rgb<u8>) -> RgbImage {
    let mut flattened = RgbImage::new(image.width(), image.height());
    flattened
        .par_chunks_exact_mut(3)
        .zip(image.par_chunks_exact(4))
        .for_each(|(target, source)| {
            let alpha = u32::from(source[3]);
            for (channel, value) in target.iter_mut().enumerate() {
                let blended = u32::from(source[channel]) * alpha
                    + u32::from(background[channel]) * (255 - alpha);
                *value = ((blended + 127) / 255) as u8;
            }
        });
    flattened
}

pub(crate) fn is_opaque(image: &RgbaImage) -> bool {
    image.par_chunks_exact(4).all(|pixel| pixel[3] == u8::MAX)
}

pub(crate) fn alpha_plane(image: &RgbaImage) -> GrayImage {
    let alpha = image.par_chunks_exact(4).map(|pixel| pixel[3]).collect();
    GrayImage::from_raw(image.width(), image.height(), alpha)
        .expect("alpha plane matches image dimensions")
}

pub(crate) fn replace_alpha(image: &mut RgbaImage, alpha: &GrayImage) {
    assert_eq!(
        image.dimensions(),
        alpha.dimensions(),
        "alpha plane must match image dimensions"
    );
    image
        .par_chunks_exact_mut(4)
        .zip(alpha.as_raw().par_iter())
        .for_each(|(pixel, &value)| pixel[3] = value);
}

pub(crate) fn multiply_alpha(image: &mut RgbaImage, coverage: &GrayImage) {
    assert_eq!(
        image.dimensions(),
        coverage.dimensions(),
        "coverage must match image dimensions"
    );
    image
        .par_chunks_exact_mut(4)
        .zip(coverage.as_raw().par_iter())
        .for_each(|(pixel, &value)| {
            pixel[3] = ((u16::from(pixel[3]) * u16::from(value) + 127) / 255) as u8;
        });
}

pub(crate) fn crop(image: &RgbaImage, bounds: BoundingBox) -> Result<RgbaImage, PipelineError> {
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

pub(crate) fn visible_bounds(image: &RgbaImage) -> Option<BoundingBox> {
    let width = image.width() as usize;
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

pub(crate) fn trim_transparent(image: &RgbaImage, margin: u32) -> Result<RgbaImage, PipelineError> {
    let bounds = visible_bounds(image)
        .ok_or(PipelineError::FullyTransparent)?
        .expanded_within(margin, Dimensions::of(image));
    crop(image, bounds)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BleedState {
    Empty,
    Queued,
    Filled,
}

pub(crate) fn bleed_transparent_colors(image: &mut RgbaImage, radius: u32) {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let neighbors = |index: usize| neighbor_indices(index, width, height);
    let mut states: Vec<BleedState> = image
        .par_chunks_exact(4)
        .map(|pixel| match pixel[3] {
            0 => BleedState::Empty,
            _ => BleedState::Filled,
        })
        .collect();
    let mut frontier: Vec<usize> = (0..states.len())
        .into_par_iter()
        .filter(|&index| {
            states[index] == BleedState::Empty
                && neighbors(index).any(|neighbor| states[neighbor] == BleedState::Filled)
        })
        .collect();
    for &index in &frontier {
        states[index] = BleedState::Queued;
    }

    for _ in 0..radius {
        if frontier.is_empty() {
            break;
        }
        let raw = image.as_raw();
        let colors: Vec<[u8; 3]> = frontier
            .par_iter()
            .map(|&index| {
                let (sum, count) = neighbors(index)
                    .filter(|&neighbor| states[neighbor] == BleedState::Filled)
                    .fold(([0u32; 3], 0u32), |(mut sum, count), neighbor| {
                        for (total, &value) in sum.iter_mut().zip(&raw[neighbor * 4..]) {
                            *total += u32::from(value);
                        }
                        (sum, count + 1)
                    });
                sum.map(|total| ((total + count / 2) / count) as u8)
            })
            .collect();
        let raw: &mut [u8] = image;
        for (&index, color) in frontier.iter().zip(&colors) {
            raw[index * 4..index * 4 + 3].copy_from_slice(color);
            states[index] = BleedState::Filled;
        }
        let mut next = Vec::with_capacity(frontier.len() + 8);
        for &index in &frontier {
            for neighbor in neighbors(index) {
                if states[neighbor] == BleedState::Empty {
                    states[neighbor] = BleedState::Queued;
                    next.push(neighbor);
                }
            }
        }
        frontier = next;
    }
}

pub(crate) fn resized<P>(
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

pub(crate) fn resized_color_channels(
    image: &RgbaImage,
    target: Dimensions,
    filter: FilterType,
) -> Result<RgbaImage, PipelineError> {
    resample(
        image,
        target,
        &ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(filter))
            .use_alpha(false),
    )
}

pub(crate) fn resized_to_fill<P>(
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
    let target = within_pixel_budget(target)?;
    let mut output = ImageBuffer::new(target.width, target.height);
    Resizer::new().resize(image, &mut output, options)?;
    Ok(output)
}

pub(crate) fn resized_f32_plane(
    plane: &[f32],
    source: Dimensions,
    target: Dimensions,
) -> Result<Vec<f32>, PipelineError> {
    let view = ImageRef::new(
        source.width,
        source.height,
        bytemuck::cast_slice(plane),
        PixelType::F32,
    )
    .expect("plane matches its dimensions");
    let mut values = vec![0.0f32; within_pixel_budget(target)?.pixel_count()];
    let mut output = Image::from_slice_u8(
        target.width,
        target.height,
        bytemuck::cast_slice_mut(&mut values),
        PixelType::F32,
    )
    .expect("buffer matches target dimensions");
    Resizer::new().resize(
        &view,
        &mut output,
        &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom)),
    )?;
    Ok(values)
}

#[cfg(test)]
mod tests {
    use image::Rgba;
    use tempfile::TempDir;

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
    fn alpha_plane_roundtrips_through_replace_alpha() {
        let mut image = RgbaImage::from_pixel(2, 2, Rgba([10, 20, 30, 255]));
        image.put_pixel(1, 1, Rgba([10, 20, 30, 64]));
        let alpha = alpha_plane(&image);
        let mut target = RgbaImage::from_pixel(2, 2, Rgba([10, 20, 30, 0]));

        replace_alpha(&mut target, &alpha);

        assert_eq!(target, image);
        assert_eq!(alpha.as_raw(), &vec![255, 255, 255, 64]);
    }

    #[test]
    fn multiply_alpha_combines_coverage() {
        let mut image =
            RgbaImage::from_raw(3, 1, vec![0, 0, 0, 255, 0, 0, 0, 128, 0, 0, 0, 0]).expect("valid");
        let coverage = GrayImage::from_raw(3, 1, vec![128, 255, 255]).expect("valid");

        multiply_alpha(&mut image, &coverage);

        assert_eq!(alpha_plane(&image).as_raw(), &vec![128, 128, 0]);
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
    fn resized_color_channels_ignores_alpha_weighting() {
        let mut image = RgbaImage::from_pixel(2, 1, Rgba([200, 0, 0, 255]));
        image.put_pixel(1, 0, Rgba([100, 0, 0, 0]));

        let output =
            resized_color_channels(&image, Dimensions::new(1, 1), FilterType::Box).expect("resize");

        assert_eq!(output.get_pixel(0, 0), &Rgba([150, 0, 0, 128]));
    }

    #[test]
    fn resized_to_fill_crops_to_target_aspect() {
        let image = RgbaImage::from_pixel(20, 10, Rgba([5, 5, 5, 255]));

        let output = resized_to_fill(&image, Dimensions::new(6, 6)).expect("resize");

        assert_eq!(output.dimensions(), (6, 6));
    }

    #[test]
    fn resizing_beyond_pixel_budget_is_rejected() {
        let image = GrayImage::new(3, 3);

        assert!(matches!(
            resized(
                &image,
                Dimensions::new(1 << 15, 1 << 15),
                FilterType::Bilinear
            ),
            Err(PipelineError::ImageTooLarge { .. })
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
    fn encode_jpeg_produces_jpeg_signature() {
        let encoded = encode_jpeg(&RgbImage::new(2, 2), 90).expect("encode");

        assert_eq!(&encoded[..2], &[0xFF, 0xD8]);
    }

    #[test]
    fn load_rgba_rejects_missing_files_and_detects_format_by_content() {
        let dir = TempDir::new().expect("temp dir");
        let disguised = dir.path().join("image.bin");
        RgbaImage::from_pixel(3, 2, Rgba([1, 2, 3, 255]))
            .save_with_format(&disguised, ImageFormat::Png)
            .expect("fixture written");

        let loaded = load_rgba(&disguised).expect("content sniffing finds png");

        assert_eq!(loaded.dimensions(), (3, 2));
        assert!(matches!(
            load_rgba(&dir.path().join("missing.png")),
            Err(PipelineError::Io { .. })
        ));
    }

    #[test]
    fn save_rgba_writes_webp_with_alpha_and_flattens_jpeg() {
        let dir = TempDir::new().expect("temp dir");
        let image = RgbaImage::from_pixel(4, 4, Rgba([10, 200, 30, 0]));
        let webp = dir.path().join("out.webp");
        let jpeg = dir.path().join("out.jpg");

        save_rgba(&image, &webp).expect("webp");
        save_rgba(&image, &jpeg).expect("jpeg");

        let decoded_webp = image::open(&webp).expect("decode webp").into_rgba8();
        assert_eq!(decoded_webp.get_pixel(0, 0)[3], 0);
        assert_eq!(
            image::open(&jpeg).expect("decode jpeg").color(),
            image::ColorType::Rgb8
        );
    }
}
