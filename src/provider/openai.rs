use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::header::{ACCEPT, CONTENT_TYPE, RETRY_AFTER};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use url::Url;

use super::sse::SseDecoder;
use super::{ChatRequest, Provider, ProviderError, ProviderStream, StreamEvent};
use crate::domain::conversation::Conversation;
use crate::domain::message::{ContentBlock, Role};

const CHAT_COMPLETIONS_PATH: &str = "/chat/completions";
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_MAX_RETRIES: u32 = 3;
const DEFAULT_RETRY_BASE_DELAY: Duration = Duration::from_millis(200);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(10);
const DEFAULT_MAX_ERROR_BODY_BYTES: usize = 8 * 1024;
const DEFAULT_MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct ProviderOptions {
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub max_retries: u32,
    pub retry_base_delay: Duration,
    pub max_error_body_bytes: usize,
    pub max_stream_bytes: usize,
}

impl Default for ProviderOptions {
    fn default() -> Self {
        Self {
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            read_timeout: DEFAULT_READ_TIMEOUT,
            max_retries: DEFAULT_MAX_RETRIES,
            retry_base_delay: DEFAULT_RETRY_BASE_DELAY,
            max_error_body_bytes: DEFAULT_MAX_ERROR_BODY_BYTES,
            max_stream_bytes: DEFAULT_MAX_STREAM_BYTES,
        }
    }
}

impl ProviderOptions {
    #[must_use]
    pub fn with_timeouts(mut self, connect_timeout: Duration, read_timeout: Duration) -> Self {
        self.connect_timeout = connect_timeout;
        self.read_timeout = read_timeout;
        self
    }

    #[must_use]
    pub fn with_max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    #[must_use]
    pub fn with_retry_base_delay(mut self, retry_base_delay: Duration) -> Self {
        self.retry_base_delay = retry_base_delay;
        self
    }

    #[must_use]
    pub fn with_max_error_body_bytes(mut self, max_error_body_bytes: usize) -> Self {
        self.max_error_body_bytes = max_error_body_bytes;
        self
    }

    #[must_use]
    pub fn with_max_stream_bytes(mut self, max_stream_bytes: usize) -> Self {
        self.max_stream_bytes = max_stream_bytes;
        self
    }
}

pub struct OpenAiProvider {
    client: reqwest::Client,
    url: Url,
    api_key: SecretString,
    options: ProviderOptions,
}

