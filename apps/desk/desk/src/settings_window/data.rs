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
//! (Demo, signed out, engine not running) the section says so and shows no
//! figure at all; it never makes one up.

use flinttrade_view::data::{Data, DatasetRow, StoreRow, TickCapture};
use flinttrade_view::en_in;
use flinttrade_view::system::{Line, Tone};
use flinttrade_view::words::data as w;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use super::{SettingsView, engine_part, field, note};
use crate::engine::{
    LinkState, POLL, Reader,
    client::{DataSnapshot, LinkError, Part},
    now_ist,
};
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
    pub(super) fn data_section(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        let link = self.engine_link(cx);
        let state = link.read(cx).state();
        let reader = link.read(cx).reader();
        let Some(reader) = reader else {
            return self.data_empty(state, cx);
        };
        let snapshot = self
            .data
            .read
            .as_ref()
            .filter(|(g, _)| *g == reader.generation)
            .map(|(_, s)| s.clone());
        let reading = self.data.reading.is_some();
        let theme = cx.theme().clone();
        let mut actions = h_flex().gap_2().items_center().child(
            Button::new("data-refresh")
                .small()
                .outline()
                .label(w::REFRESH)
                .disabled(reading)
                .on_click(cx.listener(|this, _, _, cx| this.read_data(cx))),
        );
        if let Some(snapshot) = &snapshot {
            actions = actions.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(w::read_at(&en_in::clock(snapshot.read_at))),
            );
        }
        let mut body = v_flex()
            .id("engine-data")
            .gap_4()
            .child(note(w::READ_ONLY_NOTE, cx))
            .child(actions);
        if self.data.unreadable {
            body = body.child(warning(w::UNREADABLE, cx));
        }
        match &snapshot {
            Some(snapshot) => body = body.children(snapshot_parts(snapshot, cx)),
            None => body = body.child(note(w::READING, cx)),
        }
        body.child(later(cx)).into_any_element()
    }

    /// What shows when there is no session: why, the way to System, and
    /// the settings the engine holds.
    fn data_empty(&self, state: LinkState, cx: &mut Context<'_, Self>) -> AnyElement {
        let (headline, detail) = match state {
            LinkState::NotRunning => (w::NOT_RUNNING, w::NOT_RUNNING_DETAIL),
            LinkState::SessionEnded => (w::SESSION_ENDED, w::SESSION_ENDED_DETAIL),
            _ => (w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL),
        };
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .id("data-empty")
                    .max_w(px(560.))
                    .gap_2()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(headline),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(detail),
                    )
                    .child(
                        h_flex().pt_2().child(
                            Button::new("data-open-system")
                                .small()
                                .primary()
                                .label(w::OPEN_SYSTEM)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.show(Section::System, cx)),
                                ),
                        ),
                    ),
            )
            .child(engine_part(Section::Data, cx))
            .into_any_element()
    }
}

/// The figures, the storage, tick capture, the price store and the
/// datasets, as read.
fn snapshot_parts(snapshot: &DataSnapshot, cx: &App) -> Vec<AnyElement> {
    let model = Data {
        health: Some(&snapshot.health),
        ticks: snapshot.ticks.read(),
        store: snapshot.store.read(),
        datasets: snapshot.datasets.read(),
    };
    let mut parts = Vec::new();
    let tiles = model.tiles();
    if !tiles.is_empty() {
        parts.push(tile_grid(&tiles, cx).into_any_element());
    }

    let storage = v_flex()
        .gap_1p5()
        .child(note(w::STORAGE_DETAIL, cx))
        .child(line_list("data-storage", &model.storage(), cx));
    parts.push(field(w::STORAGE_HEADING, storage, cx).into_any_element());

    let ticks = v_flex().gap_1p5().child(note(w::TICKS_DETAIL, cx)).child(
        match (&snapshot.ticks, model.tick_capture()) {
            (Part::Read(_), Some(capture)) => tick_part(&capture, cx).into_any_element(),
            (Part::NotAllowed, _) => note(w::NOT_ALLOWED, cx).into_any_element(),
            _ => note(w::NOT_OPEN, cx).into_any_element(),
        },
    );
    parts.push(field(w::TICKS_HEADING, ticks, cx).into_any_element());

    let store = v_flex()
        .gap_1p5()
        .child(note(w::STORE_DETAIL, cx))
        .child(match &snapshot.store {
            Part::Read(_) => {
                let rows = model.store_rows();
                if rows.is_empty() {
                    note(w::STORE_EMPTY, cx).into_any_element()
                } else {
                    store_table(&rows, cx).into_any_element()
                }
            }
            Part::NotAllowed => note(w::NOT_ALLOWED, cx).into_any_element(),
            Part::NotOpen => note(w::NOT_OPEN, cx).into_any_element(),
        });
    parts.push(field(w::STORE_HEADING, store, cx).into_any_element());

    let datasets = v_flex()
        .gap_1p5()
        .child(note(w::DATASETS_DETAIL, cx))
        .child(match &snapshot.datasets {
            Part::Read(_) => {
                let rows = model.dataset_rows();
                v_flex()
                    .gap_1p5()
                    .when(model.no_histories(), |this| {
                        this.child(note(w::NO_HISTORIES, cx))
                    })
                    .when(!rows.is_empty(), |this| this.child(dataset_list(&rows, cx)))
                    .into_any_element()
            }
            Part::NotAllowed => note(w::NOT_ALLOWED, cx).into_any_element(),
            Part::NotOpen => note(w::NOT_OPEN, cx).into_any_element(),
        });
    parts.push(field(w::DATASETS_HEADING, datasets, cx).into_any_element());
    parts
}

