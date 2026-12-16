//! Settings, Brokers: the broker accounts kept in the engine's vault and
//! whether each is signed in, the brokers FlintTrade has adapters for, and
//! their API rate limits, read from the engine on this computer while the
//! section is open.
//!
//! It replaces the React terminal's Brokers page and its Accounts screen
//! (the one that took over from Ditto); `docs/desk-brokers.md` lists what
//! was kept, merged and cut. Four reads, with the session the System
//! section signs in with, and nothing written:
//!
//! - `GET /api/v1/native/brokers`: the brokers and which are open for
//!   sign-in;
//! - `GET /api/v1/native/accounts`: the vault's accounts;
//! - `GET /api/v1/accounts/status`: each account's sign-in state;
//! - `GET /v1/rate-limits`: the limits in force.
//!
//! None of these answers carries a credential, a broker session or a
//! secret, and the desk reads no field that could. Account ids are shown by
//! their last characters only. Connecting, signing in again, setting the
//! primary account, removing an account and changing limits stay in the
//! terminal for now, and nothing here sends, changes or cancels an order.
//! Without a session (Demo, signed out, engine not running) the section
//! says so and shows no account at all; it never makes one up.

use flinttrade_view::brokers::{AccountRow, BrokerRow, Brokers, LimitRow};
use flinttrade_view::en_in;
use flinttrade_view::system::{Line, Tone};
use flinttrade_view::words::{self, brokers as w};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use super::{SettingsView, field, note};
use crate::engine::{
    LinkState, POLL, Reader,
    client::{BrokerSnapshot, LinkError, Part},
    now_ist,
};
use crate::settings_panel::Section;

/// What the section last read, and its reading loop.
#[derive(Default)]
pub struct BrokersRead {
    /// The last answer, with the link generation it was read with.
    read: Option<(u64, BrokerSnapshot)>,
    /// A read the engine answered in a way the desk could not read.
    unreadable: bool,
    reading: Option<Task<()>>,
    poll: Option<Task<()>>,
}

impl SettingsView {
    /// Reads the brokers every [`POLL`] while Brokers is shown, and stops
    /// (forgetting what was read) when another section is.
    pub(super) fn sync_brokers_poll(&mut self, cx: &mut Context<'_, Self>) {
        if self.section(cx) != Section::Brokers {
            self.brokers.poll = None;
            self.brokers.reading = None;
            self.brokers.read = None;
            self.brokers.unreadable = false;
            return;
        }
        if self.brokers.poll.is_some() {
            return;
        }
        self.brokers.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |this, cx| this.read_brokers(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }

    /// Follows the link: reads again when the session changed, and forgets
    /// what was read when there is none, so a signed-out desk shows no
    /// account.
    pub(super) fn follow_brokers(&mut self, cx: &mut Context<'_, Self>) {
        if self.section(cx) != Section::Brokers {
            return;
        }
        let reader = self.engine_link(cx).read(cx).reader();
        match reader {
            Some(reader) => {
                let current = self.brokers.read.as_ref().map(|(g, _)| *g);
                if current != Some(reader.generation) && self.brokers.reading.is_none() {
                    self.read_brokers(cx);
                }
            }
            None => {
                self.brokers.read = None;
                self.brokers.reading = None;
                self.brokers.unreadable = false;
            }
        }
    }

    /// The reader for a request, or `None` with the link asked to look
    /// again (a session that ran out is noticed there).
    fn brokers_reader(&self, cx: &mut Context<'_, Self>) -> Option<Reader> {
        let link = self.engine_link(cx);
        let reader = link.read(cx).reader();
        if reader.is_none() {
            link.update(cx, |link, cx| link.refresh(cx));
        }
        reader
    }

    fn read_brokers(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.brokers_reader(cx) else {
            self.brokers.read = None;
            cx.notify();
            return;
        };
        let generation = reader.generation;
        let now = now_ist();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.brokers(&reader.session, now) });
        self.brokers.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.brokers.reading = None;
                this.brokers_answer(generation, result, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn brokers_answer(
        &mut self,
        generation: u64,
        result: Result<BrokerSnapshot, LinkError>,
        cx: &mut Context<'_, Self>,
    ) {
        let link = self.engine_link(cx);
        let current = link.read(cx).reader().map(|r| r.generation);
        if current != Some(generation) {
            return;
        }
        match result {
            Ok(snapshot) => {
                self.brokers.unreadable = false;
                self.brokers.read = Some((generation, snapshot));
            }
            Err(error) => {
                self.brokers.unreadable = matches!(error, LinkError::Unreadable(_));
                link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
            }
        }
    }

    pub(super) fn brokers_section(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        let link = self.engine_link(cx);
        let state = link.read(cx).state();
        let reader = link.read(cx).reader();
        let Some(reader) = reader else {
            return self.brokers_empty(state, cx);
        };
        let snapshot = self
            .brokers
            .read
            .as_ref()
            .filter(|(g, _)| *g == reader.generation)
            .map(|(_, s)| s.clone());
        let reading = self.brokers.reading.is_some();
        let theme = cx.theme().clone();
        let mut actions = h_flex().gap_2().items_center().child(
            Button::new("brokers-refresh")
                .small()
                .outline()
                .label(w::REFRESH)
                .disabled(reading)
                .on_click(cx.listener(|this, _, _, cx| this.read_brokers(cx))),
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
            .id("brokers")
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(note(w::LIVE_NOTE, cx))
                    .child(note(w::READ_ONLY_NOTE, cx)),
            )
            .child(actions);
        if self.brokers.unreadable {
            body = body.child(warning(w::UNREADABLE, cx));
        }
        match &snapshot {
            Some(snapshot) => body = body.children(snapshot_parts(snapshot, cx)),
            None => body = body.child(note(w::READING, cx)),
        }
        body.child(later(cx)).into_any_element()
    }

    /// What shows when there is no session: why, and the way to System.
    fn brokers_empty(&self, state: LinkState, cx: &mut Context<'_, Self>) -> AnyElement {
        let (headline, detail) = match state {
            LinkState::NotRunning => (w::NOT_RUNNING, w::NOT_RUNNING_DETAIL),
            LinkState::SessionEnded => (w::SESSION_ENDED, w::SESSION_ENDED_DETAIL),
            _ => (w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL),
        };
        v_flex()
            .id("brokers-empty")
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
                    Button::new("brokers-open-system")
                        .small()
                        .primary()
                        .label(w::OPEN_SYSTEM)
                        .on_click(cx.listener(|this, _, _, cx| this.show(Section::System, cx))),
                ),
            )
            .into_any_element()
    }
}

