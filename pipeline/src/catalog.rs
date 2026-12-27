use serde_json::{Value, json};

use crate::spec::DEFAULT_SAVE_SUFFIX;

pub const PROTOCOL_VERSION: u32 = 1;
pub const DOCUMENT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskKind {
    Crop,
    RemoveBackground,
    Trim,
    Upscale,
    Resize,
    EstimateDepth,
    Transcribe,
    Save,
}

impl TaskKind {
    pub(crate) const ALL: [Self; 8] = [
        Self::Crop,
        Self::RemoveBackground,
        Self::Trim,
        Self::Upscale,
        Self::Resize,
        Self::EstimateDepth,
        Self::Transcribe,
        Self::Save,
    ];

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Crop => "crop",
            Self::RemoveBackground => "remove_background",
            Self::Trim => "trim",
            Self::Upscale => "upscale",
            Self::Resize => "resize",
            Self::EstimateDepth => "estimate_depth",
            Self::Transcribe => "transcribe",
            Self::Save => "save",
        }
    }
}

pub fn catalog() -> Value {
    json!({
        "protocol": PROTOCOL_VERSION,
        "program": { "name": "cropdeck-pipeline", "version": env!("CARGO_PKG_VERSION") },
        "document_version": DOCUMENT_VERSION,
        "tasks": TaskKind::ALL.map(descriptor),
        "templates": [
            template("Isolate and upscale", include_str!("../examples/isolate-and-upscale.json")),
            template("Dataset sample", include_str!("../examples/dataset-sample.json")),
            template("Transcribe text", include_str!("../examples/transcribe-text.json")),
            template("Transcribe comic", include_str!("../examples/transcribe-comic.json")),
        ]
    })
}

