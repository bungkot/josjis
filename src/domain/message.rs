use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolCallId(String);

impl ToolCallId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for ToolCallId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

impl From<&str> for ToolCallId {
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

impl fmt::Display for ToolCallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A request from the model to run a tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: ToolCallId,
    pub name: String,
    pub input: serde_json::Value,
}

impl ToolCall {
    pub fn new(
        id: impl Into<ToolCallId>,
        name: impl Into<String>,
        input: serde_json::Value,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            input,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    ToolUse(ToolCall),
    ToolResult {
        tool_use_id: ToolCallId,
        content: String,
        #[serde(default)]
        is_error: bool,
    },
}

impl ContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    pub fn tool_use(call: ToolCall) -> Self {
        Self::ToolUse(call)
    }

    pub fn tool_result(tool_use_id: impl Into<ToolCallId>, content: impl Into<String>) -> Self {
        Self::ToolResult {
            tool_use_id: tool_use_id.into(),
            content: content.into(),
            is_error: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    role: Role,
    content: Vec<ContentBlock>,
}

impl Message {
    pub fn new(role: Role, content: Vec<ContentBlock>) -> Self {
        Self { role, content }
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self::new(Role::System, vec![ContentBlock::text(text)])
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self::new(Role::User, vec![ContentBlock::text(text)])
    }

    pub fn assistant(content: Vec<ContentBlock>) -> Self {
        Self::new(Role::Assistant, content)
    }

    pub fn tool_result(tool_use_id: impl Into<ToolCallId>, content: impl Into<String>) -> Self {
        Self::new(
            Role::User,
            vec![ContentBlock::tool_result(tool_use_id, content)],
        )
    }

    pub fn tool_error(tool_use_id: impl Into<ToolCallId>, content: impl Into<String>) -> Self {
        Self::new(
            Role::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: tool_use_id.into(),
                content: content.into(),
                is_error: true,
            }],
        )
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn content(&self) -> &[ContentBlock] {
        &self.content
    }

    pub fn into_parts(self) -> (Role, Vec<ContentBlock>) {
        (self.role, self.content)
    }

    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl From<&str> for Message {
    fn from(text: &str) -> Self {
        Self::user(text)
    }
}

impl From<String> for Message {
    fn from(text: String) -> Self {
        Self::user(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn role_uses_snake_case() {
        assert_eq!(serde_json::to_value(Role::System).unwrap(), json!("system"));
        assert_eq!(serde_json::to_value(Role::User).unwrap(), json!("user"));
        assert_eq!(
            serde_json::to_value(Role::Assistant).unwrap(),
            json!("assistant")
        );
    }

    #[test]
    fn user_message_snapshot() {
        let message = Message::user("halo");

        assert_eq!(
            serde_json::to_value(&message).unwrap(),
            json!({
                "role": "user",
                "content": [{ "type": "text", "text": "halo" }]
            })
        );
    }

    #[test]
    fn message_roundtrips_through_json() {
        let message = Message::assistant(vec![
            ContentBlock::text("let me check"),
            ContentBlock::tool_use(ToolCall::new(
                "call_1",
                "read_file",
                json!({ "path": "src/main.rs" }),
            )),
        ]);

        let value = serde_json::to_value(&message).unwrap();
        let back: Message = serde_json::from_value(value).unwrap();

        assert_eq!(back, message);
        assert_eq!(back.role(), Role::Assistant);
        assert_eq!(back.text(), "let me check");
    }

    #[test]
    fn tool_result_snapshot_and_default_is_error() {
        let message = Message::tool_result("call_1", "file content");

        assert_eq!(
            serde_json::to_value(&message).unwrap(),
            json!({
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "call_1",
                    "content": "file content",
                    "is_error": false
                }]
            })
        );

        let back: Message = serde_json::from_value(json!({
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": "call_1",
                "content": "file content"
            }]
        }))
        .unwrap();

        assert_eq!(back, message);
    }

    #[test]
    fn tool_error_marks_block() {
        let message = Message::tool_error("call_1", "boom");

        assert_eq!(message.content().len(), 1);
        assert_eq!(
            message.content()[0],
            ContentBlock::ToolResult {
                tool_use_id: ToolCallId::new("call_1"),
                content: "boom".to_owned(),
                is_error: true,
            }
        );
    }

    #[test]
    fn text_joins_text_blocks_only() {
        let message = Message::assistant(vec![
            ContentBlock::text("first"),
            ContentBlock::tool_use(ToolCall::new("call_1", "noop", json!({}))),
            ContentBlock::text("second"),
        ]);

        assert_eq!(message.text(), "first\nsecond");
    }

    #[test]
    fn message_from_str_is_a_user_text_message() {
        assert_eq!(Message::from("halo"), Message::user("halo"));
        assert_eq!(Message::from(String::from("halo")), Message::user("halo"));
    }

    #[test]
    fn tool_call_id_displays_and_converts() {
        let id = ToolCallId::from("call_1");

        assert_eq!(id.as_str(), "call_1");
        assert_eq!(id.to_string(), "call_1");
    }
}
