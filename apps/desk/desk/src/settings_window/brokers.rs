//! Settings, Brokers: the broker accounts kept in the engine's vault and
//! whether each is signed in, the brokers FlintTrade has adapters for, and
//! their API rate limits, read from the engine on this computer while the
//! section is open. Connecting an account, signing in again and removing
//! one are in [`super::broker_sign_in`].
//!
//! It replaces the React terminal's Brokers page and its Accounts screen
//! (the one that took over from Ditto); `docs/desk-brokers.md` lists what
//! was kept, merged and cut. Four reads, with the session the System
//! section signs in with:
//!
//! - `GET /api/v1/native/brokers`: the brokers and which are open for
//!   sign-in;
//! - `GET /api/v1/native/accounts`: the vault's accounts;
//! - `GET /api/v1/accounts/status`: each account's sign-in state;
//! - `GET /v1/rate-limits`: the limits in force.
//!
//! None of these answers carries a credential, a broker session or a
//! secret, and the desk reads no field that could. Account ids are shown by
//! their last characters only. Setting the primary account and changing
//! limits stay in the terminal for now, and nothing here sends, changes or
//! cancels an order. Without a session (signed out, engine not running) the
//! section says so and shows no account at all; it never makes one up.

use flinttrade_desk_core::held_since;
use flinttrade_screens::tracking::{
    Tone as PageTone,
    board::{Cell, Table},
    page::Look,
};
use flinttrade_view::brokers::{
    AccountRow, BrokerRow, Brokers, LimitRow, broker_name, holds_dollars,
};
use flinttrade_view::en_in;
use flinttrade_view::engine::VaultAccounts;
use flinttrade_view::system::Tone;
use flinttrade_view::words::{
    self, broker_sign_in as sign_in, brokers as w, charges, held_since as since_words, selling,
};
use gpui_kit::*;

use super::approve::{self, approve_page};
use super::broker_sign_in::{again_press, connect_press, remove_press, sign_in_page};
use super::brokerage::{open_press, rates_page};
use super::upkeep::address_part;
use super::{SettingsView, later, press};
use crate::engine::{
    LinkState, POLL, Reader,
    client::{BrokerSnapshot, LinkError, Part},
    now_ist,
};
use crate::page::{Builder, button, column, note, noted, state_tone};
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

impl BrokersRead {
    /// What was last read.
    pub(super) fn snapshot(&self) -> Option<&BrokerSnapshot> {
        self.read.as_ref().map(|(_, snapshot)| snapshot)
    }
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
            self.leave_sign_in();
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
                self.leave_sign_in();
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

    /// The section: the notes, Refresh and when it was read, then what
    /// was read, or why there is nothing to show.
    pub(super) fn brokers_page(&self, b: &mut Builder, cx: &App) {
        let link = self.engine_link(cx);
        let state = link.read(cx).state();
        let Some(reader) = link.read(cx).reader() else {
            signed_out(b, "brokers", state);
            return;
        };
        if let Some(sign_in) = &self.sign_in {
            sign_in_page(b, sign_in);
            return;
        }
        if let Some(rates) = &self.brokerage {
            rates_page(b, rates);
            return;
        }
        if let Some(approving) = &self.approving {
            approve_page(b, approving);
            return;
        }
        let snapshot = self
            .brokers
            .read
            .as_ref()
            .filter(|(g, _)| *g == reader.generation)
            .map(|(_, s)| s);
        let mut actions = vec![button(
            press::BROKERS_REFRESH,
            w::REFRESH,
            Look::Outline,
            self.brokers.reading.is_some(),
        )];
        if let Some(snapshot) = snapshot {
            actions.push(note(
                w::read_at(&en_in::clock(snapshot.read_at)),
                PageTone::Muted,
            ));
        }
        b.quiet("brokers-live", w::LIVE_NOTE)
            .controls("brokers-actions", actions);
        if self.brokers.unreadable {
            b.warning("brokers-unreadable", w::UNREADABLE);
        }
        match snapshot {
            Some(snapshot) => {
                let since = self.desk.read(cx).account_changes.read(cx).rows();
                snapshot_parts(b, snapshot, &since);
            }
            None => {
                b.quiet("brokers-reading", w::READING);
            }
        }
        address_part(b, &self.upkeep);
        later(
            b,
            "brokers-later",
            w::LATER_HEADING,
            w::LATER_DETAIL,
            &[w::LATER_PRIMARY, w::LATER_LIMITS],
        );
    }

    /// Reads again now, unless a read is on its way.
    pub(super) fn refresh_brokers(&mut self, cx: &mut Context<'_, Self>) {
        if self.brokers.reading.is_none() {
            self.read_brokers(cx);
        }
    }
}

