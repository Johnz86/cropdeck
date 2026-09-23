use cropdeck_pipeline::config::{
    EnhancementRequest, IsolationConfig, UpscaleConfig, UpscaleModelKind,
};
use cropdeck_pipeline::execute_enhancement;
use cropdeck_pipeline::geometry::{Dimensions, Point2D};
use image::{Rgba, RgbaImage};
use tempfile::tempdir;

#[test]
fn test_end_to_end_pure_upscaling() {
    let temp_dir = tempdir().expect("failed to create temp dir");
    let input_path = temp_dir.path().join("input.png");
    let output_path = temp_dir.path().join("output.png");

    let mut source = RgbaImage::new(20, 30);
    for y in 0..30 {
        for x in 0..20 {
            source.put_pixel(x, y, Rgba([x as u8 * 5, y as u8 * 4, 100, 255]));
        }
    }
    source
        .save(&input_path)
        .expect("failed to save input image");

    let request = EnhancementRequest {
        source_path: input_path,
        destination_path: output_path.clone(),
        source_crop: None,
        isolation: IsolationConfig::disabled(),
        upscale: UpscaleConfig {
            model: UpscaleModelKind::AnimeCompact4x,
            target_dimensions: None,
            tile_size: 512,
            tile_padding: 32,
        },
        tight_bounding_box: false,
    };

    let result = execute_enhancement(&request).expect("pipeline execution failed");

    assert_eq!(result.dimensions(), (80, 120));
    assert!(output_path.exists());
}

#[test]
fn test_end_to_end_point_isolation_and_fit() {
    let temp_dir = tempdir().expect("failed to create temp dir");
    let input_path = temp_dir.path().join("scene.png");
    let output_path = temp_dir.path().join("isolated.png");

    let mut source = RgbaImage::new(40, 40);
    for y in 0..40 {
        for x in 0..40 {
            source.put_pixel(x, y, Rgba([200, 200, 200, 255]));
        }
    }
    source
        .save(&input_path)
        .expect("failed to save input image");

    let request = EnhancementRequest {
        source_path: input_path,
        destination_path: output_path.clone(),
        source_crop: None,
        isolation: IsolationConfig::from_point(Point2D::new(20, 20)),
        upscale: UpscaleConfig {
            model: UpscaleModelKind::AnimeCompact4x,
            target_dimensions: Some(Dimensions::new(60, 60)),
            tile_size: 512,
            tile_padding: 32,
        },
        tight_bounding_box: true,
    };

    let result = execute_enhancement(&request).expect("pipeline execution failed");

    assert!(result.width() <= 60);
    assert!(result.height() <= 60);
    assert!(output_path.exists());
}

#[test]
fn test_end_to_end_with_source_crop() {
    let temp_dir = tempdir().expect("failed to create temp dir");
    let input_path = temp_dir.path().join("master_sheet.png");
    let output_path = temp_dir.path().join("cropped_and_upscaled.png");

    let mut source = RgbaImage::new(100, 100);
    for y in 0..100 {
        for x in 0..100 {
            source.put_pixel(x, y, Rgba([120, 150, 180, 255]));
        }
    }
    source
        .save(&input_path)
        .expect("failed to save input image");

    let request = EnhancementRequest {
        source_path: input_path,
        destination_path: output_path.clone(),
        source_crop: Some(cropdeck_pipeline::geometry::BoundingBox::new(
            10, 10, 20, 30,
        )),
        isolation: IsolationConfig::disabled(),
        upscale: UpscaleConfig {
            model: UpscaleModelKind::AnimeCompact4x,
            target_dimensions: None,
            tile_size: 512,
            tile_padding: 32,
        },
        tight_bounding_box: false,
    };

    let result = execute_enhancement(&request).expect("pipeline execution failed");

    assert_eq!(result.dimensions(), (80, 120));
    assert!(output_path.exists());
}