fn descriptor(kind: TaskKind) -> Value {
    match kind {
        TaskKind::Crop => task(
            kind,
            "Crop",
            "Cut a rectangle from the working image",
            "replace_image",
            vec![
                required("x", "X", integer(0, None)),
                required("y", "Y", integer(0, None)),
                required("width", "Width", integer(1, None)),
                required("height", "Height", integer(1, None)),
            ],
        ),
        TaskKind::RemoveBackground => task(
            kind,
            "Remove background",
            "Neural foreground segmentation",
            "replace_image",
            vec![
                choice(
                    "model",
                    "Model",
                    &["birefnet_lite", "isnet_anime", "isnet_general", "u2netp"],
                    Some("birefnet_lite"),
                ),
                field("point", "Point", json!({ "type": "point" }), None),
            ],
        ),
        TaskKind::Trim => task(
            kind,
            "Trim",
            "Crop to visible pixels",
            "replace_image",
            vec![field("margin", "Margin", integer(0, None), Some(json!(0)))],
        ),
        TaskKind::Upscale => task(
            kind,
            "Upscale",
            "Tiled 4x neural super-resolution",
            "replace_image",
            vec![
                choice(
                    "model",
                    "Model",
                    &["realesr_animevideov3_x4", "realesr_general_x4v3"],
                    Some("realesr_animevideov3_x4"),
                ),
                field("tile_size", "Tile size", integer(1, None), Some(json!(512))),
                json!({ "name": "tile_overlap", "label": "Tile overlap", "kind": integer(0, None), "default_hint": "24 for the anime model, 40 for the general model" }),
            ],
        ),
        TaskKind::Resize => task(
            kind,
            "Resize",
            "Lanczos downscaling to fit, fill, or stretch",
            "replace_image",
            vec![required(
                "mode",
                "Mode",
                json!({ "type": "variant", "options": [
                    { "value": "fit", "label": "Fit inside", "fields": [
                        field("width", "Width", integer(1, None), None),
                        field("height", "Height", integer(1, None), None),
                        field("allow_enlarge", "Allow enlarge", json!({ "type": "boolean" }), Some(json!(false)))
                    ] },
                    { "value": "fill", "label": "Fill exactly", "fields": [
                        required("width", "Width", integer(1, None)),
                        required("height", "Height", integer(1, None))
                    ] },
                    { "value": "stretch", "label": "Stretch", "fields": [
                        required("width", "Width", integer(1, None)),
                        required("height", "Height", integer(1, None))
                    ] }
                ] }),
            )],
        ),
        TaskKind::EstimateDepth => task(
            kind,
            "Estimate depth",
            "Write a 16-bit depth map",
            "side_output",
            vec![
                choice(
                    "model",
                    "Model",
                    &["depth_anything_v2_small"],
                    Some("depth_anything_v2_small"),
                ),
                field(
                    "resolution",
                    "Resolution",
                    integer(1, None),
                    Some(json!(518)),
                ),
                field(
                    "output_suffix",
                    "Output suffix",
                    text(false),
                    Some(json!("_depth")),
                ),
            ],
        ),
        TaskKind::Transcribe => task(
            kind,
            "Transcribe",
            "Caption or transcribe with a vision language model",
            "side_output",
            vec![
                field(
                    "endpoint",
                    "Endpoint",
                    text(false),
                    Some(json!("http://localhost:8000/v1")),
                ),
                field(
                    "model",
                    "Model",
                    text(false),
                    Some(json!("google/gemma-4-26b-a4b-qat")),
                ),
                field(
                    "prompt",
                    "Prompt",
                    text(true),
                    Some(json!(
                        "Describe this image as a single detailed caption for an image generation dataset. Mention the subject, materials, colors, lighting, and art style. Transcribe any visible text verbatim. Reply with the caption only."
                    )),
                ),
                field("system_prompt", "System prompt", text(true), None),
                field(
                    "max_tokens",
                    "Max tokens",
                    integer(0, None),
                    Some(json!(1024)),
                ),
                field(
                    "temperature",
                    "Temperature",
                    json!({ "type": "number" }),
                    Some(json!(0.2)),
                ),
                choice(
                    "reasoning_effort",
                    "Reasoning effort",
                    &["none", "minimal", "low", "medium", "high"],
                    Some("none"),
                ),
                field(
                    "max_image_edge",
                    "Max image edge",
                    integer(1, None),
                    Some(json!(1024)),
                ),
                field(
                    "timeout_seconds",
                    "Timeout seconds",
                    integer(0, Some(u32::MAX.into())),
                    Some(json!(300)),
                ),
                field(
                    "output_suffix",
                    "Output suffix",
                    text(false),
                    Some(json!("")),
                ),
            ],
        ),
        TaskKind::Save => task(
            kind,
            "Save snapshot",
            "Write an extra image at this step; the final image is saved automatically",
            "snapshot",
            vec![field(
                "suffix",
                "Suffix",
                text(false),
                Some(json!(DEFAULT_SAVE_SUFFIX)),
            )],
        ),
    }
}

fn task(kind: TaskKind, label: &str, summary: &str, effect: &str, fields: Vec<Value>) -> Value {
    json!({ "task": kind.name(), "label": label, "summary": summary, "effect": effect, "fields": fields })
}

fn integer(min: u64, max: Option<u64>) -> Value {
    json!({ "type": "integer", "min": min, "max": max })
}

fn text(multiline: bool) -> Value {
    json!({ "type": "text", "multiline": multiline })
}

fn field(name: &str, label: &str, kind: Value, default: Option<Value>) -> Value {
    let mut value = json!({ "name": name, "label": label, "kind": kind });
    if let Some(default) = default {
        value["default"] = default;
    }
    value
}

fn required(name: &str, label: &str, kind: Value) -> Value {
    let mut value = field(name, label, kind, None);
    value["required"] = json!(true);
    value
}

fn choice(name: &str, label: &str, values: &[&str], default: Option<&str>) -> Value {
    let options: Vec<Value> = values
        .iter()
        .map(|value| json!({ "value": value, "label": value }))
        .collect();
    field(
        name,
        label,
        json!({ "type": "choice", "options": options }),
        default.map(|value| json!(value)),
    )
}

