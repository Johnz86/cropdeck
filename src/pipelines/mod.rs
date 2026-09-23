use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

pub mod catalog;
mod process;
pub mod queue;
pub mod service;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PipelineId(#[serde(with = "hex_id")] u64);

impl PipelineId {
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn random() -> Result<Self, PipelineError> {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).map_err(|error| PipelineError::Random(error.to_string()))?;
        Ok(Self(u64::from_le_bytes(bytes)))
    }
}

mod hex_id {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{value:016x}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        u64::from_str_radix(&text, 16).map_err(D::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    AfterExport,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PipelineProgram {
    Protocol {
        executable: Option<PathBuf>,
    },
    Command {
        executable: PathBuf,
        arguments: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Hash, Serialize, Deserialize)]
pub struct StepEntry {
    pub enabled: bool,
    pub step: Value,
}

#[derive(Debug, Clone, PartialEq, Hash, Serialize, Deserialize)]
pub struct PipelineDefinition {
    pub id: PipelineId,
    pub name: String,
    pub program: PipelineProgram,
    pub triggers: Vec<Trigger>,
    pub output_directory: Option<PathBuf>,
    #[serde(default = "default_document_version")]
    pub document_version: u32,
    #[serde(default)]
    pub steps: Vec<StepEntry>,
    #[serde(default)]
    pub folder_name: String,
}

const fn default_document_version() -> u32 {
    1
}

impl PipelineDefinition {
    pub fn new(name: String) -> Result<Self, PipelineError> {
        Ok(Self {
            id: PipelineId::random()?,
            folder_name: folder_slug(&name),
            name,
            program: PipelineProgram::Protocol { executable: None },
            triggers: Vec::new(),
            output_directory: None,
            document_version: default_document_version(),
            steps: Vec::new(),
        })
    }

    pub fn render_document(&self, version: u32) -> Result<String, PipelineError> {
        let steps: Vec<&Value> = self
            .steps
            .iter()
            .filter(|entry| entry.enabled)
            .map(|entry| &entry.step)
            .collect();
        serde_json::to_string(&json!({ "version": version, "steps": steps }))
            .map_err(PipelineError::Serialize)
    }

    pub fn output_directory_for(&self, input: &Path) -> Result<PathBuf, PipelineError> {
        if let Some(directory) = &self.output_directory {
            return Ok(directory.clone());
        }
        let parent = input
            .parent()
            .ok_or_else(|| PipelineError::MissingParent(input.to_path_buf()))?;
        let folder = if self.folder_name.is_empty() {
            folder_slug(&self.name)
        } else {
            self.folder_name.clone()
        };
        Ok(parent.join(folder))
    }

    fn with_destination_fallback(&self, destination: Option<&Path>) -> Self {
        let mut definition = self.clone();
        if definition.output_directory.is_none() {
            definition.output_directory = destination.map(Path::to_path_buf);
        }
        definition
    }

    pub fn validate(&self) -> Result<(), PipelineError> {
        self.validate_storage()?;
        if self.name.trim().is_empty() {
            return Err(PipelineError::EmptyName);
        }
        if let PipelineProgram::Command {
            executable,
            arguments,
        } = &self.program
        {
            if executable.as_os_str().is_empty() {
                return Err(PipelineError::EmptyExecutable);
            }
            for argument in arguments {
                validate_argument(argument)?;
            }
        } else if let PipelineProgram::Protocol {
            executable: Some(executable),
        } = &self.program
            && executable.as_os_str().is_empty()
        {
            return Err(PipelineError::EmptyExecutable);
        }
        Ok(())
    }

    fn validate_storage(&self) -> Result<(), PipelineError> {
        if self.document_version == 0 {
            return Err(PipelineError::InvalidDocumentVersion);
        }
        if !self.folder_name.is_empty()
            && !self.folder_name.chars().all(|character| {
                character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
            })
        {
            return Err(PipelineError::InvalidFolderName(self.folder_name.clone()));
        }
        for entry in &self.steps {
            let Some(step) = entry.step.as_object() else {
                return Err(PipelineError::InvalidStep);
            };
            if !step.get("task").is_some_and(Value::is_string) {
                return Err(PipelineError::InvalidStep);
            }
        }
        Ok(())
    }
}

fn folder_slug(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(slug.trim_end_matches('-').len());
    if slug.is_empty() {
        String::from("pipeline")
    } else {
        slug
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineSettings {
    pub selected: Option<PipelineId>,
    pub paused: bool,
    pub definitions: Vec<PipelineDefinition>,
}

impl PipelineSettings {
    pub fn validate(&self) -> Result<(), PipelineError> {
        let mut ids = HashSet::with_capacity(self.definitions.len());
        for definition in &self.definitions {
            if !ids.insert(definition.id) {
                return Err(PipelineError::DuplicateId(definition.id));
            }
            definition.validate_storage()?;
        }
        if self
            .selected
            .is_some_and(|selected| !ids.contains(&selected))
        {
            return Err(PipelineError::UnknownSelection);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerEvent {
    ExportCompleted {
        path: PathBuf,
    },
    Manual {
        pipeline: PipelineId,
        inputs: Vec<PathBuf>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct JobRequest {
    pub pipeline: PipelineDefinition,
    pub input: PathBuf,
}

#[must_use]
pub fn dispatch(
    event: &TriggerEvent,
    settings: &PipelineSettings,
    destination: Option<&Path>,
) -> Vec<JobRequest> {
    match event {
        TriggerEvent::ExportCompleted { path } => settings
            .definitions
            .iter()
            .filter(|definition| definition.triggers.contains(&Trigger::AfterExport))
            .map(|definition| JobRequest {
                pipeline: definition.with_destination_fallback(destination),
                input: path.clone(),
            })
            .collect(),
        TriggerEvent::Manual { pipeline, inputs } => settings
            .definitions
            .iter()
            .find(|definition| definition.id == *pipeline)
            .map(|definition| {
                inputs
                    .iter()
                    .map(|input| JobRequest {
                        pipeline: definition.with_destination_fallback(destination),
                        input: input.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

pub fn substitute_arguments(
    arguments: &[String],
    input: &Path,
    output_directory: &Path,
) -> Result<Vec<String>, PipelineError> {
    let input_text = input.to_str().ok_or(PipelineError::NonUnicodePath)?;
    let stem = input
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or(PipelineError::NonUnicodePath)?;
    let output_text = output_directory
        .to_str()
        .ok_or(PipelineError::NonUnicodePath)?;
    arguments
        .iter()
        .map(|argument| substitute_argument(argument, input_text, stem, output_text))
        .collect()
}

fn validate_argument(argument: &str) -> Result<(), PipelineError> {
    substitute_argument(argument, "", "", "").map(|_| ())
}

fn substitute_argument(
    argument: &str,
    input: &str,
    stem: &str,
    output_directory: &str,
) -> Result<String, PipelineError> {
    let mut result = String::with_capacity(argument.len());
    let mut remainder = argument;
    while let Some(open) = remainder.find('{') {
        if remainder[..open].contains('}') {
            return Err(PipelineError::UnexpectedClosingBrace);
        }
        result.push_str(&remainder[..open]);
        let token_start = &remainder[open + 1..];
        let close = token_start.find('}').ok_or(PipelineError::UnclosedToken)?;
        let token = &token_start[..close];
        result.push_str(match token {
            "input" => input,
            "input_stem" => stem,
            "output_dir" => output_directory,
            unknown => return Err(PipelineError::UnknownToken(unknown.to_owned())),
        });
        remainder = &token_start[close + 1..];
    }
    if remainder.contains('}') {
        return Err(PipelineError::UnexpectedClosingBrace);
    }
    result.push_str(remainder);
    Ok(result)
}

#[derive(Debug, Error)]
pub enum PipelineError {
    #[error("could not create a pipeline identifier: {0}")]
    Random(String),
    #[error("pipeline name must not be empty")]
    EmptyName,
    #[error("pipeline document version must be positive")]
    InvalidDocumentVersion,
    #[error("pipeline folder name is invalid: {0}")]
    InvalidFolderName(String),
    #[error("pipeline executable must not be empty")]
    EmptyExecutable,
    #[error("pipeline step must be an object with a task string")]
    InvalidStep,
    #[error("duplicate pipeline identifier: {0:?}")]
    DuplicateId(PipelineId),
    #[error("selected pipeline is missing")]
    UnknownSelection,
    #[error("unknown argument token: {0}")]
    UnknownToken(String),
    #[error("argument token has no closing brace")]
    UnclosedToken,
    #[error("argument contains a closing brace without an opening brace")]
    UnexpectedClosingBrace,
    #[error("path is not valid Unicode")]
    NonUnicodePath,
    #[error("input has no parent directory: {0}")]
    MissingParent(PathBuf),
    #[error("failed to serialize pipeline document: {0}")]
    Serialize(#[source] serde_json::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(id: u64, name: &str) -> PipelineDefinition {
        PipelineDefinition {
            id: PipelineId::new(id),
            name: name.to_owned(),
            program: PipelineProgram::Protocol { executable: None },
            triggers: vec![Trigger::AfterExport],
            output_directory: None,
            document_version: 1,
            steps: vec![
                StepEntry {
                    enabled: true,
                    step: json!({ "task": "upscale" }),
                },
                StepEntry {
                    enabled: false,
                    step: json!({ "task": "future", "setting": 1 }),
                },
            ],
            folder_name: name.to_ascii_lowercase(),
        }
    }

    #[test]
    fn settings_round_trip_and_keep_unknown_steps() {
        let settings = PipelineSettings {
            selected: Some(PipelineId::new(7)),
            paused: false,
            definitions: vec![definition(7, "A")],
        };

        let encoded = serde_json::to_string(&settings).expect("settings encode");
        let decoded: PipelineSettings = serde_json::from_str(&encoded).expect("settings decode");

        assert_eq!(decoded, settings);
        assert_eq!(decoded.definitions[0].steps[1].step["task"], "future");
        assert!(encoded.contains("0000000000000007"));
    }

    #[test]
    fn document_omits_disabled_steps() {
        let definition = definition(7, "A");

        let document = definition.render_document(1).expect("render document");
        let parsed: Value = serde_json::from_str(&document).expect("document JSON");

        assert_eq!(
            parsed,
            json!({ "version": 1, "steps": [{ "task": "upscale" }] })
        );
    }

    #[test]
    fn dispatch_preserves_pipeline_and_input_order() {
        let settings = PipelineSettings {
            selected: Some(PipelineId::new(7)),
            paused: false,
            definitions: vec![definition(7, "A"), definition(9, "B")],
        };
        let path = PathBuf::from("/exports/a.png");

        let automatic = dispatch(
            &TriggerEvent::ExportCompleted { path: path.clone() },
            &settings,
            None,
        );
        let manual = dispatch(
            &TriggerEvent::Manual {
                pipeline: PipelineId::new(9),
                inputs: vec![path.clone(), PathBuf::from("/exports/b.png")],
            },
            &settings,
            None,
        );

        assert_eq!(
            automatic
                .iter()
                .map(|job| job.pipeline.id)
                .collect::<Vec<_>>(),
            vec![PipelineId::new(7), PipelineId::new(9)]
        );
        assert_eq!(
            manual
                .iter()
                .map(|job| job.input.as_path())
                .collect::<Vec<_>>(),
            vec![Path::new("/exports/a.png"), Path::new("/exports/b.png")]
        );
    }

    #[test]
    fn dispatch_snapshots_the_crop_destination_only_for_inheriting_pipelines() {
        let inherited = definition(7, "Inherited");
        let mut explicit = definition(9, "Explicit");
        explicit.output_directory = Some(PathBuf::from("/custom"));
        let settings = PipelineSettings {
            selected: None,
            paused: false,
            definitions: vec![inherited, explicit],
        };
        let event = TriggerEvent::ExportCompleted {
            path: PathBuf::from("/exports/crop.png"),
        };

        let first = dispatch(&event, &settings, Some(Path::new("/destination-a")));
        let second = dispatch(&event, &settings, Some(Path::new("/destination-b")));

        assert_eq!(
            first[0].pipeline.output_directory.as_deref(),
            Some(Path::new("/destination-a"))
        );
        assert_eq!(
            second[0].pipeline.output_directory.as_deref(),
            Some(Path::new("/destination-b"))
        );
        assert_eq!(
            first[1].pipeline.output_directory.as_deref(),
            Some(Path::new("/custom"))
        );
        assert_eq!(
            second[1].pipeline.output_directory.as_deref(),
            Some(Path::new("/custom"))
        );
        assert!(settings.definitions[0].output_directory.is_none());
    }

    #[test]
    fn command_arguments_substitute_without_shell_processing() {
        let arguments = vec![
            "--in={input}".to_owned(),
            "{input_stem}".to_owned(),
            "{output_dir}/done".to_owned(),
        ];

        let actual = substitute_arguments(
            &arguments,
            Path::new("/exports/page 1.png"),
            Path::new("/results"),
        )
        .expect("valid arguments");

        assert_eq!(
            actual,
            ["--in=/exports/page 1.png", "page 1", "/results/done"]
        );
        assert!(matches!(
            validate_argument("{missing}"),
            Err(PipelineError::UnknownToken(_))
        ));
        assert!(matches!(
            validate_argument("{input"),
            Err(PipelineError::UnclosedToken)
        ));
        assert!(matches!(
            validate_argument("}x{input}"),
            Err(PipelineError::UnexpectedClosingBrace)
        ));
    }

    #[test]
    fn settings_reject_duplicate_ids_and_unknown_selection() {
        let mut settings = PipelineSettings {
            selected: Some(PipelineId::new(7)),
            paused: false,
            definitions: vec![definition(7, "A"), definition(7, "B")],
        };

        assert!(matches!(
            settings.validate(),
            Err(PipelineError::DuplicateId(_))
        ));
        settings.definitions.pop();
        settings.selected = Some(PipelineId::new(9));
        assert!(matches!(
            settings.validate(),
            Err(PipelineError::UnknownSelection)
        ));
    }

    #[test]
    fn incomplete_editor_drafts_remain_serializable_but_cannot_run() {
        let mut draft = definition(7, "A");
        draft.name.clear();
        draft.program = PipelineProgram::Command {
            executable: PathBuf::new(),
            arguments: vec![String::from("{missing}")],
        };
        let settings = PipelineSettings {
            selected: Some(draft.id),
            paused: false,
            definitions: vec![draft.clone()],
        };

        assert!(settings.validate().is_ok());
        assert!(matches!(draft.validate(), Err(PipelineError::EmptyName)));
        let encoded = serde_json::to_string(&settings).expect("draft serializes");
        let decoded: PipelineSettings = serde_json::from_str(&encoded).expect("draft parses");
        assert_eq!(decoded, settings);
    }

    #[test]
    fn storage_validation_rejects_broken_step_shapes() {
        let mut broken = definition(7, "A");
        broken.steps.push(StepEntry {
            enabled: true,
            step: json!({"setting": 1}),
        });
        let settings = PipelineSettings {
            selected: Some(broken.id),
            paused: false,
            definitions: vec![broken],
        };

        assert!(matches!(
            settings.validate(),
            Err(PipelineError::InvalidStep)
        ));
    }
}
