//! Settings, Data: what the engine keeps on this computer, read from the
//! engine while the section is open.
//!
//! Two reads, with the session the System section signs in with:
//!
//! - `GET /api/v1/health`: the stores and the disk, as System shows them;
//! - `GET /api/v1/data/recorder`: the price recorder.
//!
//! The one write is `PUT /api/v1/data/recorder`: on, off, or the room it may
//! take. A limit that would delete recorded days takes a second press.
//! Nothing here sends, changes or cancels an order. Without a session
//! (signed out, engine not running) the section says so and shows no
//! figure at all; it never makes one up.

use flinttrade_screens::tracking::{Tone as PageTone, page::Look};
use flinttrade_view::data;
use flinttrade_view::en_in;
use flinttrade_view::engine::Recorder;
use flinttrade_view::words::{data as w, desk};
use gpui_kit::*;

use super::{SettingsView, engine_part, later, press};
use crate::engine::{
    LinkState, POLL, Reader,
    client::{DataSnapshot, LinkError, Part},
    now_ist,
};
use crate::page::{Builder, button, note, state_tone};
use crate::settings_panel::Section;

/// What the section last read, and its reading loop.
#[derive(Default)]
pub struct DataRead {
    /// The last answer, with the link generation it was read with.
    read: Option<(u64, DataSnapshot)>,
    /// A read the engine answered in a way the desk could not read.
    unreadable: bool,
    reading: Option<Task<()>>,
    poll: Option<Task<()>>,
    /// The person's last word on the recorder.
    recorder: RecorderAsk,
}

/// A change of the price recorder: what it waits for, and how it went.
#[derive(Default)]
struct RecorderAsk {
    /// A limit that deletes days, until the person agrees or not.
    sure: Option<u64>,
    /// On its way to the engine.
    sending: Option<Task<()>>,
    /// The last one was not taken.
    failed: bool,
}

/// What the recorder's buttons post, after [`press::RECORDER`].
mod id {
    pub const ON: &str = "on";
    pub const OFF: &str = "off";
    pub const LIMIT: &str = "limit:";
    pub const DELETE: &str = "delete";
    pub const KEEP: &str = "keep";
}