fn template(name: &str, document: &str) -> Value {
    let parsed: Value = serde_json::from_str(document).expect("bundled template is valid JSON");
    json!({ "name": name, "steps": parsed["steps"] })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::PipelineSpec;

    fn default_step(task: &Value) -> Value {
        let mut step = json!({ "task": task["task"] });
        for field in task["fields"].as_array().expect("fields") {
            if field["required"] != true {
                continue;
            }
            if field["kind"]["type"] == "variant" {
                let option = &field["kind"]["options"][0];
                step[field["name"].as_str().expect("name")] = option["value"].clone();
                for nested in option["fields"].as_array().expect("nested fields") {
                    if nested["required"] == true || nested["name"] == "width" {
                        step[nested["name"].as_str().expect("name")] = field_value(nested);
                    }
                }
            } else {
                step[field["name"].as_str().expect("name")] = field_value(field);
            }
        }
        step
    }

    fn field_value(field: &Value) -> Value {
        match field["kind"]["type"].as_str().expect("field type") {
            "integer" => field["kind"]["min"]
                .as_u64()
                .map_or(json!(1), |min| json!(min)),
            "number" => json!(0.5),
            "boolean" => json!(true),
            "text" => json!("_test"),
            "choice" => field["kind"]["options"][0]["value"].clone(),
            "point" => json!({ "x": 1, "y": 2 }),
            "variant" => field["kind"]["options"][0]["value"].clone(),
            unknown => panic!("unsupported field type: {unknown}"),
        }
    }

    fn parses(step: Value) -> bool {
        let document = json!({ "version": DOCUMENT_VERSION, "steps": [step] });
        PipelineSpec::from_json(&document.to_string()).is_ok()
    }

    #[test]
    fn catalog_tasks_and_templates_parse() {
        let catalog = catalog();
        let tasks = catalog["tasks"].as_array().expect("tasks array");
        assert_eq!(tasks.len(), TaskKind::ALL.len());
        for task in tasks {
            assert!(
                parses(default_step(task)),
                "task does not parse: {}",
                task["task"]
            );
        }
        for template in catalog["templates"].as_array().expect("templates") {
            let document = json!({ "version": DOCUMENT_VERSION, "steps": template["steps"] });
            PipelineSpec::from_json(&document.to_string()).expect("template parses");
        }
    }

    #[test]
    fn catalog_options_match_parser_and_unknown_fields_are_rejected() {
        let catalog = catalog();
        for task in catalog["tasks"].as_array().expect("tasks") {
            let baseline = default_step(task);
            assert!(
                parses(baseline.clone()),
                "invalid baseline: {}",
                task["task"]
            );
            let mut unknown_field = baseline.clone();
            unknown_field["not_in_catalog"] = json!(true);
            assert!(
                !parses(unknown_field),
                "unknown field accepted: {}",
                task["task"]
            );

            for field in task["fields"].as_array().expect("fields") {
                let name = field["name"].as_str().expect("name");
                match field["kind"]["type"].as_str().expect("kind") {
                    "choice" => {
                        for option in field["kind"]["options"].as_array().expect("options") {
                            let mut step = baseline.clone();
                            step[name] = option["value"].clone();
                            assert!(parses(step), "choice rejected: {name}={}", option["value"]);
                        }
                        let mut step = baseline.clone();
                        step[name] = json!("not_in_catalog");
                        assert!(!parses(step), "unknown choice accepted: {name}");
                    }
                    "variant" => {
                        for option in field["kind"]["options"].as_array().expect("options") {
                            let mut step = json!({ "task": task["task"] });
                            step[name] = option["value"].clone();
                            for nested in option["fields"].as_array().expect("nested") {
                                if nested["required"] == true || nested["name"] == "width" {
                                    step[nested["name"].as_str().expect("name")] =
                                        field_value(nested);
                                }
                            }
                            assert!(
                                parses(step.clone()),
                                "variant rejected: {}",
                                option["value"]
                            );
                            for nested in option["fields"].as_array().expect("nested") {
                                let mut with_field = step.clone();
                                with_field[nested["name"].as_str().expect("name")] =
                                    field_value(nested);
                                assert!(
                                    parses(with_field),
                                    "nested field rejected: {}",
                                    nested["name"]
                                );
                            }
                        }
                        let mut step = baseline.clone();
                        step[name] = json!("not_in_catalog");
                        assert!(!parses(step), "unknown variant accepted: {name}");
                    }
                    "integer" | "number" | "boolean" | "text" | "point" => {
                        let mut step = baseline.clone();
                        step[name] = field_value(field);
                        assert!(parses(step), "field rejected: {name}");
                    }
                    unknown => panic!("unsupported field type: {unknown}"),
                }
            }
        }
    }
}
