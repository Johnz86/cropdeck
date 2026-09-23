use std::num::NonZeroU32;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::RgbaImage;
use serde::Deserialize;

use crate::error::PipelineError;
use crate::imaging::encode_png;
use crate::llm::{ChatClient, ChatMessage, ChatRequest, ContentPart, ImageUrl, ReasoningEffort};
use crate::tasks::resize::{FitBounds, ResizeStep, resize};

const DEFAULT_PROMPT: &str = "Describe this image as a single detailed caption for an image \
generation dataset. Mention the subject, materials, colors, lighting, and art style. \
Transcribe any visible text verbatim. Reply with the caption only.";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscribeStep {
    #[serde(default = "TranscribeStep::default_endpoint")]
    endpoint: String,
    #[serde(default = "TranscribeStep::default_model")]
    model: String,
    #[serde(default = "TranscribeStep::default_prompt")]
    prompt: String,
    #[serde(default)]
    system_prompt: Option<String>,
    #[serde(default = "TranscribeStep::default_max_tokens")]
    max_tokens: u32,
    #[serde(default = "TranscribeStep::default_temperature")]
    temperature: f32,
    #[serde(default)]
    reasoning_effort: ReasoningEffort,
    #[serde(default = "TranscribeStep::default_max_image_edge")]
    max_image_edge: NonZeroU32,
    #[serde(default = "TranscribeStep::default_timeout_seconds")]
    timeout_seconds: u64,
    #[serde(default)]
    output_suffix: String,
}

impl Default for TranscribeStep {
    fn default() -> Self {
        Self {
            endpoint: Self::default_endpoint(),
            model: Self::default_model(),
            prompt: Self::default_prompt(),
            system_prompt: None,
            max_tokens: Self::default_max_tokens(),
            temperature: Self::default_temperature(),
            reasoning_effort: ReasoningEffort::default(),
            max_image_edge: Self::default_max_image_edge(),
            timeout_seconds: Self::default_timeout_seconds(),
            output_suffix: String::new(),
        }
    }
}

impl TranscribeStep {
    fn default_endpoint() -> String {
        String::from("http://localhost:8000/v1")
    }

    fn default_model() -> String {
        String::from("google/gemma-4-26b-a4b-qat")
    }

    fn default_prompt() -> String {
        String::from(DEFAULT_PROMPT)
    }

    const fn default_max_tokens() -> u32 {
        1024
    }

    const fn default_temperature() -> f32 {
        0.2
    }

    const fn default_max_image_edge() -> NonZeroU32 {
        NonZeroU32::new(1024).expect("default edge is non-zero")
    }

    const fn default_timeout_seconds() -> u64 {
        300
    }

    #[must_use]
    pub fn output_suffix(&self) -> &str {
        &self.output_suffix
    }
}

pub fn transcribe(
    image: &RgbaImage,
    step: &TranscribeStep,
    chat: &dyn ChatClient,
) -> Result<String, PipelineError> {
    let preview = resize(
        image,
        &ResizeStep::Fit(FitBounds::longest_edge(step.max_image_edge)),
    )?;
    let data_url = format!(
        "data:image/png;base64,{}",
        STANDARD.encode(encode_png(&preview)?)
    );
    let system = step.system_prompt.as_deref().map(|text| ChatMessage {
        role: "system",
        content: vec![ContentPart::Text { text }],
    });
    let user = ChatMessage {
        role: "user",
        content: vec![
            ContentPart::Text { text: &step.prompt },
            ContentPart::ImageUrl {
                image_url: ImageUrl { url: &data_url },
            },
        ],
    };
    let request = ChatRequest {
        model: &step.model,
        messages: system.into_iter().chain([user]).collect(),
        max_tokens: step.max_tokens,
        temperature: step.temperature,
        reasoning_effort: step.reasoning_effort,
        stream: false,
    };
    chat.complete(
        &step.endpoint,
        &request,
        Duration::from_secs(step.timeout_seconds),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default)]
    struct RecordingChat {
        requests: RefCell<Vec<(String, serde_json::Value)>>,
    }

    impl ChatClient for RecordingChat {
        fn complete(
            &self,
            endpoint: &str,
            request: &ChatRequest<'_>,
            _timeout: Duration,
        ) -> Result<String, PipelineError> {
            let json = serde_json::to_value(request).expect("request serializes");
            self.requests.borrow_mut().push((endpoint.to_owned(), json));
            Ok(String::from("a caption"))
        }
    }

    #[test]
    fn transcribe_sends_downscaled_png_with_prompt() {
        let chat = RecordingChat::default();
        let step: TranscribeStep = serde_json::from_str(
            r#"{"prompt":"what is it","system_prompt":"be brief","max_image_edge":16}"#,
        )
        .expect("valid step");

        let text = transcribe(&RgbaImage::new(64, 32), &step, &chat).expect("transcription");

        assert_eq!(text, "a caption");
        let requests = chat.requests.borrow();
        let (endpoint, json) = &requests[0];
        assert_eq!(endpoint, "http://localhost:8000/v1");
        assert_eq!(json["model"], "google/gemma-4-26b-a4b-qat");
        assert_eq!(json["messages"][0]["role"], "system");
        assert_eq!(json["messages"][1]["content"][0]["text"], "what is it");
        let url = json["messages"][1]["content"][1]["image_url"]["url"]
            .as_str()
            .expect("url string");
        let png = STANDARD
            .decode(url.trim_start_matches("data:image/png;base64,"))
            .expect("base64 payload");
        let preview = image::load_from_memory(&png).expect("png payload");
        assert_eq!((preview.width(), preview.height()), (16, 8));
    }

    #[test]
    fn defaults_target_local_lm_studio_without_reasoning() {
        let step = TranscribeStep::default();

        assert_eq!(step.endpoint, "http://localhost:8000/v1");
        assert_eq!(step.reasoning_effort, ReasoningEffort::Disabled);
        assert_eq!(step.output_suffix(), "");
        assert!(serde_json::from_str::<TranscribeStep>(r#"{"unknown":1}"#).is_err());
    }
}
