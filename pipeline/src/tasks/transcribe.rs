use std::num::NonZeroU32;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use fast_image_resize::FilterType;
use image::{Rgb, RgbaImage};
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Map, Value};

use crate::error::PipelineError;
use crate::geometry::Dimensions;
use crate::imaging::{encode_jpeg, flatten_onto, resized};
use crate::llm::{
    ChatClient, ChatMessage, ChatRequest, ContentPart, ImageUrl, NamedSchema, ReasoningEffort,
    ResponseFormat,
};
use crate::spec::OutputSuffix;
use crate::tasks::resize::FitBounds;

const SCHEMA_NAME: &str = "transcription";
const DATA_URL_PREFIX: &str = "data:image/jpeg;base64,";
const PREVIEW_JPEG_QUALITY: u8 = 92;
const PREVIEW_BACKGROUND: Rgb<u8> = Rgb([255, 255, 255]);
const DEFAULT_MAX_IMAGE_EDGE: NonZeroU32 = NonZeroU32::new(1024).expect("edge is non-zero");
const DEFAULT_PROMPT: &str = "Describe this image as a single detailed caption for an image \
generation dataset. Mention the subject, materials, colors, lighting, and art style. \
Transcribe any visible text verbatim. Reply with the caption only.";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct TranscribeStep {
    endpoint: String,
    model: String,
    prompt: String,
    system_prompt: Option<String>,
    max_tokens: u32,
    temperature: f32,
    reasoning_effort: ReasoningEffort,
    json_schema: Option<Map<String, Value>>,
    max_image_edge: NonZeroU32,
    timeout_seconds: u32,
    output_suffix: OutputSuffix,
}

impl Default for TranscribeStep {
    fn default() -> Self {
        Self {
            endpoint: String::from("http://localhost:8000/v1"),
            model: String::from("google/gemma-4-26b-a4b-qat"),
            prompt: String::from(DEFAULT_PROMPT),
            system_prompt: None,
            max_tokens: 1024,
            temperature: 0.2,
            reasoning_effort: ReasoningEffort::default(),
            json_schema: None,
            max_image_edge: DEFAULT_MAX_IMAGE_EDGE,
            timeout_seconds: 300,
            output_suffix: OutputSuffix::default(),
        }
    }
}

impl TranscribeStep {
    pub(crate) fn output_suffix(&self) -> &str {
        self.output_suffix.as_str()
    }

    pub(crate) const fn output_extension(&self) -> &'static str {
        if self.json_schema.is_some() {
            "json"
        } else {
            "txt"
        }
    }

    fn response_format(&self) -> Option<ResponseFormat<'_>> {
        self.json_schema
            .as_ref()
            .map(|schema| ResponseFormat::JsonSchema {
                json_schema: NamedSchema {
                    name: SCHEMA_NAME,
                    strict: true,
                    schema,
                },
            })
    }
}

pub(crate) fn transcribe(
    image: &RgbaImage,
    step: &TranscribeStep,
    chat: &dyn ChatClient,
) -> Result<String, PipelineError> {
    let data_url = preview_data_url(image, step.max_image_edge)?;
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
        response_format: step.response_format(),
        stream: false,
    };
    let reply = chat.complete(
        &step.endpoint,
        &request,
        Duration::from_secs(step.timeout_seconds.into()),
    )?;
    if step.json_schema.is_some() {
        ensure_json(&reply)?;
    }
    Ok(reply)
}

fn ensure_json(reply: &str) -> Result<(), PipelineError> {
    serde_json::from_str::<IgnoredAny>(reply)
        .map(drop)
        .map_err(|source| PipelineError::NonJsonCompletion {
            reply: reply.to_owned(),
            source,
        })
}

