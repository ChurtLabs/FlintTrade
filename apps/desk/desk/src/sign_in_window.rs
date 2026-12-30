//! Sign in: the FlintTrade password and, when the account uses one, the
//! authenticator code, in a small window of its own.
//!
//! The PIN opens the desk; the password opens the engine, which holds the
//! accounts, prices and Practice. A desk that was locked or started again
//! has no engine session, so this window opens by itself once the desk is
//! open ([`Offer`]), and the top bar has a button for it.
//!
//! The boxes are the page's masked boxes: the page never sends them text,
//! what is typed is held in a wiped buffer ([`SecretEntry`]) until Sign in
//! hands it to the engine link, and neither takes a paste. Nothing here
//! logs, shows or saves them. Settings, System uses the same form.

use flinttrade_screens::tracking::{
    Action, Screen, Tone as PageTone,
    page::{Field, Look},
};
use flinttrade_view::words::system as w;
use gpui_kit::*;
use zeroize::Zeroize as _;

use crate::{
    app::Desk,
    engine::{
        EngineLink, LinkState, SignInNote,
        entry::{Kind, SecretEntry},
    },
    page::{Builder, button},
    screen_host::{self, Mount, ScreenPanel},
    shortcuts::{CloseSettings, SETTINGS_CONTEXT},
};

/// What the form's boxes and buttons post.
pub mod press {
    pub const PASSWORD: &str = "engine-password";
    pub const CODE: &str = "engine-code";
    pub const SIGN_IN: &str = "engine-sign-in";
    pub const NOT_NOW: &str = "not-now";
}

/// What is typed in the sign-in form.
pub struct SignInForm {
    password: SecretEntry,
    code: SecretEntry,
    /// Moves when both boxes should empty.
    reset: u64,
}

/// What the form needs to know of the engine and the desk.
#[derive(Clone, Copy)]
pub struct Asked {
    pub state: LinkState,
    pub wants_code: bool,
    pub note: Option<SignInNote>,
    /// The desk is locked: nothing is sent.
    pub locked: bool,
}

impl Asked {
    /// As the desk stands now.
    pub fn of(desk: &Desk, cx: &App) -> Self {
        let link = desk.engine.read(cx);
        Self {
            state: link.state(),
            wants_code: link.wants_code(),
            note: link.note(),
            locked: desk.desk_lock.read(cx).is_locked(),
        }
    }
}

impl SignInForm {
    pub fn new() -> Self {
        Self {
            password: SecretEntry::new(Kind::Password),
            code: SecretEntry::new(Kind::Code),
            reset: 0,
        }
    }

    /// Wipes what was typed and empties both boxes.
    pub fn clear(&mut self) {
        self.password.clear();
        self.code.clear();
        self.reset += 1;
    }

    /// A box changed: the buffer takes what it holds now, and the posted
    /// copy is wiped. Whether the box is one of this form's.
    pub fn typed(&mut self, id: &str, text: &mut String) -> bool {
        let entry = match id {
            press::PASSWORD => &mut self.password,
            press::CODE => &mut self.code,
            _ => return false,
        };
        entry.fill(text);
        text.zeroize();
        true
    }

    /// Whether everything the engine asks for is typed.
    fn ready(&self, wants_code: bool) -> bool {
        !self.password.is_empty() && (!wants_code || !self.code.is_empty())
    }

    /// Hands what is typed to the engine link, and empties the boxes.
    pub fn submit(&mut self, asked: Asked, link: &Entity<EngineLink>, cx: &mut App) {
        if asked.locked || !self.ready(asked.wants_code) {
            return;
        }
        let password = self.password.take();
        let code = asked.wants_code.then(|| self.code.take());
        self.clear();
        link.update(cx, |link, cx| link.sign_in(password, code, cx));
    }

