use crate::error::PipelineError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileWindow {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileCoordinate {
    pub source: TileWindow,
    pub core: TileWindow,
}

#[derive(Debug, Clone)]
pub struct TilingGrid {
    pub tile_size: u32,
    pub padding: u32,
    pub image_width: u32,
    pub image_height: u32,
}

impl TilingGrid {
    pub fn new(
        tile_size: u32,
        padding: u32,
        image_width: u32,
        image_height: u32,
    ) -> Result<Self, PipelineError> {
        if tile_size <= 2 * padding {
            return Err(PipelineError::InvalidTileParameters { tile_size, padding });
        }

        Ok(Self {
            tile_size,
            padding,
            image_width,
            image_height,
        })
    }

    #[must_use]
    pub fn generate_tiles(&self) -> Vec<TileCoordinate> {
        let mut tiles = Vec::new();
        let step = self.tile_size - (2 * self.padding);

        let mut y = 0u32;
        while y < self.image_height {
            let core_height = (self.image_height - y).min(step);
            let mut x = 0u32;

            while x < self.image_width {
                let core_width = (self.image_width - x).min(step);

                let src_x = x.saturating_sub(self.padding);
                let src_y = y.saturating_sub(self.padding);
                let src_right = (x + core_width + self.padding).min(self.image_width);
                let src_bottom = (y + core_height + self.padding).min(self.image_height);

                let tile = TileCoordinate {
                    source: TileWindow {
                        x: src_x,
                        y: src_y,
                        width: src_right - src_x,
                        height: src_bottom - src_y,
                    },
                    core: TileWindow {
                        x,
                        y,
                        width: core_width,
                        height: core_height,
                    },
                };

                tiles.push(tile);
                x += step;
            }

            y += step;
        }

        tiles
    }
}

#[must_use]
pub fn compute_cosine_weight(distance: f32, max_distance: f32) -> f32 {
    if distance >= max_distance || max_distance <= 0.0 {
        return 1.0;
    }
    let normalized = distance / max_distance;
    0.5 * (1.0 - (std::f32::consts::PI * normalized).cos())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tiling_grid_covers_image() {
        let grid = TilingGrid::new(100, 10, 250, 180).expect("valid parameters");
        let tiles = grid.generate_tiles();

        assert!(!tiles.is_empty());
        assert_eq!(tiles[0].core.x, 0);
        assert_eq!(tiles[0].core.y, 0);

        let last_tile = tiles.last().expect("tiles not empty");
        assert_eq!(last_tile.core.x + last_tile.core.width, 250);
        assert_eq!(last_tile.core.y + last_tile.core.height, 180);
    }

    #[test]
    fn test_invalid_tile_parameters_fail() {
        let result = TilingGrid::new(50, 25, 200, 200);
        assert!(result.is_err());
    }

    #[test]
    fn test_cosine_weight_bounds() {
        let w_zero = compute_cosine_weight(0.0, 10.0);
        let w_mid = compute_cosine_weight(5.0, 10.0);
        let w_end = compute_cosine_weight(10.0, 10.0);

        assert!((w_zero - 0.0).abs() < 1e-5);
        assert!((w_mid - 0.5).abs() < 1e-5);
        assert!((w_end - 1.0).abs() < 1e-5);
    }
}
