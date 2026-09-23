use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    pub const fn contains(self, point: Point2D) -> bool {
        point.x < self.width && point.y < self.height
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    pub const fn right(self) -> u32 {
        self.x + self.width
    }

    #[must_use]
    pub const fn bottom(self) -> u32 {
        self.y + self.height
    }

    #[must_use]
    pub const fn contains(self, point: Point2D) -> bool {
        point.x >= self.x && point.x < self.right() && point.y >= self.y && point.y < self.bottom()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dimensions_contains_boundary() {
        let dim = Dimensions::new(100, 200);

        assert!(dim.contains(Point2D::new(0, 0)));
        assert!(dim.contains(Point2D::new(99, 199)));
        assert!(!dim.contains(Point2D::new(100, 199)));
        assert!(!dim.contains(Point2D::new(99, 200)));
    }

    #[test]
    fn test_bounding_box_contains_boundary() {
        let bbox = BoundingBox::new(10, 20, 50, 60);

        assert!(bbox.contains(Point2D::new(10, 20)));
        assert!(bbox.contains(Point2D::new(59, 79)));
        assert!(!bbox.contains(Point2D::new(9, 20)));
        assert!(!bbox.contains(Point2D::new(60, 79)));
        assert!(!bbox.contains(Point2D::new(10, 80)));
    }
}
