//! Reading a training run's progress stream.
//!
//! `POST /api/train/progress` answers with server-sent events that carry a
//! name and an id, unlike the chat stream:
//!
//! ```text
//! retry: 3000
//!
//! id: 12
//! event: progress
//! data: {"job_id": "...", "step": 12, "total_steps": 60, "loss": 1.84, ...}
//!
//! ```
//!
//! The names Studio sends at the pinned commit are `progress` (a new step),
//! `heartbeat` (no new step: every 5 s while preparing, with step 0, and
//! every 10 s once stepping), `complete`, `error` (the run failed or
//! stalled) and `busy` (the run belongs to another account; its data is
//! `{"status":"busy"}` and it has no id). There is no `[DONE]`: Studio
//! closes the stream after `complete`, `error` or `busy`, and closes it at
//! once, with nothing sent, when the job asked for is not the current one.
//!
//! The id is the step, so a reader that lost the stream asks again with
//! `Last-Event-ID` set to [`ProgressReader::last_event_id`] and Studio sends
//! the steps it missed.

use serde::Deserialize;

use crate::api::TrainingProgress;
use crate::sse::{MAX_FRAME_BYTES, StreamError};

/// One event of a progress stream.
#[derive(Debug, Clone, PartialEq)]
pub enum ProgressEvent {
    /// A new step.
    Step(TrainingProgress),
    /// No new step, but the run is alive; step 0 while it prepares.
    Heartbeat(TrainingProgress),
    /// The run ended; its last step (-1 when it never stepped).
    Complete(TrainingProgress),
    /// The run failed or stalled; Studio's last reading.
    Failed(TrainingProgress),
    /// The run belongs to another account.
    Busy,
}

impl ProgressEvent {
    /// Whether Studio ends the stream after this event.
    #[must_use]
    pub const fn ends_stream(&self) -> bool {
        matches!(self, Self::Complete(_) | Self::Failed(_) | Self::Busy)
    }

    /// The reading the event carries, if any.
    #[must_use]
    pub const fn progress(&self) -> Option<&TrainingProgress> {
        match self {
            Self::Step(progress)
            | Self::Heartbeat(progress)
            | Self::Complete(progress)
            | Self::Failed(progress) => Some(progress),
            Self::Busy => None,
        }
    }
}

#[derive(Deserialize)]
struct BusyFrame {
    status: String,
}

/// Reads a progress stream piece by piece.
#[derive(Debug, Default)]
pub struct ProgressReader {
    line: Vec<u8>,
    data: String,
    has_data: bool,
    event: String,
    id: Option<String>,
    last_event_id: Option<u64>,
    retry_ms: Option<u64>,
    done: bool,
}

impl ProgressReader {
    /// A reader at the start of a stream.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether an event that ends the stream has been read.
    #[must_use]
    pub const fn is_done(&self) -> bool {
        self.done
    }

    /// The id of the last event read, for `Last-Event-ID` when asking
    /// again.
    #[must_use]
    pub const fn last_event_id(&self) -> Option<u64> {
        self.last_event_id
    }

    /// How long Studio asks a reader to wait before asking again, in
    /// milliseconds.
    #[must_use]
    pub const fn retry_ms(&self) -> Option<u64> {
        self.retry_ms
    }

    /// Takes the next bytes and returns the events they complete.
    ///
    /// # Errors
    ///
    /// [`StreamError`] at the first frame that cannot be read; the stream
    /// should then be closed.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<ProgressEvent>, StreamError> {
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

    fn end_line(&mut self, line: &[u8]) -> Result<Option<ProgressEvent>, StreamError> {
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
        match field {
            "data" => {
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(value);
                self.has_data = true;
            }
            "event" => value.clone_into(&mut self.event),
            "id" => self.id = Some(value.to_owned()),
            "retry" => {
                if let Ok(ms) = value.parse() {
                    self.retry_ms = Some(ms);
                }
            }
            _ => {}
        }
        Ok(None)
    }

