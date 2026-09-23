use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::geometry::{BoundingBox, Dimensions, Point2D};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IsolationKind {
    #[default]
    None,
    Automatic,
    PointPrompt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct IsolationConfig {
    pub kind: IsolationKind,
    pub point: Option<Point2D>,
}

impl IsolationConfig {
    #[must_use]
    pub const fn disabled() -> Self {
        Self {
            kind: IsolationKind::None,
            point: None,
        }
    }

    #[must_use]
    pub const fn automatic() -> Self {
        Self {
            kind: IsolationKind::Automatic,
            point: None,
        }
    }

    #[must_use]
    pub const fn from_point(point: Point2D) -> Self {
        Self {
            kind: IsolationKind::PointPrompt,
            point: Some(point),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpscaleModelKind {
    #[default]
    AnimeCompact4x,
    GeneralCompact4x,
    SpanPhoto4x,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpscaleConfig {
    pub model: UpscaleModelKind,
    pub target_dimensions: Option<Dimensions>,
    pub tile_size: u32,
    pub tile_padding: u32,
}

impl Default for UpscaleConfig {
    fn default() -> Self {
        Self {
            model: UpscaleModelKind::AnimeCompact4x,
            target_dimensions: None,
            tile_size: 512,
            tile_padding: 32,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnhancementRequest {
    pub source_path: PathBuf,
    pub destination_path: PathBuf,
    pub source_crop: Option<BoundingBox>,
    pub isolation: IsolationConfig,
    pub upscale: UpscaleConfig,
    pub tight_bounding_box: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_enhancement_request_serde_roundtrip() {
        let request = EnhancementRequest {
            source_path: PathBuf::from("input.png"),
            destination_path: PathBuf::from("output.png"),
            source_crop: Some(BoundingBox::new(10, 20, 200, 300)),
            isolation: IsolationConfig::from_point(Point2D::new(120, 240)),
            upscale: UpscaleConfig {
                model: UpscaleModelKind::AnimeCompact4x,
                target_dimensions: Some(Dimensions::new(1024, 1536)),
                tile_size: 512,
                tile_padding: 32,
            },
            tight_bounding_box: true,
        };

        let json = serde_json::to_string(&request).expect("serialization failed");
        let deserialized: EnhancementRequest =
            serde_json::from_str(&json).expect("deserialization failed");

        assert_eq!(request, deserialized);
    }
}
