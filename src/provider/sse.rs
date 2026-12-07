use bytes::BytesMut;
use memchr::memchr2;

pub const DEFAULT_MAX_LINE_BYTES: usize = 1024 * 1024;
pub const DEFAULT_MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SseError {
    #[error("SSE line exceeds {limit} bytes")]
    LineTooLarge { limit: usize },
    #[error("SSE event exceeds {limit} bytes")]
    EventTooLarge { limit: usize },
    #[error("invalid UTF-8 in SSE stream: {0}")]
    InvalidUtf8(#[from] std::str::Utf8Error),
}

#[derive(Debug)]
pub struct SseDecoder {
    buffer: BytesMut,
    data: String,
    event: Option<String>,
    scan_from: usize,
    started: bool,
    max_line_bytes: usize,
    max_event_bytes: usize,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_LINE_BYTES, DEFAULT_MAX_EVENT_BYTES)
    }

    pub fn with_limits(max_line_bytes: usize, max_event_bytes: usize) -> Self {
        Self {
            buffer: BytesMut::new(),
            data: String::new(),
            event: None,
            scan_from: 0,
            started: false,
            max_line_bytes,
            max_event_bytes,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, SseError> {
        self.buffer.extend_from_slice(chunk);

        if !self.started {
            const BOM: &[u8] = b"\xef\xbb\xbf";
            if self.buffer.len() < BOM.len() {
                if BOM.starts_with(&self.buffer) {
                    return Ok(Vec::new());
                }
                self.started = true;
            } else {
                self.started = true;
                if self.buffer.starts_with(BOM) {
                    let _ = self.buffer.split_to(BOM.len());
                }
            }
        }

        let mut events = Vec::new();
        loop {
            let search = &self.buffer[self.scan_from..];
            let Some(relative) = memchr2(b'\n', b'\r', search) else {
                self.scan_from = self.buffer.len();
                break;
            };
            let position = self.scan_from + relative;

            // A trailing CR might be the first half of a CRLF split across chunks.
            if self.buffer[position] == b'\r' && position + 1 == self.buffer.len() {
                self.scan_from = position;
                break;
            }

            let next = if self.buffer[position] == b'\r'
                && self.buffer.get(position + 1) == Some(&b'\n')
            {
                position + 2
            } else {
                position + 1
            };

            if position > self.max_line_bytes {
                return Err(SseError::LineTooLarge {
                    limit: self.max_line_bytes,
                });
            }

            let line_bytes = self.buffer.split_to(next);
            self.scan_from = 0;

            let line = std::str::from_utf8(&line_bytes[..position])?;
            if let Some(event) = self.process_line(line) {
                events.push(event);
            }
            if self.data.len() > self.max_event_bytes {
                return Err(SseError::EventTooLarge {
                    limit: self.max_event_bytes,
                });
            }
        }

        if self.buffer.len() > self.max_line_bytes {
            return Err(SseError::LineTooLarge {
                limit: self.max_line_bytes,
            });
        }

        Ok(events)
    }

    pub fn finish(&mut self) -> Result<Vec<SseEvent>, SseError> {
        let mut events = self.feed(b"\n")?;
        if let Some(event) = self.dispatch() {
            events.push(event);
        }
        Ok(events)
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

impl Default for SseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn parses_a_single_event() {
        let mut decoder = SseDecoder::new();
        let events = decoder.feed(b"data: {\"a\":1}\n\n").unwrap();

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
        let events = decoder.feed(b"data: line1\ndata: line2\n\n").unwrap();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "line1\nline2");
    }

    #[test]
    fn holds_back_a_crlf_split_across_chunks() {
        let mut decoder = SseDecoder::new();

        assert!(decoder.feed(b"data: hello\r").unwrap().is_empty());

        let events = decoder.feed(b"\n\r\n").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn ignores_comments_and_reads_event_fields() {
        let mut decoder = SseDecoder::new();

        assert!(decoder.feed(b": keep-alive\n\n").unwrap().is_empty());

        let events = decoder.feed(b"event: message\ndata: x\n\n").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("message"));
        assert_eq!(events[0].data, "x");
    }

    #[test]
    fn finish_flushes_an_unterminated_event() {
        let mut decoder = SseDecoder::new();

        assert!(decoder.feed(b"data: last").unwrap().is_empty());

        let events = decoder.finish().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "last");
    }

    #[test]
    fn handles_a_utf8_character_split_across_chunks() {
        let mut decoder = SseDecoder::new();
        let text = "data: halo → dunia\n\n";
        let bytes = text.as_bytes();
        let split = text.find('→').unwrap() + 1;

        assert!(decoder.feed(&bytes[..split]).unwrap().is_empty());

        let events = decoder.feed(&bytes[split..]).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "halo → dunia");
    }

    #[test]
    fn strips_a_utf8_bom_split_across_chunks() {
        let mut decoder = SseDecoder::new();

        assert!(decoder.feed(b"\xef").unwrap().is_empty());
        assert!(decoder.feed(b"\xbb").unwrap().is_empty());
        let events = decoder.feed(b"\xbfdata: halo\n\n").unwrap();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "halo");
    }

    #[test]
    fn rejects_invalid_utf8() {
        let mut decoder = SseDecoder::new();
        let error = decoder.feed(b"data: \xff\n\n").unwrap_err();
        assert!(matches!(error, SseError::InvalidUtf8(_)));
    }

    #[test]
    fn rejects_oversized_lines() {
        let mut decoder = SseDecoder::with_limits(8, 64);
        let error = decoder.feed(b"data: too long\n\n").unwrap_err();
        assert!(matches!(error, SseError::LineTooLarge { .. }));
    }

    #[test]
    fn rejects_oversized_events() {
        let mut decoder = SseDecoder::with_limits(64, 4);
        let error = decoder.feed(b"data: too long\n\n").unwrap_err();
        assert!(matches!(error, SseError::EventTooLarge { .. }));
    }

    proptest! {
        #[test]
        fn never_panics_on_arbitrary_bytes(data in prop::collection::vec(any::<u8>(), 0..2048)) {
            let mut decoder = SseDecoder::with_limits(1024, 4096);
            let _ = decoder.feed(&data);
            let _ = decoder.finish();
        }

        #[test]
        fn arbitrary_chunk_boundaries_produce_the_same_events(
            mut cuts in prop::collection::vec(0_usize..128, 0..16),
        ) {
            const STREAM: &str = ": keep-alive\r\nevent: message\r\ndata: halo → dunia\r\ndata: baris kedua\r\n\r\ndata: selesai\n\n";

            let bytes = STREAM.as_bytes();
            for cut in &mut cuts {
                *cut %= bytes.len() + 1;
            }
            cuts.sort_unstable();
            cuts.dedup();
            cuts.push(bytes.len());

            let mut split_decoder = SseDecoder::new();
            let mut split_events = Vec::new();
            let mut start = 0;
            for end in cuts {
                split_events.extend(split_decoder.feed(&bytes[start..end]).unwrap());
                start = end;
            }
            split_events.extend(split_decoder.finish().unwrap());

            let mut whole_decoder = SseDecoder::new();
            let mut whole_events = whole_decoder.feed(bytes).unwrap();
            whole_events.extend(whole_decoder.finish().unwrap());

            prop_assert_eq!(split_events, whole_events);
        }
    }
}
