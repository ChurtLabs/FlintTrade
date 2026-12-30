//! Settings, System: the graphics check, then the engine's health, order
//! latency by broker and the audit log, read from the engine on this
//! computer while the section is open.
//!
//! Read only. Without a session it shows how the link stands and the
//! sign-in form of [`crate::sign_in_window`], which is emptied whenever
//! another section is shown.

use flinttrade_desk_core::first_run::Need;
use flinttrade_screens::tracking::{
    Tone as PageTone,
    board::{Cell, Column, Table},
    page::Look,
};
use flinttrade_view::system::{self as model, LatencyRow, Tone};
use flinttrade_view::words::{first_run as fw, settings as sw, system as w};
use gpui_kit::*;

use super::{SettingsView, press, rows};
use crate::engine::{
    EngineLink, LinkState, POLL,
    client::{Part, Snapshot},
};
use crate::page::{Builder, button, column, note, state_tone};
use crate::settings_panel::{self, Section};
use crate::sign_in_window::{Asked, SignInForm, can_sign_in, link_words};

/// The sign-in form and the section's reading loop.
pub struct SystemForm {
    pub(super) sign_in: SignInForm,
    poll: Option<Task<()>>,
}

impl SystemForm {
    pub fn new() -> Self {
        Self {
            sign_in: SignInForm::new(),
            poll: None,
        }
    }
}

impl SettingsView {
    pub(super) fn engine_link(&self, cx: &App) -> Entity<EngineLink> {
        self.desk.read(cx).engine.clone()
    }

