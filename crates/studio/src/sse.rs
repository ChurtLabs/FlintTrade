//! Reading Studio's streamed chat answers.
//!
//! A streamed answer is server-sent events: frames of `data: <json>` lines
//! ended by an empty line, then `data: [DONE]`. A frame is a
//! [`ChatChunk`], or `{"error": {"message", "type"}}` when the answer failed
//! part way. [`StreamReader`] takes the bytes as they arrive, in pieces of
//! any size, and returns each event once its frame is whole.

use serde::Deserialize;

use crate::api::ChatChunk;

/// The longest frame the reader keeps, so a server that never ends a frame
/// cannot fill memory.
pub const MAX_FRAME_BYTES: usize = 1 << 20;

/// One event of a streamed answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    /// A piece of the answer.
    Chunk(ChatChunk),
    /// The answer failed; Studio's message and its error type.
    Failed {
        /// What Studio said.
        message: String,
        /// Studio's error type, such as `server_error`.
        kind: String,
    },
    /// The answer is complete.
    Done,
}

/// Why the stream could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamError {
    /// A frame was not text.
    NotText,
    /// A frame was neither a piece, an error nor `[DONE]`.
    Unreadable(String),
    /// A frame grew past [`MAX_FRAME_BYTES`].
    FrameTooLong,
    /// Bytes came after `[DONE]`.
    AfterDone,
}

#[derive(Deserialize)]
struct ErrorFrame {
    error: ErrorDetail,
}

#[derive(Deserialize)]
struct ErrorDetail {
    message: String,
    #[serde(default, rename = "type")]
    kind: String,
}

/// Reads a streamed answer piece by piece.
#[derive(Debug, Default)]
pub struct StreamReader {
    line: Vec<u8>,
    data: String,
    has_data: bool,
    done: bool,
}

impl StreamReader {
    /// A reader at the start of a stream.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `[DONE]` has been read.
    #[must_use]
    pub const fn is_done(&self) -> bool {
        self.done
    }

    /// Takes the next bytes and returns the events they complete.
    ///
    /// # Errors
    ///
    /// [`StreamError`] at the first frame that cannot be read; the stream
    /// should then be closed.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<StreamEvent>, StreamError> {
        let mut events = Vec::new();
        for &byte in bytes {
            if byte != b'\n' {
                self.line.push(byte);
                if self.line.len() + self.data.len() > MAX_FRAME_BYTES {
                    return Err(StreamError::FrameTooLong);
                }
                continue;
            }
            if self.line.last() == Some(&b'\r') {
                self.line.pop();
            }
            let line = std::mem::take(&mut self.line);
            if let Some(event) = self.end_line(&line)? {
                events.push(event);
            }
        }
        Ok(events)
    }

    fn end_line(&mut self, line: &[u8]) -> Result<Option<StreamEvent>, StreamError> {
        if line.is_empty() {
            return self.end_frame();
        }
        if self.done {
            return Err(StreamError::AfterDone);
        }
        let line = std::str::from_utf8(line).map_err(|_| StreamError::NotText)?;
        if line.starts_with(':') {
            return Ok(None);
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        if field == "data" {
            if self.has_data {
                self.data.push('\n');
            }
            self.data.push_str(value);
            self.has_data = true;
        }
        Ok(None)
    }

    fn end_frame(&mut self) -> Result<Option<StreamEvent>, StreamError> {
        if !self.has_data {
            return Ok(None);
        }
        self.has_data = false;
        let data = std::mem::take(&mut self.data);
        if self.done {
            return Err(StreamError::AfterDone);
        }
        if data == "[DONE]" {
            self.done = true;
            return Ok(Some(StreamEvent::Done));
        }
        if let Ok(chunk) = serde_json::from_str::<ChatChunk>(&data) {
            return Ok(Some(StreamEvent::Chunk(chunk)));
        }
        if let Ok(frame) = serde_json::from_str::<ErrorFrame>(&data) {
            return Ok(Some(StreamEvent::Failed {
                message: frame.error.message,
                kind: frame.error.kind,
            }));
        }
        Err(StreamError::Unreadable(data.chars().take(120).collect()))
    }
}

/// The text of a whole streamed answer: every piece's text in order.
#[must_use]
pub fn answer_text(events: &[StreamEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Chunk(chunk) => chunk.choices.first()?.delta.content.as_deref(),
            StreamEvent::Failed { .. } | StreamEvent::Done => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const STREAM: &str = concat!(
        ": keep-alive\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Nifty \"},\"finish_reason\":null}]}\r\n\r\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"is up.\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );

    #[test]
    fn a_stream_reads_whole() {
        let mut reader = StreamReader::new();
        let events = reader.feed(STREAM.as_bytes()).unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(events.last(), Some(&StreamEvent::Done));
        assert_eq!(answer_text(&events), "Nifty is up.");
        assert!(reader.is_done());
    }

    #[test]
    fn an_error_frame_is_an_event() {
        let mut reader = StreamReader::new();
        let events = reader
            .feed(b"data: {\"error\": {\"message\": \"Model crashed\", \"type\": \"server_error\"}}\n\ndata: [DONE]\n\n")
            .unwrap();
        assert_eq!(
            events,
            [
                StreamEvent::Failed {
                    message: "Model crashed".to_owned(),
                    kind: "server_error".to_owned()
                },
                StreamEvent::Done
            ]
        );
    }

    #[test]
    fn nothing_may_follow_done() {
        let mut reader = StreamReader::new();
        let error = reader.feed(b"data: [DONE]\n\ndata: {}\n\n").unwrap_err();
        assert_eq!(error, StreamError::AfterDone);
    }

    #[test]
    fn an_endless_frame_is_refused() {
        let mut reader = StreamReader::new();
        let long = vec![b'a'; MAX_FRAME_BYTES + 1];
        assert_eq!(reader.feed(&long).unwrap_err(), StreamError::FrameTooLong);
    }

    #[test]
    fn a_strange_frame_is_refused() {
        let mut reader = StreamReader::new();
        let error = reader.feed(b"data: {\"hello\": 1}\n\n").unwrap_err();
        assert!(matches!(error, StreamError::Unreadable(_)));
    }

    proptest! {
        #[test]
        fn any_split_reads_the_same(cuts in proptest::collection::vec(0..STREAM.len(), 0..12)) {
            let bytes = STREAM.as_bytes();
            let mut cuts = cuts;
            cuts.sort_unstable();
            let mut reader = StreamReader::new();
            let mut events = Vec::new();
            let mut from = 0;
            for cut in cuts.into_iter().chain([bytes.len()]) {
                events.extend(reader.feed(&bytes[from..cut]).unwrap());
                from = cut;
            }
            prop_assert_eq!(events.len(), 4);
            prop_assert_eq!(answer_text(&events), "Nifty is up.");
        }
    }
}
