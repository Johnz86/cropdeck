use std::path::Path;

use serde::Deserialize;

use crate::assets::ModelAsset;
use crate::catalog::TaskKind;
use crate::error::PipelineError;
use crate::geometry::BoundingBox;
use crate::tasks::background::RemoveBackgroundStep;
use crate::tasks::depth::DepthStep;
use crate::tasks::resize::ResizeStep;
use crate::tasks::transcribe::TranscribeStep;
use crate::tasks::upscale::UpscaleStep;

const SUPPORTED_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineSpec {
    version: SpecVersion,
    steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "u32")]
struct SpecVersion;

impl TryFrom<u32> for SpecVersion {
    type Error = String;

    fn try_from(version: u32) -> Result<Self, Self::Error> {
        match version {
            SUPPORTED_VERSION => Ok(Self),
            other => Err(format!(
                "unsupported pipeline version {other}, expected {SUPPORTED_VERSION}"
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "task", rename_all = "snake_case")]
pub(crate) enum Step {
    Crop(BoundingBox),
    RemoveBackground(RemoveBackgroundStep),
    Trim(TrimStep),
    Upscale(UpscaleStep),
    Resize(ResizeStep),
    EstimateDepth(DepthStep),
    Transcribe(TranscribeStep),
    Save(SaveStep),
}

impl Step {
    pub(crate) const fn name(&self) -> &'static str {
        self.kind().name()
    }

    const fn kind(&self) -> TaskKind {
        match self {
            Self::Crop(_) => TaskKind::Crop,
            Self::RemoveBackground(_) => TaskKind::RemoveBackground,
            Self::Trim(_) => TaskKind::Trim,
            Self::Upscale(_) => TaskKind::Upscale,
            Self::Resize(_) => TaskKind::Resize,
            Self::EstimateDepth(_) => TaskKind::EstimateDepth,
            Self::Transcribe(_) => TaskKind::Transcribe,
            Self::Save(_) => TaskKind::Save,
        }
    }

    pub(crate) fn side_output(&self) -> Option<SideOutput<'_>> {
        let (suffix, extension) = match self {
            Self::Save(settings) => (settings.suffix(), None),
            Self::EstimateDepth(settings) => (settings.output_suffix(), Some("png")),
            Self::Transcribe(settings) => {
                (settings.output_suffix(), Some(settings.output_extension()))
            }
            Self::Crop(_)
            | Self::RemoveBackground(_)
            | Self::Trim(_)
            | Self::Upscale(_)
            | Self::Resize(_) => return None,
        };
        Some(SideOutput { suffix, extension })
    }

    pub(crate) const fn model_asset(&self) -> Option<&'static ModelAsset> {
        match self {
            Self::RemoveBackground(step) => Some(step.model().asset()),
            Self::Upscale(step) => Some(step.model().asset()),
            Self::EstimateDepth(step) => Some(step.model().asset()),
            Self::Crop(_)
            | Self::Trim(_)
            | Self::Resize(_)
            | Self::Transcribe(_)
            | Self::Save(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SideOutput<'a> {
    pub(crate) suffix: &'a str,
    pub(crate) extension: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct TrimStep {
    margin: u32,
}

impl TrimStep {
    pub(crate) const fn margin(self) -> u32 {
        self.margin
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct SaveStep {
    suffix: String,
}

pub(crate) const DEFAULT_SAVE_SUFFIX: &str = "_snapshot";

impl Default for SaveStep {
    fn default() -> Self {
        Self {
            suffix: String::from(DEFAULT_SAVE_SUFFIX),
        }
    }
}

impl SaveStep {
    pub(crate) fn suffix(&self) -> &str {
        if self.suffix.is_empty() {
            DEFAULT_SAVE_SUFFIX
        } else {
            &self.suffix
        }
    }
}

impl PipelineSpec {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn from_path(path: &Path) -> Result<Self, PipelineError> {
        let text = std::fs::read_to_string(path).map_err(PipelineError::io_at(path))?;
        Self::from_json(&text).map_err(|source| PipelineError::InvalidSpec {
            path: path.to_path_buf(),
            source,
        })
    }

    pub(crate) fn steps(&self) -> &[Step] {
        &self.steps
    }

    #[must_use]
    pub fn required_assets(&self) -> Vec<&'static ModelAsset> {
        let mut assets: Vec<&'static ModelAsset> = Vec::with_capacity(self.steps.len());
        for asset in self.steps.iter().filter_map(Step::model_asset) {
            if !assets.contains(&asset) {
                assets.push(asset);
            }
        }
        assets
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_PIPELINE: &str = r#"{
        "version": 1,
        "steps": [
            { "task": "crop", "x": 0, "y": 0, "width": 64, "height": 64 },
            { "task": "remove_background", "model": "isnet_anime", "point": { "x": 3, "y": 4 } },
            { "task": "trim", "margin": 4 },
            { "task": "upscale", "model": "realesr_general_x4v3", "tile_size": 256 },
            { "task": "save", "suffix": "_4x" },
            { "task": "resize", "mode": "fit", "width": 1024, "height": 1024 },
            { "task": "estimate_depth" },
            { "task": "transcribe", "prompt": "Transcribe the text." },
            { "task": "remove_background" }
        ]
    }"#;

    #[test]
    fn parses_every_task_in_declared_order() {
        let spec = PipelineSpec::from_json(FULL_PIPELINE).expect("valid pipeline");

        let names: Vec<&str> = spec.steps().iter().map(Step::name).collect();

        assert_eq!(
            names,
            vec![
                "crop",
                "remove_background",
                "trim",
                "upscale",
                "save",
                "resize",
                "estimate_depth",
                "transcribe",
                "remove_background",
            ]
        );
    }

    #[test]
    fn required_assets_are_deduplicated_in_order() {
        let spec = PipelineSpec::from_json(FULL_PIPELINE).expect("valid pipeline");

        let names: Vec<&str> = spec
            .required_assets()
            .iter()
            .map(|asset| asset.name)
            .collect();

        assert_eq!(
            names,
            vec![
                "isnet-anime",
                "realesr-general-x4v3",
                "depth-anything-v2-small",
                "birefnet-lite"
            ]
        );
    }

    #[test]
    fn rejects_unknown_versions_tasks_and_fields() {
        assert!(PipelineSpec::from_json(r#"{"version":2,"steps":[]}"#).is_err());
        assert!(PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"sharpen"}]}"#).is_err());
        assert!(
            PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"trim","pad":1}]}"#).is_err()
        );
        assert!(PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"save"}]}"#).is_ok());
        assert!(
            PipelineSpec::from_json(
                r#"{"version":1,"steps":[{"task":"upscale","model":"unknown"}]}"#
            )
            .is_err()
        );
    }