fn preview_data_url(image: &RgbaImage, max_edge: NonZeroU32) -> Result<String, PipelineError> {
    let source = Dimensions::of(image);
    let target = FitBounds::within_square(max_edge).target(source);
    let flattened = if target == source {
        flatten_onto(image, PREVIEW_BACKGROUND)
    } else {
        flatten_onto(
            &resized(image, target, FilterType::Lanczos3)?,
            PREVIEW_BACKGROUND,
        )
    };
    let mut url = String::from(DATA_URL_PREFIX);
    STANDARD.encode_string(encode_jpeg(&flattened, PREVIEW_JPEG_QUALITY)?, &mut url);
    Ok(url)
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::testing::FakeChat;

    #[test]
    fn transcribe_sends_downscaled_flattened_jpeg_with_prompt() {
        let chat = FakeChat::replying("a caption");
        let step: TranscribeStep = serde_json::from_str(
            r#"{"prompt":"what is it","system_prompt":"be brief","max_image_edge":16}"#,
        )
        .expect("valid step");
        let image = RgbaImage::from_pixel(64, 32, Rgba([0, 0, 0, 0]));

        let text = transcribe(&image, &step, &chat).expect("transcription");

        assert_eq!(text, "a caption");
        let requests = chat.requests();
        let (endpoint, json) = &requests[0];
        assert_eq!(endpoint, "http://localhost:8000/v1");
        assert_eq!(json["model"], "google/gemma-4-26b-a4b-qat");
        assert!(json.get("response_format").is_none());
        assert_eq!(json["messages"][0]["role"], "system");
        assert_eq!(json["messages"][1]["content"][0]["text"], "what is it");
        let url = json["messages"][1]["content"][1]["image_url"]["url"]
            .as_str()
            .expect("url string");
        let jpeg = STANDARD
            .decode(url.trim_start_matches(DATA_URL_PREFIX))
            .expect("base64 payload");
        let preview = image::load_from_memory(&jpeg)
            .expect("jpeg payload")
            .into_rgb8();
        assert_eq!(preview.dimensions(), (16, 8));
        assert!(
            preview
                .get_pixel(8, 4)
                .0
                .iter()
                .all(|&channel| channel > 250)
        );
    }

    #[test]
    fn defaults_target_local_lm_studio_without_reasoning() {
        let step: TranscribeStep = serde_json::from_str("{}").expect("valid");

        assert_eq!(step, TranscribeStep::default());
        assert_eq!(step.endpoint, "http://localhost:8000/v1");
        assert_eq!(step.reasoning_effort, ReasoningEffort::Disabled);
        assert_eq!(step.output_suffix(), "");
        assert_eq!(step.output_extension(), "txt");
        assert!(serde_json::from_str::<TranscribeStep>(r#"{"unknown":1}"#).is_err());
    }

    #[test]
    fn a_timeout_beyond_the_clock_range_is_rejected() {
        let document = format!(r#"{{"timeout_seconds":{}}}"#, u64::MAX);

        assert!(serde_json::from_str::<TranscribeStep>(&document).is_err());
    }

    fn structured_step() -> TranscribeStep {
        serde_json::from_str(
            r#"{"json_schema":{"type":"object","properties":{"text":{"type":"string"}}}}"#,
        )
        .expect("valid step")
    }

    #[test]
    fn json_schema_requests_strict_structured_output() {
        let chat = FakeChat::replying(r#"{"text":"Thunder Sword"}"#);
        let step = structured_step();
        let image = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));

        let reply = transcribe(&image, &step, &chat).expect("transcription");

        assert_eq!(reply, r#"{"text":"Thunder Sword"}"#);
        let requests = chat.requests();
        let format = &requests[0].1["response_format"];
        assert_eq!(format["type"], "json_schema");
        assert_eq!(format["json_schema"]["name"], SCHEMA_NAME);
        assert_eq!(format["json_schema"]["strict"], true);
        assert_eq!(
            format["json_schema"]["schema"]["properties"]["text"]["type"],
            "string"
        );
    }

    #[test]
    fn json_schema_switches_output_to_json_file() {
        let step = structured_step();

        let extension = step.output_extension();

        assert_eq!(extension, "json");
    }

    #[test]
    fn json_schema_rejects_replies_that_are_not_json() {
        let chat = FakeChat::replying("Thunder Sword");
        let image = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));

        let error = transcribe(&image, &structured_step(), &chat).expect_err("not json");

        assert!(matches!(
            error,
            PipelineError::NonJsonCompletion { reply, .. } if reply == "Thunder Sword"
        ));
    }

    #[test]
    fn json_schema_must_be_an_object() {
        assert!(serde_json::from_str::<TranscribeStep>(r#"{"json_schema":true}"#).is_err());
        assert!(serde_json::from_str::<TranscribeStep>(r#"{"json_schema":"{}"}"#).is_err());
    }
}