/// What shows when there is no session: why, and the way to System.
fn signed_out(b: &mut Builder, id: &str, state: LinkState) {
    let (headline, detail) = match state {
        LinkState::NotRunning => (w::NOT_RUNNING, w::NOT_RUNNING_DETAIL),
        LinkState::SessionEnded => (w::SESSION_ENDED, w::SESSION_ENDED_DETAIL),
        _ => (w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL),
    };
    b.heading(&format!("{id}-headline"), headline, None)
        .text(&format!("{id}-why"), detail, PageTone::Muted)
        .controls(
            &format!("{id}-open-system"),
            vec![button(
                press::OPEN_SYSTEM,
                w::OPEN_SYSTEM,
                Look::Primary,
                false,
            )],
        );
}

/// The figures, the accounts, the brokers and the limits, as read.
fn snapshot_parts(b: &mut Builder, snapshot: &BrokerSnapshot, since: &[held_since::Row]) {
    let model = Brokers {
        catalogue: snapshot.catalogue.read(),
        accounts: snapshot.accounts.read(),
        status: snapshot.status.read(),
        limits: snapshot.limits.read(),
    };
    let tiles = model.tiles();
    if !tiles.is_empty() {
        b.tiles("brokers-tiles", &tiles);
    }

    let account_rows = model.account_rows();
    b.heading("accounts", w::ACCOUNTS_HEADING, None)
        .quiet("accounts-detail", w::ACCOUNTS_DETAIL);
    if snapshot.accounts == Part::NotOpen {
        b.warning("vault-closed", w::VAULT_CLOSED);
    }
    let refused = snapshot.accounts == Part::NotAllowed && snapshot.status == Part::NotAllowed;
    if refused {
        b.quiet("accounts-refused", w::NOT_ALLOWED);
    } else if account_rows.is_empty() {
        b.quiet("accounts-none", w::NO_ACCOUNTS);
    } else {
        account_list(b, &account_rows, snapshot.accounts.read());
        let untried = model.untried();
        if !untried.is_empty() {
            b.quiet("accounts-untried", w::not_tried_here(&untried));
        }
        let dollars = snapshot.accounts.read().and_then(|list| {
            let mut all = list.accounts.iter();
            all.find(|account| holds_dollars(&account.adapter_id))
        });
        if let Some(account) = dollars {
            let broker = broker_name(&account.adapter_id);
            b.quiet("accounts-dollars", w::in_dollars(broker));
        }
        held_since_part(b, since);
    }

    b.heading("catalogue", w::BROKERS_HEADING, None)
        .quiet("catalogue-detail", w::BROKERS_DETAIL);
    match &snapshot.catalogue {
        Part::Read(_) => {
            let rows = model.broker_rows();
            if rows.is_empty() {
                b.quiet("catalogue-none", w::NO_BROKERS);
            } else {
                broker_list(b, &rows);
            }
        }
        Part::NotAllowed => {
            b.quiet("catalogue-refused", w::NOT_ALLOWED);
        }
        Part::NotOpen => {
            b.quiet("catalogue-closed", w::NOT_OPEN);
        }
    }

    b.heading("limits", w::LIMITS_HEADING, None)
        .quiet("limits-detail", w::LIMITS_DETAIL);
    match &snapshot.limits {
        Part::Read(_) => {
            let rows = model.limit_rows();
            if rows.is_empty() {
                b.quiet("limits-none", w::NO_LIMITS);
            } else {
                limit_table(b, &rows);
            }
        }
        Part::NotAllowed => {
            b.quiet("limits-refused", w::NOT_ALLOWED);
        }
        Part::NotOpen => {
            b.quiet("limits-closed", w::NOT_OPEN);
        }
    }
    b.quiet("order-cap", w::ORDER_CAP_NOTE)
        .quiet("data-off", w::DATA_OFF_NOTE);
}

/// What changed on each account while FlintTrade was not looking.
fn held_since_part(b: &mut Builder, rows: &[held_since::Row]) {
    if rows.is_empty() {
        return;
    }
    let row = |row: &held_since::Row| {
        let mut words = row.changes.iter().map(String::as_str).collect::<Vec<_>>();
        if words.is_empty() {
            words.push(row.state.as_str());
        }
        let tone = if row.changes.is_empty() {
            PageTone::Muted
        } else {
            PageTone::Warn
        };
        vec![
            noted(row.account.as_str(), row.since.clone(), PageTone::Plain),
            noted(words.join("; "), None, tone),
        ]
    };
    b.heading("held-since", since_words::HEADING, None)
        .quiet("held-since-detail", since_words::DETAIL)
        .table(
            "held-since-rows",
            Table {
                columns: vec![column("", 260.0, false), column("", 410.0, true)],
                rows: rows.iter().map(row).collect(),
            },
        );
}

/// Words joined with a middle dot, the empty ones left out.
fn joined<'a>(parts: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let kept: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    (!kept.is_empty()).then(|| kept.join(" · "))
}

