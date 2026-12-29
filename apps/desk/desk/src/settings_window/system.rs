//! Settings, System: the graphics check, then the engine's health, order
//! latency by broker and the audit log, read from the engine on this
//! computer while the section is open.
//!
//! Read only. Without a session it shows how the link stands, a sign-in
//! form when the engine runs, and the same "set in the engine" list as the
//! other engine sections. The password and authenticator code boxes are
//! the page's masked boxes: the page never sends them text, what is typed
//! is held in a wiped buffer ([`SecretEntry`]) until Sign in hands it to
//! the engine link, and both boxes are emptied then and whenever another
//! section is shown. Neither takes a paste, and neither is ever copied
//! out. Nothing here logs or saves them.

use flinttrade_desk_core::first_run::Need;
use flinttrade_screens::tracking::{
    Tone as PageTone,
    board::{Cell, Column, Table},
    page::{Field, Look},
};
use flinttrade_view::system::{self as model, LatencyRow, Tone};
use flinttrade_view::words::{first_run as fw, settings as sw, system as w};
use gpui_kit::*;
use zeroize::Zeroize as _;

use super::{SettingsView, engine_part, press, rows};
use crate::engine::{
    EngineLink, LinkState, POLL, SignInNote,
    client::{Part, Snapshot},
    entry::{Kind, SecretEntry},
};
use crate::page::{Builder, button, column, note, state_tone};
use crate::settings_panel::{self, Section};

/// The sign-in form's typed values and the section's reading loop.
pub struct SystemForm {
    password: SecretEntry,
    code: SecretEntry,
    /// Moves when both boxes should empty.
    reset: u64,
    poll: Option<Task<()>>,
}

impl SystemForm {
    pub fn new() -> Self {
        Self {
            password: SecretEntry::new(Kind::Password),
            code: SecretEntry::new(Kind::Code),
            reset: 0,
            poll: None,
        }
    }

