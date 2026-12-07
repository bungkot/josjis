//! Provider abstraction and implementations.
//!
//! A provider turns a [`ChatRequest`] into a [`ProviderStream`]. The stream is
//! the only interface the agent loop needs: it hides whether events come from a
//! mock, an OpenAI-compatible HTTP API, or something else.

pub mod mock;
pub mod openai;
pub mod sse;

use std::pin::Pin;

use async_trait::async_trait;
use futures_util::Stream;

use crate::domain::conversation::Conversation;

/// Events emitted by a provider while streaming one model turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    /// A chunk of assistant text.
    TextDelta(String),
    /// A chunk of a tool call. Deltas sharing the same `index` belong together.
    ToolCallDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments_delta: String,
    },
    /// The provider reported why generation stopped.
    Finished { reason: String },
}

/// A boxed, `Send` stream of provider events.
///
/// Boxing is what keeps the trait object-safe (`Box<dyn Provider>`). The stream
/// is lazy, so HTTP backpressure propagates naturally.
pub type ProviderStream = Pin<Box<dyn Stream<Item = Result<StreamEvent, ProviderError>> + Send>>;

/// Request for one model turn.
#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub model: String,
    pub conversation: Conversation,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

impl ChatRequest {
    pub fn new(model: impl Into<String>, conversation: Conversation) -> Self {
        Self {
            model: model.into(),
            conversation,
            temperature: None,
            max_tokens: None,
        }
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("provider API error: {0}")]
    Api(String),
    #[error("HTTP {status}: {body}")]
    Http {
        status: reqwest::StatusCode,
        body: String,
    },
    #[error("network error: {0}")]
    Request(#[from] reqwest::Error),
    #[error("invalid provider event: {0}")]
    InvalidEvent(String),
}

/// Anything that can stream a completion for a conversation.
#[async_trait]
pub trait Provider: Send + Sync {
    async fn stream(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError>;
}
