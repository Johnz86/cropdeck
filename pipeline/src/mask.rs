use image::GrayImage;
use rayon::prelude::*;

use crate::error::PipelineError;
use crate::geometry::{Dimensions, Point2D, neighbor_indices};
use crate::inference::{unit_to_byte, value_range};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskActivation {
    Sigmoid,
    MinMax,
}

#[must_use]
pub fn probabilities_to_mask(
    values: &[f32],
    size: Dimensions,
    activation: MaskActivation,
) -> GrayImage {
    let (min, max) = match activation {
        MaskActivation::Sigmoid => (0.0, 1.0),
        MaskActivation::MinMax => value_range(values.par_iter().copied()),
    };
    let range = (max - min).max(f32::EPSILON);
    let bytes = values
        .par_iter()
        .map(|&value| {
            let probability = match activation {
                MaskActivation::Sigmoid => 1.0 / (1.0 + (-value).exp()),
                MaskActivation::MinMax => (value - min) / range,
            };
            unit_to_byte(probability)
        })
        .collect();
    GrayImage::from_raw(size.width, size.height, bytes).expect("mask buffer matches dimensions")
}

pub fn isolate_component_at(
    mask: &GrayImage,
    point: Point2D,
    threshold: u8,
) -> Result<GrayImage, PipelineError> {
    let dimensions = Dimensions::of(mask);
    if !dimensions.contains(point) {
        return Err(PipelineError::PointOutOfBounds {
            point,
            bounds: dimensions,
        });
    }
    let width = dimensions.width as usize;
    let height = dimensions.height as usize;
    let values = mask.as_raw();
    let seed = nearest_foreground(mask, point, threshold)
        .ok_or(PipelineError::NoForegroundAtPoint(point))?;

    let mut selected = vec![false; values.len()];
    let mut stack = vec![seed];
    selected[seed] = true;
    while let Some(index) = stack.pop() {
        for neighbor in neighbor_indices(index, width, height) {
            if !selected[neighbor] && values[neighbor] >= threshold {
                selected[neighbor] = true;
                stack.push(neighbor);
            }
        }
    }

    let isolated = values
        .iter()
        .zip(&selected)
        .map(|(&value, &keep)| if keep { value } else { 0 })
        .collect();
    Ok(
        GrayImage::from_raw(dimensions.width, dimensions.height, isolated)
            .expect("isolated mask matches dimensions"),
    )
}

fn seed_search_radius(dimensions: Dimensions) -> u32 {
    (dimensions.width.max(dimensions.height) / 32).max(16)
}

fn nearest_foreground(mask: &GrayImage, point: Point2D, threshold: u8) -> Option<usize> {
    let dimensions = Dimensions::of(mask);
    let radius = seed_search_radius(dimensions);
    let left = point.x.saturating_sub(radius);
    let top = point.y.saturating_sub(radius);
    let right = point.x.saturating_add(radius).min(dimensions.width - 1);
    let bottom = point.y.saturating_add(radius).min(dimensions.height - 1);
    (top..=bottom)
        .flat_map(|y| (left..=right).map(move |x| (x, y)))
        .filter(|&(x, y)| mask.get_pixel(x, y)[0] >= threshold)
        .min_by_key(|&(x, y)| {
            let dx = u64::from(x.abs_diff(point.x));
            let dy = u64::from(y.abs_diff(point.y));
            dx * dx + dy * dy
        })
        .map(|(x, y)| y as usize * dimensions.width as usize + x as usize)
}

#[must_use]
pub fn multiply_alpha(base: &GrayImage, coverage: &GrayImage) -> GrayImage {
    let combined = base
        .as_raw()
        .iter()
        .zip(coverage.as_raw())
        .map(|(&a, &b)| ((u16::from(a) * u16::from(b) + 127) / 255) as u8)
        .collect();
    GrayImage::from_raw(base.width(), base.height(), combined)
        .expect("alpha planes share dimensions")
}

#[cfg(test)]
mod tests {
    use image::Luma;

    use super::*;

    fn two_blob_mask() -> GrayImage {
        let mut mask = GrayImage::new(40, 20);
        (2..8).for_each(|y| (2..8).for_each(|x| mask.put_pixel(x, y, Luma([255]))));
        (10..18).for_each(|y| (25..35).for_each(|x| mask.put_pixel(x, y, Luma([200]))));
        mask
    }

    #[test]
    fn sigmoid_activation_maps_logits_to_bytes() {
        let mask = probabilities_to_mask(
            &[-20.0, 0.0, 20.0],
            Dimensions::new(3, 1),
            MaskActivation::Sigmoid,
        );

        assert_eq!(mask.as_raw(), &vec![0, 128, 255]);
    }

    #[test]
    fn min_max_activation_stretches_range() {
        let mask = probabilities_to_mask(
            &[2.0, 4.0, 6.0],
            Dimensions::new(3, 1),
            MaskActivation::MinMax,
        );

        assert_eq!(mask.as_raw(), &vec![0, 128, 255]);
    }

    #[test]
    fn isolate_keeps_only_clicked_component() {
        let mask = two_blob_mask();

        let isolated = isolate_component_at(&mask, Point2D::new(30, 12), 128).expect("blob found");

        assert_eq!(isolated.get_pixel(30, 12)[0], 200);
        assert_eq!(isolated.get_pixel(4, 4)[0], 0);
    }

    #[test]
    fn isolate_snaps_to_nearby_foreground() {
        let mask = two_blob_mask();

        let isolated = isolate_component_at(&mask, Point2D::new(10, 5), 128).expect("blob near");

        assert_eq!(isolated.get_pixel(4, 4)[0], 255);
        assert_eq!(isolated.get_pixel(30, 12)[0], 0);
    }

    #[test]
    fn isolate_rejects_empty_neighborhood_and_out_of_bounds() {
        let mask = GrayImage::new(100, 100);

        assert!(matches!(
            isolate_component_at(&mask, Point2D::new(50, 50), 128),
            Err(PipelineError::NoForegroundAtPoint(_))
        ));
        assert!(matches!(
            isolate_component_at(&mask, Point2D::new(100, 0), 128),
            Err(PipelineError::PointOutOfBounds { .. })
        ));
    }

    #[test]
    fn multiply_alpha_combines_coverage() {
        let base = GrayImage::from_raw(3, 1, vec![255, 128, 0]).expect("valid");
        let coverage = GrayImage::from_raw(3, 1, vec![128, 255, 255]).expect("valid");

        assert_eq!(
            multiply_alpha(&base, &coverage).as_raw(),
            &vec![128, 128, 0]
        );
    }
}