impl fmt::Debug for OpenAiProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiProvider")
            .field("url", &self.url)
            .field("api_key", &"[REDACTED]")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl OpenAiProvider {
    pub fn new(base_url: impl AsRef<str>, api_key: SecretString) -> Result<Self, ProviderError> {
        Self::with_options(base_url, api_key, ProviderOptions::default())
    }

    pub fn with_options(
        base_url: impl AsRef<str>,
        api_key: SecretString,
        options: ProviderOptions,
    ) -> Result<Self, ProviderError> {
        let base_url = crate::config::Config::parse_base_url(base_url.as_ref())
            .map_err(|error| ProviderError::InvalidUrl(error.to_string()))?;
        let url = completions_url(&base_url)?;
        let client = reqwest::Client::builder()
            .user_agent(concat!("josjis/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(options.connect_timeout)
            .read_timeout(options.read_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(ProviderError::ClientBuild)?;

        Ok(Self {
            client,
            url,
            api_key,
            options,
        })
    }

    async fn send_with_retry(
        &self,
        body: &WireRequest<'_>,
    ) -> Result<reqwest::Response, ProviderError> {
        let mut attempt = 0;

        loop {
            let result = self
                .client
                .post(self.url.clone())
                .bearer_auth(self.api_key.expose_secret())
                .header(ACCEPT, "text/event-stream")
                .json(body)
                .send()
                .await;

            match result {
                Ok(response) if response.status().is_success() => return Ok(response),
                Ok(response) => {
                    let status = response.status();
                    let retry_after = parse_retry_after(&response);
                    let body = read_error_body(response, self.options.max_error_body_bytes).await;
                    let error = ProviderError::Http { status, body };

                    if attempt >= self.options.max_retries || !error.is_retryable() {
                        return Err(error);
                    }

                    let delay = retry_after.unwrap_or_else(|| self.backoff(attempt));
                    tracing::warn!(
                        attempt = attempt + 1,
                        max_retries = self.options.max_retries,
                        status = %status,
                        delay_ms = delay.as_millis(),
                        "retrying provider request"
                    );
                    tokio::time::sleep(delay).await;
                }
                Err(error) => {
                    let retryable = error.is_timeout() || error.is_connect();
                    let error = ProviderError::Request(error);

                    if !retryable || attempt >= self.options.max_retries {
                        return Err(error);
                    }

                    let delay = self.backoff(attempt);
                    tracing::warn!(
                        attempt = attempt + 1,
                        max_retries = self.options.max_retries,
                        delay_ms = delay.as_millis(),
                        "retrying provider request after network error"
                    );
                    tokio::time::sleep(delay).await;
                }
            }

            attempt += 1;
        }
    }

    fn backoff(&self, attempt: u32) -> Duration {
        let factor = 1_u32.checked_shl(attempt.min(5)).unwrap_or(32);
        let delay = self
            .options
            .retry_base_delay
            .saturating_mul(factor)
            .min(MAX_RETRY_DELAY);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos())
            .unwrap_or(0);
        let jitter = 0.5 + f64::from(nanos % 1000) / 2000.0;
        delay.mul_f64(jitter)
    }
}

fn completions_url(base_url: &Url) -> Result<Url, ProviderError> {
    let mut url = base_url.clone();
    url.set_fragment(None);

    let path = url.path().trim_end_matches('/').to_owned();
    if path.ends_with(CHAT_COMPLETIONS_PATH) {
        url.set_path(&path);
        return Ok(url);
    }

    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| ProviderError::InvalidUrl("base URL cannot be a base".to_owned()))?;
        segments.pop_if_empty();
        segments.push("chat").push("completions");
    }

    Ok(url)
}

async fn read_error_body(response: reqwest::Response, limit: usize) -> String {
    let mut body = Vec::with_capacity(limit.min(8192));
    let mut stream = response.bytes_stream();

    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            break;
        };
        let remaining = limit.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if body.len() >= limit {
            break;
        }
    }

    String::from_utf8_lossy(&body).into_owned()
}

fn parse_retry_after(response: &reqwest::Response) -> Option<Duration> {
    response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_retry_after_value)
}

fn parse_retry_after_value(value: &str) -> Option<Duration> {
    let value = value.trim();
    let delay = if let Ok(seconds) = value.parse::<u64>() {
        Duration::from_secs(seconds)
    } else {
        let date = httpdate::parse_http_date(value).ok()?;
        date.duration_since(SystemTime::now())
            .unwrap_or(Duration::ZERO)
    };
    Some(delay.min(MAX_RETRY_DELAY))
}

fn ensure_sse_content_type(response: &reqwest::Response) -> Result<(), ProviderError> {
    let Some(value) = response.headers().get(CONTENT_TYPE) else {
        tracing::debug!("provider response is missing content-type; assuming SSE");
        return Ok(());
    };

    let value = value
        .to_str()
        .map_err(|_| ProviderError::InvalidContentType("<non-UTF-8>".to_owned()))?;
    let media_type = value.split(';').next().unwrap_or_default().trim();

    if media_type.eq_ignore_ascii_case("text/event-stream") {
        Ok(())
    } else {
        Err(ProviderError::InvalidContentType(media_type.to_owned()))
    }
}

