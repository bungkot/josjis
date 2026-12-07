//! OpenAI-compatible provider (used for NVIDIA's `integrate.api.nvidia.com`).
//!
//! This module owns the *wire format*: the canonical domain model in
//! [`crate::domain`] is converted to the OpenAI shape here, and SSE chunks are
//! converted back into [`StreamEvent`]s.

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use super::sse::SseDecoder;
use super::{ChatRequest, Provider, ProviderError, ProviderStream, StreamEvent};
use crate::domain::conversation::Conversation;
use crate::domain::message::{ContentBlock, Role};

const CHAT_COMPLETIONS_PATH: &str = "/chat/completions";

pub struct OpenAiProvider {
    client: reqwest::Client,
    url: String,
    api_key: String,
}

impl OpenAiProvider {
    pub fn new(base_url: impl AsRef<str>, api_key: impl Into<String>) -> Self {
        Self {
            client: reqwest::Client::new(),
            url: completions_url(base_url.as_ref()),
            api_key: api_key.into(),
        }
    }
}

/// Accepts either `https://host/v1` or a full `.../chat/completions` URL.
fn completions_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with(CHAT_COMPLETIONS_PATH) {
        base.to_owned()
    } else {
        format!("{base}{CHAT_COMPLETIONS_PATH}")
    }
}

#[async_trait]
impl Provider for OpenAiProvider {
    async fn stream(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError> {
        let body = WireRequest {
            model: &request.model,
            messages: to_wire_messages(&request.conversation),
            stream: true,
            temperature: request.temperature,
            max_tokens: request.max_tokens,
        };

        let response = self
            .client
            .post(&self.url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(ProviderError::Http { status, body });
        }

        let stream: ProviderStream = Box::pin(async_stream::try_stream! {
            let mut bytes = response.bytes_stream();
            let mut decoder = SseDecoder::new();

            while let Some(chunk) = bytes.next().await {
                let chunk = chunk?;
                for event in decoder.feed(&chunk) {
                    if event.data.trim() == "[DONE]" {
                        return;
                    }
                    if event.data.is_empty() {
                        continue;
                    }
                    for parsed in parse_chunk(&event.data)? {
                        yield parsed;
                    }
                }
            }

            for event in decoder.finish() {
                if event.data.trim() == "[DONE]" {
                    return;
                }
                if event.data.is_empty() {
                    continue;
                }
                for parsed in parse_chunk(&event.data)? {
                    yield parsed;
                }
            }
        });

        Ok(stream)
    }
}

// ---------------------------------------------------------------------------
// Request wire format
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    messages: Vec<WireMessage>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
}

#[derive(Debug, Serialize)]
struct WireMessage {
    role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<WireToolCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct WireToolCall {
    id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunction,
}

#[derive(Debug, Serialize)]
struct WireFunction {
    name: String,
    /// OpenAI expects the arguments as a JSON *string*, not a JSON object.
    arguments: String,
}

fn to_wire_messages(conversation: &Conversation) -> Vec<WireMessage> {
    let mut wire = Vec::new();

    for message in conversation.messages() {
        match message.role() {
            Role::System => {
                let text = message.text();
                if !text.is_empty() {
                    wire.push(text_message("system", text));
                }
            }
            Role::User => {
                // A canonical user message may mix text and tool results. The
                // OpenAI shape needs them as separate messages, so flush the
                // pending text before each tool result.
                let mut text_parts: Vec<&str> = Vec::new();
                for block in message.content() {
                    match block {
                        ContentBlock::Text { text } => text_parts.push(text),
                        ContentBlock::ToolResult {
                            tool_use_id,
                            content,
                            ..
                        } => {
                            let pending = text_parts.join("\n");
                            if !pending.is_empty() {
                                wire.push(text_message("user", pending));
                                text_parts.clear();
                            }
                            wire.push(WireMessage {
                                role: "tool",
                                content: Some(content.clone()),
                                tool_calls: Vec::new(),
                                tool_call_id: Some(tool_use_id.to_string()),
                            });
                        }
                        // Invalid in a user message; ignore rather than emit a
                        // malformed request.
                        ContentBlock::ToolUse(_) => {}
                    }
                }

                let text = text_parts.join("\n");
                if !text.is_empty() {
                    wire.push(text_message("user", text));
                }
            }
            Role::Assistant => {
                let text = message.text();
                let tool_calls: Vec<WireToolCall> = message
                    .content()
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::ToolUse(call) => Some(WireToolCall {
                            id: call.id.to_string(),
                            kind: "function",
                            function: WireFunction {
                                name: call.name.clone(),
                                arguments: call.input.to_string(),
                            },
                        }),
                        _ => None,
                    })
                    .collect();

                if text.is_empty() && tool_calls.is_empty() {
                    continue;
                }

                wire.push(WireMessage {
                    role: "assistant",
                    content: if text.is_empty() { None } else { Some(text) },
                    tool_calls,
                    tool_call_id: None,
                });
            }
        }
    }

    wire
}

