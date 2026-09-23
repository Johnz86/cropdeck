use crate::geometry::{BoundingBox, Dimensions};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tile {
    pub source: BoundingBox,
    pub core: BoundingBox,
}

#[must_use]
pub fn tile_grid(image: Dimensions, core_size: u32, overlap: u32) -> Vec<Tile> {
    let core_size = core_size.max(1);
    let columns = image.width.div_ceil(core_size);
    let rows = image.height.div_ceil(core_size);
    let mut tiles = Vec::with_capacity(columns as usize * rows as usize);
    for row in 0..rows {
        for column in 0..columns {
            let core_x = column * core_size;
            let core_y = row * core_size;
            let core = BoundingBox::new(
                core_x,
                core_y,
                core_size.min(image.width - core_x),
                core_size.min(image.height - core_y),
            );
            tiles.push(Tile {
                source: core.expanded_within(overlap, image),
                core,
            });
        }
    }
    tiles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_cores_partition_the_image() {
        let image = Dimensions::new(250, 180);

        let tiles = tile_grid(image, 100, 10);

        assert_eq!(tiles.len(), 6);
        let covered: u64 = tiles
            .iter()
            .map(|tile| u64::from(tile.core.width) * u64::from(tile.core.height))
            .sum();
        assert_eq!(covered, 250 * 180);
        let last = tiles.last().expect("tiles exist");
        assert_eq!(last.core, BoundingBox::new(200, 100, 50, 80));
        assert_eq!(last.source, BoundingBox::new(190, 90, 60, 90));
    }

    #[test]
    fn tile_sources_extend_by_overlap_inside_image() {
        let tiles = tile_grid(Dimensions::new(300, 100), 100, 16);

        assert_eq!(tiles[0].source, BoundingBox::new(0, 0, 116, 100));
        assert_eq!(tiles[1].source, BoundingBox::new(84, 0, 132, 100));
    }

    #[test]
    fn single_tile_for_small_images() {
        let tiles = tile_grid(Dimensions::new(20, 30), 512, 24);

        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].source, tiles[0].core);
    }
}