#[async_trait]
impl Provider for OpenAiProvider {
    async fn stream(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError> {
        let body = wire_request(&request)?;

        let response = self.send_with_retry(&body).await?;
        ensure_sse_content_type(&response)?;
        let max_stream_bytes = self.options.max_stream_bytes;

        let stream: ProviderStream = Box::pin(async_stream::try_stream! {
            let mut bytes = response.bytes_stream();
            let mut decoder = SseDecoder::new();
            let mut received = 0_usize;
            let mut saw_finished = false;

            while let Some(chunk) = bytes.next().await {
                let chunk = chunk?;
                received = received.saturating_add(chunk.len());
                if received > max_stream_bytes {
                    Err(ProviderError::StreamTooLarge {
                        limit: max_stream_bytes,
                    })?;
                }
                for event in decoder.feed(&chunk)? {
                    if event.data.trim() == "[DONE]" {
                        return;
                    }
                    if event.data.is_empty() {
                        continue;
                    }
                    for parsed in parse_chunk(&event.data)? {
                        if matches!(parsed, StreamEvent::Finished { .. }) {
                            saw_finished = true;
                        }
                        yield parsed;
                    }
                }
            }

            for event in decoder.finish()? {
                if event.data.trim() == "[DONE]" {
                    return;
                }
                if event.data.is_empty() {
                    continue;
                }
                for parsed in parse_chunk(&event.data)? {
                    if matches!(parsed, StreamEvent::Finished { .. }) {
                        saw_finished = true;
                    }
                    yield parsed;
                }
            }

            if !saw_finished {
                Err(ProviderError::Truncated)?;
            }
        });

        Ok(stream)
    }
}

#[derive(Debug, Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    messages: Vec<WireMessage>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_k: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    frequency_penalty: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    presence_penalty: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop: Option<&'a [String]>,
}

fn wire_request(request: &ChatRequest) -> Result<WireRequest<'_>, ProviderError> {
    Ok(WireRequest {
        model: &request.model,
        messages: to_wire_messages(&request.conversation)?,
        stream: true,
        temperature: request.temperature,
        max_tokens: request.max_tokens,
        top_p: request.top_p,
        top_k: request.top_k,
        frequency_penalty: request.frequency_penalty,
        presence_penalty: request.presence_penalty,
        seed: request.seed,
        stop: (!request.stop.is_empty()).then_some(request.stop.as_slice()),
    })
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

