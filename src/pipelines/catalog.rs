use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ProgramCatalog {
    pub protocol: u32,
    pub program: ProgramIdentity,
    pub document_version: u32,
    pub tasks: Vec<TaskDescriptor>,
    #[serde(default)]
    pub templates: Vec<PipelineTemplate>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ProgramIdentity {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TaskDescriptor {
    pub task: String,
    pub label: String,
    pub summary: String,
    pub effect: TaskEffect,
    pub fields: Vec<FieldDescriptor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskEffect {
    ReplaceImage,
    SideOutput,
    Snapshot,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FieldDescriptor {
    pub name: String,
    pub label: String,
    #[serde(default)]
    pub required: bool,
    pub kind: FieldKind,
    pub default: Option<Value>,
    pub default_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FieldKind {
    Integer {
        min: Option<i64>,
        max: Option<i64>,
    },
    Number {
        min: Option<f64>,
        max: Option<f64>,
    },
    Boolean,
    Text {
        #[serde(default)]
        multiline: bool,
        placeholder: Option<String>,
    },
    Choice {
        options: Vec<FieldOption>,
    },
    Point,
    Variant {
        options: Vec<VariantOption>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FieldOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VariantOption {
    pub value: String,
    pub label: String,
    pub fields: Vec<FieldDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineTemplate {
    pub name: String,
    pub steps: Vec<Value>,
}

impl ProgramCatalog {
    pub fn task(&self, task: &str) -> Option<&TaskDescriptor> {
        self.tasks.iter().find(|descriptor| descriptor.task == task)
    }
}

pub fn step_summary(task: &TaskDescriptor, step: &Value) -> String {
    let Some(object) = step.as_object() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for field in &task.fields {
        summarize_field(field, object, &mut parts);
    }
    parts.join(", ")
}

fn summarize_field(
    field: &FieldDescriptor,
    object: &serde_json::Map<String, Value>,
    parts: &mut Vec<String>,
) {
    let Some(value) = object.get(&field.name) else {
        return;
    };
    if field.default.as_ref() == Some(value) {
        return;
    }
    let display = match (&field.kind, value) {
        (FieldKind::Choice { options }, Value::String(selected)) => options
            .iter()
            .find(|option| option.value == *selected)
            .map_or(selected.as_str(), |option| option.label.as_str())
            .to_owned(),
        (FieldKind::Variant { options }, Value::String(selected)) => {
            if let Some(option) = options.iter().find(|option| option.value == *selected) {
                for nested in &option.fields {
                    summarize_field(nested, object, parts);
                }
                option.label.clone()
            } else {
                selected.clone()
            }
        }
        (FieldKind::Text { .. }, Value::String(value)) => value.clone(),
        (FieldKind::Point, Value::Object(point)) => format!(
            "{}, {}",
            point.get("x").map_or(String::from("?"), Value::to_string),
            point.get("y").map_or(String::from("?"), Value::to_string)
        ),
        (_, value) => value.to_string(),
    };
    parts.push(format!("{} {display}", field.label));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_recursive_variant_catalog() {
        let source = r#"{
            "protocol":1,
            "program":{"name":"custom","version":"1.0"},
            "document_version":1,
            "tasks":[{"task":"resize","label":"Resize","summary":"Rescale",
                "effect":"replace_image","fields":[{"name":"mode","label":"Mode",
                    "kind":{"type":"variant","options":[{"value":"fit","label":"Fit",
                        "fields":[{"name":"width","label":"Width",
                            "kind":{"type":"integer","min":1}}]}]}}]}]
        }"#;

        let catalog: ProgramCatalog = serde_json::from_str(source).expect("catalog parses");

        assert_eq!(catalog.task("resize").expect("task").fields.len(), 1);
        assert!(catalog.task("missing").is_none());
    }

    #[test]
    fn summary_omits_defaults_and_includes_variant_fields() {
        let catalog: ProgramCatalog = serde_json::from_str(
            r#"{
            "protocol":1,"program":{"name":"custom","version":"1"},"document_version":1,
            "tasks":[{"task":"resize","label":"Resize","summary":"Resize",
                "effect":"replace_image","fields":[
                    {"name":"quality","label":"Quality","kind":{"type":"integer"},"default":2},
                    {"name":"mode","label":"Mode","kind":{"type":"variant","options":[
                        {"value":"fit","label":"Fit","fields":[
                            {"name":"width","label":"Width","kind":{"type":"integer"}}
                        ]}
                    ]}}
                ]}]
        }"#,
        )
        .expect("catalog");
        let step = serde_json::json!({"task":"resize","quality":2,"mode":"fit","width":320});

        let summary = step_summary(catalog.task("resize").expect("task"), &step);

        assert_eq!(summary, "Width 320, Mode Fit");
    }
}
