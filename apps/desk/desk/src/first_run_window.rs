//! The setup window: a new user's first ten minutes, a step at a time.
//!
//! 1. **Welcome:** what FlintTrade is, and that money can be lost, with a
//!    tick to go on.
//! 2. **Account:** a username, an email address, a password and a PIN. The
//!    engine makes the account; the desk then opens the credential vault
//!    with a secret made at random, marks setup finished and takes the
//!    session, so there is no second sign-in. An earlier setup that stopped
//!    half way carries on with the account's password.
//! 3. **Trading:** the kinds of trader the user is, each a layout.
//! 4. **Broker:** opens Settings > Brokers, or leaves it for later.
//! 5. **Limits:** the engine's order limits as they stand.
//! 6. **Ready:** what is done, and the button that opens the desk.
//!
//! It opens by itself once, when the engine says there is no account or an
//! unfinished one ([`crate::app::Desk`]), and from Settings > System. The
//! password and PIN boxes are the page's masked boxes: the page never sends
//! them text, what is typed is held in buffers wiped when taken, emptied or
//! dropped ([`SecretEntry`]), and nothing here logs, shows or saves them.
//! It places no order and never offers Live.

use std::time::Duration;

use flinttrade_desk_core::{
    first_run::{self, Need, TraderKind},
    risk_limits,
};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Choice, Control, Field, Look, NotedField},
};
use flinttrade_view::words::first_run as w;
use gpui_kit::*;
use zeroize::Zeroize as _;

use crate::{
    app::Desk,
    engine::{
        client::{NewAccount, Part, Session, SetupError},
        entry::{Kind, SecretEntry},
    },
    layouts, logbook,
    page::{Builder, button, column},
    practice::FirstDesk,
    screen_host::{self, Mount, ScreenPanel},
    settings_panel::Section,
    shortcuts::{CloseSettings, SETTINGS_CONTEXT},
};

/// How often the brokers are looked at while their step shows.
const BROKER_LOOK: Duration = Duration::from_secs(4);

mod press {
    pub const RISK: &str = "risk";
    pub const NEXT: &str = "next";
    pub const BACK: &str = "back";
    pub const MAKE: &str = "make";
    pub const USERNAME: &str = "username";
    pub const EMAIL: &str = "email";
    pub const PASSWORD: &str = "password";
    pub const PASSWORD_AGAIN: &str = "password-again";
    pub const PIN: &str = "pin";
    pub const PIN_AGAIN: &str = "pin-again";
    pub const CODE: &str = "code";
    pub const KIND: &str = "kind:";
    pub const BROKER: &str = "broker";
    pub const LIMITS: &str = "limits";
    pub const OPEN: &str = "open";
}

/// The steps, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Welcome,
    Account,
    Trading,
    Broker,
    Limits,
    Ready,
}

impl Step {
    const ALL: [Self; 6] = [
        Self::Welcome,
        Self::Account,
        Self::Trading,
        Self::Broker,
        Self::Limits,
        Self::Ready,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }

    fn next(self) -> Self {
        Self::ALL.get(self.index() + 1).copied().unwrap_or(self)
    }

    /// The step before, if it can be gone back to: the account is made
    /// once.
    fn back(self) -> Option<Self> {
        match self {
            Self::Account => Some(Self::Welcome),
            Self::Broker | Self::Limits | Self::Ready => Self::ALL.get(self.index() - 1).copied(),
            Self::Welcome | Self::Trading => None,
        }
    }
}

/// The account step's boxes.
struct Form {
    username: String,
    email: String,
    password: SecretEntry,
    password_again: SecretEntry,
    pin: SecretEntry,
    pin_again: SecretEntry,
    code: SecretEntry,
    /// Make account was pressed: what is wrong shows on every box, not only
    /// on those typed in.
    tried: bool,
    /// Moves when the masked boxes should empty.
    reset: u64,
}

