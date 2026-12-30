//! Go Live: the step from Practice to Live, in a small window of its own.
//!
//! It says that Live uses real money, takes the account Live orders go to,
//! and asks for the PIN. An account without an authenticator sets one up
//! here first, once: the password, the key typed into the person's app with
//! the backup codes to write down, and a first code. The Mode menu opens it,
//! and only while [`LIVE_OPEN`] is true.
//!
//! The boxes are masked and never sent text, and none takes a paste. What is
//! typed is held in a wiped buffer ([`SecretEntry`]) until its button hands
//! it on. The key and the backup codes are shown once and wiped with the
//! step. Nothing here logs or saves any of them.

use flinttrade_desk_core::{LIVE_OPEN, live_account::LiveAccount};
use flinttrade_screens::tracking::{
    Action, Screen, Tone as PageTone,
    page::{Choice, Field, Look, Part},
};
use flinttrade_view::words::go_live as w;
use gpui_kit::*;
use zeroize::Zeroize as _;

use crate::{
    app::Desk,
    engine::{
        client::AccountId,
        entry::{Kind, SecretEntry},
        mode_step::{NewAuthenticator, StepError},
    },
    page::{Builder, button},
    practice::PracticeDesk,
    screen_host::{self, Mount, ScreenPanel},
    settings_panel::Section,
    shortcuts::{CloseSettings, SETTINGS_CONTEXT},
};

/// What the window's boxes and buttons post.
mod press {
    pub const ACCOUNT: &str = "live-account:";
    pub const PIN: &str = "live-pin";
    pub const GO: &str = "go-live";
    pub const PASSWORD: &str = "authenticator-password";
    pub const MAKE: &str = "make-authenticator";
    pub const CODE: &str = "authenticator-code";
    pub const CONFIRM: &str = "confirm-authenticator";
    pub const STAY: &str = "stay";
    pub const BROKERS: &str = "open-brokers";
}

/// Where the person is.
#[derive(Default)]
enum Step {
    /// The account and the PIN.
    #[default]
    Pin,
    /// The password, for a new authenticator.
    Password,
    /// The new authenticator, waiting for its first code.
    Code(NewAuthenticator),
}

/// What the page needs to know of the desk.
struct Asked<'a> {
    open: bool,
    accounts: &'a [LiveAccount],
    chosen: Option<&'a AccountId>,
    /// The engine is asked for something.
    busy: bool,
}

/// What is typed, and how far the person is.
struct Form {
    step: Step,
    pin: SecretEntry,
    password: SecretEntry,
    code: SecretEntry,
    /// Moves when the boxes should empty.
    reset: u64,
    error: Option<StepError>,
    /// The authenticator was set up in this window.
    confirmed: bool,
}

impl Form {
    fn new() -> Self {
        Self {
            step: Step::Pin,
            pin: SecretEntry::new(Kind::Password),
            password: SecretEntry::new(Kind::Password),
            code: SecretEntry::new(Kind::Code),
            reset: 0,
            error: None,
            confirmed: false,
        }
    }

    /// Goes to `step` with every box empty.
    fn at(&mut self, step: Step) {
        self.step = step;
        self.clear();
        self.error = None;
    }

    fn clear(&mut self) {
        self.pin.clear();
        self.password.clear();
        self.code.clear();
        self.reset += 1;
    }

    fn typed(&mut self, id: &str, text: &mut String) {
        let entry = match id {
            press::PIN => Some(&mut self.pin),
            press::PASSWORD => Some(&mut self.password),
            press::CODE => Some(&mut self.code),
            _ => None,
        };
        if let Some(entry) = entry {
            entry.fill(text);
        }
        text.zeroize();
    }

    /// Takes why a request failed: an account with no authenticator goes to
    /// set one up, and one the engine no longer holds is made again.
    fn failed(&mut self, error: StepError) {
        match error {
            StepError::NoAuthenticator => self.at(Step::Password),
            StepError::AskPassword => {
                self.at(Step::Password);
                self.error = Some(error);
            }
            _ => {
                self.clear();
                self.error = Some(error);
            }
        }
    }

    fn error_words(&self) -> Option<String> {
        let words = match self.error.as_ref()? {
            StepError::Wrong => match self.step {
                Step::Pin => w::WRONG_PIN,
                Step::Password => w::WRONG_PASSWORD,
                Step::Code(_) => w::WRONG_CODE,
            },
            StepError::NoPin => w::NO_PIN,
            StepError::NoAuthenticator => w::AUTHENTICATOR,
            StepError::AskPassword => w::START_AGAIN,
            StepError::Locked => w::ACCOUNT_LOCKED,
            StepError::TooManyTries => w::TOO_MANY_TRIES,
            StepError::NotRunning => w::NOT_RUNNING,
            StepError::SessionEnded | StepError::Lost => w::SIGN_IN_AGAIN,
            StepError::Refused(Some(said)) => return Some(said.clone()),
            StepError::Refused(None) => w::REFUSED,
        };
        Some(words.to_owned())
    }