    #[test]
    fn empty_save_suffix_uses_a_safe_snapshot_name() {
        let spec = PipelineSpec::from_json(
            r#"{"version":1,"steps":[{"task":"estimate_depth"},{"task":"save","suffix":""}]}"#,
        )
        .expect("legacy save step parses");

        assert!(matches!(&spec.steps()[1], Step::Save(step) if step.suffix() == "_snapshot"));
    }

    #[test]
    fn omitted_save_suffix_uses_the_snapshot_default() {
        let spec = PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"save"}]}"#)
            .expect("save step parses");

        assert!(matches!(&spec.steps()[0], Step::Save(step) if step.suffix() == "_snapshot"));
    }

    #[test]
    fn bundled_examples_parse() {
        let examples = [
            include_str!("../examples/isolate-and-upscale.json"),
            include_str!("../examples/dataset-sample.json"),
            include_str!("../examples/transcribe-text.json"),
            include_str!("../examples/transcribe-comic.json"),
        ];

        for example in examples {
            PipelineSpec::from_json(example).expect("bundled example is valid");
        }
    }

    #[test]
    fn empty_pipeline_is_valid() {
        let spec = PipelineSpec::from_json(r#"{"version":1,"steps":[]}"#).expect("valid");

        assert!(spec.steps().is_empty());
        assert!(spec.required_assets().is_empty());
    }
}