impl Form {
    fn new() -> Self {
        Self {
            username: String::new(),
            email: String::new(),
            password: SecretEntry::new(Kind::Password),
            password_again: SecretEntry::new(Kind::Password),
            pin: SecretEntry::new(Kind::Code),
            pin_again: SecretEntry::new(Kind::Code),
            code: SecretEntry::new(Kind::Code),
            tried: false,
            reset: 0,
        }
    }

    fn typed(&mut self, id: &str, mut text: String) {
        let secret = match id {
            press::USERNAME => return self.username = text.trim().to_owned(),
            press::EMAIL => return self.email = text.trim().to_owned(),
            press::PASSWORD => &mut self.password,
            press::PASSWORD_AGAIN => &mut self.password_again,
            press::PIN => &mut self.pin,
            press::PIN_AGAIN => &mut self.pin_again,
            press::CODE => &mut self.code,
            _ => return,
        };
        secret.fill(&text);
        text.zeroize();
    }

    /// Wipes the password, PIN and code and empties their boxes.
    fn drop_secrets(&mut self) {
        for secret in [
            &mut self.password,
            &mut self.password_again,
            &mut self.pin,
            &mut self.pin_again,
            &mut self.code,
        ] {
            secret.clear();
        }
        self.reset += 1;
    }

    /// What is wrong in the box `id`, whether or not it is time to say so.
    fn fault(&self, id: &str) -> Option<&'static str> {
        match id {
            press::USERNAME => {
                (!first_run::username_ok(&self.username)).then_some(w::USERNAME_RULE)
            }
            press::EMAIL => (!first_run::email_ok(&self.email)).then_some(w::EMAIL_WRONG),
            press::PASSWORD => {
                (!first_run::password_ok(&self.password.copy())).then_some(w::PASSWORD_RULE)
            }
            press::PASSWORD_AGAIN => (*self.password.copy() != *self.password_again.copy())
                .then_some(w::PASSWORDS_DIFFER),
            press::PIN => first_run::pin_fault(&self.pin.copy()),
            press::PIN_AGAIN => {
                (*self.pin.copy() != *self.pin_again.copy()).then_some(w::PINS_DIFFER)
            }
            _ => None,
        }
    }

    fn ready(&self) -> bool {
        BOXES.iter().all(|b| self.fault(b.id).is_none())
    }

    fn boxes(&self) -> Vec<NotedField> {
        BOXES
            .iter()
            .map(|b| NotedField {
                id: b.id.to_owned(),
                note: (!b.rule.is_empty()).then(|| b.rule.to_owned()),
                field: Field {
                    label: Some(b.label.to_owned()),
                    masked: b.masked,
                    numeric: matches!(b.id, press::PIN | press::PIN_AGAIN),
                    // A clipboard copy would outlive the desk.
                    no_paste: b.masked,
                    error: self
                        .tried
                        .then(|| self.fault(b.id))
                        .flatten()
                        .map(str::to_owned),
                    submit: Some(press::MAKE.to_owned()),
                    reset: if b.masked { self.reset } else { 0 },
                    ..Field::default()
                },
            })
            .collect()
    }
}

/// One of the account step's boxes.
struct FormBox {
    id: &'static str,
    label: &'static str,
    rule: &'static str,
    masked: bool,
}

const fn plain(id: &'static str, label: &'static str, rule: &'static str) -> FormBox {
    FormBox {
        id,
        label,
        rule,
        masked: false,
    }
}

const fn secret(id: &'static str, label: &'static str, rule: &'static str) -> FormBox {
    FormBox {
        id,
        label,
        rule,
        masked: true,
    }
}

const BOXES: [FormBox; 6] = [
    plain(press::USERNAME, w::USERNAME, w::USERNAME_RULE),
    plain(press::EMAIL, w::EMAIL, w::EMAIL_RULE),
    secret(press::PASSWORD, w::PASSWORD, w::PASSWORD_RULE),
    secret(press::PASSWORD_AGAIN, w::PASSWORD_AGAIN, ""),
    secret(press::PIN, w::PIN, w::PIN_RULE),
    secret(press::PIN_AGAIN, w::PIN_AGAIN, ""),
];