    fn draw(&self, b: &mut Builder, asked: &Asked<'_>) {
        b.title("title", w::TITLE);
        if !asked.open {
            b.quiet("locked", w::LOCKED);
            return;
        }
        match &self.step {
            Step::Pin => self.draw_pin(b, asked),
            Step::Password => {
                b.heading("authenticator", w::AUTHENTICATOR, None)
                    .quiet("why", w::AUTHENTICATOR_WHY)
                    .field(
                        press::PASSWORD,
                        secret_box(w::PASSWORD, self.reset, press::MAKE),
                    );
                let ready = !self.password.is_empty();
                self.buttons(b, asked, press::MAKE, w::MAKE, w::MAKING, ready);
            }
            Step::Code(new) => {
                b.heading("key", w::KEY, None);
                figures(b, "key-value", &in_fours(&new.key));
                b.quiet("key-detail", w::KEY_DETAIL);
                if !new.backup_codes.is_empty() {
                    b.heading("backup", w::BACKUP_CODES, None);
                    let codes: Vec<&str> = new.backup_codes.iter().map(|c| c.as_str()).collect();
                    for (row, pair) in codes.chunks(3).enumerate() {
                        figures(b, &format!("backup-{row}"), &pair.join("    "));
                    }
                    b.quiet("backup-detail", w::BACKUP_CODES_DETAIL);
                }
                b.field(press::CODE, secret_box(w::CODE, self.reset, press::CONFIRM));
                let ready = !self.code.is_empty();
                self.buttons(b, asked, press::CONFIRM, w::CONFIRM, w::CONFIRMING, ready);
            }
        }
    }

    fn draw_pin(&self, b: &mut Builder, asked: &Asked<'_>) {
        b.warning("real", w::REAL_MONEY);
        if asked.accounts.is_empty() {
            b.text("no-account", w::NO_ACCOUNT, PageTone::Warn)
                .quiet("no-account-detail", w::NO_ACCOUNT_DETAIL)
                .controls(
                    "no-account-buttons",
                    vec![
                        button(press::BROKERS, w::OPEN_BROKERS, Look::Primary, false),
                        button(press::STAY, w::STAY, Look::Ghost, false),
                    ],
                );
            return;
        }
        b.heading("account", w::ACCOUNT, None).choices(
            "accounts",
            asked
                .accounts
                .iter()
                .enumerate()
                .map(|(k, account)| Choice {
                    id: format!("{}{k}", press::ACCOUNT),
                    title: account.name.clone(),
                    detail: String::new(),
                    chosen: asked.chosen == Some(&account.id),
                })
                .collect(),
        );
        if asked.chosen.is_none() {
            b.quiet("pick", w::PICK_ACCOUNT);
        }
        if self.confirmed {
            b.small("confirmed", w::CONFIRMED, PageTone::Good);
        }
        b.field(press::PIN, secret_box(w::PIN, self.reset, press::GO))
            .quiet("pin-detail", w::PIN_DETAIL);
        let ready = !self.pin.is_empty() && asked.chosen.is_some();
        self.buttons(b, asked, press::GO, w::GO_LIVE, w::GOING_LIVE, ready);
    }

    /// The step's button, the way out, and why the last try failed.
    fn buttons(
        &self,
        b: &mut Builder,
        asked: &Asked<'_>,
        id: &str,
        label: &str,
        busy: &str,
        ready: bool,
    ) {
        b.controls(
            "buttons",
            vec![
                button(
                    id,
                    if asked.busy { busy } else { label },
                    Look::Primary,
                    asked.busy || !ready,
                ),
                button(press::STAY, w::STAY, Look::Ghost, asked.busy),
            ],
        );
        if let Some(line) = self.error_words().filter(|_| !asked.busy) {
            b.small("error", line, PageTone::Bad);
        }
    }
}