    /// The boxes, Sign in, `beside` it, and why the last try failed.
    pub fn draw(
        &self,
        b: &mut Builder,
        asked: Asked,
        beside: Option<flinttrade_screens::tracking::page::Control>,
    ) {
        let busy = asked.state == LinkState::SigningIn;
        // In its own window the password box takes the keyboard at once.
        let password = Field {
            first: beside.is_some(),
            ..secret_box(w::PASSWORD, self.reset)
        };
        b.field(press::PASSWORD, password);
        if asked.wants_code {
            b.field(press::CODE, secret_box(w::AUTHENTICATOR_CODE, self.reset))
                .quiet("authenticator-detail", w::AUTHENTICATOR_DETAIL);
        }
        let mut buttons = vec![button(
            press::SIGN_IN,
            if busy { w::SIGNING_IN } else { w::SIGN_IN },
            Look::Primary,
            busy || asked.locked || !self.ready(asked.wants_code),
        )];
        buttons.extend(beside);
        b.controls("sign-in", buttons);
        let note = asked.note.map(|n| match n {
            SignInNote::Wrong => w::WRONG_SIGN_IN,
            SignInNote::TooManyTries => w::TOO_MANY_TRIES,
            SignInNote::Failed => w::SIGN_IN_FAILED,
        });
        if let Some(line) = note {
            b.small("sign-in-note", line, PageTone::Bad);
        }
    }
}

/// A masked box of the form: it is never sent text, takes no paste, and
/// Return signs in.
fn secret_box(label: &str, reset: u64) -> Field {
    Field {
        label: Some(label.to_owned()),
        value: None,
        masked: true,
        // A clipboard copy of the password would outlive the desk.
        no_paste: true,
        submit: Some(press::SIGN_IN.to_owned()),
        reset,
        width: Some(260.0),
        ..Field::default()
    }
}

/// Whether the form can be used while the link stands so.
pub const fn can_sign_in(state: LinkState) -> bool {
    matches!(
        state,
        LinkState::SignedOut | LinkState::SessionEnded | LinkState::SigningIn
    )
}

/// How the link stands without a session, and what to do about it.
pub const fn link_words(state: LinkState) -> (&'static str, Option<&'static str>) {
    match state {
        LinkState::Checking => (w::CHECKING, None),
        LinkState::NotLocal => (w::NOT_LOCAL, Some(w::NOT_LOCAL_DETAIL)),
        LinkState::NotRunning => (w::NOT_RUNNING, Some(w::NOT_RUNNING_DETAIL)),
        LinkState::NotSetUp => (w::NOT_SET_UP, Some(w::NOT_SET_UP_DETAIL)),
        LinkState::AccountLocked => (w::ACCOUNT_LOCKED, Some(w::ACCOUNT_LOCKED_DETAIL)),
        LinkState::Paused => (w::ENGINE_PAUSED, Some(w::ENGINE_PAUSED_DETAIL)),
        LinkState::SignedOut => (w::SIGNED_OUT, Some(w::SIGNED_OUT_DETAIL)),
        LinkState::SigningIn => (w::SIGNING_IN, None),
        LinkState::SessionEnded => (w::SESSION_ENDED, Some(w::SESSION_ENDED_DETAIL)),
        LinkState::Unreadable => (w::UNREADABLE, Some(w::UNREADABLE_DETAIL)),
        LinkState::SignedIn => (w::SIGNED_IN_AS, Some(w::SIGNED_IN_DETAIL)),
    }
}

/// When the sign-in window opens by itself: once each time the desk is
/// opened without a session, and once when a session ends on its own. One
/// closed by hand, or a sign-out the person asked for, is left alone.
#[derive(Debug, Default)]
pub struct Offer {
    asked: bool,
    /// There was a session when last looked at.
    session: bool,
}

