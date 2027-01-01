//! Settings, Security: the account's password, its PIN and its
//! authenticator, each changed with the password in use, and the password
//! and the authenticator with the code of an authenticator in use too.
//!
//! The boxes are masked and never sent text. What is typed is held in wiped
//! buffers ([`SecretEntry`]) until it is sent, and emptied then and whenever
//! another section is shown or the desk locks. A new authenticator's key and
//! backup codes are shown once and wiped with the form.

use flinttrade_desk_core::first_run::pin_fault;
use flinttrade_screens::tracking::{Tone, page::Field, page::Look};
use flinttrade_view::engine::AuthStatus;
use flinttrade_view::words::{first_run, go_live, security as w};
use gpui_kit::*;
use zeroize::{Zeroize as _, Zeroizing};

use super::{SettingsView, press, section_heading};
use crate::engine::entry::{Kind, SecretEntry};
use crate::engine::mode_step::{NewAuthenticator, StepError};
use crate::go_live_window::draw_new;
use crate::page::{Builder, button};
use crate::settings_panel::Section;

/// The shortest password the engine takes, in characters.
const SHORTEST_PASSWORD: usize = 8;

/// What is being changed.
#[derive(Default)]
enum Open {
    #[default]
    Nothing,
    Password,
    Pin,
    Authenticator,
    /// The new authenticator, waiting for its first code.
    Confirm(NewAuthenticator),
}

/// What is typed, asked and answered.
pub struct SecurityForm {
    open: Open,
    password: SecretEntry,
    code: SecretEntry,
    new: SecretEntry,
    again: SecretEntry,
    /// Moves when the boxes should empty.
    reset: u64,
    note: Option<(String, Tone)>,
    /// How the account stands; read each time the section is shown and
    /// after each change.
    status: Option<AuthStatus>,
    looking: Option<Task<()>>,
    asking: Option<Task<()>>,
    /// A new password was sent: the session after it is waited for.
    sent: bool,
    /// The section is the one shown.
    shown: bool,
}

impl SecurityForm {
    pub fn new() -> Self {
        Self {
            open: Open::Nothing,
            password: SecretEntry::new(Kind::Password),
            code: SecretEntry::new(Kind::Code),
            new: SecretEntry::new(Kind::Password),
            again: SecretEntry::new(Kind::Password),
            reset: 0,
            note: None,
            status: None,
            looking: None,
            asking: None,
            sent: false,
            shown: false,
        }
    }

    fn wipe(&mut self) {
        for entry in [
            &mut self.password,
            &mut self.code,
            &mut self.new,
            &mut self.again,
        ] {
            entry.clear();
        }
        self.reset += 1;
    }

    fn turn_to(&mut self, open: Open) {
        self.wipe();
        self.open = open;
        self.note = None;
    }