    /// Wipes what was typed and empties both boxes.
    fn clear(&mut self) {
        self.password.clear();
        self.code.clear();
        self.reset += 1;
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
                self.system.clear();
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

    /// A masked box changed: the buffer takes what it holds now, and the
    /// posted copy is wiped.
    pub(super) fn secret_typed(
        &mut self,
        kind: Kind,
        mut text: String,
        cx: &mut Context<'_, Self>,
    ) {
        let entry = match kind {
            Kind::Password => &mut self.system.password,
            Kind::Code | Kind::Key => &mut self.system.code,
        };
        entry.fill(&text);
        text.zeroize();
        // Sign in's rule follows what is typed.
        cx.notify();
    }

    pub(super) fn submit_sign_in(&mut self, cx: &mut Context<'_, Self>) {
        let desk = self.desk.read(cx);
        if desk.desk_lock.read(cx).is_locked() {
            return;
        }
        let link = desk.engine.clone();
        let wants_code = link.read(cx).wants_code();
        if self.system.password.is_empty() || (wants_code && self.system.code.is_empty()) {
            return;
        }
        let password = self.system.password.take();
        let code = wants_code.then(|| self.system.code.take());
        self.system.clear();
        link.update(cx, |link, cx| link.sign_in(password, code, cx));
        cx.notify();
    }

    pub(super) fn sign_out_engine(&mut self, cx: &mut Context<'_, Self>) {
        let link = self.engine_link(cx);
        link.update(cx, |link, cx| link.sign_out(cx));
    }

    /// The section: the graphics check, the link, then what was read or
    /// the settings the engine holds.
    pub(super) fn system_page(&self, b: &mut Builder, cx: &App) {
        let graphics = settings_panel::graphics(self.desk.read(cx).gpu.as_ref());
        b.heading("graphics", sw::GRAPHICS, None);
        rows(b, "graphics-rows", &[graphics]);
        let link = LinkView::of(self.engine_link(cx).read(cx));
        b.heading("engine", w::ENGINE, None);
        self.link_part(b, &link, cx);
        match (link.state, &link.snapshot) {
            (LinkState::SignedIn, Some(snapshot)) => snapshot_parts(b, snapshot),
            _ => engine_part(b, Section::System),
        }
    }

    /// Where the link stands, and what can be done from here.
    fn link_part(&self, b: &mut Builder, link: &LinkView, cx: &App) {
        let state = link.state;
        let (headline, detail): (String, Option<&'static str>) = match state {
            LinkState::Checking => (w::CHECKING.into(), None),
            LinkState::NotLocal => (w::NOT_LOCAL.into(), Some(w::NOT_LOCAL_DETAIL)),
            LinkState::NotRunning => (w::NOT_RUNNING.into(), Some(w::NOT_RUNNING_DETAIL)),
            LinkState::NotSetUp => (w::NOT_SET_UP.into(), Some(w::NOT_SET_UP_DETAIL)),
            LinkState::AccountLocked => (w::ACCOUNT_LOCKED.into(), Some(w::ACCOUNT_LOCKED_DETAIL)),
            LinkState::Paused => (w::ENGINE_PAUSED.into(), Some(w::ENGINE_PAUSED_DETAIL)),
            LinkState::SignedOut => (w::SIGNED_OUT.into(), Some(w::SIGNED_OUT_DETAIL)),
            LinkState::SigningIn => (w::SIGNING_IN.into(), None),
            LinkState::SessionEnded => (w::SESSION_ENDED.into(), Some(w::SESSION_ENDED_DETAIL)),
            LinkState::Unreadable => (w::UNREADABLE.into(), Some(w::UNREADABLE_DETAIL)),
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
        let signing = matches!(
            state,
            LinkState::SignedOut | LinkState::SessionEnded | LinkState::SigningIn
        );
        if signing {
            let locked = self.desk.read(cx).desk_lock.read(cx).is_locked();
            sign_in_form(b, link, &self.system, locked);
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

/// A masked box of the sign-in form: it is never sent text, takes no
/// paste, and Return signs in.
fn secret_box(label: &str, reset: u64) -> Field {
    Field {
        label: Some(label.to_owned()),
        value: None,
        masked: true,
        // A clipboard copy of the password would outlive the desk.
        no_paste: true,
        submit: Some(press::ENGINE_SIGN_IN.to_owned()),
        reset,
        width: Some(260.0),
        ..Field::default()
    }
}

/// The password and, when the engine asks for one, the authenticator
/// code, with Sign in and why the last try failed.
fn sign_in_form(b: &mut Builder, link: &LinkView, form: &SystemForm, locked: bool) {
    let busy = link.state == LinkState::SigningIn;
    let ready = !form.password.is_empty() && (!link.wants_code || !form.code.is_empty());
    b.field(press::ENGINE_PASSWORD, secret_box(w::PASSWORD, form.reset));
    if link.wants_code {
        b.field(
            press::ENGINE_CODE,
            secret_box(w::AUTHENTICATOR_CODE, form.reset),
        )
        .quiet("authenticator-detail", w::AUTHENTICATOR_DETAIL);
    }
    b.controls(
        "sign-in",
        vec![button(
            press::ENGINE_SIGN_IN,
            if busy { w::SIGNING_IN } else { w::SIGN_IN },
            Look::Primary,
            busy || locked || !ready,
        )],
    );
    let note_line = link.note.map(|n| match n {
        SignInNote::Wrong => w::WRONG_SIGN_IN,
        SignInNote::TooManyTries => w::TOO_MANY_TRIES,
        SignInNote::Failed => w::SIGN_IN_FAILED,
    });
    if let Some(line) = note_line {
        b.small("sign-in-note", line, PageTone::Bad);
    }
}

/// What the section draws from the link, read once per frame.
struct LinkView {
    state: LinkState,
    need: Option<Need>,
    url: Option<String>,
    wants_code: bool,
    note: Option<SignInNote>,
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
            wants_code: link.wants_code(),
            note: link.note(),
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

    b.heading("latency", sw::ORDER_LATENCY, None);
    match &snapshot.latency {
        Part::Read(latency) if latency.is_empty() => {
            b.quiet("latency-none", w::NO_LATENCY);
        }
        Part::Read(latency) => latency_table(b, &model::latency(latency)),
        Part::NotAllowed => {
            b.quiet("latency-refused", w::AUDIT_NOT_ALLOWED);
        }
        Part::NotOpen => {
            b.quiet("latency-none", w::NO_LATENCY);
        }
    }

    b.heading("actions", w::ACTIONS, None)
        .quiet("actions-detail", w::ACTIONS_DETAIL);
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
        Part::NotOpen => {
            b.quiet("actions-closed", w::AUDIT_NOT_OPEN);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::Part as Block;

    fn link(state: LinkState, wants_code: bool) -> LinkView {
        LinkView {
            state,
            need: None,
            url: None,
            wants_code,
            note: None,
            username: None,
            expires: None,
            busy: false,
            snapshot: None,
        }
    }

    fn fields(b: Builder) -> Vec<Field> {
        b.finish()
            .blocks
            .into_iter()
            .filter_map(|b| match b.part {
                Block::Field { field } => Some(field),
                _ => None,
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn the_sign_in_boxes_are_masked_and_never_sent_text() {
        let mut form = SystemForm::new();
        form.password.fill("correct horse");
        form.code.fill("123456");
        let mut b = Builder::window();
        sign_in_form(&mut b, &link(LinkState::SignedOut, true), &form, false);
        let page = b.finish();
        let json = serde_json::to_string(&page).expect("a page");
        assert!(!json.contains("correct horse") && !json.contains("123456"));
        let mut b = Builder::window();
        sign_in_form(&mut b, &link(LinkState::SignedOut, true), &form, false);
        let boxes = fields(b);
        assert_eq!(boxes.len(), 2);
        for f in &boxes {
            assert!(f.masked && f.no_paste);
            assert_eq!(f.value, None);
            assert_eq!(f.submit.as_deref(), Some(press::ENGINE_SIGN_IN));
        }
    }

    #[::core::prelude::v1::test]
    fn clearing_the_form_wipes_both_and_empties_the_boxes() {
        let mut form = SystemForm::new();
        form.password.fill("pw");
        form.code.fill("1");
        let before = form.reset;
        form.clear();
        assert!(form.password.is_empty() && form.code.is_empty());
        assert_eq!(form.reset, before + 1);
    }

    #[::core::prelude::v1::test]
    fn sign_in_waits_for_what_the_engine_asks_and_an_open_desk() {
        let sign_in = |form: &SystemForm, wants_code: bool, locked: bool| {
            let mut b = Builder::window();
            sign_in_form(
                &mut b,
                &link(LinkState::SignedOut, wants_code),
                form,
                locked,
            );
            b.finish()
                .blocks
                .into_iter()
                .find(|b| b.id == "sign-in")
                .map(|b| b.part)
        };
        let off = |part: Option<Block>| {
            matches!(part, Some(Block::Controls { controls })
                if controls[0] == button(press::ENGINE_SIGN_IN, w::SIGN_IN, Look::Primary, true))
        };
        let mut form = SystemForm::new();
        assert!(off(sign_in(&form, false, false)), "nothing typed");
        form.password.fill("pw");
        assert!(!off(sign_in(&form, false, false)));
        assert!(off(sign_in(&form, true, false)), "the code is missing");
        assert!(off(sign_in(&form, false, true)), "the desk is locked");
    }
}
