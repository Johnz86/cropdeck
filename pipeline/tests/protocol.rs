use std::io::Write;
use std::process::{Command, Stdio};

use image::{Rgba, RgbaImage};
use serde_json::Value;
use tempfile::TempDir;

fn command(arguments: &[&str], document: Option<&str>) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cropdeck-pipeline"))
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("pipeline process starts");
    if let Some(document) = document {
        child
            .stdin
            .as_mut()
            .expect("stdin pipe")
            .write_all(document.as_bytes())
            .expect("document is written");
    }
    child.wait_with_output().expect("pipeline process finishes")
}

fn lines(output: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(output)
        .lines()
        .map(|line| serde_json::from_str(line).expect("JSON event line"))
        .collect()
}

#[test]
fn describe_reports_versioned_catalog() {
    let output = command(&["describe"], None);

    assert!(output.status.success());
    let catalog = lines(&output.stdout);
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0]["protocol"], 1);
    assert_eq!(catalog[0]["document_version"], 1);
    assert_eq!(catalog[0]["tasks"].as_array().expect("tasks").len(), 8);
}

#[test]
fn validate_reads_stdin_and_returns_two_for_invalid_documents() {
    let valid = command(
        &["validate", "--pipeline", "-"],
        Some(r#"{"version":1,"steps":[{"task":"save","suffix":""}]}"#),
    );
    let invalid = command(
        &["validate", "--pipeline", "-"],
        Some(r#"{"version":2,"steps":[]}"#),
    );

    assert!(valid.status.success());
    assert!(valid.stdout.is_empty());
    assert_eq!(invalid.status.code(), Some(2));
    assert!(
        lines(&invalid.stdout)[0]["error"]
            .as_str()
            .expect("error")
            .contains("unsupported pipeline version")
    );
}

#[test]
fn fetch_reads_stdin_without_contacting_a_model_source_when_no_models_are_needed() {
    let output = command(
        &["fetch", "--pipeline", "-"],
        Some(r#"{"version":1,"steps":[]}"#),
    );

    assert!(output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn failed_jobs_report_the_underlying_cause() {
    let directory = TempDir::new().expect("temporary directory");
    let missing = directory.path().join("missing.png");
    let output = directory.path().join("result.png");

    let result = command(
        &[
            "run",
            "--pipeline",
            "-",
            "--output",
            output.to_str().expect("output path"),
            missing.to_str().expect("input path"),
        ],
        Some(r#"{"version":1,"steps":[]}"#),
    );

    assert_eq!(result.status.code(), Some(1));
    let events = lines(&result.stdout);
    let failure = events
        .iter()
        .find(|event| event["event"] == "job_failed")
        .expect("job_failed event");
    let error = failure["error"].as_str().expect("error text");
    assert!(error.contains("(os error"), "{error}");
}

#[test]
fn run_reads_stdin_emits_events_and_increments_existing_outputs() {
    let directory = TempDir::new().expect("temporary directory");
    let input = directory.path().join("input.png");
    let output = directory.path().join("result.png");
    RgbaImage::from_pixel(2, 2, Rgba([40, 60, 80, 255]))
        .save(&input)
        .expect("input image");
    std::fs::write(&output, b"existing").expect("existing output");
    let input_text = input.to_str().expect("input path");
    let output_text = output.to_str().expect("output path");

    let result = command(
        &[
            "run",
            "--pipeline",
            "-",
            "--output",
            output_text,
            "--on-exists",
            "increment",
            input_text,
        ],
        Some(r#"{"version":1,"steps":[{"task":"trim"}]}"#),
    );

    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let events = lines(&result.stdout);
    assert_eq!(
        events
            .iter()
            .map(|event| event["event"].as_str().expect("event"))
            .collect::<Vec<_>>(),
        [
            "job_started",
            "step_started",
            "step_finished",
            "job_finished"
        ]
    );
    assert_eq!(std::fs::read(&output).expect("existing stays"), b"existing");
    assert!(directory.path().join("result_2.png").is_file());
}

#[test]
fn run_increments_when_the_requested_output_is_the_input() {
    let directory = TempDir::new().expect("temporary directory");
    let input = directory.path().join("input.png");
    RgbaImage::from_pixel(2, 2, Rgba([40, 60, 80, 255]))
        .save(&input)
        .expect("input image");
    let original = std::fs::read(&input).expect("original input");
    let input_text = input.to_str().expect("input path");

    let result = command(
        &[
            "run",
            "--pipeline",
            "-",
            "--output",
            input_text,
            "--on-exists",
            "increment",
            input_text,
        ],
        Some(r#"{"version":1,"steps":[{"task":"save","suffix":""}]}"#),
    );

    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(std::fs::read(&input).expect("unchanged input"), original);
    assert!(directory.path().join("input_2.png").is_file());
    assert!(directory.path().join("input_2_snapshot.png").is_file());
    assert_eq!(
        lines(&result.stdout).last().expect("finished event")["outputs"][1],
        directory
            .path()
            .join("input_2.png")
            .to_str()
            .expect("output path")
    );
}

#[cfg(unix)]
#[test]
fn a_name_that_is_not_unicode_does_not_stop_the_batch() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let directory = TempDir::new().expect("temp dir");
    let image = RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255]));
    let odd = directory.path().join(OsStr::from_bytes(b"n\xff.png"));
    let plain = directory.path().join("plain.png");
    if image.save(&odd).is_err() {
        return;
    }
    image.save(&plain).expect("plain input");
    let document = directory.path().join("pipeline.json");
    std::fs::write(&document, r#"{"version":1,"steps":[]}"#).expect("document");

    let output = Command::new(env!("CARGO_BIN_EXE_cropdeck-pipeline"))
        .args(["run", "--pipeline"])
        .arg(&document)
        .arg("--output-dir")
        .arg(directory.path().join("out"))
        .args([&odd, &plain])
        .output()
        .expect("pipeline runs");

    assert!(output.status.success());
    let finished = lines(&output.stdout)
        .iter()
        .filter(|event| event["event"] == "job_finished")
        .count();
    assert_eq!(finished, 2);
    assert!(directory.path().join("out").join("plain.png").is_file());
}