fn text_message(role: &'static str, content: String) -> WireMessage {
    WireMessage {
        role,
        content: Some(content),
        tool_calls: Vec::new(),
        tool_call_id: None,
    }
}

// ---------------------------------------------------------------------------
// Streaming response wire format
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct WireChunk {
    #[serde(default)]
    choices: Vec<WireChoice>,
    #[serde(default)]
    error: Option<WireError>,
}

#[derive(Debug, Deserialize)]
struct WireError {
    message: String,
}

#[derive(Debug, Deserialize)]
struct WireChoice {
    #[serde(default)]
    delta: WireDelta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WireDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<WireToolCallDelta>,
}

#[derive(Debug, Deserialize)]
struct WireToolCallDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<WireFunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct WireFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

fn parse_chunk(data: &str) -> Result<Vec<StreamEvent>, ProviderError> {
    let chunk: WireChunk = serde_json::from_str(data)
        .map_err(|error| ProviderError::InvalidEvent(format!("{error}: {data}")))?;

    if let Some(error) = chunk.error {
        return Err(ProviderError::Api(error.message));
    }

    let mut events = Vec::new();
    for choice in chunk.choices {
        if let Some(text) = choice.delta.content.filter(|text| !text.is_empty()) {
            events.push(StreamEvent::TextDelta(text));
        }

        for tool_call in choice.delta.tool_calls {
            let (name, arguments_delta) = match tool_call.function {
                Some(function) => (function.name, function.arguments.unwrap_or_default()),
                None => (None, String::new()),
            };
            events.push(StreamEvent::ToolCallDelta {
                index: tool_call.index,
                id: tool_call.id,
                name,
                arguments_delta,
            });
        }

        if let Some(reason) = choice.finish_reason {
            events.push(StreamEvent::Finished { reason });
        }
    }

    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::message::{Message, ToolCall};
    use futures_util::StreamExt;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn builds_the_completions_url_from_a_base_or_full_url() {
        assert_eq!(
            completions_url("https://integrate.api.nvidia.com/v1"),
            "https://integrate.api.nvidia.com/v1/chat/completions"
        );
        assert_eq!(
            completions_url("https://integrate.api.nvidia.com/v1/"),
            "https://integrate.api.nvidia.com/v1/chat/completions"
        );
        assert_eq!(
            completions_url("https://integrate.api.nvidia.com/v1/chat/completions"),
            "https://integrate.api.nvidia.com/v1/chat/completions"
        );
    }

    #[test]
    fn converts_system_and_user_text() {
        let conversation =
            Conversation::from(vec![Message::system("be nice"), Message::user("halo")]);

        assert_eq!(
            serde_json::to_value(to_wire_messages(&conversation)).unwrap(),
            json!([
                { "role": "system", "content": "be nice" },
                { "role": "user", "content": "halo" }
            ])
        );
    }

    #[test]
    fn converts_assistant_tool_use_and_tool_result() {
        let conversation = Conversation::from(vec![
            Message::assistant(vec![
                ContentBlock::text("checking"),
                ContentBlock::tool_use(ToolCall::new(
                    "call_1",
                    "read_file",
                    json!({ "path": "src/main.rs" }),
                )),
            ]),
            Message::tool_result("call_1", "file content"),
        ]);

        assert_eq!(
            serde_json::to_value(to_wire_messages(&conversation)).unwrap(),
            json!([
                {
                    "role": "assistant",
                    "content": "checking",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {
                            "name": "read_file",
                            "arguments": "{\"path\":\"src/main.rs\"}"
                        }
                    }]
                },
                {
                    "role": "tool",
                    "content": "file content",
                    "tool_call_id": "call_1"
                }
            ])
        );
    }

    #[test]
    fn assistant_with_only_tool_calls_has_no_content() {
        let conversation =
            Conversation::from(vec![Message::assistant(vec![ContentBlock::tool_use(
                ToolCall::new("call_1", "noop", json!({})),
            )])]);

        assert_eq!(
            serde_json::to_value(to_wire_messages(&conversation)).unwrap(),
            json!([{
                "role": "assistant",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "noop", "arguments": "{}" }
                }]
            }])
        );
    }

    #[test]
    fn parses_a_text_delta() {
        let data = r#"{"choices":[{"delta":{"content":"halo"},"finish_reason":null}]}"#;

        assert_eq!(
            parse_chunk(data).unwrap(),
            vec![StreamEvent::TextDelta("halo".to_owned())]
        );
    }

    #[test]
    fn parses_a_tool_call_delta() {
        let data = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read_file","arguments":"{\"pa"}}]},"finish_reason":null}]}"#;

        assert_eq!(
            parse_chunk(data).unwrap(),
            vec![StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("call_1".to_owned()),
                name: Some("read_file".to_owned()),
                arguments_delta: "{\"pa".to_owned(),
            }]
        );
    }

    #[test]
    fn parses_a_finish_reason() {
        let data = r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#;

        assert_eq!(
            parse_chunk(data).unwrap(),
            vec![StreamEvent::Finished {
                reason: "stop".to_owned()
            }]
        );
    }

    #[test]
    fn reports_an_in_stream_api_error() {
        let data = r#"{"error":{"message":"model overloaded"}}"#;

        let error = parse_chunk(data).unwrap_err();
        assert!(matches!(error, ProviderError::Api(message) if message == "model overloaded"));
    }

    #[test]
    fn rejects_invalid_json() {
        let error = parse_chunk("not json").unwrap_err();
        assert!(matches!(error, ProviderError::InvalidEvent(_)));
    }

    /// End-to-end test of the HTTP + SSE pipeline against a tiny local server,
    /// without any additional mocking dependency.
    #[tokio::test]
    async fn streams_sse_over_http() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();

        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();

            let mut request = [0_u8; 4096];
            let _ = socket.read(&mut request).await.unwrap();

            let body = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"ha\"},\"finish_reason\":null}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n",
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        });

        let provider = OpenAiProvider::new(format!("http://{address}"), "test-key");
        let request = ChatRequest::new(
            "test-model",
            Conversation::from(vec![Message::user("halo")]),
        );

        let mut stream = provider.stream(request).await.unwrap();

        let mut text = String::new();
        let mut finish_reason = None;
        while let Some(event) = stream.next().await {
            match event.unwrap() {
                StreamEvent::TextDelta(delta) => text.push_str(&delta),
                StreamEvent::Finished { reason } => finish_reason = Some(reason),
                StreamEvent::ToolCallDelta { .. } => {}
            }
        }

        assert_eq!(text, "halo");
        assert_eq!(finish_reason.as_deref(), Some("stop"));
    }
}