    /// An authenticator is in use, so its code is asked for.
    fn has_authenticator(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.totp_enabled)
    }

    fn typed(&mut self, name: &str, text: &str) {
        let entry = match name {
            press::SECURITY_PASSWORD => &mut self.password,
            press::SECURITY_CODE => &mut self.code,
            press::SECURITY_NEW => &mut self.new,
            press::SECURITY_AGAIN => &mut self.again,
            _ => return,
        };
        entry.fill(text);
        self.note = None;
    }

    /// What is wrong with the new password or PIN, once it is typed.
    fn fault(&self, name: &str) -> Option<&'static str> {
        let pin = matches!(self.open, Open::Pin);
        match name {
            _ if self.new.is_empty() => None,
            press::SECURITY_NEW if pin => pin_fault(&self.new.copy()),
            press::SECURITY_NEW => {
                let typed = self.new.copy();
                let letters = std::str::from_utf8(&typed).map_or(0, |t| t.chars().count());
                (letters < SHORTEST_PASSWORD).then_some(first_run::PASSWORD_RULE)
            }
            _ if self.again.is_empty() || *self.new.copy() == *self.again.copy() => None,
            _ if pin => Some(first_run::PINS_DIFFER),
            _ => Some(first_run::PASSWORDS_DIFFER),
        }
    }

    /// Whether the form can be sent.
    fn ready(&self) -> bool {
        let coded = !self.has_authenticator() || !self.code.is_empty();
        let agreed = !self.again.is_empty()
            && [press::SECURITY_NEW, press::SECURITY_AGAIN]
                .iter()
                .all(|name| self.fault(name).is_none());
        let password = !self.password.is_empty();
        self.asking.is_none()
            && !self.sent
            && match self.open {
                Open::Nothing => false,
                Open::Password => password && coded && agreed,
                Open::Pin => password && agreed,
                Open::Authenticator => password && coded,
                Open::Confirm(_) => !self.code.is_empty(),
            }
    }

    /// Takes why a change was not made.
    fn failed(&mut self, error: StepError) {
        let said = match error {
            StepError::Wrong if matches!(self.open, Open::Confirm(_)) => go_live::WRONG_CODE,
            StepError::Wrong => go_live::WRONG_PASSWORD,
            StepError::AskPassword => {
                self.turn_to(Open::Authenticator);
                go_live::START_AGAIN
            }
            StepError::Locked => go_live::ACCOUNT_LOCKED,
            StepError::TooManyTries => go_live::TOO_MANY_TRIES,
            StepError::NotRunning => go_live::NOT_RUNNING,
            StepError::SessionEnded => w::SIGN_IN_AGAIN,
            StepError::Lost => w::NOT_KNOWN,
            StepError::Refused(Some(said)) => {
                self.note = Some((said, Tone::Bad));
                return;
            }
            StepError::NoPin | StepError::NoAuthenticator | StepError::Refused(None) => {
                go_live::REFUSED
            }
        };
        self.note = Some((said.to_owned(), Tone::Bad));
    }

    fn done(&mut self, said: &str) {
        self.turn_to(Open::Nothing);
        self.note = Some((said.to_owned(), Tone::Up));
    }
}

/// What the engine was asked.
enum Asked {
    Pin(Zeroizing<Vec<u8>>, Zeroizing<Vec<u8>>),
    Make(Zeroizing<Vec<u8>>, Zeroizing<Vec<u8>>),
    Confirm(Zeroizing<Vec<u8>>),
}

/// What it answered.
enum Made {
    Pin,
    Authenticator(NewAuthenticator),
    Confirmed,
}

impl SettingsView {
    /// Reads how the account stands when the section is shown, and wipes
    /// what was typed when another is, or when the desk locks.
    pub(super) fn sync_security(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.section(cx) == Section::Security
            && !self.desk.read(cx).desk_lock.read(cx).is_locked();
        if shown == self.security.shown {
            return;
        }
        self.security.shown = shown;
        if shown {
            self.look_at_account(cx);
        } else if !self.security.sent {
            self.security.turn_to(Open::Nothing);
        }
    }