/// Tick capture: its state, why, its counts, the symbols and any fault.
fn tick_part(capture: &TickCapture, cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    let symbols = if capture.symbols.is_empty() {
        w::NO_SYMBOLS.to_owned()
    } else {
        capture.symbols.join(", ")
    };
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tone_colour(capture.tone, cx))
                .child(capture.state),
        )
        .when_some(capture.detail, |this, detail| this.child(note(detail, cx)))
        .when(!capture.counts.is_empty(), |this| {
            this.child(line_list("data-ticks", &capture.counts, cx))
                .child(
                    h_flex()
                        .py_1()
                        .gap_3()
                        .text_sm()
                        .child(
                            div()
                                .w(px(240.))
                                .flex_none()
                                .text_color(theme.muted_foreground)
                                .child(w::CAPTURED),
                        )
                        .child(div().flex_1().min_w_0().child(symbols)),
                )
        })
        .when(!capture.faults.is_empty(), |this| {
            this.children(capture.faults.iter().map(|&fault| warning(fault, cx)))
                .child(note(w::FAULT_LOG, cx))
        })
}

/// What stays in the terminal for now, listed so nobody looks for it here.
fn later(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let items = [
        w::LATER_FOLDERS,
        w::LATER_LEASES,
        w::LATER_DOWNLOAD_LIST,
        w::LATER_DOWNLOADS,
        w::LATER_EXPIRED_CHAINS,
        w::LATER_BACKUPS,
    ];
    field(
        w::LATER_HEADING,
        v_flex().gap_1p5().child(note(w::LATER_DETAIL, cx)).child(
            v_flex()
                .id("data-later")
                .children(items.into_iter().map(|item| {
                    div()
                        .py_1()
                        .border_b_1()
                        .border_color(theme.border)
                        .text_sm()
                        .child(item)
                })),
        ),
        cx,
    )
}

fn tone_colour(tone: Tone, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        Tone::Plain => theme.foreground,
        Tone::Good => theme.success,
        Tone::Warn => theme.warning,
        Tone::Bad => theme.danger,
    }
}

fn warning(text: &'static str, cx: &App) -> impl IntoElement {
    div().text_xs().text_color(cx.theme().warning).child(text)
}

fn quiet(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// The figures over the lists.
fn tile_grid(tiles: &[Line], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    h_flex()
        .id("data-tiles")
        .flex_wrap()
        .gap_2()
        .children(tiles.iter().map(|tile| {
            v_flex()
                .w(px(170.))
                .p_2()
                .gap_0p5()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .child(quiet(tile.label, cx))
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(theme.mono_font_family.clone())
                        .text_color(tone_colour(tile.tone, cx))
                        .child(tile.value.clone()),
                )
                .when_some(tile.detail.clone(), |this, detail| {
                    this.child(quiet(detail, cx))
                })
        }))
}

/// Labelled figures, one a line, with a second line where there is one.
fn line_list(id: &'static str, lines: &[Line], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex().id(id).children(lines.iter().map(|line| {
        h_flex()
            .py_1()
            .gap_3()
            .items_start()
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .child(
                div()
                    .w(px(240.))
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .child(line.label),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_color(tone_colour(line.tone, cx))
                            .child(line.value.clone()),
                    )
                    .when_some(line.detail.clone(), |this, detail| {
                        this.child(quiet(detail, cx))
                    }),
            )
    }))
}

/// Bars kept, symbols and dates, by bar length.
fn store_table(rows: &[StoreRow], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let cell = |text: String, width: f32| div().w(px(width)).flex_none().child(text);
    let head = h_flex()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(cell(w::BAR_LENGTH.into(), 120.))
        .child(cell(w::ROWS.into(), 120.))
        .child(cell(w::SYMBOLS.into(), 90.))
        .child(cell(w::SPAN.into(), 240.));
    v_flex()
        .id("data-store")
        .child(head)
        .children(rows.iter().map(|row| {
            h_flex()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
                .child(cell(row.bars.clone(), 120.))
                .child(cell(row.rows.clone(), 120.))
                .child(cell(row.symbols.clone(), 90.))
                .child(cell(row.span.clone(), 240.))
        }))
}

/// One line per dataset: what it is, then its state and coverage.
fn dataset_list(rows: &[DatasetRow], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    v_flex()
        .id("data-datasets")
        .children(rows.iter().map(|row| {
            h_flex()
                .py_1p5()
                .gap_3()
                .items_start()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    v_flex()
                        .w(px(260.))
                        .flex_none()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(row.title.clone()),
                        )
                        .child(quiet(row.detail.clone(), cx)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .text_color(tone_colour(row.tone, cx))
                                .child(row.state),
                        )
                        .when_some(row.coverage.clone(), |this, coverage| {
                            this.child(quiet(coverage, cx))
                        }),
                )
        }))
}
