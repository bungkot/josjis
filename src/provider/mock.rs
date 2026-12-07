use async_trait::async_trait;
use futures_util::stream;

use super::{ChatRequest, Provider, ProviderError, ProviderStream, StreamEvent};
use crate::domain::message::{Message, Role};

#[derive(Debug, Default, Clone, Copy)]
pub struct MockProvider;

impl MockProvider {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Provider for MockProvider {
    async fn stream(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError> {
        let prompt = request
            .conversation
            .messages()
            .iter()
            .rev()
            .find(|message| message.role() == Role::User)
            .map(Message::text)
            .unwrap_or_default();

        let events = vec![
            Ok(StreamEvent::TextDelta(format!(
                "(mock) kamu mengirim: {prompt}"
            ))),
            Ok(StreamEvent::Finished {
                reason: "stop".to_owned(),
            }),
        ];

        Ok(Box::pin(stream::iter(events)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::conversation::Conversation;
    use futures_util::StreamExt;

    #[tokio::test]
    async fn echoes_the_last_user_message() {
        let provider = MockProvider::new();
        let request = ChatRequest::new("mock", Conversation::from(vec![Message::user("halo")]));

        let mut events = provider.stream(request).await.unwrap();

        let mut text = String::new();
        let mut finished = false;
        while let Some(event) = events.next().await {
            match event.unwrap() {
                StreamEvent::TextDelta(delta) => text.push_str(&delta),
                StreamEvent::Finished { .. } => finished = true,
                StreamEvent::ReasoningDelta(_)
                | StreamEvent::Refusal(_)
                | StreamEvent::ToolCallDelta { .. }
                | StreamEvent::Usage { .. } => {}
            }
        }

        assert_eq!(text, "(mock) kamu mengirim: halo");
        assert!(finished);
    }
}