    fn look_at_account(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.engine_link(cx).read(cx).reader() else {
            return;
        };
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.status() });
        self.security.looking = Some(cx.spawn(async move |this, cx| {
            let status = job.await.ok();
            let _ = this.update(cx, |this, cx| {
                this.security.looking = None;
                if status.is_some() {
                    this.security.status = status;
                }
                cx.notify();
            });
        }));
    }

    /// Follows the link: the session after a new password, or why there is
    /// none; and the account once there is a session.
    pub(super) fn follow_security(&mut self, cx: &mut Context<'_, Self>) {
        let link = self.engine_link(cx);
        let link = link.read(cx);
        if self.security.sent && !link.stepping() {
            self.security.sent = false;
            match link.step_error().cloned() {
                Some(error) => self.security.failed(error),
                None => self.security.done(w::PASSWORD_CHANGED),
            }
        } else if self.security.shown
            && self.security.status.is_none()
            && self.security.looking.is_none()
            && link.reader().is_some()
        {
            self.look_at_account(cx);
        }
    }

    pub(super) fn security_typed(
        &mut self,
        name: &str,
        mut text: String,
        cx: &mut Context<'_, Self>,
    ) {
        self.security.typed(name, &text);
        text.zeroize();
        cx.notify();
    }

    pub(super) fn press_security(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if self.desk.read(cx).desk_lock.read(cx).is_locked()
            || self.security.asking.is_some()
            || self.security.sent
        {
            return;
        }
        match id {
            press::SECURITY_SEND => self.send_security(cx),
            press::SECURITY_CHANGE_PASSWORD => self.security.turn_to(Open::Password),
            press::SECURITY_CHANGE_PIN => self.security.turn_to(Open::Pin),
            press::SECURITY_CHANGE_APP => self.security.turn_to(Open::Authenticator),
            press::SECURITY_CANCEL => self.security.turn_to(Open::Nothing),
            _ => {}
        }
        cx.notify();
    }

    fn send_security(&mut self, cx: &mut Context<'_, Self>) {
        if !self.security.ready() {
            return;
        }
        let link = self.engine_link(cx);
        let Some(reader) = link.read(cx).reader() else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        let form = &mut self.security;
        let (password, code, new) = (form.password.take(), form.code.take(), form.new.take());
        form.wipe();
        form.note = None;
        let asked = match form.open {
            Open::Nothing => return,
            Open::Password => {
                form.sent = true;
                link.update(cx, |link, cx| {
                    link.change_password([password, code, new], cx);
                });
                return;
            }
            Open::Pin => Asked::Pin(password, new),
            Open::Authenticator => Asked::Make(password, code),
            Open::Confirm(_) => Asked::Confirm(code),
        };
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            let (client, session) = (&reader.client, &reader.session);
            match asked {
                Asked::Pin(password, pin) => {
                    client.set_pin(session, &password, &pin).map(|()| Made::Pin)
                }
                Asked::Make(password, code) => client
                    .new_authenticator(session, &password, &code)
                    .map(Made::Authenticator),
                Asked::Confirm(code) => client
                    .confirm_authenticator(session, &code)
                    .map(|()| Made::Confirmed),
            }
        });
        self.security.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.security.asking = None;
                this.security_answer(generation, answer, cx);
                this.look_at_account(cx);
                cx.notify();
            });
        }));
    }

    fn security_answer(
        &mut self,
        generation: u64,
        answer: Result<Made, StepError>,
        cx: &mut Context<'_, Self>,
    ) {
        match answer {
            Ok(Made::Pin) => {
                self.security.done(w::PIN_CHANGED);
                // The desk locks with it from now, when there was none.
                if !self.desk.read(cx).desk_lock.read(cx).has_pin() {
                    self.desk.update(cx, |desk, cx| desk.find_pin(cx));
                }
            }
            // Not shown once the section or the desk was left.
            Ok(Made::Authenticator(new)) if self.security.shown => {
                self.security.turn_to(Open::Confirm(new));
            }
            Ok(Made::Authenticator(_)) => self.security.turn_to(Open::Nothing),
            Ok(Made::Confirmed) => self.security.done(w::APP_CHANGED),
            Err(error) => {
                if error == StepError::SessionEnded {
                    let link = self.engine_link(cx);
                    let ended = crate::engine::client::LinkError::SessionEnded;
                    link.update(cx, |link, cx| link.read_failed(generation, &ended, cx));
                }
                self.security.failed(error);
            }
        }
    }

    /// The section.
    pub(super) fn security_page(&self, b: &mut Builder, cx: &App) {
        let signed_in = self.engine_link(cx).read(cx).reader().is_some();
        blocks(b, signed_in, &self.security);
    }
}

fn secret(b: &mut Builder, form: &SecurityForm, id: &str, label: &str, first: bool) {
    b.field(
        id,
        Field {
            label: Some(label.to_owned()),
            masked: true,
            numeric: matches!(form.open, Open::Pin)
                && matches!(id, press::SECURITY_NEW | press::SECURITY_AGAIN),
            no_paste: true,
            submit: Some(press::SECURITY_SEND.to_owned()),
            reset: form.reset,
            width: Some(260.0),
            error: matches!(id, press::SECURITY_NEW | press::SECURITY_AGAIN)
                .then(|| form.fault(id))
                .flatten()
                .map(str::to_owned),
            first,
            ..Field::default()
        },
    );
}