/// The figures, the accounts, the brokers and the limits, as read.
fn snapshot_parts(snapshot: &BrokerSnapshot, cx: &App) -> Vec<AnyElement> {
    let model = Brokers {
        catalogue: snapshot.catalogue.read(),
        accounts: snapshot.accounts.read(),
        status: snapshot.status.read(),
        limits: snapshot.limits.read(),
    };
    let mut parts = Vec::new();
    let tiles = model.tiles();
    if !tiles.is_empty() {
        parts.push(tile_grid(&tiles, cx).into_any_element());
    }

    let account_rows = model.account_rows();
    let mut accounts = v_flex().gap_1p5().child(note(w::ACCOUNTS_DETAIL, cx));
    if snapshot.accounts == Part::NotOpen {
        accounts = accounts.child(warning(w::VAULT_CLOSED, cx));
    }
    let refused = snapshot.accounts == Part::NotAllowed && snapshot.status == Part::NotAllowed;
    accounts = if refused {
        accounts.child(note(w::NOT_ALLOWED, cx))
    } else if account_rows.is_empty() {
        accounts.child(note(w::NO_ACCOUNTS, cx))
    } else {
        accounts.child(account_list(&account_rows, cx))
    };
    parts.push(field(w::ACCOUNTS_HEADING, accounts, cx).into_any_element());

    let brokers =
        v_flex()
            .gap_1p5()
            .child(note(w::BROKERS_DETAIL, cx))
            .child(match &snapshot.catalogue {
                Part::Read(_) => {
                    let rows = model.broker_rows();
                    if rows.is_empty() {
                        note(w::NO_BROKERS, cx).into_any_element()
                    } else {
                        broker_list(&rows, cx).into_any_element()
                    }
                }
                Part::NotAllowed => note(w::NOT_ALLOWED, cx).into_any_element(),
                Part::NotOpen => note(w::NOT_OPEN, cx).into_any_element(),
            });
    parts.push(field(w::BROKERS_HEADING, brokers, cx).into_any_element());

    let limits = v_flex()
        .gap_1p5()
        .child(note(w::LIMITS_DETAIL, cx))
        .child(match &snapshot.limits {
            Part::Read(_) => {
                let rows = model.limit_rows();
                if rows.is_empty() {
                    note(w::NO_LIMITS, cx).into_any_element()
                } else {
                    limit_table(&rows, cx).into_any_element()
                }
            }
            Part::NotAllowed => note(w::NOT_ALLOWED, cx).into_any_element(),
            Part::NotOpen => note(w::NOT_OPEN, cx).into_any_element(),
        })
        .child(note(w::ORDER_CAP_NOTE, cx))
        .child(note(w::DATA_OFF_NOTE, cx));
    parts.push(field(w::LIMITS_HEADING, limits, cx).into_any_element());
    parts
}

