use std::borrow::Cow;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ureq::Agent;

use crate::error::PipelineError;
use crate::http::http_agent;

const TRUNCATED_FINISH_REASON: &str = "length";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    #[default]
    #[serde(rename = "none")]
    Disabled,
    Minimal,
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChatRequest<'a> {
    pub model: &'a str,
    pub messages: Vec<ChatMessage<'a>>,
    pub max_tokens: u32,
    pub temperature: f32,
    pub reasoning_effort: ReasoningEffort,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_format: Option<ResponseFormat<'a>>,
    pub stream: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponseFormat<'a> {
    JsonSchema { json_schema: NamedSchema<'a> },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NamedSchema<'a> {
    pub name: &'a str,
    pub strict: bool,
    pub schema: &'a Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChatMessage<'a> {
    pub role: &'static str,
    pub content: Vec<ContentPart<'a>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart<'a> {
    Text { text: &'a str },
    ImageUrl { image_url: ImageUrl<'a> },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImageUrl<'a> {
    pub url: &'a str,
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ResponseMessage,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResponseMessage {
    content: Option<String>,
}

pub trait ChatClient {
    fn complete(
        &self,
        endpoint: &str,
        request: &ChatRequest<'_>,
        timeout: Duration,
    ) -> Result<String, PipelineError>;
}

pub struct HttpChatClient {
    agent: Agent,
}

impl HttpChatClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            agent: http_agent(),
        }
    }
}

impl Default for HttpChatClient {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatClient for HttpChatClient {
    fn complete(
        &self,
        endpoint: &str,
        request: &ChatRequest<'_>,
        timeout: Duration,
    ) -> Result<String, PipelineError> {
        let url = format!("{}/chat/completions", endpoint.trim_end_matches('/'));
        let public_url = without_credentials(&url);
        let http_error = |source| PipelineError::Http {
            url: public_url.clone().into_owned(),
            source: Box::new(match source {
                ureq::Error::BadUri(reason) => {
                    ureq::Error::BadUri(reason.replace(&url, &public_url))
                }
                source => source,
            }),
        };
        let mut response = self
            .agent
            .post(&url)
            .config()
            .timeout_global(Some(timeout))
            .build()
            .send_json(request)
            .map_err(http_error)?;
        let status = response.status();
        let body = response.body_mut().read_to_string().map_err(http_error)?;
        if !status.is_success() {
            return Err(PipelineError::HttpStatus {
                url: public_url.into_owned(),
                status: status.as_u16(),
                body,
            });
        }
        completion_text(&public_url, &body)
    }
}

fn without_credentials(url: &str) -> Cow<'_, str> {
    let start = url.find("://").map_or(0, |scheme| scheme + 3);
    let end = url[start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |length| start + length);
    match url[start..end].rfind('@') {
        Some(separator) => Cow::Owned(format!(
            "{}{}",
            &url[..start],
            &url[start + separator + 1..]
        )),
        None => Cow::Borrowed(url),
    }
}

fn completion_text(url: &str, body: &str) -> Result<String, PipelineError> {
    let response: ChatResponse =
        serde_json::from_str(body).map_err(|source| PipelineError::InvalidResponse {
            url: url.to_owned(),
            source,
        })?;
    let Some(ChatChoice {
        message,
        finish_reason,
    }) = response.choices.into_iter().next()
    else {
        return Err(PipelineError::EmptyCompletion {
            finish_reason: String::from("no choices"),
        });
    };
    let content = message
        .content
        .map(|content| content.trim().to_owned())
        .filter(|content| !content.is_empty());
    match (content, finish_reason.as_deref()) {
        (Some(reply), Some(TRUNCATED_FINISH_REASON)) => {
            Err(PipelineError::TruncatedCompletion { reply })
        }
        (Some(reply), _) => Ok(reply),
        (None, _) => Err(PipelineError::EmptyCompletion {
            finish_reason: finish_reason.unwrap_or_else(|| String::from("unspecified")),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_urls_omit_credentials() {
        assert_eq!(
            without_credentials("http://user:p@ss@host:8000/v1/chat"),
            "http://host:8000/v1/chat"
        );
        assert_eq!(
            without_credentials("http://host/v1?mail=a@b"),
            "http://host/v1?mail=a@b"
        );
    }

    #[test]
    fn failed_requests_do_not_reveal_endpoint_credentials() {
        let request = ChatRequest {
            model: "m",
            messages: Vec::new(),
            max_tokens: 1,
            temperature: 0.0,
            reasoning_effort: ReasoningEffort::Disabled,
            response_format: None,
            stream: false,
        };

        for endpoint in ["http://user:hunter2@127.0.0.1:1/v1", "user:hunter2@host"] {
            let error = HttpChatClient::new()
                .complete(endpoint, &request, Duration::from_secs(2))
                .expect_err("unreachable endpoint");

            let debug = format!("{error:?}");
            let display = format!("{:#}", anyhow::Error::from(error));

            assert!(!debug.contains("hunter2") && !display.contains("hunter2"));
        }
    }

    #[test]
    fn request_serializes_to_openai_vision_format() {
        let request = ChatRequest {
            model: "vision-model",
            messages: vec![ChatMessage {
                role: "user",
                content: vec![
                    ContentPart::Text { text: "describe" },
                    ContentPart::ImageUrl {
                        image_url: ImageUrl {
                            url: "data:image/png;base64,AAAA",
                        },
                    },
                ],
            }],
            max_tokens: 64,
            temperature: 0.5,
            reasoning_effort: ReasoningEffort::Disabled,
            response_format: None,
            stream: false,
        };

        let json = serde_json::to_value(&request).expect("serializes");

        assert_eq!(json["reasoning_effort"], "none");
        assert!(json.get("response_format").is_none());
        assert_eq!(json["messages"][0]["content"][0]["type"], "text");
        assert_eq!(json["messages"][0]["content"][1]["type"], "image_url");
        assert_eq!(
            json["messages"][0]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AAAA"
        );
    }

    #[test]
    fn json_schema_format_serializes_to_openai_structured_output() {
        let schema = serde_json::json!({"type": "object"});
        let format = ResponseFormat::JsonSchema {
            json_schema: NamedSchema {
                name: "caption",
                strict: true,
                schema: schema.as_object().expect("object schema"),
            },
        };

        let json = serde_json::to_value(&format).expect("serializes");

        assert_eq!(
            json,
            serde_json::json!({
                "type": "json_schema",
                "json_schema": {"name": "caption", "strict": true, "schema": {"type": "object"}}
            })
        );
    }

    #[test]
    fn completion_text_extracts_trimmed_content() {
        let body =
            r#"{"choices":[{"message":{"content":"  A tankard. \n"},"finish_reason":"stop"}]}"#;

        assert_eq!(completion_text("url", body).expect("content"), "A tankard.");
    }

    #[test]
    fn completion_text_rejects_replies_cut_off_by_the_token_limit() {
        let body =
            r#"{"choices":[{"message":{"content":"A tankard with a"},"finish_reason":"length"}]}"#;

        let error = completion_text("url", body).expect_err("truncated content");

        assert!(matches!(
            error,
            PipelineError::TruncatedCompletion { reply } if reply == "A tankard with a"
        ));
    }

    #[test]
    fn completion_text_reports_reasoning_exhaustion() {
        let body = r#"{"choices":[{"message":{"content":"","reasoning_content":"..."},"finish_reason":"length"}]}"#;

        let error = completion_text("url", body).expect_err("empty content");

        assert!(matches!(
            error,
            PipelineError::EmptyCompletion { finish_reason } if finish_reason == "length"
        ));
    }

    #[test]
    fn completion_text_rejects_malformed_json() {
        assert!(matches!(
            completion_text("url", "not json"),
            Err(PipelineError::InvalidResponse { .. })
        ));
        assert!(matches!(
            completion_text("url", r#"{"choices":[]}"#),
            Err(PipelineError::EmptyCompletion { .. })
        ));
    }

    #[test]
    fn reasoning_effort_parses_lowercase_names() {
        let effort: ReasoningEffort = serde_json::from_str(r#""medium""#).expect("valid");

        assert_eq!(effort, ReasoningEffort::Medium);
        assert_eq!(ReasoningEffort::default(), ReasoningEffort::Disabled);
    }
}