impl SettingsView {
    /// Reads the engine's data every [`POLL`] while Data is shown, and stops
    /// (forgetting what was read) when another section is.
    pub(super) fn sync_data_poll(&mut self, cx: &mut Context<'_, Self>) {
        if self.section(cx) != Section::Data {
            self.data.poll = None;
            self.data.reading = None;
            self.data.read = None;
            self.data.unreadable = false;
            self.data.recorder = RecorderAsk::default();
            return;
        }
        if self.data.poll.is_some() {
            return;
        }
        self.data.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |this, cx| this.read_data(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }

    /// Follows the link: reads again when the session changed, and forgets
    /// what was read when there is none, so a signed-out desk shows no
    /// figure.
    pub(super) fn follow_data(&mut self, cx: &mut Context<'_, Self>) {
        if self.section(cx) != Section::Data {
            return;
        }
        let reader = self.engine_link(cx).read(cx).reader();
        match reader {
            Some(reader) => {
                let current = self.data.read.as_ref().map(|(g, _)| *g);
                if current != Some(reader.generation) && self.data.reading.is_none() {
                    self.read_data(cx);
                }
            }
            None => {
                self.data.read = None;
                self.data.reading = None;
                self.data.unreadable = false;
                self.data.recorder = RecorderAsk::default();
            }
        }
    }

    /// The recorder as last read.
    fn recorder_read(&self) -> Option<&Recorder> {
        let (_, snapshot) = self.data.read.as_ref()?;
        snapshot.recorder.read()
    }

    /// A press of one of the recorder's buttons.
    pub(super) fn press_recorder(&mut self, pressed: &str, cx: &mut Context<'_, Self>) {
        let Some(now) = self.recorder_read() else {
            return;
        };
        if self.data.recorder.sending.is_some() {
            return;
        }
        if let Some(limit) = pressed.strip_prefix(id::LIMIT) {
            let Ok(limit) = limit.parse::<u64>() else {
                return;
            };
            if limit == now.limit_bytes {
                self.data.recorder.sure = None;
            } else if data::deletes(now, limit) {
                self.data.recorder.sure = Some(limit);
            } else {
                self.send_recorder(None, Some(limit), cx);
            }
            cx.notify();
            return;
        }
        match pressed {
            id::ON | id::OFF => {
                let on = pressed == id::ON;
                if now.enabled != on {
                    self.send_recorder(Some(on), None, cx);
                }
            }
            id::DELETE => {
                if let Some(limit) = self.data.recorder.sure {
                    self.send_recorder(None, Some(limit), cx);
                }
            }
            id::KEEP => self.data.recorder.sure = None,
            _ => {}
        }
        cx.notify();
    }

    fn send_recorder(
        &mut self,
        enabled: Option<bool>,
        limit: Option<u64>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(reader) = self.data_reader(cx) else {
            return;
        };
        let generation = reader.generation;
        self.data.recorder.sure = None;
        self.data.recorder.failed = false;
        // An older read would show the recorder as it was.
        self.data.reading = None;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.set_recorder(&reader.session, enabled, limit) });
        self.data.recorder.sending = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.data.recorder.sending = None;
                match (answer, &mut this.data.read) {
                    (Ok(part @ Part::Read(_)), Some((g, snapshot))) if *g == generation => {
                        snapshot.recorder = part;
                    }
                    _ => this.data.recorder.failed = true,
                }
                this.read_data(cx);
            });
        }));
    }

    /// The reader for a request, or `None` with the link asked to look
    /// again (a session that ran out is noticed there).
    fn data_reader(&self, cx: &mut Context<'_, Self>) -> Option<Reader> {
        let link = self.engine_link(cx);
        let reader = link.read(cx).reader();
        if reader.is_none() {
            link.update(cx, |link, cx| link.refresh(cx));
        }
        reader
    }

    fn read_data(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.data_reader(cx) else {
            self.data.read = None;
            cx.notify();
            return;
        };
        let generation = reader.generation;
        let now = now_ist();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.data(&reader.session, now) });
        self.data.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.data.reading = None;
                this.data_answer(generation, result, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn data_answer(
        &mut self,
        generation: u64,
        result: Result<DataSnapshot, LinkError>,
        cx: &mut Context<'_, Self>,
    ) {
        let link = self.engine_link(cx);
        let current = link.read(cx).reader().map(|r| r.generation);
        if current != Some(generation) {
            return;
        }
        match result {
            Ok(snapshot) => {
                self.data.unreadable = false;
                self.data.read = Some((generation, snapshot));
            }
            Err(error) => {
                self.data.unreadable = matches!(error, LinkError::Unreadable(_));
                link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
            }
        }
    }

    /// The engine's half of the Data section: what it keeps, read only, or
    /// why there is nothing to show.
    pub(super) fn data_page(&self, b: &mut Builder, cx: &App) {
        let link = self.engine_link(cx);
        let state = link.read(cx).state();
        let Some(reader) = link.read(cx).reader() else {
            signed_out(b, state);
            engine_part(b, Section::Data);
            return;
        };
        let snapshot = self
            .data
            .read
            .as_ref()
            .filter(|(g, _)| *g == reader.generation)
            .map(|(_, s)| s);
        let mut actions = vec![button(
            press::DATA_REFRESH,
            w::REFRESH,
            Look::Outline,
            self.data.reading.is_some(),
        )];
        if let Some(snapshot) = snapshot {
            actions.push(note(
                w::read_at(&en_in::clock(snapshot.read_at)),
                PageTone::Muted,
            ));
        }
        b.quiet("data-read-only", w::READ_ONLY_NOTE)
            .controls("data-actions", actions);
        if self.data.unreadable {
            b.warning("data-unreadable", w::UNREADABLE);
        }
        match snapshot {
            Some(snapshot) => snapshot_parts(b, snapshot, &self.data.recorder),
            None => {
                b.quiet("data-reading", w::READING);
            }
        }
        later(
            b,
            "data-later",
            w::LATER_HEADING,
            w::LATER_DETAIL,
            &[w::LATER_FOLDERS, w::LATER_DOWNLOADS],
        );
    }

    /// Reads again now, unless a read is on its way.
    pub(super) fn refresh_data(&mut self, cx: &mut Context<'_, Self>) {
        if self.data.reading.is_none() {
            self.read_data(cx);
        }
    }
}

/// What shows when there is no session: why, and the way to System.
fn signed_out(b: &mut Builder, state: LinkState) {
    let (headline, detail) = match state {
        LinkState::NotRunning => (w::NOT_RUNNING, w::NOT_RUNNING_DETAIL),
        LinkState::SessionEnded => (w::SESSION_ENDED, w::SESSION_ENDED_DETAIL),
        _ => (w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL),
    };
    b.heading("data-headline", headline, None)
        .text("data-why", detail, PageTone::Muted)
        .controls(
            "data-open-system",
            vec![button(
                press::OPEN_SYSTEM,
                w::OPEN_SYSTEM,
                Look::Primary,
                false,
            )],
        );
}

