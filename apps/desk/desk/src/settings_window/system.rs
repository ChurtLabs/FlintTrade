//! Settings, System: the graphics check, then the engine's health, order
//! latency by broker and the audit log, read from the engine on this
//! computer while the section is open.
//!
//! Read only. Without a session it shows how the link stands, a sign-in
//! form when the engine runs, and the same "set in the engine" list as the
//! other engine sections.

use flinttrade_view::system::{self as model, LatencyRow, Line, Tone};
use flinttrade_view::words::{settings as sw, system as w};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use super::{SettingsView, engine_part, field, note, rows};
use crate::engine::{
    EngineLink, LinkState, POLL, SignInNote,
    client::{Part, Snapshot},
    entry::{self, Kind, SecretEntry},
};
use crate::settings_panel::{self, Section};

/// The sign-in form's typed values and the section's reading loop.
pub struct SystemForm {
    password: SecretEntry,
    code: SecretEntry,
    active: Kind,
    focus: FocusHandle,
    poll: Option<Task<()>>,
}

impl SystemForm {
    pub fn new(cx: &mut App) -> Self {
        Self {
            password: SecretEntry::new(Kind::Password),
            code: SecretEntry::new(Kind::Code),
            active: Kind::Password,
            focus: cx.focus_handle(),
            poll: None,
        }
    }
}

impl SettingsView {
    pub(super) fn engine_link(&self, cx: &App) -> Entity<EngineLink> {
        self.desk.read(cx).engine.clone()
    }