/// One row per account: its name and tags over its broker and masked id,
/// then its state over why, signing in again where that is what it needs or
/// approving sales where it is signed in, its brokerage, and removing it.
fn account_list(b: &mut Builder, rows: &[AccountRow], vault: Option<&VaultAccounts>) {
    // Only the vault's own list can be acted on: the rows follow its order.
    let held = |i: usize| vault.and_then(|list| list.accounts.get(i));
    b.table(
        "accounts-rows",
        Table {
            columns: vec![
                column("", 170.0, false),
                column("", 210.0, true),
                column("", 120.0, false),
                column("", 95.0, false),
                column("", 85.0, false),
            ],
            rows: rows
                .iter()
                .enumerate()
                .map(|(i, row)| {
                    let title = std::iter::once(row.title.as_str())
                        .chain(row.tags.iter().copied())
                        .collect::<Vec<_>>()
                        .join(" · ");
                    vec![
                        noted(
                            title,
                            joined([row.broker.as_str(), row.id.as_str()]),
                            PageTone::Plain,
                        ),
                        noted(
                            row.state,
                            joined([row.detail.as_deref().or(row.next).unwrap_or_default()]),
                            state_tone(row.tone),
                        ),
                        held(i).map_or_else(Cell::default, |_| {
                            if row.next.is_some() {
                                Cell::press(sign_in::SIGN_IN_AGAIN, again_press(i))
                            } else {
                                Cell::press(selling::APPROVE, approve::open_press(i))
                            }
                        }),
                        held(i).map_or_else(Cell::default, |_| {
                            Cell::press(charges::BROKERAGE, open_press(i))
                        }),
                        held(i).map_or_else(Cell::default, |_| {
                            Cell::press(sign_in::REMOVE, remove_press(i))
                        }),
                    ]
                })
                .collect(),
        },
    );
}

/// One row per broker: its name over its exchanges, how to sign in or what
/// keeps it closed, whether live orders need a fixed address, and Connect.
fn broker_list(b: &mut Builder, rows: &[BrokerRow]) {
    b.table(
        "catalogue-rows",
        Table {
            columns: vec![
                column(words::system::BROKER, 200.0, false),
                column(w::SIGN_IN_WITH, 210.0, true),
                column("", 200.0, false),
                column("", 90.0, false),
            ],
            rows: rows
                .iter()
                .map(|row| {
                    let ways = if row.open {
                        noted(row.methods.join(", "), None, PageTone::Plain)
                    } else {
                        let waiting = (!row.waiting_on.is_empty())
                            .then(|| format!("{} {}", w::WAITING_ON, row.waiting_on.join("; ")));
                        noted(row.state, waiting, state_tone(row.tone))
                    };
                    vec![
                        noted(
                            row.name.clone(),
                            (!row.exchanges.is_empty()).then(|| row.exchanges.clone()),
                            PageTone::Plain,
                        ),
                        ways,
                        noted(
                            row.tags.join(", "),
                            // The SDK is said only when it stands in the way.
                            joined([
                                if row.untried { w::NOT_TRIED } else { "" },
                                if matches!(row.sdk_tone, Tone::Warn | Tone::Bad) {
                                    row.sdk.as_str()
                                } else {
                                    ""
                                },
                            ]),
                            PageTone::Muted,
                        ),
                        if row.open {
                            Cell::press(sign_in::CONNECT, connect_press(&row.adapter))
                        } else {
                            Cell::default()
                        },
                    ]
                })
                .collect(),
        },
    );
}

/// Orders, data and quotes a second, by broker.
fn limit_table(b: &mut Builder, rows: &[LimitRow]) {
    let quotes = rows.iter().any(|r| r.quotes.is_some());
    let mut columns = vec![
        column(words::system::BROKER, 160.0, false),
        column(w::ORDERS, 170.0, false),
        column(w::DATA, 170.0, false),
    ];
    if quotes {
        columns.push(column(w::QUOTES, 170.0, false));
    }
    b.table(
        "limits-rows",
        Table {
            columns,
            rows: rows
                .iter()
                .map(|row| {
                    let mut cells = vec![
                        Cell::plain(row.broker.clone()),
                        Cell::plain(row.orders.clone()),
                        Cell::plain(row.data.clone()),
                    ];
                    if quotes {
                        cells.push(Cell::plain(row.quotes.clone().unwrap_or_default()));
                    }
                    cells
                })
                .collect(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn joined_words_leave_out_the_empty_ones() {
        assert_eq!(
            joined(["Zerodha", "", "…4821"]).as_deref(),
            Some("Zerodha · …4821")
        );
        assert_eq!(joined(["", ""]), None);
    }

    #[::core::prelude::v1::test]
    fn signed_out_offers_the_system_section() {
        let mut b = Builder::window();
        signed_out(&mut b, "brokers", LinkState::NotRunning);
        let page = b.finish();
        assert!(page.blocks.iter().any(|b| b.id == "brokers-open-system"));
    }
}
