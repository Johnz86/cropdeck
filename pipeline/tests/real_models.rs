use std::path::{Path, PathBuf};

use cropdeck_pipeline::inference::OnnxModelProvider;
use cropdeck_pipeline::llm::HttpChatClient;
use cropdeck_pipeline::runner::{JobReport, Pipeline};
use cropdeck_pipeline::spec::PipelineSpec;
use tempfile::TempDir;

fn crate_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn run(spec: &str, asset: &str, output: &Path) -> JobReport {
    let spec = PipelineSpec::from_json(spec).expect("valid spec");
    let mut models = OnnxModelProvider::new(crate_path("models"));
    let chat = HttpChatClient::new();
    Pipeline::new(&spec, &mut models, &chat)
        .run(&crate_path(".test-asset").join(asset), output)
        .expect("pipeline succeeds")
}

#[test]
#[ignore = "requires downloaded models and pipeline/.test-asset"]
fn point_prompt_isolates_a_single_prop() {
    let dir = TempDir::new().expect("temp dir");
    let output = dir.path().join("potion.png");
    let spec = r#"{"version":1,"steps":[
        {"task":"remove_background","point":{"x":3072,"y":864}},
        {"task":"trim","margin":8}
    ]}"#;

    run(spec, "props.jpg", &output);

    let image = image::open(&output).expect("output").into_rgba8();
    assert!(image.width() < 1000 && image.height() < 1400);
    assert_eq!(image.get_pixel(0, 0)[3], 0);
    assert_eq!(
        image.get_pixel(image.width() / 2, image.height() / 2)[3],
        255
    );
}

#[test]
#[ignore = "requires downloaded models and pipeline/.test-asset"]
fn upscale_then_downscale_to_target_tier() {
    let dir = TempDir::new().expect("temp dir");
    let output = dir.path().join("tankard.png");
    let spec = r#"{"version":1,"steps":[
        {"task":"crop","x":730,"y":130,"width":730,"height":660},
        {"task":"upscale","tile_size":256},
        {"task":"save","suffix":"_4x"},
        {"task":"resize","mode":"fit","width":1536,"height":1536}
    ]}"#;

    let report = run(spec, "props.jpg", &output);

    let master = image::open(&report.outputs[0]).expect("4x master");
    let tier = image::open(&output).expect("tier output");
    assert_eq!((master.width(), master.height()), (2920, 2640));
    assert_eq!((tier.width(), tier.height()), (1536, 1389));
}

#[test]
#[ignore = "requires downloaded models and pipeline/.test-asset"]
fn depth_map_matches_source_dimensions() {
    let dir = TempDir::new().expect("temp dir");
    let output = dir.path().join("houses.png");

    let report = run(
        r#"{"version":1,"steps":[{"task":"estimate_depth"}]}"#,
        "houses.jpeg",
        &output,
    );

    let depth = image::open(&report.outputs[0]).expect("depth map");
    assert_eq!(depth.color(), image::ColorType::L16);
    assert_eq!((depth.width(), depth.height()), (2560, 1440));
}

#[test]
#[ignore = "requires LM Studio serving google/gemma-4-26b-a4b-qat on localhost:8000"]
fn transcription_reads_sheet_labels() {
    let dir = TempDir::new().expect("temp dir");
    let output = dir.path().join("weapons.png");
    let spec = r#"{"version":1,"steps":[{"task":"transcribe",
        "prompt":"List every piece of visible text in this image verbatim, one per line."}]}"#;

    let report = run(spec, "weapons.jpg", &output);

    let text = std::fs::read_to_string(&report.outputs[0]).expect("transcription");
    ["Axe of Wind", "Blood Moon Dagger", "Thunder Sword"]
        .iter()
        .for_each(|label| assert!(text.contains(label), "missing {label} in {text}"));
}