/// What stays in the terminal for now, listed so nobody looks for it here.
fn later(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let items = [
        w::LATER_CONNECT,
        w::LATER_RECONNECT,
        w::LATER_PRIMARY,
        w::LATER_DISCONNECT,
        w::LATER_LIMITS,
    ];
    field(
        w::LATER_HEADING,
        v_flex().gap_1p5().child(note(w::LATER_DETAIL, cx)).child(
            v_flex()
                .id("brokers-later")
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

fn badge(text: &'static str, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex_none()
        .px_1p5()
        .rounded(theme.radius)
        .bg(theme.muted)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(text)
}

/// The figures over the lists.
fn tile_grid(tiles: &[Line], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    h_flex()
        .id("brokers-tiles")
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

/// One line per account: its name, broker and masked id, then its state.
fn account_list(rows: &[AccountRow], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    v_flex()
        .id("brokers-accounts")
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
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(row.title.clone()),
                                )
                                .children(row.tags.iter().map(|&tag| badge(tag, cx))),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(row.broker.clone())
                                .child(
                                    div()
                                        .font_family(theme.mono_font_family.clone())
                                        .child(row.id.clone()),
                                ),
                        ),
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
                        .when_some(row.detail.clone(), |this, detail| {
                            this.child(quiet(detail, cx))
                        })
                        .when_some(row.next, |this, next| this.child(quiet(next, cx))),
                )
        }))
}

/// One block per broker: open or not, how to sign in, and its SDK.
fn broker_list(rows: &[BrokerRow], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    let fact = |label: &'static str, value: String, tone: Tone| {
        h_flex()
            .gap_3()
            .text_xs()
            .child(
                div()
                    .w(px(90.))
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(tone_colour(tone, cx))
                    .child(value),
            )
    };
    v_flex()
        .id("brokers-catalogue")
        .children(rows.iter().map(|row| {
            v_flex()
                .py_1p5()
                .gap_0p5()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .w(px(140.))
                                .flex_none()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(row.name.clone()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(tone_colour(row.tone, cx))
                                .child(row.state),
                        )
                        .children(row.tags.iter().map(|&tag| badge(tag, cx)))
                        .child(quiet(row.accounts.clone(), cx)),
                )
                .when(!row.waiting_on.is_empty(), |this| {
                    this.child(fact(w::WAITING_ON, row.waiting_on.join("; "), Tone::Warn))
                })
                .when(!row.methods.is_empty(), |this| {
                    this.child(fact(w::SIGN_IN_WITH, row.methods.join(", "), Tone::Plain))
                })
                .when(!row.exchanges.is_empty(), |this| {
                    this.child(fact(w::EXCHANGES, row.exchanges.clone(), Tone::Plain))
                })
                .child(fact(w::SDK, row.sdk.clone(), row.sdk_tone))
        }))
}

/// Orders, data and quotes a second, by broker.
fn limit_table(rows: &[LimitRow], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let quotes = rows.iter().any(|r| r.quotes.is_some());
    let cell = |text: String, width: f32| div().w(px(width)).flex_none().child(text);
    let head = h_flex()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(cell(words::system::BROKER.into(), 160.))
        .child(cell(w::ORDERS.into(), 170.))
        .child(cell(w::DATA.into(), 170.))
        .when(quotes, |this| this.child(cell(w::QUOTES.into(), 170.)));
    v_flex()
        .id("brokers-limits")
        .child(head)
        .children(rows.iter().map(|row| {
            h_flex()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
                .child(cell(row.broker.clone(), 160.))
                .child(cell(row.orders.clone(), 170.))
                .child(cell(row.data.clone(), 170.))
                .when(quotes, |this| {
                    this.child(cell(row.quotes.clone().unwrap_or_default(), 170.))
                })
        }))
}