fn acts(b: &mut Builder, form: &SecurityForm, label: &str) {
    let busy = form.asking.is_some() || form.sent;
    b.controls(
        "security-acts",
        vec![
            button(
                press::SECURITY_SEND,
                if busy { w::ASKING } else { label },
                Look::Primary,
                !form.ready(),
            ),
            button(press::SECURITY_CANCEL, w::CANCEL, Look::Ghost, busy),
        ],
    );
}

fn note(b: &mut Builder, form: &SecurityForm) {
    if let Some((words, tone)) = &form.note {
        b.small("security-note", words.clone(), *tone);
    }
}

/// The boxes of the change that is open.
fn open_form(b: &mut Builder, form: &SecurityForm) {
    let code = |b: &mut Builder| {
        if form.has_authenticator() {
            secret(b, form, press::SECURITY_CODE, w::CODE_NOW, false);
        }
    };
    match &form.open {
        Open::Nothing => {}
        Open::Password => {
            secret(b, form, press::SECURITY_PASSWORD, w::PASSWORD_NOW, true);
            code(b);
            secret(b, form, press::SECURITY_NEW, w::PASSWORD_NEW, false);
            secret(b, form, press::SECURITY_AGAIN, w::PASSWORD_AGAIN, false);
            b.quiet("security-detail", w::PASSWORD_LOSES);
            acts(b, form, w::CHANGE_PASSWORD);
        }
        Open::Pin => {
            secret(b, form, press::SECURITY_PASSWORD, w::PASSWORD, true);
            secret(b, form, press::SECURITY_NEW, w::PIN_NEW, false);
            secret(b, form, press::SECURITY_AGAIN, w::PIN_AGAIN, false);
            acts(b, form, w::SAVE_PIN);
        }
        Open::Authenticator => {
            if form.has_authenticator() {
                b.warning("security-replaces", w::APP_REPLACES);
            }
            secret(b, form, press::SECURITY_PASSWORD, w::PASSWORD, true);
            code(b);
            acts(b, form, w::MAKE_APP);
        }
        Open::Confirm(new) => {
            draw_new(b, new);
            secret(b, form, press::SECURITY_CODE, go_live::CODE, true);
            acts(b, form, go_live::CONFIRM);
        }
    }
    note(b, form);
}

