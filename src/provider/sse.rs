//! Minimal Server-Sent Events decoder (enough for OpenAI-compatible streams).
//!
//! It is incremental: chunk boundaries may fall anywhere, including in the
//! middle of a `\r\n`, a UTF-8 character, or a multi-line `data:` field.

/// One dispatched SSE event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

/// Incremental SSE parser. Feed it raw bytes from the HTTP response.
#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    data: String,
    event: Option<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Consumes a chunk and returns every event completed by it.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(chunk);

        let mut events = Vec::new();
        while let Some((line_end, next)) = find_line_end(&self.buffer) {
            let line = String::from_utf8_lossy(&self.buffer[..line_end]).into_owned();
            self.buffer.drain(..next);

            if let Some(event) = self.process_line(&line) {
                events.push(event);
            }
        }
        events
    }

    /// Flushes a final event that was not terminated by a blank line.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut events = self.feed(b"\n");
        if let Some(event) = self.dispatch() {
            events.push(event);
        }
        events
    }

    fn process_line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return None; // comment / keep-alive
        }

        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };

        match field {
            "data" => {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(value);
            }
            "event" => self.event = Some(value.to_owned()),
            _ => {} // `id` and `retry` are irrelevant here
        }
        None
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        if self.data.is_empty() && self.event.is_none() {
            return None;
        }
        Some(SseEvent {
            event: self.event.take(),
            data: std::mem::take(&mut self.data),
        })
    }
}

/// Returns `(line_end, next_offset)` for the first complete line.
///
/// A trailing `\r` is held back: it may be the first half of a `\r\n` split
/// across two chunks.
fn find_line_end(buffer: &[u8]) -> Option<(usize, usize)> {
    let pos = buffer
        .iter()
        .position(|&byte| byte == b'\n' || byte == b'\r')?;
    if buffer[pos] == b'\r' && pos + 1 == buffer.len() {
        return None;
    }
    let next = if buffer[pos] == b'\r' && buffer.get(pos + 1) == Some(&b'\n') {
        pos + 2
    } else {
        pos + 1
    };
    Some((pos, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_single_event() {
        let mut decoder = SseDecoder::new();
        let events = decoder.feed(b"data: {\"a\":1}\n\n");

        assert_eq!(
            events,
            vec![SseEvent {
                event: None,
                data: "{\"a\":1}".to_owned(),
            }]
        );
    }

    #[test]
    fn joins_multiline_data() {
        let mut decoder = SseDecoder::new();
        let events = decoder.feed(b"data: line1\ndata: line2\n\n");

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "line1\nline2");
    }

    #[test]
    fn holds_back_a_crlf_split_across_chunks() {
        let mut decoder = SseDecoder::new();

        assert!(decoder.feed(b"data: hello\r").is_empty());

        let events = decoder.feed(b"\n\r\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn ignores_comments_and_reads_event_fields() {
        let mut decoder = SseDecoder::new();

        assert!(decoder.feed(b": keep-alive\n\n").is_empty());

        let events = decoder.feed(b"event: message\ndata: x\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("message"));
        assert_eq!(events[0].data, "x");
    }

    #[test]
    fn finish_flushes_an_unterminated_event() {
        let mut decoder = SseDecoder::new();

        assert!(decoder.feed(b"data: last").is_empty());

        let events = decoder.finish();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "last");
    }

    #[test]
    fn handles_a_utf8_character_split_across_chunks() {
        let mut decoder = SseDecoder::new();
        let text = "data: halo → dunia\n\n";
        let bytes = text.as_bytes();
        let split = text.find('→').unwrap() + 1; // in the middle of the 3-byte arrow

        assert!(decoder.feed(&bytes[..split]).is_empty());

        let events = decoder.feed(&bytes[split..]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "halo → dunia");
    }
}
