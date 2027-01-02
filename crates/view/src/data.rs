//! The Data section's view model: what the engine keeps on this computer, in
//! words. Its stores and disk, from the health check ([`Health`]), and the
//! price recorder ([`Recorder`]).
//!
//! The engine's own English is not shown: each state is worded from the
//! answer's flags and fields, as the desk words every engine state. Every
//! count is grouped the Indian way.

use crate::en_in;
use crate::engine::{Health, Recorder, RecorderState};
use crate::system::{self, Line, Tone};
use crate::words::{data as w, system as sw};

/// The stores and the disk, worded as System words them.
#[must_use]
pub fn storage(from: &Health) -> Vec<Line> {
    system::health(from)
        .lines
        .into_iter()
        .filter(|line| line.label == sw::STORAGE || line.label == sw::DISK)
        .collect()
}

/// The room the recorder can be given, in bytes.
pub const LIMITS: [u64; 5] = [
    5_000_000_000,
    20_000_000_000,
    50_000_000_000,
    100_000_000_000,
    200_000_000_000,
];

/// The price recorder, as the section shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecorderView {
    /// Where it stands.
    pub state: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// Its room, days, contracts and counts.
    pub lines: Vec<Line>,
    /// What stops or harms it now.
    pub faults: Vec<&'static str>,
}

/// The price recorder in words.
#[must_use]
pub fn recorder(from: &Recorder) -> RecorderView {
    let (state, tone) = match from.state {
        RecorderState::Recording => (w::RECORDER_ON, Tone::Good),
        RecorderState::Waiting => (w::RECORDER_WAITING, Tone::Plain),
        RecorderState::Paused => (w::RECORDER_PAUSED, Tone::Bad),
        RecorderState::Off => (w::RECORDER_OFF, Tone::Plain),
    };
    let day = |text: Option<&String>| {
        text.map_or_else(|| w::NO_DATE.to_owned(), |day| en_in::day_words(day))
    };
    let days = if from.days.is_empty() {
        w::RECORDER_NO_DAYS.to_owned()
    } else {
        let span = w::span(&day(from.days.first()), &day(from.days.last()));
        w::days_kept(from.days.len(), &span)
    };
    let mut lines = Vec::new();
    if let Some(used) = from.used_bytes {
        let room = w::room(used, from.limit_bytes);
        lines.push(tile(w::RECORDER_ROOM, room, Tone::Plain));
    }
    lines.push(tile(w::RECORDER_DAYS, days, Tone::Plain));
    if !from.instruments.is_empty() {
        // `NSE_INDEX:Nifty 50` by its name.
        let names: Vec<&str> = from
            .instruments
            .keys()
            .map(|id| id.split_once(':').map_or(id.as_str(), |(_, name)| name))
            .collect();
        lines.push(tile(w::RECORDER_KEEPS, names.join(", "), Tone::Plain));
    }
    lines.push(tile(w::RECORDER_KEPT, w::count(from.written), Tone::Plain));
    if from.dropped > 0 {
        lines.push(tile(w::RECORDER_LOST, w::count(from.dropped), Tone::Warn));
    }
    let faults = from
        .faults
        .iter()
        .map(|code| match code.as_str() {
            "disk_low" => w::RECORDER_DISK_LOW,
            "limit_reached" => w::RECORDER_FULL,
            "write_failed" => w::RECORDER_NOT_WRITTEN,
            "pack_failed" => w::RECORDER_NOT_PACKED,
            "settings_unreadable" => w::RECORDER_SETTINGS,
            _ => w::FAULT_OTHER,
        })
        .collect();
    RecorderView {
        state,
        tone,
        lines,
        faults,
    }
}

/// Whether giving the recorder only `limit` deletes days it keeps. While the
/// room they take can't be read, any smaller limit may.
#[must_use]
pub fn deletes(from: &Recorder, limit: u64) -> bool {
    limit < from.limit_bytes && from.used_bytes.is_none_or(|used| used > limit)
}

fn tile(label: &'static str, value: String, tone: Tone) -> Line {
    Line {
        label,
        value,
        detail: None,
        tone,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recorder_says_what_it_keeps_and_what_stops_it() {
        let mut r: Recorder = serde_json::from_value(serde_json::json!({
            "enabled": true, "limit_bytes": 20_000_000_000_u64,
            "instruments": {"NSE_INDEX:Nifty 50": "last", "BSE_INDEX:SENSEX": "last"},
            "state": "recording", "faults": [], "received": 1500, "written": 147_900,
            "waiting": 0, "dropped": 0, "used_bytes": 1_240_000_000_u64,
            "days": ["2026-12-28", "2026-12-29"]
        }))
        .expect("the engine's answer");
        let shown = recorder(&r);
        assert_eq!((shown.state, shown.tone), (w::RECORDER_ON, Tone::Good));
        let values: Vec<&str> = shown.lines.iter().map(|l| l.value.as_str()).collect();
        assert_eq!(
            values,
            [
                "1.2 GB of 20 GB",
                "2 days, 28 Dec 2026 to 29 Dec 2026",
                "SENSEX, Nifty 50",
                "1,47,900",
            ]
        );
        // A smaller limit deletes days only when they no longer fit.
        assert!(!deletes(&r, 5_000_000_000));
        r.used_bytes = Some(6_000_000_000);
        assert!(deletes(&r, 5_000_000_000));
        assert!(!deletes(&r, 50_000_000_000));
        r.used_bytes = None;
        assert!(deletes(&r, 5_000_000_000));

        r.state = RecorderState::Paused;
        r.faults = vec!["disk_low".into(), "new_fault".into()];
        r.dropped = 3;
        r.days.clear();
        let shown = recorder(&r);
        assert_eq!(shown.tone, Tone::Bad);
        assert_eq!(shown.faults, [w::RECORDER_DISK_LOW, w::FAULT_OTHER]);
        assert_eq!(shown.lines[0].value, w::RECORDER_NO_DAYS);
        assert_eq!(shown.lines.last().map(|l| l.tone), Some(Tone::Warn));
    }
}