fn blocks(b: &mut Builder, signed_in: bool, form: &SecurityForm) {
    let status = form.status.as_ref().filter(|_| signed_in);
    let Some(status) = status else {
        b.quiet(
            "security-closed",
            if signed_in {
                w::READING
            } else {
                w::NEEDS_ENGINE
            },
        );
        if !signed_in {
            let open = button(press::OPEN_SYSTEM, w::OPEN_SYSTEM, Look::Outline, false);
            b.controls("security-open-system", vec![open]);
        }
        note(b, form);
        return;
    };
    let idle = matches!(form.open, Open::Nothing);
    let row = |b: &mut Builder, id: &str, heading, detail, open, (press, label)| {
        section_heading(b, id, heading);
        b.quiet(&format!("{id}-detail"), detail);
        if open {
            open_form(b, form);
        } else if idle {
            b.controls(
                &format!("{id}-acts"),
                vec![button(press, label, Look::Outline, false)],
            );
        }
    };
    row(
        b,
        "security-password",
        w::PASSWORD_HEADING,
        w::PASSWORD_DETAIL,
        matches!(form.open, Open::Password),
        (press::SECURITY_CHANGE_PASSWORD, w::CHANGE_PASSWORD),
    );
    let (detail, label) = if status.has_pin {
        (w::PIN_DETAIL, w::CHANGE_PIN)
    } else {
        (w::NO_PIN_DETAIL, w::SET_PIN)
    };
    row(
        b,
        "security-pin",
        w::PIN_HEADING,
        detail,
        matches!(form.open, Open::Pin),
        (press::SECURITY_CHANGE_PIN, label),
    );
    let (detail, label) = if status.totp_enabled {
        (w::APP_DETAIL, w::CHANGE_APP)
    } else {
        (w::NO_APP_DETAIL, w::SET_APP)
    };
    row(
        b,
        "security-app",
        w::APP_HEADING,
        detail,
        matches!(form.open, Open::Authenticator | Open::Confirm(_)),
        (press::SECURITY_CHANGE_APP, label),
    );
    if idle {
        note(b, form);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::tests as page;

    fn form(totp_enabled: bool) -> SecurityForm {
        SecurityForm {
            status: Some(AuthStatus {
                is_setup: true,
                is_locked: false,
                has_pin: true,
                totp_enabled,
                vault_open: None,
                setup_finished: Some(true),
                vault_presecured: None,
                migration_blocked: None,
            }),
            ..SecurityForm::new()
        }
    }

    fn page_of(form: &SecurityForm) -> flinttrade_screens::tracking::page::Page {
        page::drawn(|b| blocks(b, true, form))
    }

    #[::core::prelude::v1::test]
    fn each_change_asks_for_the_password_in_use_first() {
        for open in [
            press::SECURITY_CHANGE_PASSWORD,
            press::SECURITY_CHANGE_PIN,
            press::SECURITY_CHANGE_APP,
        ] {
            assert!(page::buttons(&page_of(&form(false))).contains(&open.to_owned()));
        }
        let mut form = form(true);
        form.turn_to(Open::Password);
        form.typed(press::SECURITY_NEW, "a longer one");
        form.typed(press::SECURITY_AGAIN, "a longer one");
        assert!(!form.ready(), "the password in use");
        form.typed(press::SECURITY_PASSWORD, "the old one");
        assert!(!form.ready(), "the authenticator's code");
        form.typed(press::SECURITY_CODE, "123456");
        assert!(form.ready());
        form.typed(press::SECURITY_AGAIN, "another one");
        assert_eq!(
            form.fault(press::SECURITY_AGAIN),
            Some(first_run::PASSWORDS_DIFFER)
        );
        assert!(!form.ready());

        let sent = serde_json::to_string(&page_of(&form)).expect("json");
        for secret in ["a longer one", "the old one", "123456"] {
            assert!(!sent.contains(secret), "what is typed is never sent");
        }
        form.turn_to(Open::Nothing);
        assert!(form.password.is_empty() && form.new.is_empty() && form.code.is_empty());
    }

    #[::core::prelude::v1::test]
    fn signed_out_it_only_leads_to_the_sign_in() {
        let page = page::drawn(|b| blocks(b, false, &form(true)));
        assert_eq!(page::buttons(&page), [press::OPEN_SYSTEM]);
    }

    #[::core::prelude::v1::test]
    fn a_pin_is_checked_as_setup_checks_it() {
        let mut form = form(true);
        form.turn_to(Open::Pin);
        form.typed(press::SECURITY_PASSWORD, "the old one");
        for (pin, fault) in [
            ("12", Some(first_run::PIN_WRONG)),
            ("123456", Some(first_run::PIN_EASY)),
            ("482915", None),
        ] {
            form.typed(press::SECURITY_NEW, pin);
            form.typed(press::SECURITY_AGAIN, pin);
            assert_eq!(form.fault(press::SECURITY_NEW), fault, "{pin}");
            assert_eq!(form.ready(), fault.is_none(), "{pin}");
        }
    }

    #[::core::prelude::v1::test]
    fn a_new_authenticator_is_shown_until_its_code_is_right() {
        let mut form = form(false);
        form.turn_to(Open::Confirm(NewAuthenticator {
            key: Zeroizing::new("ABCD2345".to_owned()),
            backup_codes: vec![Zeroizing::new("11112222".to_owned())],
        }));
        form.failed(StepError::Wrong);
        let words = page::words(&page_of(&form));
        for shown in ["ABCD 2345", "11112222", go_live::WRONG_CODE] {
            assert!(words.iter().any(|w| w == shown), "{shown}: {words:?}");
        }
        form.failed(StepError::AskPassword);
        assert!(matches!(form.open, Open::Authenticator));
        form.done(w::APP_CHANGED);
        assert!(
            !page::words(&page_of(&form))
                .iter()
                .any(|w| w == "ABCD 2345")
        );
    }
}