    fn end_frame(&mut self) -> Result<Option<ProgressEvent>, StreamError> {
        let event = std::mem::take(&mut self.event);
        let id = self.id.take();
        if !self.has_data {
            return Ok(None);
        }
        self.has_data = false;
        let data = std::mem::take(&mut self.data);
        if self.done {
            return Err(StreamError::AfterDone);
        }
        if let Some(id) = id.and_then(|id| id.parse().ok()) {
            self.last_event_id = Some(id);
        }
        let unreadable = || StreamError::Unreadable(data.chars().take(120).collect());
        let reading = || serde_json::from_str::<TrainingProgress>(&data).map_err(|_| unreadable());
        let read = match event.as_str() {
            // An unnamed event is `message`, which Studio never sends.
            "progress" => ProgressEvent::Step(reading()?),
            "heartbeat" => ProgressEvent::Heartbeat(reading()?),
            "complete" => ProgressEvent::Complete(reading()?),
            "error" => ProgressEvent::Failed(reading()?),
            "busy" => match serde_json::from_str::<BusyFrame>(&data) {
                Ok(frame) if frame.status == "busy" => ProgressEvent::Busy,
                _ => return Err(unreadable()),
            },
            // A name a later Studio adds is passed over, as the spec says.
            _ => return Ok(None),
        };
        if read.ends_stream() {
            self.done = true;
        }
        Ok(Some(read))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const STREAM: &str = concat!(
        "retry: 3000\n\n",
        "id: 0\nevent: progress\ndata: {\"job_id\":\"job-a1\",\"step\":0,\"total_steps\":0,\"loss\":null,\"learning_rate\":null,\"progress_percent\":0.0}\n\n",
        "id: 0\r\nevent: heartbeat\r\ndata: {\"job_id\":\"job-a1\",\"step\":0,\"total_steps\":30,\"progress_percent\":0.0}\r\n\r\n",
        "id: 1\nevent: progress\ndata: {\"job_id\":\"job-a1\",\"step\":1,\"total_steps\":30,\"loss\":2.25,\"learning_rate\":0.0002,\"progress_percent\":3.3}\n\n",
        "id: 30\nevent: complete\ndata: {\"job_id\":\"job-a1\",\"step\":30,\"total_steps\":30,\"loss\":0.5,\"progress_percent\":100.0}\n\n",
    );

    #[test]
    fn a_stream_reads_whole() {
        let mut reader = ProgressReader::new();
        let events = reader.feed(STREAM.as_bytes()).unwrap();
        assert_eq!(events.len(), 4);
        assert!(matches!(events[0], ProgressEvent::Step(_)));
        assert!(matches!(events[1], ProgressEvent::Heartbeat(_)));
        assert!(matches!(&events[3], ProgressEvent::Complete(p) if p.step == 30));
        assert!(reader.is_done());
        assert_eq!(reader.last_event_id(), Some(30));
        assert_eq!(reader.retry_ms(), Some(3000));
    }

    #[test]
    fn busy_ends_the_stream() {
        let mut reader = ProgressReader::new();
        let events = reader
            .feed(b"event: busy\ndata: {\"status\":\"busy\"}\n\n")
            .unwrap();
        assert_eq!(events, [ProgressEvent::Busy]);
        assert!(reader.is_done());
        assert_eq!(reader.last_event_id(), None);
    }

    #[test]
    fn an_unknown_name_is_passed_over() {
        let mut reader = ProgressReader::new();
        let events = reader.feed(b"event: later\ndata: {}\n\n").unwrap();
        assert!(events.is_empty());
        assert!(!reader.is_done());
    }

    #[test]
    fn nothing_may_follow_the_end() {
        let mut reader = ProgressReader::new();
        let error = reader
            .feed(b"event: busy\ndata: {\"status\":\"busy\"}\n\nevent: progress\ndata: {}\n\n")
            .unwrap_err();
        assert_eq!(error, StreamError::AfterDone);
    }

    #[test]
    fn a_strange_reading_is_refused() {
        let mut reader = ProgressReader::new();
        let error = reader
            .feed(b"event: progress\ndata: {\"hello\": 1}\n\n")
            .unwrap_err();
        assert!(matches!(error, StreamError::Unreadable(_)));
    }

    #[test]
    fn an_endless_frame_is_refused() {
        let mut reader = ProgressReader::new();
        let long = vec![b'a'; MAX_FRAME_BYTES + 1];
        assert_eq!(reader.feed(&long).unwrap_err(), StreamError::FrameTooLong);
    }

    proptest! {
        #[test]
        fn any_split_reads_the_same(cuts in proptest::collection::vec(0..STREAM.len(), 0..12)) {
            let bytes = STREAM.as_bytes();
            let mut cuts = cuts;
            cuts.sort_unstable();
            let mut reader = ProgressReader::new();
            let mut events = Vec::new();
            let mut from = 0;
            for cut in cuts.into_iter().chain([bytes.len()]) {
                events.extend(reader.feed(&bytes[from..cut]).unwrap());
                from = cut;
            }
            prop_assert_eq!(events.len(), 4);
            prop_assert_eq!(reader.last_event_id(), Some(30));
        }
    }
}
