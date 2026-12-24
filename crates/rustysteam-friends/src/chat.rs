//! Chat messages.

use std::collections::VecDeque;
use std::fmt;

/// Messages kept per conversation.
const HISTORY: usize = 500;

#[derive(Clone, PartialEq, Eq)]
pub struct ChatMessage {
    /// The other person, whoever wrote the message.
    pub friend: u64,
    pub outgoing: bool,
    pub text: String,
    /// Unix time according to Steam.
    pub timestamp: u32,
    /// Tells messages within the same second apart.
    pub ordinal: u32,
}

/// Leaves out the text, so conversations do not end up in logs.
impl fmt::Debug for ChatMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatMessage")
            .field("outgoing", &self.outgoing)
            .field("timestamp", &self.timestamp)
            .finish_non_exhaustive()
    }
}

impl ChatMessage {
    fn key(&self) -> (u32, u32) {
        (self.timestamp, self.ordinal)
    }
}

/// The recent messages exchanged with one person, oldest first and without duplicates.
#[derive(Debug, Default)]
pub struct Conversation {
    messages: VecDeque<ChatMessage>,
    pub unread: usize,
}

impl Conversation {
    /// Inserts a message at its place in time. Returns `false` if it was already there, which
    /// happens when loaded history overlaps with live messages.
    pub fn insert(&mut self, message: ChatMessage) -> bool {
        let index = self
            .messages
            .partition_point(|other| other.key() < message.key());
        let duplicate = self
            .messages
            .iter()
            .skip(index)
            .take_while(|other| other.key() == message.key())
            .any(|other| other.outgoing == message.outgoing && other.text == message.text);
        if duplicate {
            return false;
        }
        self.messages.insert(index, message);
        if self.messages.len() > HISTORY {
            self.messages.pop_front();
        }
        true
    }

    pub fn messages(&self) -> impl ExactSizeIterator<Item = &ChatMessage> {
        self.messages.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(timestamp: u32, ordinal: u32, text: &str) -> ChatMessage {
        ChatMessage {
            friend: 1,
            outgoing: false,
            text: text.into(),
            timestamp,
            ordinal,
        }
    }

    #[test]
    fn messages_are_ordered_and_unique() {
        let mut chat = Conversation::default();
        for (timestamp, ordinal, text) in [(5, 0, "c"), (1, 0, "a"), (5, 1, "d"), (3, 0, "b")] {
            assert!(chat.insert(message(timestamp, ordinal, text)));
        }
        assert!(!chat.insert(message(3, 0, "b")));
        let text: String = chat.messages().map(|m| m.text.as_str()).collect();
        assert_eq!(text, "abcd");
    }

    #[test]
    fn history_is_bounded() {
        let mut chat = Conversation::default();
        for timestamp in 0..HISTORY as u32 + 10 {
            chat.insert(message(timestamp, 0, "x"));
        }
        assert_eq!(chat.messages().len(), HISTORY);
        assert_eq!(chat.messages().next().unwrap().timestamp, 10);
    }

    #[test]
    fn debug_output_has_no_text() {
        assert!(!format!("{:?}", message(1, 0, "private")).contains("private"));
    }
}
