//! The Data section's view model: what the engine keeps on this computer,
//! in words. Its stores and disk, the tick recorder, the local price store
//! and the recorded datasets.
//!
//! Built from the answers in [`crate::engine`]: the health check
//! ([`Health`], for its stores and disk only), the tick recorder's state
//! ([`TickStatus`]), the local price store's tables ([`StoreSummary`]) and
//! the dataset catalogue ([`DatasetCatalogue`]). It merges what the React
//! terminal showed in Settings under Data Paths and in the Testing app's
//! Local datasets panel into one section.
//!
//! The price recorder ([`Recorder`]) is shown in place of the tick recorder
//! by an engine that has it.
//!
//! The engine's own English (the recorder's hints and faults,
//! the datasets' labels) is not shown: each state is worded from the
//! answer's flags and fields, as the desk words every engine state. Every
//! count is grouped the Indian way.

use time::Date;

use crate::en_in;
use crate::engine::{
    Dataset, DatasetCatalogue, DatasetStatus, Health, Recorder, RecorderState, SourceKind,
    StoreSummary, StoreTable, TickStatus,
};
use crate::system::{self, Line, Tone};
use crate::words::{data as w, system as sw};

/// The tick recorder, as the section shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TickCapture {
    /// Where it stands.
    pub state: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// Why it is off, when it is.
    pub detail: Option<&'static str>,
    /// The counters, when capture is on or anything was ever counted.
    pub counts: Vec<Line>,
    /// The symbols captured: `NIFTY (NSE)`. Empty when none.
    pub symbols: Vec<String>,
    /// The faults reported, in the desk's words.
    pub faults: Vec<&'static str>,
}

/// One table of the local price store that holds bars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreRow {
    /// The bar length: `Daily`, `5 minutes`.
    pub bars: String,
    /// Bars kept.
    pub rows: String,
    /// Symbols with a bar.
    pub symbols: String,
    /// The first to the last bar's date.
    pub span: String,
}

/// One dataset, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatasetRow {
    /// The instrument, or the native feed's name.
    pub title: String,
    /// The exchange and bar length, or why a feed is closed.
    pub detail: String,
    /// Complete, bars missing, not available.
    pub state: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// `3 of 4 bars · 1 bar missing`, for a recorded history.
    pub coverage: Option<String>,
}

/// What the section shows, from what was read. A part not read is `None`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Data<'a> {
    /// The engine's health, for its stores and disk.
    pub health: Option<&'a Health>,
    /// The tick recorder.
    pub ticks: Option<&'a TickStatus>,
    /// The local price store.
    pub store: Option<&'a StoreSummary>,
    /// The datasets.
    pub datasets: Option<&'a DatasetCatalogue>,
}

