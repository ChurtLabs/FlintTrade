//! Settings, Data: what the engine keeps on this computer, read from the
//! engine while the section is open. Its stores and disk, tick capture, the
//! local price store and the recorded datasets.
//!
//! It replaces the React terminal's Data settings page and its Local data
//! panel, and the read half of its dataset controls; `docs/desk-data.md`
//! lists what was kept, merged and cut. Four reads, with the session the
//! System section signs in with, and nothing written:
//!
//! - `GET /api/v1/health`: the stores and the disk, as System shows them;
//! - `GET /api/v1/data/ticks/status`: tick capture's state, counts and
//!   symbols;
//! - `GET /v1/historify/bars/summary`: the local price store, by bar
//!   length;
//! - `GET /api/v1/data/datasets`: the recorded histories and the native
//!   feeds.
//!
//! None of these downloads, records, compacts or deletes anything, and
//! nothing here sends, changes or cancels an order. The storage folders,
//! dataset leases, the download list, history downloads, expired option
//! chains and backups stay in the terminal for now. Without a session
//! (signed out, engine not running) the section says so and shows no
//! figure at all; it never makes one up.

use flinttrade_screens::tracking::{
    Tone as PageTone,
    board::{Cell, Table},
    page::Look,
};
use flinttrade_view::data::{Data, DatasetRow, StoreRow, TickCapture};
use flinttrade_view::en_in;
use flinttrade_view::system::{Line, Tone};
use flinttrade_view::words::data as w;
use gpui_kit::*;

use super::{SettingsView, engine_part, later, press};
use crate::engine::{
    LinkState, POLL, Reader,
    client::{DataSnapshot, LinkError, Part},
    now_ist,
};
use crate::page::{Builder, button, column, note, noted, state_tone};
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
            }
        }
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
            Some(snapshot) => snapshot_parts(b, snapshot),
            None => {
                b.quiet("data-reading", w::READING);
            }
        }
        later(
            b,
            "data-later",
            w::LATER_HEADING,
            w::LATER_DETAIL,
            &[
                w::LATER_FOLDERS,
                w::LATER_LEASES,
                w::LATER_DOWNLOAD_LIST,
                w::LATER_DOWNLOADS,
                w::LATER_EXPIRED_CHAINS,
                w::LATER_BACKUPS,
            ],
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

/// The figures, the storage, tick capture, the price store and the
/// datasets, as read.
fn snapshot_parts(b: &mut Builder, snapshot: &DataSnapshot) {
    let model = Data {
        health: Some(&snapshot.health),
        ticks: snapshot.ticks.read(),
        store: snapshot.store.read(),
        datasets: snapshot.datasets.read(),
    };
    let tiles = model.tiles();
    if !tiles.is_empty() {
        b.tiles("data-tiles", &tiles);
    }
    b.heading("storage", w::STORAGE_HEADING, None)
        .quiet("storage-detail", w::STORAGE_DETAIL)
        .line_list("storage-lines", &model.storage());

    b.heading("ticks", w::TICKS_HEADING, None)
        .quiet("ticks-detail", w::TICKS_DETAIL);
    match (&snapshot.ticks, model.tick_capture()) {
        (Part::Read(_), Some(capture)) => tick_part(b, &capture),
        (Part::NotAllowed, _) => {
            b.quiet("ticks-refused", w::NOT_ALLOWED);
        }
        _ => {
            b.quiet("ticks-closed", w::NOT_OPEN);
        }
    }

    b.heading("store", w::STORE_HEADING, None)
        .quiet("store-detail", w::STORE_DETAIL);
    match &snapshot.store {
        Part::Read(_) => {
            let rows = model.store_rows();
            if rows.is_empty() {
                b.quiet("store-empty", w::STORE_EMPTY);
            } else {
                store_table(b, &rows);
            }
        }
        Part::NotAllowed => {
            b.quiet("store-refused", w::NOT_ALLOWED);
        }
        Part::NotOpen => {
            b.quiet("store-closed", w::NOT_OPEN);
        }
    }

    b.heading("datasets", w::DATASETS_HEADING, None)
        .quiet("datasets-detail", w::DATASETS_DETAIL);
    match &snapshot.datasets {
        Part::Read(_) => {
            let rows = model.dataset_rows();
            if model.no_histories() {
                b.quiet("datasets-none", w::NO_HISTORIES);
            }
            if !rows.is_empty() {
                dataset_list(b, &rows);
            }
        }
        Part::NotAllowed => {
            b.quiet("datasets-refused", w::NOT_ALLOWED);
        }
        Part::NotOpen => {
            b.quiet("datasets-closed", w::NOT_OPEN);
        }
    }
}

/// Tick capture: its state, why, its counts, the symbols and any fault.
fn tick_part(b: &mut Builder, capture: &TickCapture) {
    b.text("ticks-state", capture.state, state_tone(capture.tone));
    if let Some(detail) = capture.detail {
        b.quiet("ticks-why", detail);
    }
    if !capture.counts.is_empty() {
        let symbols = if capture.symbols.is_empty() {
            w::NO_SYMBOLS.to_owned()
        } else {
            capture.symbols.join(", ")
        };
        let mut lines = capture.counts.clone();
        lines.push(Line {
            label: w::CAPTURED,
            value: symbols,
            detail: None,
            tone: Tone::Plain,
        });
        b.line_list("ticks-counts", &lines);
    }
    if !capture.faults.is_empty() {
        for (i, fault) in capture.faults.iter().enumerate() {
            b.warning(&format!("ticks-fault-{i}"), *fault);
        }
        b.quiet("ticks-fault-log", w::FAULT_LOG);
    }
}

/// Bars kept, symbols and dates, by bar length.
fn store_table(b: &mut Builder, rows: &[StoreRow]) {
    b.table(
        "store-rows",
        Table {
            columns: vec![
                column(w::BAR_LENGTH, 120.0, false),
                column(w::ROWS, 120.0, false),
                column(w::SYMBOLS, 90.0, false),
                column(w::SPAN, 240.0, true),
            ],
            rows: rows
                .iter()
                .map(|row| {
                    vec![
                        Cell::plain(row.bars.clone()),
                        Cell::plain(row.rows.clone()),
                        Cell::plain(row.symbols.clone()),
                        Cell::plain(row.span.clone()),
                    ]
                })
                .collect(),
        },
    );
}

/// One row per dataset: what it is, then its state and coverage.
fn dataset_list(b: &mut Builder, rows: &[DatasetRow]) {
    b.table(
        "datasets-rows",
        Table {
            columns: vec![column("", 280.0, false), column("", 260.0, true)],
            rows: rows
                .iter()
                .map(|row| {
                    vec![
                        noted(row.title.clone(), Some(row.detail.clone()), PageTone::Plain),
                        noted(row.state, row.coverage.clone(), state_tone(row.tone)),
                    ]
                })
                .collect(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::Part as Block;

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