impl Offer {
    /// Takes how things stand now; whether to open the window.
    pub fn look(&mut self, state: LinkState, needs_setup: bool, locked: bool) -> bool {
        if locked {
            *self = Self::default();
            return false;
        }
        match state {
            LinkState::SignedIn => {
                self.session = true;
                self.asked = true;
            }
            LinkState::SessionEnded | LinkState::NotRunning if self.session => {
                *self = Self::default();
            }
            LinkState::SignedOut => self.session = false,
            _ => {}
        }
        let open = matches!(state, LinkState::SignedOut | LinkState::SessionEnded);
        if !open || needs_setup || self.asked {
            return false;
        }
        self.asked = true;
        true
    }
}

/// The window's root view.
pub struct SignInView {
    desk: Entity<Desk>,
    form: SignInForm,
    focus: FocusHandle,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl SignInView {
    /// The window on the running desk. It closes itself once signed in, or
    /// when the desk locks.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let appearance = desk.read(cx).appearance.clone();
        let engine = desk.read(cx).engine.clone();
        let lock = desk.read(cx).desk_lock.clone();
        let subs = vec![
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            cx.observe_in(&engine, window, |_, engine, window, cx| {
                if engine.read(cx).state() == LinkState::SignedIn {
                    window.remove_window();
                }
                cx.notify();
            }),
            cx.observe_in(&lock, window, |this, lock, window, cx| {
                if lock.read(cx).is_locked() {
                    this.form.clear();
                    window.remove_window();
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            desk,
            form: SignInForm::new(),
            focus,
            mount: None,
            _subs: subs,
        }
    }
}

impl ScreenPanel for SignInView {
    fn screen(&self, cx: &App) -> Screen {
        let asked = Asked::of(self.desk.read(cx), cx);
        let mut b = Builder::window();
        b.title("title", w::SIGN_IN_TITLE);
        if can_sign_in(asked.state) {
            if asked.state == LinkState::SessionEnded {
                b.warning("ended", w::SESSION_ENDED);
            }
            b.quiet("why", w::SIGN_IN_WHY);
            let not_now = button(press::NOT_NOW, w::NOT_NOW, Look::Ghost, false);
            self.form.draw(&mut b, asked, Some(not_now));
        } else {
            let (words, detail) = link_words(asked.state);
            b.text("state", words, PageTone::Warn);
            if let Some(detail) = detail {
                b.quiet("state-detail", detail);
            }
        }
        Screen::Page(Box::new(b.finish()))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, mut text } => {
                self.form.typed(&id, &mut text);
            }
            Action::Press { id } if id == press::SIGN_IN => {
                let desk = self.desk.read(cx);
                let (asked, link) = (Asked::of(desk, cx), desk.engine.clone());
                self.form.submit(asked, &link, cx);
            }
            Action::Press { id } if id == press::NOT_NOW => window.remove_window(),
            _ => {}
        }
        cx.notify();
    }
}

impl Focusable for SignInView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for SignInView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let mut mount = self.mount.take();
        let new = mount.is_none();
        let title = w::SIGN_IN_TITLE;
        let shown = screen_host::mounted(self, &mut mount, &appearance, title, window, cx);
        if let Some(mount) = mount.as_ref().filter(|_| new) {
            mount.focus_handle(cx).focus(window, cx);
        }
        self.mount = mount;
        div()
            .id("sign-in-window")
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
    use flinttrade_screens::tracking::page::Part as Block;

    const OUT: Asked = Asked {
        state: LinkState::SignedOut,
        wants_code: false,
        note: None,
        locked: false,
    };
    const CODE: Asked = Asked {
        wants_code: true,
        ..OUT
    };

    fn drawn(form: &SignInForm, asked: Asked) -> flinttrade_screens::tracking::page::Page {
        let mut b = Builder::window();
        form.draw(&mut b, asked, None);
        b.finish()
    }