    /// Reads the engine every [`POLL`] while System is shown, and stops when
    /// another section is. Demo never waits on it.
    pub(super) fn sync_system_poll(&mut self, cx: &mut Context<'_, Self>) {
        let showing = self.section(cx) == Section::System;
        if !showing {
            if self.system.poll.take().is_some() {
                self.system.password.clear();
                self.system.code.clear();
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

    fn submit_sign_in(&mut self, cx: &mut Context<'_, Self>) {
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
        self.system.code.clear();
        self.system.active = Kind::Password;
        link.update(cx, |link, cx| link.sign_in(password, code, cx));
        cx.notify();
    }

    fn sign_out_engine(&mut self, cx: &mut Context<'_, Self>) {
        let link = self.engine_link(cx);
        link.update(cx, |link, cx| link.sign_out(cx));
    }

    fn on_sign_in_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
        let wants_code = self.engine_link(cx).read(cx).wants_code();
        let key = event.keystroke.key.as_str();
        if key == "enter" {
            self.submit_sign_in(cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let form = &mut self.system;
        if key == "tab" && wants_code {
            form.active = match form.active {
                Kind::Password => Kind::Code,
                Kind::Code => Kind::Password,
            };
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let entry = match form.active {
            Kind::Code if wants_code => &mut form.code,
            _ => &mut form.password,
        };
        let handled = match key {
            "backspace" => {
                entry.pop();
                true
            }
            "escape" => {
                entry.clear();
                true
            }
            _ => entry::typed_char(&event.keystroke).is_some_and(|c| entry.push(c)),
        };
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(super) fn system_section(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let graphics = settings_panel::graphics(self.desk.read(cx).gpu.as_ref());
        let link = LinkView::of(self.engine_link(cx).read(cx));
        let mut body = v_flex()
            .gap_4()
            .child(field(sw::GRAPHICS, rows(&[graphics], cx), cx))
            .child(field(w::ENGINE, self.link_part(&link, window, cx), cx));
        match (link.state, &link.snapshot) {
            (LinkState::SignedIn, Some(snapshot)) => {
                body = body.children(snapshot_parts(snapshot, cx));
            }
            _ => body = body.child(engine_part(Section::System, cx)),
        }
        body.into_any_element()
    }

    /// Where the link stands, and what can be done from here.
    fn link_part(
        &self,
        link: &LinkView,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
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
        let colour = tone_colour(tone, cx);
        let mut part = v_flex()
            .id("engine-link")
            .gap_1p5()
            .child(div().text_sm().text_color(colour).child(headline))
            .when_some(detail, |this, detail| this.child(note(detail, cx)));
        let signing = matches!(
            state,
            LinkState::SignedOut | LinkState::SessionEnded | LinkState::SigningIn
        );
        if signing {
            part = part.child(self.sign_in_form(link, window, cx));
        }
        let mut actions = h_flex().gap_2().items_center();
        if state == LinkState::SignedIn {
            actions = actions.child(
                Button::new("engine-sign-out")
                    .small()
                    .outline()
                    .label(w::SIGN_OUT)
                    .on_click(cx.listener(|this, _, _, cx| this.sign_out_engine(cx))),
            );
        }
        if state != LinkState::NotLocal && state != LinkState::SigningIn {
            let link_entity = self.engine_link(cx);
            actions = actions.child(
                Button::new("engine-refresh")
                    .small()
                    .outline()
                    .label(w::REFRESH)
                    .disabled(link.busy)
                    .on_click(move |_, _, cx| link_entity.update(cx, |l, cx| l.refresh(cx))),
            );
        }
        if let Some(snapshot) = &link.snapshot {
            actions = actions.child(div().text_xs().text_color(theme.muted_foreground).child(
                format!("{} {}", w::READ_AT, model::moment_words(snapshot.read_at)),
            ));
        }
        part = part.child(actions);
        let address = link
            .url
            .clone()
            .unwrap_or_else(|| crate::settings::DEFAULT_ENGINE_URL.to_owned());
        part.child(
            h_flex()
                .gap_3()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(w::ENGINE_ADDRESS)
                .child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .child(address),
                ),
        )
        .child(note(w::ENGINE_ADDRESS_DETAIL, cx))
        .into_any_element()
    }

    fn sign_in_form(
        &self,
        link: &LinkView,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let form = &self.system;
        let wants_code = link.wants_code;
        let focused = form.focus.is_focused(window);
        let busy = link.state == LinkState::SigningIn;
        let locked = self.desk.read(cx).desk_lock.read(cx).is_locked();
        let masked = |entry: &SecretEntry, active: bool, id: &'static str, kind: Kind| {
            let shown = "●".repeat(entry.len().min(32));
            div()
                .id(id)
                .w(px(260.))
                .h(px(30.))
                .px_2()
                .flex()
                .items_center()
                .border_1()
                .rounded(theme.radius)
                .border_color(if active && focused {
                    theme.ring
                } else {
                    theme.input
                })
                .bg(theme.background)
                .cursor_text()
                .font_family(theme.mono_font_family.clone())
                .child(shown)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.system.active = kind;
                    this.system.focus.focus(window, cx);
                    cx.notify();
                }))
        };
        let note_line = link.note.map(|n| match n {
            SignInNote::Wrong => w::WRONG_SIGN_IN,
            SignInNote::TooManyTries => w::TOO_MANY_TRIES,
            SignInNote::Failed => w::SIGN_IN_FAILED,
        });
        let ready = !form.password.is_empty() && (!wants_code || !form.code.is_empty());
        v_flex()
            .id("engine-sign-in")
            .key_context("EngineSignIn")
            .track_focus(&form.focus)
            .on_key_down(cx.listener(Self::on_sign_in_key))
            .gap_2()
            .pt_1()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(div().w(px(150.)).text_sm().child(w::PASSWORD))
                    .child(masked(
                        &form.password,
                        form.active == Kind::Password || !wants_code,
                        "engine-password",
                        Kind::Password,
                    )),
            )
            .when(wants_code, |this| {
                this.child(
                    h_flex()
                        .gap_3()
                        .items_center()
                        .child(div().w(px(150.)).text_sm().child(w::AUTHENTICATOR_CODE))
                        .child(masked(
                            &form.code,
                            form.active == Kind::Code,
                            "engine-code",
                            Kind::Code,
                        )),
                )
                .child(note(w::AUTHENTICATOR_DETAIL, cx))
            })
            .child(
                h_flex().gap_2().items_center().child(
                    Button::new("engine-sign-in-button")
                        .small()
                        .primary()
                        .label(if busy { w::SIGNING_IN } else { w::SIGN_IN })
                        .disabled(busy || locked || !ready)
                        .on_click(cx.listener(|this, _, _, cx| this.submit_sign_in(cx))),
                ),
            )
            .when_some(note_line, |this, line| {
                this.child(div().text_xs().text_color(theme.danger).child(line))
            })
    }
}