/// `key` in groups of four, easier to type.
fn in_fours(key: &str) -> String {
    let letters: Vec<char> = key.chars().collect();
    letters
        .chunks(4)
        .map(|four| four.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Letters and digits to copy by eye.
fn figures(b: &mut Builder, id: &str, text: &str) {
    b.add(
        id,
        Part::Text {
            text: text.to_owned(),
            tone: PageTone::Plain,
            small: false,
            mono: true,
        },
    );
}

/// A masked box: never sent text, takes no paste, Return presses `submit`.
fn secret_box(label: &str, reset: u64, submit: &str) -> Field {
    Field {
        label: Some(label.to_owned()),
        value: None,
        masked: true,
        no_paste: true,
        submit: Some(submit.to_owned()),
        reset,
        width: Some(260.0),
        first: true,
        ..Field::default()
    }
}

/// The window's root view.
pub struct GoLiveView {
    desk: Entity<Desk>,
    form: Form,
    /// The authenticator's request on its way.
    asking: Option<Task<()>>,
    /// The step to Live was asked for from here.
    sent: bool,
    focus: FocusHandle,
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl GoLiveView {
    /// The window on the running desk. It closes itself once the desk is in
    /// Live, or locked.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let appearance = desk.read(cx).appearance.clone();
        let practice = desk.read(cx).practice.clone();
        let engine = desk.read(cx).engine.clone();
        let lock = desk.read(cx).desk_lock.clone();
        let subs = vec![
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            cx.observe_in(&practice, window, |_, practice, window, cx| {
                if practice.read(cx).in_live() {
                    window.remove_window();
                }
                cx.notify();
            }),
            cx.observe(&engine, |this: &mut Self, engine, cx| {
                let error = engine.read(cx).step_error().cloned();
                if let Some(error) = error.filter(|_| this.sent) {
                    this.sent = false;
                    this.form.failed(error);
                }
                cx.notify();
            }),
            cx.observe_in(&lock, window, |this, lock, window, cx| {
                if lock.read(cx).is_locked() {
                    this.form.at(Step::Pin);
                    window.remove_window();
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            desk,
            form: Form::new(),
            asking: None,
            sent: false,
            focus,
            mount: None,
            _subs: subs,
        }
    }

    fn practice(&self, cx: &App) -> Entity<PracticeDesk> {
        self.desk.read(cx).practice.clone()
    }

    fn go(&mut self, cx: &mut Context<'_, Self>) {
        let practice = self.practice(cx);
        let p = practice.read(cx);
        if self.form.pin.is_empty() || p.stepping() || p.live_account().is_none() {
            return;
        }
        let pin = self.form.pin.take();
        self.form.clear();
        self.form.error = None;
        self.sent = true;
        practice.update(cx, |p, cx| p.go_live(pin, cx));
    }

    /// Asks the engine for a new authenticator, or confirms it.
    fn authenticator(&mut self, cx: &mut Context<'_, Self>) {
        let reader = self.desk.read(cx).engine.read(cx).reader();
        let (Some(reader), None) = (reader, &self.asking) else {
            return;
        };
        let confirming = matches!(self.form.step, Step::Code(_));
        let typed = if confirming {
            self.form.code.take()
        } else {
            self.form.password.take()
        };
        if typed.is_empty() {
            return;
        }
        self.form.clear();
        self.form.error = None;
        let job = cx.background_executor().spawn(async move {
            if confirming {
                reader
                    .client
                    .confirm_authenticator(&reader.session, &typed)
                    .map(|()| None)
            } else {
                reader
                    .client
                    .new_authenticator(&reader.session, &typed)
                    .map(Some)
            }
        });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                match result {
                    Ok(Some(new)) => this.form.at(Step::Code(new)),
                    Ok(None) => {
                        this.form.at(Step::Pin);
                        this.form.confirmed = true;
                    }
                    Err(error) => this.form.failed(error),
                }
                cx.notify();
            });
        }));
    }
}

impl ScreenPanel for GoLiveView {
    fn screen(&self, cx: &App) -> Screen {
        let practice = self.practice(cx);
        let practice = practice.read(cx);
        let mut b = Builder::window();
        self.form.draw(
            &mut b,
            &Asked {
                open: LIVE_OPEN,
                accounts: practice.accounts(),
                chosen: practice.live_account().map(|account| &account.id),
                busy: practice.stepping() || self.asking.is_some(),
            },
        );
        Screen::Page(Box::new(b.finish()))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, mut text } => self.form.typed(&id, &mut text),
            Action::Press { id } => match id.as_str() {
                press::GO => self.go(cx),
                press::MAKE | press::CONFIRM => self.authenticator(cx),
                press::STAY => window.remove_window(),
                press::BROKERS => {
                    self.desk
                        .update(cx, |d, cx| d.open_settings_at(Section::Brokers, cx));
                    window.remove_window();
                    return;
                }
                other => {
                    let place = other
                        .strip_prefix(press::ACCOUNT)
                        .and_then(|k| k.parse::<usize>().ok());
                    self.practice(cx).update(cx, |p, cx| {
                        let picked = place.and_then(|k| p.accounts().get(k));
                        if let Some(id) = picked.map(|account| account.id.clone()) {
                            p.pick_account(id, cx);
                        }
                    });
                }
            },
            _ => {}
        }
        cx.notify();
    }
}

