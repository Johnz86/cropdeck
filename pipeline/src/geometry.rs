use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point2D {
    pub x: u32,
    pub y: u32,
}

impl Point2D {
    #[must_use]
    pub const fn new(x: u32, y: u32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dimensions {
    pub width: u32,
    pub height: u32,
}

impl Dimensions {
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    #[must_use]
    pub const fn square(side: u32) -> Self {
        Self::new(side, side)
    }

    #[must_use]
    pub const fn scaled(self, factor: u32) -> Option<Self> {
        match (
            self.width.checked_mul(factor),
            self.height.checked_mul(factor),
        ) {
            (Some(width), Some(height)) => Some(Self::new(width, height)),
            _ => None,
        }
    }

    #[must_use]
    pub fn of<P: image::Pixel>(image: &image::ImageBuffer<P, Vec<P::Subpixel>>) -> Self {
        Self::new(image.width(), image.height())
    }

    #[must_use]
    pub const fn contains(self, point: Point2D) -> bool {
        point.x < self.width && point.y < self.height
    }

    #[must_use]
    pub const fn encloses(self, bounds: BoundingBox) -> bool {
        match (
            bounds.x.checked_add(bounds.width),
            bounds.y.checked_add(bounds.height),
        ) {
            (Some(right), Some(bottom)) => right <= self.width && bottom <= self.height,
            _ => false,
        }
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    #[must_use]
    pub const fn pixel_count(self) -> usize {
        self.width as usize * self.height as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundingBox {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl BoundingBox {
    #[must_use]
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    #[must_use]
    pub fn expanded_within(self, margin: u32, bounds: Dimensions) -> Self {
        let left = self.x.saturating_sub(margin);
        let top = self.y.saturating_sub(margin);
        let right = self
            .x
            .saturating_add(self.width)
            .saturating_add(margin)
            .min(bounds.width);
        let bottom = self
            .y
            .saturating_add(self.height)
            .saturating_add(margin)
            .min(bounds.height);
        Self::new(left, top, right - left, bottom - top)
    }
}

const NEIGHBOR_OFFSETS: [(isize, isize); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

pub(crate) fn neighbor_indices(
    index: usize,
    width: usize,
    height: usize,
) -> impl Iterator<Item = usize> {
    let (x, y) = (index % width, index / width);
    NEIGHBOR_OFFSETS.into_iter().filter_map(move |(dx, dy)| {
        let nx = x.checked_add_signed(dx).filter(|&nx| nx < width)?;
        let ny = y.checked_add_signed(dy).filter(|&ny| ny < height)?;
        Some(ny * width + nx)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_contains_respects_exclusive_edges() {
        let dimensions = Dimensions::new(100, 200);

        assert!(dimensions.contains(Point2D::new(0, 0)));
        assert!(dimensions.contains(Point2D::new(99, 199)));
        assert!(!dimensions.contains(Point2D::new(100, 199)));
        assert!(!dimensions.contains(Point2D::new(99, 200)));
    }

    #[test]
    fn dimensions_encloses_rejects_overflowing_boxes() {
        let dimensions = Dimensions::new(100, 100);

        assert!(dimensions.encloses(BoundingBox::new(0, 0, 100, 100)));
        assert!(!dimensions.encloses(BoundingBox::new(1, 0, 100, 100)));
        assert!(!dimensions.encloses(BoundingBox::new(u32::MAX, 0, 2, 1)));
    }

    #[test]
    fn dimensions_report_emptiness_and_pixel_count() {
        assert!(Dimensions::new(0, 5).is_empty());
        assert!(!Dimensions::new(3, 5).is_empty());
        assert_eq!(Dimensions::new(3, 5).pixel_count(), 15);
    }

    #[test]
    fn scaled_detects_overflow() {
        assert_eq!(
            Dimensions::new(3, 5).scaled(4),
            Some(Dimensions::new(12, 20))
        );
        assert_eq!(Dimensions::new(u32::MAX, 1).scaled(2), None);
        assert_eq!(Dimensions::square(7), Dimensions::new(7, 7));
    }

    #[test]
    fn expanded_within_clamps_to_bounds() {
        let bounds = Dimensions::new(50, 40);
        let bbox = BoundingBox::new(5, 30, 10, 8);

        let expanded = bbox.expanded_within(8, bounds);

        assert_eq!(expanded, BoundingBox::new(0, 22, 23, 18));
    }

    #[test]
    fn neighbor_indices_clip_at_edges() {
        let corner: Vec<usize> = neighbor_indices(0, 3, 3).collect();
        let center: Vec<usize> = neighbor_indices(4, 3, 3).collect();

        assert_eq!(corner, vec![1, 3, 4]);
        assert_eq!(center, vec![0, 1, 2, 3, 5, 6, 7, 8]);
    }
}