/// What the section draws from the link, read once per frame.
struct LinkView {
    state: LinkState,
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
fn snapshot_parts(snapshot: &Snapshot, cx: &App) -> Vec<AnyElement> {
    let health = model::health(&snapshot.health);
    let mut lines = vec![health.overall.clone()];
    lines.extend(health.lines.iter().cloned());
    let mut parts = vec![field(sw::ENGINE_HEALTH, health_lines(&lines, cx), cx).into_any_element()];
    let latency = match &snapshot.latency {
        Part::Read(latency) if latency.is_empty() => note(w::NO_LATENCY, cx).into_any_element(),
        Part::Read(latency) => latency_table(&model::latency(latency), cx).into_any_element(),
        Part::NotAllowed => note(w::AUDIT_NOT_ALLOWED, cx).into_any_element(),
        Part::NotOpen => note(w::NO_LATENCY, cx).into_any_element(),
    };
    parts.push(field(sw::ORDER_LATENCY, latency, cx).into_any_element());
    let actions = match &snapshot.actions {
        Part::Read(page) if page.entries.is_empty() => note(w::NO_ACTIONS, cx).into_any_element(),
        Part::Read(page) => {
            let rows: Vec<[String; 4]> = model::actions(page)
                .into_iter()
                .map(|r| [r.time, r.action, r.by, r.details])
                .collect();
            let tones: Vec<Tone> = model::actions(page).iter().map(|r| r.tone).collect();
            table(
                "engine-actions",
                [w::TIME, w::ACTION, w::WHO, w::DETAILS],
                &rows,
                &tones,
                cx,
            )
            .into_any_element()
        }
        Part::NotAllowed => note(w::AUDIT_NOT_ALLOWED, cx).into_any_element(),
        Part::NotOpen => note(w::AUDIT_NOT_OPEN, cx).into_any_element(),
    };
    parts.push(
        field(
            w::ACTIONS,
            v_flex()
                .gap_1p5()
                .child(note(w::ACTIONS_DETAIL, cx))
                .child(actions),
            cx,
        )
        .into_any_element(),
    );
    let audit = match &snapshot.audit {
        Part::Read(day) if day.logs.is_empty() => note(w::NO_EVENTS, cx).into_any_element(),
        Part::Read(day) => {
            let built = model::audit(day);
            let tones: Vec<Tone> = built.iter().map(|r| r.tone).collect();
            let rows: Vec<[String; 4]> = built
                .into_iter()
                .map(|r| [r.time, r.event, String::new(), r.details])
                .collect();
            table(
                "engine-audit",
                [w::TIME, w::EVENT, "", w::DETAILS],
                &rows,
                &tones,
                cx,
            )
            .into_any_element()
        }
        Part::NotAllowed => note(w::AUDIT_NOT_ALLOWED, cx).into_any_element(),
        Part::NotOpen => note(w::AUDIT_NOT_OPEN, cx).into_any_element(),
    };
    parts.push(
        field(
            w::ORDER_AUDIT,
            v_flex()
                .gap_1p5()
                .child(note(w::ORDER_AUDIT_DETAIL, cx))
                .child(audit),
            cx,
        )
        .into_any_element(),
    );
    parts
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

fn health_lines(lines: &[Line], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .id("engine-health")
        .children(lines.iter().map(|line| {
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
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(detail),
                            )
                        }),
                )
        }))
}

fn latency_table(rows: &[LatencyRow], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let cell = |text: String, width: f32| div().w(px(width)).flex_none().child(text);
    let head = h_flex()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(cell(w::BROKER.into(), 140.))
        .child(cell(w::ORDERS.into(), 70.))
        .child(cell(w::AVERAGE.into(), 90.))
        .child(cell(w::P50.into(), 90.))
        .child(cell(w::P95.into(), 90.))
        .child(cell(w::P99.into(), 90.));
    v_flex()
        .id("engine-latency")
        .child(head)
        .children(rows.iter().map(|row| {
            h_flex()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
                .font_family(theme.mono_font_family.clone())
                .child(cell(row.broker.clone(), 140.))
                .child(cell(row.orders.clone(), 70.))
                .child(cell(row.average.clone(), 90.))
                .child(cell(row.p50.clone(), 90.))
                .child(cell(row.p95.clone(), 90.))
                .child(
                    div()
                        .w(px(90.))
                        .flex_none()
                        .text_color(tone_colour(row.tone, cx))
                        .child(row.p99.clone()),
                )
        }))
}

/// A four-column list: time, what, who (left out when empty), details.
fn table(
    id: &'static str,
    heads: [&'static str; 4],
    rows: &[[String; 4]],
    tones: &[Tone],
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let with_who = !heads[2].is_empty();
    let head = h_flex()
        .py_1()
        .gap_3()
        .border_b_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(div().w(px(170.)).flex_none().child(heads[0]))
        .child(div().w(px(170.)).flex_none().child(heads[1]))
        .when(with_who, |this| {
            this.child(div().w(px(90.)).flex_none().child(heads[2]))
        })
        .child(div().flex_1().min_w_0().child(heads[3]));
    v_flex()
        .id(id)
        .child(head)
        .children(rows.iter().zip(tones).map(|(row, &tone)| {
            h_flex()
                .py_1()
                .gap_3()
                .items_start()
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
                .child(
                    div()
                        .w(px(170.))
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(row[0].clone()),
                )
                .child(
                    div()
                        .w(px(170.))
                        .flex_none()
                        .text_color(tone_colour(tone, cx))
                        .child(row[1].clone()),
                )
                .when(with_who, |this| {
                    this.child(div().w(px(90.)).flex_none().child(row[2].clone()))
                })
                .child(div().flex_1().min_w_0().text_xs().child(row[3].clone()))
        }))
}