impl Focusable for GoLiveView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for GoLiveView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let mut mount = self.mount.take();
        let new = mount.is_none();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        if let Some(mount) = mount.as_ref().filter(|_| new) {
            mount.focus_handle(cx).focus(window, cx);
        }
        self.mount = mount;
        div()
            .id("go-live-window")
            .key_context(SETTINGS_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseSettings, window, _| window.remove_window())
            .size_full()
            .child(shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::Page;
    use zeroize::Zeroizing;

    fn account(name: &str) -> LiveAccount {
        LiveAccount {
            id: AccountId {
                adapter: "upstox".to_owned(),
                account: name.to_owned(),
            },
            name: format!("Upstox {name}"),
            whole: false,
        }
    }

    fn drawn(form: &Form, accounts: &[LiveAccount], chosen: Option<usize>, open: bool) -> Page {
        let mut b = Builder::window();
        form.draw(
            &mut b,
            &Asked {
                open,
                accounts,
                chosen: chosen.map(|k| &accounts[k].id),
                busy: false,
            },
        );
        b.finish()
    }

    /// Whether the page has the button `id`, and whether it can be pressed.
    fn can_press(page: &Page, id: &str, label: &str) -> Option<bool> {
        page.blocks.iter().find_map(|b| match &b.part {
            Part::Controls { controls } => [true, false]
                .into_iter()
                .find(|on| controls.contains(&button(id, label, Look::Primary, !on))),
            _ => None,
        })
    }

    fn new_authenticator() -> NewAuthenticator {
        NewAuthenticator {
            key: Zeroizing::new("ABCDEFGH23".to_owned()),
            backup_codes: vec![Zeroizing::new("AAAA-BBBB".to_owned())],
        }
    }

    #[::core::prelude::v1::test]
    fn while_live_is_locked_the_window_asks_for_nothing() {
        let page = drawn(&Form::new(), &[account("a")], Some(0), false);
        assert_eq!(can_press(&page, press::GO, w::GO_LIVE), None);
        assert!(
            !page
                .blocks
                .iter()
                .any(|b| matches!(b.part, Part::Field { .. }))
        );
    }

    #[::core::prelude::v1::test]
    fn going_live_takes_an_account_and_the_pin() {
        let two = [account("a"), account("b")];
        let mut form = Form::new();
        let go = |form: &Form, chosen| {
            can_press(&drawn(form, &two, chosen, true), press::GO, w::GO_LIVE)
        };
        assert_eq!(go(&form, Some(0)), Some(false), "no PIN");
        form.typed(press::PIN, &mut "4821".to_owned());
        assert_eq!(go(&form, None), Some(false), "no account picked");
        assert_eq!(go(&form, Some(1)), Some(true));
        let none = drawn(&form, &[], None, true);
        assert_eq!(can_press(&none, press::GO, w::GO_LIVE), None);
        assert_eq!(
            can_press(&none, press::BROKERS, w::OPEN_BROKERS),
            Some(true)
        );
    }

    #[::core::prelude::v1::test]
    fn nothing_typed_is_ever_in_the_page() {
        let accounts = [account("a")];
        let mut form = Form::new();
        for (step, id) in [
            (Step::Pin, press::PIN),
            (Step::Password, press::PASSWORD),
            (Step::Code(new_authenticator()), press::CODE),
        ] {
            form.at(step);
            let mut typed = "774411".to_owned();
            form.typed(id, &mut typed);
            assert!(typed.is_empty(), "the posted copy is wiped");
            let page = drawn(&form, &accounts, Some(0), true);
            assert!(
                !serde_json::to_string(&page)
                    .expect("page")
                    .contains("774411")
            );
            let field = page.blocks.iter().find_map(|b| match &b.part {
                Part::Field { field } => Some(field),
                _ => None,
            });
            assert!(field.is_some_and(|f| f.masked && f.no_paste && f.value.is_none()));
        }
    }

    #[::core::prelude::v1::test]
    fn an_account_with_no_authenticator_sets_one_up_first() {
        let accounts = [account("a")];
        let mut form = Form::new();
        form.failed(StepError::NoAuthenticator);
        assert!(matches!(form.step, Step::Password));
        assert_eq!(form.error_words(), None);
        form.at(Step::Code(new_authenticator()));
        let page = serde_json::to_string(&drawn(&form, &accounts, Some(0), true)).expect("page");
        assert!(page.contains("ABCD EFGH 23") && page.contains("AAAA-BBBB"));
        form.failed(StepError::Wrong);
        assert!(
            matches!(form.step, Step::Code(_)),
            "the same key still counts"
        );
        assert_eq!(form.error_words().as_deref(), Some(w::WRONG_CODE));
        form.failed(StepError::AskPassword);
        assert!(matches!(form.step, Step::Password));
        assert_eq!(form.error_words().as_deref(), Some(w::START_AGAIN));
    }
}