/// The recorder and the storage, as read.
fn snapshot_parts(b: &mut Builder, snapshot: &DataSnapshot, ask: &RecorderAsk) {
    b.heading("recorder", w::RECORDER, None)
        .quiet("recorder-detail", w::RECORDER_DETAIL);
    match &snapshot.recorder {
        Part::Read(now) => recorder_part(b, now, ask),
        Part::NotAllowed => {
            b.quiet("recorder-refused", w::NOT_ALLOWED);
        }
        Part::NotOpen => {
            b.quiet("recorder-closed", w::NOT_OPEN);
        }
    }
    b.heading("storage", w::STORAGE_HEADING, None)
        .quiet("storage-detail", w::STORAGE_DETAIL)
        .line_list("storage-lines", &data::storage(&snapshot.health));
}

/// The price recorder: its state, the switch, its counts and faults, and the
/// room it may take.
fn recorder_part(b: &mut Builder, now: &Recorder, ask: &RecorderAsk) {
    let shown = data::recorder(now);
    let busy = ask.sending.is_some();
    let choice = |name: &str, label: &str, chosen: bool| {
        let look = if chosen { Look::Primary } else { Look::Outline };
        button(&format!("{}{name}", press::RECORDER), label, look, busy)
    };
    b.text("recorder-state", shown.state, state_tone(shown.tone))
        .controls(
            "recorder-switch",
            vec![
                choice(id::ON, desk::ON, now.enabled),
                choice(id::OFF, desk::OFF, !now.enabled),
            ],
        );
    if ask.failed {
        b.warning("recorder-failed", w::RECORDER_NOT_CHANGED);
    }
    for (i, fault) in shown.faults.iter().enumerate() {
        b.warning(&format!("recorder-fault-{i}"), *fault);
    }
    b.line_list("recorder-lines", &shown.lines);
    let mut limits = data::LIMITS.to_vec();
    if !limits.contains(&now.limit_bytes) {
        limits.push(now.limit_bytes);
        limits.sort_unstable();
    }
    b.quiet("recorder-limit", w::RECORDER_LIMIT)
        .controls(
            "recorder-limits",
            limits
                .into_iter()
                .map(|limit| {
                    choice(
                        &format!("{}{limit}", id::LIMIT),
                        &w::gigabytes(limit),
                        limit == now.limit_bytes,
                    )
                })
                .collect(),
        )
        .quiet("recorder-limit-detail", w::RECORDER_LIMIT_DETAIL);
    if let Some(limit) = ask.sure {
        let sure = now.used_bytes.map_or_else(
            || w::RECORDER_LIMIT_DETAIL.to_owned(),
            |used| w::sure(used, limit),
        );
        b.warning("recorder-sure", sure).controls(
            "recorder-agree",
            vec![
                choice(id::DELETE, w::RECORDER_DELETE, false),
                choice(id::KEEP, w::RECORDER_KEEP, true),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::Part as Block;

    fn recorder(used: u64) -> Recorder {
        serde_json::from_value(serde_json::json!({
            "enabled": true, "limit_bytes": 20_000_000_000_u64, "state": "recording",
            "written": 5, "dropped": 0, "used_bytes": used, "days": ["2026-12-29"]
        }))
        .expect("a recorder")
    }

    fn ids(ask: &RecorderAsk) -> Vec<String> {
        let mut b = Builder::window();
        recorder_part(&mut b, &recorder(9_000_000_000), ask);
        b.finish().blocks.into_iter().map(|b| b.id).collect()
    }

    #[::core::prelude::v1::test]
    fn a_limit_that_deletes_days_asks_first() {
        assert!(!ids(&RecorderAsk::default()).contains(&"recorder-agree".to_owned()));
        let ask = RecorderAsk {
            sure: Some(5_000_000_000),
            ..RecorderAsk::default()
        };
        let ids = ids(&ask);
        assert!(ids.contains(&"recorder-sure".to_owned()));
        assert!(ids.contains(&"recorder-agree".to_owned()));
        // The press itself never sends such a limit.
        let source = include_str!("data.rs");
        let asks = "} else if data::deletes(now, limit) {\n                \
                    self.data.recorder.sure = Some(limit);";
        assert_eq!(source.matches(asks).count(), 1);
    }

    #[::core::prelude::v1::test]
    fn signed_out_offers_the_system_section_and_the_engine_settings() {
        let mut b = Builder::window();
        signed_out(&mut b, LinkState::SessionEnded);
        engine_part(&mut b, Section::Data);
        let page = b.finish();
        assert!(matches!(
            &page.blocks[0].part,
            Block::Heading { text, .. } if text == w::SESSION_ENDED
        ));
        assert!(page.blocks.iter().any(|b| b.id == "data-open-system"));
        assert!(page.blocks.iter().any(|b| b.id.starts_with("engine-")));
    }
}
