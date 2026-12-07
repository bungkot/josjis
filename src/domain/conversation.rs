use serde::{Deserialize, Serialize};

use super::message::Message;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Conversation {
    messages: Vec<Message>,
}

impl Conversation {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, message: Message) {
        self.messages.push(message);
    }

    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn into_messages(self) -> Vec<Message> {
        self.messages
    }

    pub fn len(&self) -> usize {
        self.messages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    pub fn last(&self) -> Option<&Message> {
        self.messages.last()
    }
}

impl From<Vec<Message>> for Conversation {
    fn from(messages: Vec<Message>) -> Self {
        Self { messages }
    }
}

impl FromIterator<Message> for Conversation {
    fn from_iter<T: IntoIterator<Item = Message>>(iter: T) -> Self {
        Self {
            messages: iter.into_iter().collect(),
        }
    }
}

impl Extend<Message> for Conversation {
    fn extend<T: IntoIterator<Item = Message>>(&mut self, iter: T) {
        self.messages.extend(iter);
    }
}

impl IntoIterator for Conversation {
    type Item = Message;
    type IntoIter = std::vec::IntoIter<Message>;

    fn into_iter(self) -> Self::IntoIter {
        self.messages.into_iter()
    }
}

impl<'a> IntoIterator for &'a Conversation {
    type Item = &'a Message;
    type IntoIter = std::slice::Iter<'a, Message>;

    fn into_iter(self) -> Self::IntoIter {
        self.messages.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::message::{ContentBlock, Role};
    use serde_json::json;

    #[test]
    fn push_grows_the_conversation() {
        let mut conversation = Conversation::new();
        assert!(conversation.is_empty());

        conversation.push(Message::user("halo"));
        conversation.push(Message::assistant(vec![ContentBlock::text("hai")]));

        assert_eq!(conversation.len(), 2);
        assert_eq!(conversation.last().unwrap().role(), Role::Assistant);
    }

    #[test]
    fn serializes_as_a_transparent_array() {
        let conversation = Conversation::from(vec![Message::user("halo")]);

        assert_eq!(
            serde_json::to_value(&conversation).unwrap(),
            json!([{
                "role": "user",
                "content": [{ "type": "text", "text": "halo" }]
            }])
        );
    }

    #[test]
    fn roundtrips_through_json() {
        let conversation = Conversation::from(vec![
            Message::system("you are helpful"),
            Message::user("halo"),
            Message::assistant(vec![ContentBlock::text("hai")]),
        ]);

        let value = serde_json::to_value(&conversation).unwrap();
        let back: Conversation = serde_json::from_value(value).unwrap();

        assert_eq!(back, conversation);
    }

    #[test]
    fn collects_from_an_iterator() {
        let conversation: Conversation = vec![Message::user("a"), Message::user("b")]
            .into_iter()
            .collect();

        assert_eq!(conversation.len(), 2);
    }

    #[test]
    fn extends_with_more_messages() {
        let mut conversation = Conversation::from(vec![Message::user("a")]);
        conversation.extend(vec![Message::user("b")]);

        assert_eq!(conversation.len(), 2);
    }

    #[test]
    fn iterates_by_reference_and_by_value() {
        let conversation = Conversation::from(vec![Message::user("a"), Message::user("b")]);

        let roles: Vec<Role> = (&conversation).into_iter().map(Message::role).collect();
        assert_eq!(roles, vec![Role::User, Role::User]);

        let messages: Vec<Message> = conversation.into_iter().collect();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0], Message::user("a"));
    }

    #[test]
    fn exposes_owned_messages() {
        let conversation = Conversation::from(vec![Message::user("a")]);
        let messages = conversation.into_messages();

        assert_eq!(messages, vec![Message::user("a")]);
    }
}