    #[::core::prelude::v1::test]
    fn the_sign_in_boxes_are_masked_and_never_sent_text() {
        let mut form = SignInForm::new();
        let mut typed = "correct horse".to_owned();
        assert!(form.typed(press::PASSWORD, &mut typed));
        assert!(typed.is_empty(), "the posted copy is wiped");
        assert!(form.typed(press::CODE, &mut "123456".to_owned()));
        assert!(!form.typed("broker-box:0", &mut "x".to_owned()));
        let page = drawn(&form, CODE);
        let json = serde_json::to_string(&page).expect("a page");
        assert!(!json.contains("correct horse") && !json.contains("123456"));
        let boxes: Vec<Field> = page
            .blocks
            .into_iter()
            .filter_map(|b| match b.part {
                Block::Field { field } => Some(field),
                _ => None,
            })
            .collect();
        assert_eq!(boxes.len(), 2);
        for f in &boxes {
            assert!(f.masked && f.no_paste);
            assert_eq!(f.value, None);
            assert_eq!(f.submit.as_deref(), Some(press::SIGN_IN));
        }
    }

    #[::core::prelude::v1::test]
    fn clearing_the_form_wipes_both_and_empties_the_boxes() {
        let mut form = SignInForm::new();
        form.password.fill("pw");
        form.code.fill("1");
        let before = form.reset;
        form.clear();
        assert!(form.password.is_empty() && form.code.is_empty());
        assert_eq!(form.reset, before + 1);
    }

    #[::core::prelude::v1::test]
    fn sign_in_waits_for_what_the_engine_asks_and_an_open_desk() {
        let off = |form: &SignInForm, asked: Asked| {
            let page = drawn(form, asked);
            let part = page.blocks.into_iter().find(|b| b.id == "sign-in");
            matches!(part.map(|b| b.part), Some(Block::Controls { controls })
                if controls[0] == button(press::SIGN_IN, w::SIGN_IN, Look::Primary, true))
        };
        let mut form = SignInForm::new();
        assert!(off(&form, OUT), "nothing typed");
        form.password.fill("pw");
        assert!(!off(&form, OUT));
        assert!(off(&form, CODE), "the code is missing");
        assert!(
            off(
                &form,
                Asked {
                    locked: true,
                    ..OUT
                }
            ),
            "the desk is locked"
        );
    }

    #[::core::prelude::v1::test]
    fn the_password_is_asked_for_once_after_each_unlock() {
        use LinkState as S;
        let mut offer = Offer::default();
        assert!(!offer.look(S::SignedOut, false, true), "locked");
        assert!(!offer.look(S::Checking, false, false));
        assert!(offer.look(S::SignedOut, false, false));
        assert!(!offer.look(S::SignedOut, false, false), "closed by hand");
        assert!(!offer.look(S::SigningIn, false, false));
        assert!(!offer.look(S::SignedOut, false, false), "a wrong password");
        offer.look(S::SignedOut, false, true);
        assert!(offer.look(S::SignedOut, false, false), "unlocked again");
    }

    #[::core::prelude::v1::test]
    fn a_session_that_ends_by_itself_is_asked_for_again_but_a_sign_out_is_not() {
        use LinkState as S;
        let mut offer = Offer::default();
        assert!(!offer.look(S::SignedIn, false, false));
        assert!(!offer.look(S::Checking, false, false));
        assert!(
            !offer.look(S::SignedOut, false, false),
            "their own sign-out"
        );
        assert!(!offer.look(S::SignedIn, false, false));
        assert!(offer.look(S::SessionEnded, false, false));
        assert!(!offer.look(S::SessionEnded, false, false));
        // The engine stopped and came back.
        assert!(!offer.look(S::SignedIn, false, false));
        assert!(!offer.look(S::NotRunning, false, false));
        assert!(offer.look(S::SignedOut, false, false));
    }

    #[::core::prelude::v1::test]
    fn setup_comes_before_a_sign_in() {
        let mut offer = Offer::default();
        assert!(!offer.look(LinkState::SignedOut, true, false));
        assert!(offer.look(LinkState::SignedOut, false, false));
    }
}