    /// Reads the engine every [`POLL`] while System is shown, and stops when
    /// another section is.
    pub(super) fn sync_system_poll(&mut self, cx: &mut Context<'_, Self>) {
        let showing = self.section(cx) == Section::System;
        if !showing {
            if self.system.poll.take().is_some() {
                self.system.sign_in.clear();
            }
            return;
        }
        if self.system.poll.is_some() {
            return;
        }
        let link = self.engine_link(cx).downgrade();
        self.system.poll = Some(cx.spawn(async move |_, cx| {
            loop {
                if link.update(cx, |link, cx| link.refresh(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }

    pub(super) fn submit_sign_in(&mut self, cx: &mut Context<'_, Self>) {
        let desk = self.desk.read(cx);
        let (asked, link) = (Asked::of(desk, cx), desk.engine.clone());
        self.system.sign_in.submit(asked, &link, cx);
        cx.notify();
    }

    pub(super) fn sign_out_engine(&mut self, cx: &mut Context<'_, Self>) {
        let link = self.engine_link(cx);
        link.update(cx, |link, cx| link.sign_out(cx));
    }

    /// The section: the graphics check, the link, then what was
    /// read.
    pub(super) fn system_page(&self, b: &mut Builder, cx: &App) {
        let graphics = settings_panel::graphics(self.desk.read(cx).gpu.as_ref());
        b.heading("graphics", sw::GRAPHICS, None);
        rows(b, "graphics-rows", &[graphics]);
        let link = LinkView::of(self.engine_link(cx).read(cx));
        b.heading("engine", w::ENGINE, None);
        self.link_part(b, &link, cx);
        // Signed out, the words over the sign-in say what it will show.
        if let (LinkState::SignedIn, Some(snapshot)) = (link.state, &link.snapshot) {
            snapshot_parts(b, snapshot);
        }
    }

    /// Where the link stands, and what can be done from here.
    fn link_part(&self, b: &mut Builder, link: &LinkView, cx: &App) {
        let state = link.state;
        let (headline, detail): (String, Option<&'static str>) = match state {
            LinkState::SignedIn => {
                let mut line = format!(
                    "{} {}",
                    w::SIGNED_IN_AS,
                    link.username.as_deref().unwrap_or(w::BY_ENGINE)
                );
                if let Some(expires) = link.expires {
                    line.push_str(&format!(
                        " · {} {}",
                        w::SESSION_UNTIL,
                        model::moment_words(expires)
                    ));
                }
                (line, Some(w::SIGNED_IN_DETAIL))
            }
            _ => {
                let (words, detail) = link_words(state);
                (words.into(), detail)
            }
        };
        let tone = match state {
            LinkState::SignedIn => Tone::Good,
            LinkState::NotRunning
            | LinkState::NotLocal
            | LinkState::Checking
            | LinkState::SigningIn => Tone::Plain,
            _ => Tone::Warn,
        };
        b.text("link-state", headline, state_tone(tone));
        if let Some(detail) = detail {
            b.quiet("link-detail", detail);
        }
        if can_sign_in(state) {
            let asked = Asked::of(self.desk.read(cx), cx);
            self.system.sign_in.draw(b, asked, None);
        }
        let mut actions = Vec::new();
        if state == LinkState::SignedIn {
            actions.push(button(
                press::ENGINE_SIGN_OUT,
                w::SIGN_OUT,
                Look::Outline,
                false,
            ));
        }
        if link.need.is_some() {
            actions.push(button(press::SET_UP, fw::TITLE, Look::Primary, false));
        }
        if state != LinkState::NotLocal && state != LinkState::SigningIn {
            actions.push(button(
                press::ENGINE_REFRESH,
                w::REFRESH,
                Look::Outline,
                link.busy,
            ));
        }
        if let Some(snapshot) = &link.snapshot {
            actions.push(note(
                format!("{} {}", w::READ_AT, model::moment_words(snapshot.read_at)),
                PageTone::Muted,
            ));
        }
        if !actions.is_empty() {
            b.controls("link-actions", actions);
        }
        let address = link
            .url
            .clone()
            .unwrap_or_else(|| crate::settings::DEFAULT_ENGINE_URL.to_owned());
        b.controls(
            "engine-address",
            vec![
                note(w::ENGINE_ADDRESS, PageTone::Muted),
                note(address, PageTone::Plain),
            ],
        )
        .quiet("engine-address-detail", w::ENGINE_ADDRESS_DETAIL);
    }
}

/// What the section draws from the link, read once per frame.
struct LinkView {
    state: LinkState,
    need: Option<Need>,
    url: Option<String>,
    username: Option<String>,
    expires: Option<flinttrade_core::ist::IstDateTime>,
    busy: bool,
    snapshot: Option<Snapshot>,
}

impl LinkView {
    fn of(link: &EngineLink) -> Self {
        Self {
            state: link.state(),
            need: link.need(),
            url: link.url(),
            username: link.username().map(str::to_owned),
            expires: link.expires(),
            busy: link.busy(),
            snapshot: link.snapshot().cloned(),
        }
    }
}

/// Health, latency, the action log and the order audit, as read.
fn snapshot_parts(b: &mut Builder, snapshot: &Snapshot) {
    let health = model::health(&snapshot.health);
    let mut lines = vec![health.overall.clone()];
    lines.extend(health.lines.iter().cloned());
    b.heading("health", sw::ENGINE_HEALTH, None)
        .line_list("health-lines", &lines);

    if snapshot.latency != Part::NotOpen {
        b.heading("latency", sw::ORDER_LATENCY, None);
    }
    match &snapshot.latency {
        Part::Read(latency) if latency.is_empty() => {
            b.quiet("latency-none", w::NO_LATENCY);
        }
        Part::Read(latency) => latency_table(b, &model::latency(latency)),
        Part::NotAllowed => {
            b.quiet("latency-refused", w::AUDIT_NOT_ALLOWED);
        }
        // This version does not measure it.
        Part::NotOpen => {}
    }

    if snapshot.actions != Part::NotOpen {
        b.heading("actions", w::ACTIONS, None)
            .quiet("actions-detail", w::ACTIONS_DETAIL);
    }
    match &snapshot.actions {
        Part::Read(page) if page.entries.is_empty() => {
            b.quiet("actions-none", w::NO_ACTIONS);
        }
        Part::Read(page) => {
            let rows = model::actions(page)
                .into_iter()
                .map(|r| {
                    vec![
                        Cell::toned(r.time, PageTone::Muted),
                        Cell::toned(r.action, state_tone(r.tone)),
                        Cell::plain(r.by),
                        Cell::plain(r.details),
                    ]
                })
                .collect();
            b.table(
                "actions-rows",
                Table {
                    columns: vec![
                        small(column(w::TIME, 170.0, false)),
                        column(w::ACTION, 170.0, false),
                        column(w::WHO, 90.0, false),
                        small(column(w::DETAILS, 200.0, true)),
                    ],
                    rows,
                },
            );
        }
        Part::NotAllowed => {
            b.quiet("actions-refused", w::AUDIT_NOT_ALLOWED);
        }
        // This version keeps no such log.
        Part::NotOpen => {}
    }

    b.heading("audit", w::ORDER_AUDIT, None)
        .quiet("audit-detail", w::ORDER_AUDIT_DETAIL);
    match &snapshot.audit {
        Part::Read(day) if day.logs.is_empty() => {
            b.quiet("audit-none", w::NO_EVENTS);
        }
        Part::Read(day) => {
            let rows = model::audit(day)
                .into_iter()
                .map(|r| {
                    vec![
                        Cell::toned(r.time, PageTone::Muted),
                        Cell::toned(r.event, state_tone(r.tone)),
                        Cell::plain(r.details),
                    ]
                })
                .collect();
            b.table(
                "audit-rows",
                Table {
                    columns: vec![
                        small(column(w::TIME, 170.0, false)),
                        column(w::EVENT, 170.0, false),
                        small(column(w::DETAILS, 200.0, true)),
                    ],
                    rows,
                },
            );
        }
        Part::NotAllowed => {
            b.quiet("audit-refused", w::AUDIT_NOT_ALLOWED);
        }
        Part::NotOpen => {
            b.quiet("audit-closed", w::AUDIT_NOT_OPEN);
        }
    }
}

/// A column in the small size.
fn small(c: Column) -> Column {
    Column { small: true, ..c }
}

/// A column of figures.
fn figures(c: Column) -> Column {
    Column { numbers: true, ..c }
}

fn latency_table(b: &mut Builder, rows: &[LatencyRow]) {
    b.table(
        "latency-rows",
        Table {
            columns: vec![
                column(w::BROKER, 140.0, false),
                figures(column(w::ORDERS, 70.0, false)),
                figures(column(w::AVERAGE, 90.0, false)),
                figures(column(w::P50, 90.0, false)),
                figures(column(w::P95, 90.0, false)),
                figures(column(w::P99, 90.0, false)),
            ],
            rows: rows
                .iter()
                .map(|row| {
                    vec![
                        Cell::plain(row.broker.clone()),
                        Cell::plain(row.orders.clone()),
                        Cell::plain(row.average.clone()),
                        Cell::plain(row.p50.clone()),
                        Cell::plain(row.p95.clone()),
                        Cell::toned(row.p99.clone(), state_tone(row.tone)),
                    ]
                })
                .collect(),
        },
    );
}
