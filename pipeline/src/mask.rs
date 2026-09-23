use image::GrayImage;
use rayon::prelude::*;

use crate::geometry::{Dimensions, Point2D, neighbor_indices};
use crate::inference::{unit_to_byte, value_range};

const MIN_DISCRIMINATING_RANGE: f32 = 1e-6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MaskActivation {
    Sigmoid,
    MinMax,
}

pub(crate) fn probabilities_to_mask(
    values: &[f32],
    size: Dimensions,
    activation: MaskActivation,
) -> GrayImage {
    let bytes = match activation {
        MaskActivation::Sigmoid => values
            .par_iter()
            .map(|&logit| unit_to_byte(1.0 / (1.0 + (-logit).exp())))
            .collect(),
        MaskActivation::MinMax => {
            let (min, max) = value_range(values.par_iter().copied());
            let range = max - min;
            if range < MIN_DISCRIMINATING_RANGE {
                vec![u8::MAX; values.len()]
            } else {
                values
                    .par_iter()
                    .map(|&value| unit_to_byte((value - min) / range))
                    .collect()
            }
        }
    };
    GrayImage::from_raw(size.width, size.height, bytes).expect("mask buffer matches dimensions")
}

pub(crate) fn suppress_below(mask: &mut GrayImage, floor: u8) {
    mask.par_iter_mut()
        .filter(|value| **value < floor)
        .for_each(|value| *value = 0);
}

pub(crate) fn isolate_component_at(
    mask: &GrayImage,
    point: Point2D,
    threshold: u8,
) -> Option<GrayImage> {
    let dimensions = Dimensions::of(mask);
    let (width, height) = (dimensions.width as usize, dimensions.height as usize);
    let values = mask.as_raw();
    let seed = nearest_foreground(mask, point, threshold)?;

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
        .par_iter()
        .zip(&selected)
        .map(|(&value, &keep)| if keep { value } else { 0 })
        .collect();
    GrayImage::from_raw(dimensions.width, dimensions.height, isolated)
}

fn seed_search_radius(dimensions: Dimensions) -> u32 {
    (dimensions.width.max(dimensions.height) / 32).max(16)
}

fn nearest_foreground(mask: &GrayImage, point: Point2D, threshold: u8) -> Option<usize> {
    let dimensions = Dimensions::of(mask);
    if !dimensions.contains(point) {
        return None;
    }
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

#[cfg(test)]
mod tests {
    use image::Luma;

    use super::*;

    fn two_blob_mask() -> GrayImage {
        let mut mask = GrayImage::new(40, 20);
        for y in 2..8 {
            for x in 2..8 {
                mask.put_pixel(x, y, Luma([255]));
            }
        }
        for y in 10..18 {
            for x in 25..35 {
                mask.put_pixel(x, y, Luma([200]));
            }
        }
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
    fn uniform_min_max_output_keeps_everything() {
        let mask = probabilities_to_mask(&[0.7; 4], Dimensions::new(2, 2), MaskActivation::MinMax);

        assert_eq!(mask.as_raw(), &vec![255; 4]);
    }

    #[test]
    fn suppress_below_zeroes_only_faint_values() {
        let mut mask = GrayImage::from_raw(4, 1, vec![0, 7, 8, 255]).expect("valid");

        suppress_below(&mut mask, 8);

        assert_eq!(mask.as_raw(), &vec![0, 0, 8, 255]);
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
    fn isolate_finds_nothing_in_empty_neighborhood_or_outside() {
        let mask = GrayImage::new(100, 100);

        assert!(isolate_component_at(&mask, Point2D::new(50, 50), 128).is_none());
        assert!(isolate_component_at(&two_blob_mask(), Point2D::new(400, 0), 128).is_none());
    }
}