fn to_wire_messages(conversation: &Conversation) -> Result<Vec<WireMessage>, ProviderError> {
    let mut wire = Vec::new();

    for message in conversation.messages() {
        match message.role() {
            Role::System => {
                if message
                    .content()
                    .iter()
                    .any(|block| !matches!(block, ContentBlock::Text { .. }))
                {
                    return Err(ProviderError::InvalidConversation(
                        "system messages may contain only text".to_owned(),
                    ));
                }
                let text = message.text();
                if !text.is_empty() {
                    wire.push(text_message("system", text));
                }
            }
            Role::User => {
                // OpenAI requires tool results to immediately follow the
                // assistant message that requested them. Emit all tool
                // results first, then any user text.
                let mut text_parts: Vec<&str> = Vec::new();
                let mut tool_results = Vec::new();

                for block in message.content() {
                    match block {
                        ContentBlock::Text { text } => text_parts.push(text),
                        ContentBlock::ToolResult {
                            tool_use_id,
                            content,
                            ..
                        } => {
                            tool_results.push(WireMessage {
                                role: "tool",
                                content: Some(content.clone()),
                                tool_calls: Vec::new(),
                                tool_call_id: Some(tool_use_id.to_string()),
                            });
                        }
                        ContentBlock::ToolUse(_) => {
                            return Err(ProviderError::InvalidConversation(
                                "tool use blocks are not valid in user messages".to_owned(),
                            ));
                        }
                    }
                }

                wire.extend(tool_results);
                let text = text_parts.join("\n");
                if !text.is_empty() {
                    wire.push(text_message("user", text));
                }
            }
            Role::Assistant => {
                if message
                    .content()
                    .iter()
                    .any(|block| matches!(block, ContentBlock::ToolResult { .. }))
                {
                    return Err(ProviderError::InvalidConversation(
                        "tool result blocks are not valid in assistant messages".to_owned(),
                    ));
                }

                let text = message.text();
                let mut tool_calls = Vec::new();
                for block in message.content() {
                    if let ContentBlock::ToolUse(call) = block {
                        if !call.input.is_object() {
                            return Err(ProviderError::InvalidConversation(format!(
                                "tool call {} arguments must be a JSON object",
                                call.id
                            )));
                        }
                        tool_calls.push(WireToolCall {
                            id: call.id.to_string(),
                            kind: "function",
                            function: WireFunction {
                                name: call.name.clone(),
                                arguments: call.input.to_string(),
                            },
                        });
                    }
                }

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

    Ok(wire)
}

fn text_message(role: &'static str, content: String) -> WireMessage {
    WireMessage {
        role,
        content: Some(content),
        tool_calls: Vec::new(),
        tool_call_id: None,
    }
}

#[derive(Debug, Deserialize)]
struct WireChunk {
    #[serde(default)]
    choices: Option<Vec<WireChoice>>,
    #[serde(default)]
    error: Option<WireError>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Deserialize)]
struct WireError {
    #[serde(default)]
    message: String,
    #[serde(default)]
    code: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct WireUsage {
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct WireChoice {
    #[serde(default)]
    delta: Option<WireDelta>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct WireDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    refusal: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<WireToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct WireToolCallDelta {
    #[serde(default)]
    index: Option<usize>,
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
    let chunk: WireChunk =
        serde_json::from_str(data).map_err(|error| invalid_event(error, data))?;

    if let Some(error) = chunk.error {
        let code = error.code.map(|code| match code {
            serde_json::Value::String(code) => code,
            other => other.to_string(),
        });
        let message = match code {
            Some(code) => format!("{} ({code})", error.message),
            None => error.message,
        };
        return Err(ProviderError::Api { message });
    }

    let mut events = Vec::new();
    for choice in chunk.choices.unwrap_or_default() {
        if let Some(delta) = choice.delta {
            if let Some(text) = delta.content.filter(|text| !text.is_empty()) {
                events.push(StreamEvent::TextDelta(text));
            }
            if let Some(text) = delta.reasoning_content.filter(|text| !text.is_empty()) {
                events.push(StreamEvent::ReasoningDelta(text));
            }
            if let Some(text) = delta.refusal.filter(|text| !text.is_empty()) {
                events.push(StreamEvent::Refusal(text));
            }

            for tool_call in delta.tool_calls.unwrap_or_default() {
                let (name, arguments_delta) = match tool_call.function {
                    Some(function) => (function.name, function.arguments.unwrap_or_default()),
                    None => (None, String::new()),
                };
                events.push(StreamEvent::ToolCallDelta {
                    index: tool_call.index.unwrap_or(0),
                    id: tool_call.id,
                    name,
                    arguments_delta,
                });
            }
        }

        if let Some(reason) = choice.finish_reason {
            events.push(StreamEvent::Finished { reason });
        }
    }

    if let Some(usage) = chunk.usage {
        events.push(StreamEvent::Usage {
            prompt_tokens: usage.prompt_tokens.unwrap_or(0),
            completion_tokens: usage.completion_tokens.unwrap_or(0),
            total_tokens: usage.total_tokens.unwrap_or(0),
        });
    }

    Ok(events)
}

fn invalid_event(error: serde_json::Error, data: &str) -> ProviderError {
    let snippet: String = data.chars().take(512).collect();
    ProviderError::InvalidEvent(format!("{error}: {snippet}"))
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
        let cases = [
            (
                "https://integrate.api.nvidia.com/v1",
                "https://integrate.api.nvidia.com/v1/chat/completions",
            ),
            (
                "https://integrate.api.nvidia.com/v1/",
                "https://integrate.api.nvidia.com/v1/chat/completions",
            ),
            (
                "https://integrate.api.nvidia.com/v1/chat/completions",
                "https://integrate.api.nvidia.com/v1/chat/completions",
            ),
            (
                "https://integrate.api.nvidia.com/v1/chat/completions/",
                "https://integrate.api.nvidia.com/v1/chat/completions",
            ),
            (
                "https://example.com/v1?key=value",
                "https://example.com/v1/chat/completions?key=value",
            ),
            (
                "https://example.com",
                "https://example.com/chat/completions",
            ),
        ];

        for (input, expected) in cases {
            let url = Url::parse(input).unwrap();
            assert_eq!(completions_url(&url).unwrap().as_str(), expected);
        }
    }

    #[test]
    fn converts_system_and_user_text() {
        let conversation =
            Conversation::from(vec![Message::system("be nice"), Message::user("halo")]);

        assert_eq!(
            serde_json::to_value(to_wire_messages(&conversation).unwrap()).unwrap(),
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
            serde_json::to_value(to_wire_messages(&conversation).unwrap()).unwrap(),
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
    fn places_tool_results_before_user_text_in_mixed_messages() {
        let conversation = Conversation::from(vec![
            Message::assistant(vec![ContentBlock::tool_use(ToolCall::new(
                "call_1",
                "noop",
                json!({}),
            ))]),
            Message::new(
                Role::User,
                vec![
                    ContentBlock::text("context"),
                    ContentBlock::tool_result("call_1", "result"),
                    ContentBlock::text("after"),
                ],
            ),
        ]);

        assert_eq!(
            serde_json::to_value(to_wire_messages(&conversation).unwrap()).unwrap(),
            json!([
                {
                    "role": "assistant",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "noop", "arguments": "{}" }
                    }]
                },
                {
                    "role": "tool",
                    "content": "result",
                    "tool_call_id": "call_1"
                },
                { "role": "user", "content": "context\nafter" }
            ])
        );
    }

    #[test]
    fn rejects_tool_use_in_user_messages() {
        let conversation = Conversation::from(vec![Message::new(
            Role::User,
            vec![ContentBlock::tool_use(ToolCall::new(
                "call_1",
                "noop",
                json!({}),
            ))],
        )]);

        let error = to_wire_messages(&conversation).unwrap_err();
        assert!(matches!(error, ProviderError::InvalidConversation(_)));
    }

    #[test]
    fn rejects_non_object_tool_arguments() {
        let conversation =
            Conversation::from(vec![Message::assistant(vec![ContentBlock::tool_use(
                ToolCall::new("call_1", "noop", json!("not an object")),
            )])]);

        let error = to_wire_messages(&conversation).unwrap_err();
        assert!(matches!(error, ProviderError::InvalidConversation(_)));
    }

    #[test]
    fn assistant_with_only_tool_calls_has_no_content() {
        let conversation =
            Conversation::from(vec![Message::assistant(vec![ContentBlock::tool_use(
                ToolCall::new("call_1", "noop", json!({})),
            )])]);

        assert_eq!(
            serde_json::to_value(to_wire_messages(&conversation).unwrap()).unwrap(),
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
    fn serializes_generation_parameters() {
        let conversation = Conversation::from(vec![Message::user("halo")]);
        let request = ChatRequest::new("test-model", conversation)
            .with_temperature(0.5)
            .with_max_tokens(128)
            .with_top_p(0.75)
            .with_top_k(40)
            .with_frequency_penalty(0.5)
            .with_presence_penalty(-0.25)
            .with_seed(42)
            .with_stop(vec!["STOP".to_owned(), "\n\n".to_owned()]);

        assert_eq!(
            serde_json::to_value(wire_request(&request).unwrap()).unwrap(),
            json!({
                "model": "test-model",
                "messages": [{ "role": "user", "content": "halo" }],
                "stream": true,
                "temperature": 0.5,
                "max_tokens": 128,
                "top_p": 0.75,
                "top_k": 40,
                "frequency_penalty": 0.5,
                "presence_penalty": -0.25,
                "seed": 42,
                "stop": ["STOP", "\n\n"]
            })
        );
    }

    #[test]
    fn omits_unset_generation_parameters() {
        let request = ChatRequest::new(
            "test-model",
            Conversation::from(vec![Message::user("halo")]),
        );

        assert_eq!(
            serde_json::to_value(wire_request(&request).unwrap()).unwrap(),
            json!({
                "model": "test-model",
                "messages": [{ "role": "user", "content": "halo" }],
                "stream": true
            })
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
    fn parses_reasoning_and_refusal_deltas() {
        let data = r#"{"choices":[{"delta":{"reasoning_content":"think","refusal":"no"}}]}"#;

        assert_eq!(
            parse_chunk(data).unwrap(),
            vec![
                StreamEvent::ReasoningDelta("think".to_owned()),
                StreamEvent::Refusal("no".to_owned())
            ]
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
    fn parses_usage() {
        let data =
            r#"{"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":5,"total_tokens":8}}"#;

        assert_eq!(
            parse_chunk(data).unwrap(),
            vec![StreamEvent::Usage {
                prompt_tokens: 3,
                completion_tokens: 5,
                total_tokens: 8,
            }]
        );
    }

    #[test]
    fn tolerates_null_delta_and_tool_calls() {
        let data = r#"{"choices":[{"delta":null,"finish_reason":"stop"}]}"#;
        assert_eq!(
            parse_chunk(data).unwrap(),
            vec![StreamEvent::Finished {
                reason: "stop".to_owned()
            }]
        );

        let data = r#"{"choices":[{"delta":{"tool_calls":null}}]}"#;
        assert!(parse_chunk(data).unwrap().is_empty());
    }

    #[test]
    fn reports_an_in_stream_api_error() {
        let data = r#"{"error":{"message":"model overloaded","code":"overloaded"}}"#;

        let error = parse_chunk(data).unwrap_err();
        assert!(
            matches!(error, ProviderError::Api { message } if message == "model overloaded (overloaded)")
        );
    }

    #[test]
    fn rejects_invalid_json() {
        let error = parse_chunk("not json").unwrap_err();
        assert!(matches!(error, ProviderError::InvalidEvent(_)));
    }

    #[test]
    fn parses_numeric_error_codes() {
        let data = r#"{"error":{"message":"rate limited","code":429}}"#;

        let error = parse_chunk(data).unwrap_err();
        assert!(matches!(error, ProviderError::Api { message } if message == "rate limited (429)"));
    }

    #[test]
    fn tolerates_null_usage_fields() {
        let data = r#"{"choices":[],"usage":{"prompt_tokens":null,"completion_tokens":5,"total_tokens":null}}"#;

        assert_eq!(
            parse_chunk(data).unwrap(),
            vec![StreamEvent::Usage {
                prompt_tokens: 0,
                completion_tokens: 5,
                total_tokens: 0,
            }]
        );
    }

    #[test]
    fn parses_retry_after_seconds_and_http_dates() {
        assert_eq!(parse_retry_after_value("7"), Some(Duration::from_secs(7)));
        assert_eq!(parse_retry_after_value("9999"), Some(MAX_RETRY_DELAY));

        let future = SystemTime::now() + Duration::from_secs(30);
        let header = httpdate::fmt_http_date(future);
        let parsed = parse_retry_after_value(&header).unwrap();
        assert!(parsed > Duration::ZERO && parsed <= MAX_RETRY_DELAY);

        let past = httpdate::fmt_http_date(SystemTime::now() - Duration::from_secs(30));
        assert_eq!(parse_retry_after_value(&past), Some(Duration::ZERO));
        assert_eq!(parse_retry_after_value("not a date"), None);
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

        let provider = OpenAiProvider::new(
            format!("http://{address}"),
            SecretString::from("test-key".to_owned()),
        )
        .unwrap();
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
                StreamEvent::ReasoningDelta(_)
                | StreamEvent::Refusal(_)
                | StreamEvent::ToolCallDelta { .. }
                | StreamEvent::Usage { .. } => {}
            }
        }

        assert_eq!(text, "halo");
        assert_eq!(finish_reason.as_deref(), Some("stop"));
    }

    #[tokio::test]
    async fn reports_a_truncated_stream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();

        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let _ = socket.read(&mut request).await.unwrap();

            let body = "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        });

        let provider = OpenAiProvider::new(
            format!("http://{address}"),
            SecretString::from("test-key".to_owned()),
        )
        .unwrap();
        let request = ChatRequest::new(
            "test-model",
            Conversation::from(vec![Message::user("halo")]),
        );
        let mut stream = provider.stream(request).await.unwrap();

        let mut saw_text = false;
        let mut saw_truncated = false;
        while let Some(event) = stream.next().await {
            match event {
                Ok(StreamEvent::TextDelta(text)) => {
                    assert_eq!(text, "partial");
                    saw_text = true;
                }
                Ok(_) => {}
                Err(ProviderError::Truncated) => saw_truncated = true,
                Err(error) => panic!("unexpected error: {error}"),
            }
        }

        assert!(saw_text);
        assert!(saw_truncated);
    }

    #[tokio::test]
    async fn retries_a_429_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();

        tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 4096];
                let _ = socket.read(&mut request).await.unwrap();

                let (status, body) = if attempt == 0 {
                    (
                        "429 Too Many Requests",
                        "{\"error\":{\"message\":\"slow down\"}}".to_owned(),
                    )
                } else {
                    (
                        "200 OK",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n".to_owned(),
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: text/event-stream\r\nretry-after: 0\r\ncontent-length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                socket.shutdown().await.unwrap();
            }
        });

        let provider = OpenAiProvider::with_options(
            format!("http://{address}"),
            SecretString::from("test-key".to_owned()),
            ProviderOptions::default()
                .with_max_retries(1)
                .with_retry_base_delay(Duration::from_millis(1)),
        )
        .unwrap();
        let request = ChatRequest::new(
            "test-model",
            Conversation::from(vec![Message::user("halo")]),
        );
        let mut stream = provider.stream(request).await.unwrap();

        let mut text = String::new();
        while let Some(event) = stream.next().await {
            if let StreamEvent::TextDelta(delta) = event.unwrap() {
                text.push_str(&delta);
            }
        }

        assert_eq!(text, "ok");
    }

    fn http_response(status: &str, extra_headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\ncontent-type: text/event-stream\r\n{extra_headers}content-length: {}\r\n\r\n{body}",
            body.len(),
        )
    }

    /// Serve a fixed sequence of raw HTTP responses, one per connection.
    async fn serve(responses: Vec<String>) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();

        let handle = tokio::spawn(async move {
            for response in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 4096];
                let _ = socket.read(&mut request).await;
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        (address, handle)
    }

    fn provider_for(address: std::net::SocketAddr, options: ProviderOptions) -> OpenAiProvider {
        OpenAiProvider::with_options(
            format!("http://{address}"),
            SecretString::from("test-key".to_owned()),
            options,
        )
        .unwrap()
    }

    fn simple_request() -> ChatRequest {
        ChatRequest::new(
            "test-model",
            Conversation::from(vec![Message::user("halo")]),
        )
    }

    #[test]
    fn validates_base_urls_like_the_cli() {
        let key = || SecretString::from("test-key".to_owned());

        for url in [
            "http://example.com",
            "https://user:secret@example.com",
            "ftp://example.com",
        ] {
            let error = OpenAiProvider::new(url, key()).unwrap_err();
            assert!(
                matches!(error, ProviderError::InvalidUrl(_)),
                "{url} should be rejected, got {error}"
            );
        }

        assert!(OpenAiProvider::new("http://127.0.0.1:9", key()).is_ok());
    }

    #[tokio::test]
    async fn retries_a_500_response() {
        let (address, _) = serve(vec![
            http_response(
                "500 Internal Server Error",
                "",
                "{\"error\":{\"message\":\"boom\"}}",
            ),
            http_response(
                "200 OK",
                "",
                "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
            ),
        ])
        .await;

        let provider = provider_for(
            address,
            ProviderOptions::default()
                .with_max_retries(1)
                .with_retry_base_delay(Duration::from_millis(1)),
        );
        let mut stream = provider.stream(simple_request()).await.unwrap();

        let mut text = String::new();
        while let Some(event) = stream.next().await {
            if let StreamEvent::TextDelta(delta) = event.unwrap() {
                text.push_str(&delta);
            }
        }

        assert_eq!(text, "ok");
    }

    #[tokio::test]
    async fn does_not_retry_a_401_response() {
        let (address, _) = serve(vec![http_response(
            "401 Unauthorized",
            "",
            "{\"error\":{\"message\":\"no\"}}",
        )])
        .await;

        let provider = provider_for(
            address,
            ProviderOptions::default()
                .with_max_retries(3)
                .with_retry_base_delay(Duration::from_millis(1)),
        );
        let error = provider.stream(simple_request()).await.err().unwrap();

        assert!(matches!(
            error,
            ProviderError::Http { status, .. } if status == reqwest::StatusCode::UNAUTHORIZED
        ));
    }

    #[tokio::test]
    async fn stops_after_the_retry_budget_is_exhausted() {
        let failure = http_response(
            "503 Service Unavailable",
            "retry-after: 0\r\n",
            "{\"error\":{\"message\":\"unavailable\"}}",
        );
        let (address, server) = serve(vec![failure.clone(), failure.clone(), failure]).await;

        let provider = provider_for(
            address,
            ProviderOptions::default()
                .with_max_retries(2)
                .with_retry_base_delay(Duration::from_millis(1)),
        );
        let error = provider.stream(simple_request()).await.err().unwrap();

        assert!(matches!(
            error,
            ProviderError::Http { status, .. } if status == reqwest::StatusCode::SERVICE_UNAVAILABLE
        ));
        tokio::time::timeout(Duration::from_secs(1), server)
            .await
            .expect("server should receive exactly three attempts")
            .unwrap();
    }

    #[tokio::test]
    async fn caps_the_error_body_size() {
        let body = "x".repeat(100);
        let (address, _) = serve(vec![http_response("400 Bad Request", "", &body)]).await;

        let provider = provider_for(
            address,
            ProviderOptions::default()
                .with_max_retries(0)
                .with_max_error_body_bytes(16),
        );
        let error = provider.stream(simple_request()).await.err().unwrap();

        match error {
            ProviderError::Http { body, .. } => assert_eq!(body.len(), 16),
            other => panic!("unexpected error: {other}"),
        }
    }

    #[tokio::test]
    async fn rejects_a_non_sse_content_type() {
        let response =
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}"
                .to_owned();
        let (address, _) = serve(vec![response]).await;

        let provider = provider_for(address, ProviderOptions::default().with_max_retries(0));
        let error = provider.stream(simple_request()).await.err().unwrap();

        assert!(matches!(
            error,
            ProviderError::InvalidContentType(value) if value == "application/json"
        ));
    }

    #[tokio::test]
    async fn accepts_a_missing_content_type() {
        let body =
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n";
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        let (address, _) = serve(vec![response]).await;

        let provider = provider_for(address, ProviderOptions::default().with_max_retries(0));
        let mut stream = provider.stream(simple_request()).await.unwrap();

        let mut text = String::new();
        while let Some(event) = stream.next().await {
            if let StreamEvent::TextDelta(delta) = event.unwrap() {
                text.push_str(&delta);
            }
        }

        assert_eq!(text, "ok");
    }

    #[tokio::test]
    async fn caps_the_total_stream_size() {
        let body = format!(
            "{}{}",
            "data: {\"choices\":[{\"delta\":{\"content\":\"spam\"}}]}\n\n".repeat(8),
            "data: [DONE]\n\n"
        );
        let (address, _) = serve(vec![http_response("200 OK", "", &body)]).await;

        let provider = provider_for(
            address,
            ProviderOptions::default()
                .with_max_retries(0)
                .with_max_stream_bytes(32),
        );
        let mut stream = provider.stream(simple_request()).await.unwrap();

        let mut saw_limit = false;
        while let Some(event) = stream.next().await {
            match event {
                Err(ProviderError::StreamTooLarge { limit: 32 }) => saw_limit = true,
                Err(error) => panic!("unexpected error: {error}"),
                Ok(_) => {}
            }
        }

        assert!(saw_limit);
    }
}