impl Data<'_> {
    /// The figures over the lists: bars in the price store, ticks kept and
    /// recorded histories. A figure that was not read is left out.
    #[must_use]
    pub fn tiles(&self) -> Vec<Line> {
        let mut tiles = Vec::new();
        if let Some(store) = self.store {
            let bars = store
                .tables
                .values()
                .fold(0_u64, |sum, t| sum.saturating_add(t.rows));
            tiles.push(tile(w::BARS_KEPT, w::count(bars), Tone::Plain));
        }
        if let Some(ticks) = self.ticks {
            tiles.push(tile(w::TICKS_KEPT, w::count(written(ticks)), Tone::Plain));
        }
        if let Some(catalogue) = self.datasets {
            let histories = catalogue
                .datasets
                .iter()
                .filter(|d| d.source_kind == SourceKind::RecordedHistory)
                .count();
            tiles.push(tile(
                w::HISTORIES,
                w::count(u64::try_from(histories).unwrap_or(u64::MAX)),
                Tone::Plain,
            ));
        }
        tiles
    }

    /// The stores and the disk, worded as System words them.
    #[must_use]
    pub fn storage(&self) -> Vec<Line> {
        self.health
            .map(|health| {
                system::health(health)
                    .lines
                    .into_iter()
                    .filter(|line| line.label == sw::STORAGE || line.label == sw::DISK)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The tick recorder, when it was read.
    #[must_use]
    pub fn tick_capture(&self) -> Option<TickCapture> {
        self.ticks.map(tick_capture)
    }

    /// The price store's tables that hold bars, shortest bars first.
    #[must_use]
    pub fn store_rows(&self) -> Vec<StoreRow> {
        let Some(store) = self.store else {
            return Vec::new();
        };
        let mut tables: Vec<(&String, &StoreTable)> =
            store.tables.iter().filter(|(_, t)| t.rows > 0).collect();
        tables.sort_by_key(|(name, _)| (order(name), (*name).clone()));
        tables
            .into_iter()
            .map(|(name, table)| StoreRow {
                bars: bar_name(name),
                rows: w::count(table.rows),
                symbols: w::count(table.symbols),
                span: w::span(
                    &bar_date(table.first.as_deref()),
                    &bar_date(table.last.as_deref()),
                ),
            })
            .collect()
    }

    /// The datasets, recorded histories first, in the engine's order.
    #[must_use]
    pub fn dataset_rows(&self) -> Vec<DatasetRow> {
        let Some(catalogue) = self.datasets else {
            return Vec::new();
        };
        let mut rows: Vec<(bool, DatasetRow)> = catalogue
            .datasets
            .iter()
            .map(|d| (d.source_kind != SourceKind::RecordedHistory, dataset_row(d)))
            .collect();
        rows.sort_by_key(|(native, _)| *native);
        rows.into_iter().map(|(_, row)| row).collect()
    }

    /// Whether the catalogue holds no recorded history.
    #[must_use]
    pub fn no_histories(&self) -> bool {
        self.datasets.is_some_and(|c| {
            !c.datasets
                .iter()
                .any(|d| d.source_kind == SourceKind::RecordedHistory)
        })
    }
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
    let day = |text: Option<&String>| bar_date(text.map(String::as_str));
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

/// Ticks written to the store: the recorder's own count, else every tick
/// received (an older recorder counted only those).
fn written(ticks: &TickStatus) -> u64 {
    ticks.persisted_tick_count.unwrap_or(ticks.tick_count)
}

fn tick_capture(ticks: &TickStatus) -> TickCapture {
    let fault = ticks
        .last_error
        .as_deref()
        .is_some_and(|e| !e.trim().is_empty());
    let (state, tone) = if !ticks.enabled {
        (w::TICKS_UNAVAILABLE, Tone::Plain)
    } else if ticks.running && ticks.connected {
        if fault {
            (w::TICKS_DEGRADED, Tone::Bad)
        } else {
            (w::TICKS_RECORDING, Tone::Good)
        }
    } else if ticks.running {
        if fault {
            (w::TICKS_RECONNECTING, Tone::Warn)
        } else {
            (w::TICKS_CONNECTING, Tone::Warn)
        }
    } else if fault {
        (w::TICKS_FAULT, Tone::Bad)
    } else {
        (w::TICKS_STOPPED, Tone::Warn)
    };

    let written = written(ticks);
    let waiting = ticks
        .pending_tick_count
        .unwrap_or_else(|| ticks.tick_count.saturating_sub(written));
    let dropped = ticks.dropped_tick_count.unwrap_or(0);
    let refused = [
        ticks.stale_source_timestamp_rejections,
        ticks.future_source_timestamp_rejections,
        ticks.invalid_source_timestamp_rejections,
    ]
    .into_iter()
    .flatten()
    .fold(0_u64, u64::saturating_add);
    let symbols = captured(ticks);
    let counted = written > 0 || ticks.tick_count > 0 || waiting > 0 || dropped > 0;
    let counts = if ticks.enabled || counted || !symbols.is_empty() {
        vec![
            tile(w::TICKS_WRITTEN, w::count(written), Tone::Plain),
            tile(w::TICKS_RECEIVED, w::count(ticks.tick_count), Tone::Plain),
            tile(w::TICKS_WAITING, w::count(waiting), Tone::Plain),
            tile(
                w::TICKS_DROPPED,
                w::count(dropped),
                if dropped > 0 { Tone::Warn } else { Tone::Plain },
            ),
            tile(
                w::TICKS_REFUSED,
                w::count(refused),
                if refused > 0 { Tone::Warn } else { Tone::Plain },
            ),
        ]
    } else {
        Vec::new()
    };

    let present = |field: &Option<String>| field.as_deref().is_some_and(|e| !e.trim().is_empty());
    let mut faults = Vec::new();
    if present(&ticks.integration_error) {
        faults.push(w::FAULT_SETUP);
    }
    if present(&ticks.transport_error) {
        faults.push(w::FAULT_FEED);
    }
    if present(&ticks.persistence_error) {
        faults.push(w::FAULT_WRITE);
    }
    if present(&ticks.source_timestamp_error) {
        faults.push(w::FAULT_TIME);
    }
    if fault && faults.is_empty() {
        faults.push(w::FAULT_OTHER);
    }

    TickCapture {
        state,
        tone,
        detail: (!ticks.enabled).then_some(w::TICKS_OFF_DETAIL),
        counts,
        symbols,
        faults,
    }
}

/// The captured symbols, last traded price feeds first, then quotes, then
/// depth, each once.
fn captured(ticks: &TickStatus) -> Vec<String> {
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for mode in ["ltp", "quote", "depth"] {
        for instrument in ticks.watchlist.get(mode).into_iter().flatten() {
            let pair = format!(
                "{}:{}",
                instrument.exchange.to_uppercase(),
                instrument.symbol.to_uppercase()
            );
            if seen.contains(&pair) {
                continue;
            }
            seen.push(pair);
            out.push(format!("{} ({})", instrument.symbol, instrument.exchange));
        }
    }
    out
}

/// Where a table sorts: by its bar length, unknown tables last.
fn order(table: &str) -> u8 {
    match table {
        "ohlcv_1m" => 0,
        "ohlcv_5m" => 1,
        "ohlcv_15m" => 2,
        "ohlcv_1h" => 3,
        "ohlcv_1d" => 4,
        _ => 5,
    }
}

/// A table's bar length, in words; an unknown table by its name.
fn bar_name(table: &str) -> String {
    match table {
        "ohlcv_1m" => w::ONE_MINUTE,
        "ohlcv_5m" => w::FIVE_MINUTES,
        "ohlcv_15m" => w::FIFTEEN_MINUTES,
        "ohlcv_1h" => w::ONE_HOUR,
        "ohlcv_1d" => w::DAILY,
        other => return other.to_owned(),
    }
    .to_owned()
}

/// The date of a bar time as the store writes it (`2026-12-14 00:00:00`).
/// The store keeps the time as the bar's source gave it, so only the date
/// is shown, as the terminal showed it.
fn bar_date(text: Option<&str>) -> String {
    text.and_then(|t| t.get(..10))
        .and_then(parse_date)
        .map_or_else(|| w::NO_DATE.to_owned(), en_in::date)
}

fn parse_date(text: &str) -> Option<Date> {
    let mut parts = text.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Date::from_calendar_date(year, time::Month::try_from(month).ok()?, day).ok()
}

fn dataset_row(dataset: &Dataset) -> DatasetRow {
    match dataset.source_kind {
        SourceKind::RecordedHistory => {
            let (state, tone) = match dataset.status {
                DatasetStatus::Available => (w::COMPLETE, Tone::Good),
                DatasetStatus::Partial => (w::PARTIAL, Tone::Warn),
                DatasetStatus::Unavailable => (w::UNAVAILABLE, Tone::Plain),
                DatasetStatus::Other => (w::UNKNOWN, Tone::Plain),
            };
            let (title, detail) = dataset.identity.as_ref().map_or_else(
                || (w::OTHER_DATASET.to_owned(), String::new()),
                |identity| {
                    (
                        identity.instrument_id.clone(),
                        format!(
                            "{} · {}",
                            identity.venue,
                            w::bar_length(identity.interval_seconds)
                        ),
                    )
                },
            );
            let coverage = dataset.coverage.as_ref().map(|c| {
                let lacking = u64::try_from(c.missing.len())
                    .unwrap_or(u64::MAX)
                    .max(c.expected.saturating_sub(c.observed));
                let mut text = w::bars_of(c.observed, c.expected);
                if lacking > 0 {
                    text.push_str(" · ");
                    text.push_str(&w::missing(lacking));
                }
                text
            });
            DatasetRow {
                title,
                detail,
                state,
                tone,
                coverage,
            }
        }
        SourceKind::Native => {
            let feed = dataset
                .dataset_id
                .strip_prefix("native:")
                .unwrap_or_default();
            let title = match feed {
                "quote" => w::NATIVE_QUOTES,
                "historical" => w::NATIVE_HISTORY,
                "ticks" => w::NATIVE_TICKS,
                _ => w::NATIVE_OTHER,
            };
            let open = dataset.status != DatasetStatus::Unavailable;
            DatasetRow {
                title: title.to_owned(),
                detail: if open {
                    String::new()
                } else {
                    w::NATIVE_DETAIL.to_owned()
                },
                state: match dataset.status {
                    DatasetStatus::Available => w::COMPLETE,
                    DatasetStatus::Partial => w::PARTIAL,
                    DatasetStatus::Unavailable => w::UNAVAILABLE,
                    DatasetStatus::Other => w::UNKNOWN,
                },
                tone: Tone::Plain,
                coverage: None,
            }
        }
        SourceKind::Other => DatasetRow {
            title: w::OTHER_DATASET.to_owned(),
            detail: String::new(),
            state: w::UNKNOWN,
            tone: Tone::Plain,
            coverage: None,
        },
    }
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
    use crate::engine::{Coverage, DatasetIdentity, TickInstrument};
    use std::collections::BTreeMap;

    fn ticks() -> TickStatus {
        TickStatus {
            enabled: false,
            running: false,
            connected: false,
            tick_count: 0,
            persisted_tick_count: None,
            pending_tick_count: None,
            dropped_tick_count: None,
            stale_source_timestamp_rejections: None,
            future_source_timestamp_rejections: None,
            invalid_source_timestamp_rejections: None,
            watchlist: BTreeMap::new(),
            hint: None,
            last_error: None,
            transport_error: None,
            persistence_error: None,
            source_timestamp_error: None,
            integration_error: None,
        }
    }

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

    fn state(t: &TickStatus) -> (&'static str, Tone) {
        let c = tick_capture(t);
        (c.state, c.tone)
    }

    #[test]
    fn tick_states_follow_the_terminal() {
        let mut t = ticks();
        assert_eq!(state(&t), (w::TICKS_UNAVAILABLE, Tone::Plain));
        // Off and never counted: no counters, the reason in the desk's words.
        let off = tick_capture(&t);
        assert!(off.counts.is_empty());
        assert_eq!(off.detail, Some(w::TICKS_OFF_DETAIL));
        t.enabled = true;
        assert_eq!(state(&t), (w::TICKS_STOPPED, Tone::Warn));
        t.last_error = Some("x".into());
        assert_eq!(state(&t), (w::TICKS_FAULT, Tone::Bad));
        t.running = true;
        assert_eq!(state(&t), (w::TICKS_RECONNECTING, Tone::Warn));
        t.connected = true;
        assert_eq!(state(&t), (w::TICKS_DEGRADED, Tone::Bad));
        t.last_error = Some("  ".into());
        assert_eq!(state(&t), (w::TICKS_RECORDING, Tone::Good));
        t.connected = false;
        assert_eq!(state(&t), (w::TICKS_CONNECTING, Tone::Warn));
        // On, the counters show even at zero.
        assert_eq!(tick_capture(&t).counts.len(), 5);
        assert_eq!(tick_capture(&t).detail, None);
    }

    #[test]
    fn tick_counts_fall_back_as_the_terminal_did() {
        let mut t = ticks();
        t.tick_count = 150_000;
        let c = tick_capture(&t);
        // No written count: every received tick counts as written, none waits.
        assert_eq!(c.counts[0].value, "1,50,000");
        assert_eq!(c.counts[2].value, "0");
        t.persisted_tick_count = Some(140_000);
        assert_eq!(tick_capture(&t).counts[2].value, "10,000");
        t.pending_tick_count = Some(7);
        assert_eq!(tick_capture(&t).counts[2].value, "7");
    }

    #[test]
    fn a_fault_with_no_kind_is_still_said() {
        let mut t = ticks();
        t.last_error = Some("the engine's own words".into());
        let c = tick_capture(&t);
        assert_eq!(c.faults, [w::FAULT_OTHER]);
        assert!(!format!("{c:?}").contains("the engine's own words"));
    }

    #[test]
    fn captured_symbols_show_once_in_feed_order() {
        let mut t = ticks();
        let i = |exchange: &str, symbol: &str| TickInstrument {
            exchange: exchange.into(),
            symbol: symbol.into(),
        };
        t.watchlist
            .insert("depth".into(), vec![i("nse", "nifty"), i("BFO", "SENSEX")]);
        t.watchlist.insert("ltp".into(), vec![i("NSE", "NIFTY")]);
        assert_eq!(tick_capture(&t).symbols, ["NIFTY (NSE)", "SENSEX (BFO)"]);
    }

    #[test]
    fn store_dates_read_or_say_so() {
        assert_eq!(bar_date(Some("2026-12-14 00:00:00")), "14 Dec 2026");
        assert_eq!(bar_date(Some("2026-02-30 00:00:00")), w::NO_DATE);
        assert_eq!(bar_date(Some("soon")), w::NO_DATE);
        assert_eq!(bar_date(None), w::NO_DATE);
        assert_eq!(bar_name("ohlcv_30m"), "ohlcv_30m");
    }

    #[test]
    fn coverage_counts_the_missing_bars() {
        let dataset = Dataset {
            dataset_id: "history:abc".into(),
            source_kind: SourceKind::RecordedHistory,
            status: DatasetStatus::Partial,
            snapshot_id: Some("abc".into()),
            identity: Some(DatasetIdentity {
                instrument_id: "NIFTY26DECFUT".into(),
                venue: "NFO".into(),
                asset_class: None,
                interval_seconds: 300,
            }),
            coverage: Some(Coverage {
                expected: 100_000,
                observed: 99_998,
                missing: vec!["a".into()],
            }),
            reason: None,
        };
        let row = dataset_row(&dataset);
        assert_eq!(row.detail, "NFO · 5-minute bars");
        assert_eq!(
            row.coverage.as_deref(),
            Some("99,998 of 1,00,000 bars · 2 bars missing")
        );
        assert_eq!((row.state, row.tone), (w::PARTIAL, Tone::Warn));
    }
}