/// What a job on the engine ended with: the session, if one was made, and
/// how the last part went.
type Made = (Option<Session>, Result<(), SetupError>);

/// The setup window's root view.
pub struct FirstRunView {
    desk: Entity<Desk>,
    step: Step,
    /// The risk is ticked.
    understood: bool,
    form: Form,
    /// There is an account already: only its password is asked.
    resume: bool,
    /// A session whose setup is not finished yet, for trying again.
    session: Option<Session>,
    /// The account's name, for the last step.
    made: Option<String>,
    note: Option<String>,
    job: Option<Task<()>>,
    kinds: Vec<TraderKind>,
    /// How many broker accounts are signed in, once read.
    brokers: Option<usize>,
    /// The engine can't list them, or does not do it.
    brokers_not_open: bool,
    broker_look: Option<Task<()>>,
    focus: FocusHandle,
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl FirstRunView {
    /// The setup window on the running desk.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let d = desk.read(cx);
        let (appearance, desk_lock, engine, practice) = (
            d.appearance.clone(),
            d.desk_lock.clone(),
            d.engine.clone(),
            d.practice.clone(),
        );
        let resume = engine.read(cx).need() == Some(Need::Finish);
        let subs = vec![
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            cx.observe(&practice, |_, _, cx| cx.notify()),
            cx.observe(&desk_lock, |this, lock, cx| {
                if lock.read(cx).is_locked() {
                    this.form.drop_secrets();
                }
                cx.notify();
            }),
            cx.observe(&engine, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            desk,
            step: Step::Welcome,
            understood: false,
            form: Form::new(),
            resume,
            session: None,
            made: None,
            note: None,
            job: None,
            kinds: Vec::new(),
            brokers: None,
            brokers_not_open: false,
            broker_look: None,
            focus,
            mount: None,
            _subs: subs
                .into_iter()
                .chain(crate::practice_frame::follow(cx))
                .collect(),
        }
    }

    fn locked(&self, cx: &App) -> bool {
        self.desk.read(cx).desk_lock.read(cx).is_locked()
    }

    fn go(&mut self, step: Step, cx: &mut Context<'_, Self>) {
        self.step = step;
        self.note = None;
        self.broker_look = (step == Step::Broker).then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    if this.update(cx, |this, cx| this.count_brokers(cx)).is_err() {
                        break;
                    }
                    cx.background_executor().timer(BROKER_LOOK).await;
                }
            })
        });
        cx.notify();
    }

    fn count_brokers(&self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.desk.read(cx).engine.read(cx).reader() else {
            return;
        };
        let read = cx
            .background_executor()
            .spawn(async move { reader.client.broker_accounts(&reader.session) });
        cx.spawn(async move |this, cx| {
            // A failed look is made again in a moment, and the Brokers
            // section says what is wrong.
            let Ok(list) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.brokers_not_open = list == Part::NotOpen;
                this.brokers = list.read().map(|list| {
                    let accounts = list.accounts.iter();
                    accounts.filter(|a| a.has_session == Some(true)).count()
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether the account step can be sent.
    fn can_send(&self, cx: &App) -> bool {
        if self.job.is_some() {
            false
        } else if self.session.is_some() {
            true
        } else if self.resume {
            let wants_code = self.desk.read(cx).engine.read(cx).wants_code();
            !self.form.password.is_empty() && (!wants_code || !self.form.code.is_empty())
        } else {
            // Pressed too early it says what is missing.
            !self.form.username.is_empty()
        }
    }

    /// Makes the account, or carries on an unfinished one, then finishes
    /// setup.
    fn send(&mut self, cx: &mut Context<'_, Self>) {
        if !self.can_send(cx) {
            return;
        }
        let engine = self.desk.read(cx).engine.clone();
        let Some(client) = engine.read(cx).setup_client() else {
            return;
        };
        self.note = None;
        let job = if let Some(session) = self.session.take() {
            cx.background_executor().spawn(async move {
                let done = client.finish_setup(&session);
                (Some(session), done)
            })
        } else if self.resume {
            let code = engine.read(cx).wants_code().then(|| self.form.code.copy());
            let password = self.form.password.copy();
            cx.background_executor().spawn(async move {
                finished(
                    &client,
                    client.resume_setup(&password, code.as_ref().map(|c| c.as_slice())),
                )
            })
        } else {
            self.form.tried = true;
            if !self.form.ready() {
                cx.notify();
                return;
            }
            let (username, email) = (self.form.username.clone(), self.form.email.clone());
            self.made = Some(username.clone());
            let (password, pin) = (self.form.password.copy(), self.form.pin.copy());
            cx.background_executor().spawn(async move {
                let made = client.set_up(&NewAccount {
                    username: &username,
                    email: &email,
                    password: &password,
                    pin: &pin,
                });
                finished(&client, made)
            })
        };
        self.job = Some(cx.spawn(async move |this, cx| {
            let made = job.await;
            let _ = this.update(cx, |this, cx| {
                this.job = None;
                this.answered(made, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn answered(&mut self, (session, done): Made, cx: &mut Context<'_, Self>) {
        match (session, done) {
            (Some(session), Ok(())) => {
                logbook::note("setup: finished");
                self.form.drop_secrets();
                if session.username.is_some() {
                    self.made.clone_from(&session.username);
                }
                self.desk.update(cx, |d, cx| {
                    d.engine.update(cx, |link, cx| link.adopt(session, cx));
                    d.find_pin(cx);
                });
                self.go(Step::Trading, cx);
            }
            (session, Err(error)) => {
                if let SetupError::Failed(why) = &error {
                    logbook::note(&format!("setup: {why}"));
                }
                if session.is_some() && error != SetupError::Wrong {
                    // The account is there: only the end has to be done
                    // again, with the session it gave.
                    self.form.drop_secrets();
                    self.session = session;
                    self.note = Some(w::UNFINISHED.to_owned());
                    return;
                }
                if error == SetupError::Exists || session.is_some() {
                    self.resume = true;
                    self.form.drop_secrets();
                    self.note = Some(w::EXISTS.to_owned());
                    return;
                }
                self.note = Some(match error {
                    SetupError::NotRunning => w::NOT_RUNNING.to_owned(),
                    SetupError::Wrong => w::WRONG.to_owned(),
                    SetupError::TooManyTries => w::TOO_MANY.to_owned(),
                    SetupError::Refused(why) => why.unwrap_or_else(|| w::FAILED.to_owned()),
                    SetupError::Exists | SetupError::Failed(_) => w::FAILED.to_owned(),
                });
            }
            (None, Ok(())) => self.note = Some(w::FAILED.to_owned()),
        }
    }

    fn press(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.locked(cx) {
            return;
        }
        if let Some(i) = id.strip_prefix(press::KIND) {
            if let Some(&kind) = i.parse::<usize>().ok().and_then(|i| TraderKind::ALL.get(i)) {
                if let Some(at) = self.kinds.iter().position(|&k| k == kind) {
                    self.kinds.remove(at);
                } else {
                    self.kinds.push(kind);
                }
                cx.notify();
            }
            return;
        }
        match id {
            press::RISK => {
                self.understood = !self.understood;
                cx.notify();
            }
            press::NEXT => {
                let held = match self.step {
                    Step::Welcome => !self.understood,
                    Step::Account | Step::Ready => true,
                    Step::Trading | Step::Broker | Step::Limits => false,
                };
                if !held {
                    self.go(self.step.next(), cx);
                }
            }
            press::BACK if self.job.is_none() => {
                if let Some(step) = self.step.back() {
                    self.go(step, cx);
                }
            }
            press::MAKE if self.step == Step::Account => self.send(cx),
            press::BROKER => self
                .desk
                .update(cx, |d, cx| d.open_settings_at(Section::Brokers, cx)),
            press::LIMITS => self
                .desk
                .update(cx, |d, cx| d.open_settings_at(Section::Risk, cx)),
            press::OPEN if self.step == Step::Ready => {
                let templates = layouts::templates_for(&self.kinds);
                self.desk.update(cx, |d, cx| {
                    d.practice
                        .update(cx, |p, cx| p.begin(FirstDesk::opened(), cx));
                    if templates.is_empty() {
                        d.show_main(cx);
                    } else {
                        d.lay_out(templates, cx);
                    }
                });
                window.remove_window();
            }
            _ => {}
        }
    }

    fn page(&self, cx: &App) -> flinttrade_screens::tracking::page::Page {
        let mut b = Builder::window();
        b.place(format!("{:?}", self.step))
            .steps(&w::STEPS, self.step.index());
        if self.locked(cx) {
            b.text("locked", w::LOCKED, Tone::Plain);
            return b.finish();
        }
        match self.step {
            Step::Welcome => self.welcome(&mut b),
            Step::Account => self.account(&mut b, cx),
            Step::Trading => self.trading(&mut b),
            Step::Broker => self.broker(&mut b),
            Step::Limits => self.limits(&mut b, cx),
            Step::Ready => self.ready(&mut b, cx),
        }
        b.finish()
    }

    fn welcome(&self, b: &mut Builder) {
        b.title("title", w::WELCOME)
            .text("detail", w::WELCOME_DETAIL, Tone::Plain)
            .heading("risk-heading", w::RISK, None)
            .figure("risk-figure", w::RISK_FIGURE, w::RISK_MEANING, Tone::Warn)
            .text("risk-detail", w::RISK_DETAIL, Tone::Plain)
            .choices(
                "risk-tick",
                vec![Choice {
                    id: press::RISK.to_owned(),
                    title: w::RISK_TICK.to_owned(),
                    detail: String::new(),
                    chosen: self.understood,
                }],
            )
            .foot(Vec::new(), vec![next(w::NEXT, !self.understood)]);
    }

    fn account(&self, b: &mut Builder, cx: &App) {
        let busy = self.job.is_some();
        let label = if self.session.is_some() {
            b.title("title", w::FINISH);
            w::TRY_AGAIN
        } else if self.resume {
            b.title("title", w::FINISH)
                .text("detail", w::FINISH_DETAIL, Tone::Plain);
            let mut boxes = vec![resume_box(press::PASSWORD, w::PASSWORD, self.form.reset)];
            if self.desk.read(cx).engine.read(cx).wants_code() {
                boxes.push(resume_box(press::CODE, w::CODE, self.form.reset));
            }
            b.pair("resume", boxes);
            w::CARRY_ON
        } else {
            b.title("title", w::ACCOUNT)
                .text("detail", w::ACCOUNT_DETAIL, Tone::Plain)
                .pair("boxes", self.form.boxes());
            w::MAKE
        };
        if let Some(note) = &self.note {
            b.text("note", note.clone(), Tone::Bad);
        }
        b.foot(
            vec![button(press::BACK, w::BACK, Look::Ghost, busy)],
            vec![button(
                press::MAKE,
                if busy { w::MAKING } else { label },
                Look::Primary,
                !self.can_send(cx),
            )],
        );
    }

    fn trading(&self, b: &mut Builder) {
        let choices = TraderKind::ALL
            .iter()
            .enumerate()
            .map(|(i, kind)| {
                let (title, detail) = kind.words();
                Choice {
                    id: format!("{}{i}", press::KIND),
                    title: title.to_owned(),
                    detail: detail.to_owned(),
                    chosen: self.kinds.contains(kind),
                }
            })
            .collect();
        b.title("title", w::TRADE)
            .text("detail", w::TRADE_DETAIL, Tone::Plain)
            .choices("kinds", choices)
            .foot(
                Vec::new(),
                if self.kinds.is_empty() {
                    vec![button(press::NEXT, w::LATER, Look::Outline, false)]
                } else {
                    vec![next(w::NEXT, false)]
                },
            );
    }

    fn broker(&self, b: &mut Builder) {
        b.title("title", w::BROKER)
            .text("detail", w::BROKER_DETAIL, Tone::Plain);
        let connected = self.brokers.unwrap_or(0);
        match self.brokers {
            None if self.brokers_not_open => b.quiet("state", w::BROKER_NOT_OPEN),
            None => b.quiet("state", w::BROKER_READING),
            Some(0) => b
                .text("state", w::BROKER_NONE, Tone::Plain)
                .quiet("without", w::BROKER_WITHOUT),
            Some(n) => b.text("state", w::brokers_connected(n), Tone::Good),
        };
        // The main button is the one that comes next: connecting, then
        // going on.
        b.foot(
            vec![back()],
            if connected == 0 {
                vec![
                    button(press::NEXT, w::LATER, Look::Ghost, false),
                    button(press::BROKER, w::BROKER_OPEN, Look::Primary, false),
                ]
            } else {
                vec![
                    button(press::BROKER, w::BROKER_ANOTHER, Look::Outline, false),
                    next(w::NEXT, false),
                ]
            },
        );
    }

    fn limits(&self, b: &mut Builder, cx: &App) {
        b.title("title", w::LIMITS)
            .text("detail", w::LIMITS_DETAIL, Tone::Plain);
        let practice = self.desk.read(cx).practice.read(cx);
        match practice.limits() {
            Some(page) => table(b, "limits", risk_limits::in_force(page)),
            None if practice.limits_lost() => {
                b.quiet("not-open", w::LIMITS_NOT_OPEN);
            }
            None => {
                b.quiet("reading", w::LIMITS_READING);
            }
        }
        b.foot(
            vec![back()],
            vec![
                button(press::LIMITS, w::LIMITS_CHANGE, Look::Outline, false),
                next(w::NEXT, false),
            ],
        );
    }

    fn ready(&self, b: &mut Builder, cx: &App) {
        let layouts: Vec<&str> = layouts::templates_for(&self.kinds)
            .iter()
            .map(|t| t.name())
            .collect();
        let mut rows = Vec::new();
        if let Some(name) = &self.made {
            rows.push((w::ROW_ACCOUNT.to_owned(), name.clone()));
        }
        if !layouts.is_empty() {
            rows.push((w::ROW_LAYOUTS.to_owned(), layouts.join(", ")));
        }
        rows.push((
            w::ROW_BROKER.to_owned(),
            match self.brokers {
                Some(n) if n > 0 => w::brokers_connected(n),
                _ => w::BROKER_NONE.to_owned(),
            },
        ));
        // The mode is the engine's to say, and it needs a broker.
        let broker = self.brokers.is_some_and(|n| n > 0);
        let mode = if self.desk.read(cx).practice.read(cx).in_practice() {
            w::MODE_PRACTICE
        } else if broker {
            w::MODE_READING
        } else {
            w::MODE_WAITS
        };
        rows.push((w::ROW_MODE.to_owned(), mode.to_owned()));
        let detail = if broker {
            w::READY_DETAIL
        } else {
            w::READY_NO_BROKER
        };
        b.title("title", w::READY)
            .text("detail", detail, Tone::Plain);
        table(b, "done", rows);
        b.foot(
            vec![back()],
            vec![button(press::OPEN, w::OPEN_DESK, Look::Primary, false)],
        );
    }
}

/// Finishes setup with the session `made` ended with, if it made one.
fn finished(client: &crate::engine::client::Client, made: Result<Session, SetupError>) -> Made {
    match made {
        Ok(session) => {
            let done = client.finish_setup(&session);
            (Some(session), done)
        }
        Err(error) => (None, Err(error)),
    }
}

/// Labelled values, one a row.
fn table(b: &mut Builder, id: &str, rows: Vec<(String, String)>) {
    b.table(
        id,
        Table {
            columns: vec![column("", 490.0, false), column("", 240.0, true)],
            rows: rows
                .into_iter()
                .map(|(label, value)| vec![Cell::toned(label, Tone::Muted), Cell::plain(value)])
                .collect(),
        },
    );
}

fn next(label: &str, disabled: bool) -> Control {
    button(press::NEXT, label, Look::Primary, disabled)
}

fn back() -> Control {
    button(press::BACK, w::BACK, Look::Ghost, false)
}

/// A masked box of an unfinished setup.
fn resume_box(id: &str, label: &str, reset: u64) -> NotedField {
    NotedField {
        id: id.to_owned(),
        note: None,
        field: Field {
            label: Some(label.to_owned()),
            masked: true,
            no_paste: true,
            submit: Some(press::MAKE.to_owned()),
            reset,
            ..Field::default()
        },
    }
}

impl ScreenPanel for FirstRunView {
    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(self.page(cx)))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, text } => {
                self.form.typed(&id, text);
                cx.notify();
            }
            Action::Press { id } => self.press(&id, window, cx),
            _ => {}
        }
    }
}

impl Render for FirstRunView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        self.mount = mount;
        let content = div()
            .id("first-run")
            .key_context(SETTINGS_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseSettings, window, _| window.remove_window())
            .size_full()
            .child(shown)
            .into_any_element();
        crate::practice_frame::frame(content, look)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled() -> Form {
        let mut form = Form::new();
        for (id, text) in [
            (press::USERNAME, " asha "),
            (press::EMAIL, "asha@example.com"),
            (press::PASSWORD, "seven plus one"),
            (press::PASSWORD_AGAIN, "seven plus one"),
            (press::PIN, "482913"),
            (press::PIN_AGAIN, "482913"),
        ] {
            form.typed(id, text.to_owned());
        }
        form
    }

    #[::core::prelude::v1::test]
    fn the_account_is_sent_only_when_every_box_is_right() {
        let mut form = filled();
        assert!(form.ready());
        assert_eq!(form.username, "asha");
        for (id, wrong, says) in [
            (press::USERNAME, "a", w::USERNAME_RULE),
            (press::EMAIL, "asha", w::EMAIL_WRONG),
            (press::PASSWORD_AGAIN, "another", w::PASSWORDS_DIFFER),
            (press::PIN, "123456", w::PIN_EASY),
            (press::PIN_AGAIN, "482914", w::PINS_DIFFER),
        ] {
            let mut form = filled();
            form.typed(id, wrong.to_owned());
            assert!(!form.ready(), "{id}");
            assert_eq!(form.fault(id), Some(says));
        }
        // Nothing is called wrong before Make account is pressed.
        form.typed(press::PIN, "1".to_owned());
        assert!(form.boxes().iter().all(|b| b.field.error.is_none()));
        form.tried = true;
        assert_eq!(
            form.boxes()
                .iter()
                .filter(|b| b.field.error.is_some())
                .count(),
            2
        );
    }

    #[::core::prelude::v1::test]
    fn the_boxes_never_carry_what_was_typed() {
        let mut form = filled();
        form.tried = true;
        let sent = serde_json::to_string(&form.boxes()).expect("json");
        assert!(!sent.contains("seven plus one") && !sent.contains("482913"));
        assert!(
            form.boxes()
                .iter()
                .filter(|b| b.field.masked)
                .all(|b| b.field.no_paste)
        );
        let reset = form.reset;
        form.drop_secrets();
        assert!(form.password.is_empty() && form.pin.is_empty() && form.reset > reset);
        assert_eq!(form.username, "asha");
    }

    #[::core::prelude::v1::test]
    fn the_account_cannot_be_gone_back_to_once_made() {
        assert_eq!(Step::ALL.len(), w::STEPS.len());
        assert_eq!(Step::Trading.back(), None);
        assert_eq!(Step::Account.back(), Some(Step::Welcome));
        assert_eq!(Step::Ready.back(), Some(Step::Limits));
        assert_eq!(Step::Ready.next(), Step::Ready);
    }
}
