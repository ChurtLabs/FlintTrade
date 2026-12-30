//! The lock screen: FlintTrade's PIN stands between the desk and its panels.
//!
//! When the workspace has a PIN, the desk opens locked and shows only this
//! screen: six masked boxes that take digits only, an Unlock button and one
//! line of status. Each try is checked and recorded by [`crate::pin`] on a
//! background thread. The desk locks again from the top bar's Lock button,
//! the Tools menu, the tray, the shortcut (Ctrl+Shift+L, or Cmd+Shift+L on a
//! Mac), or after the idle lock set in Settings (15 minutes unless changed)
//! without a key press, click, scroll or pointer move.
//!
//! The digits live in one fixed buffer that is wiped as soon as they are
//! sent for checking, when the screen is reset, and when it is dropped. They
//! are never logged.

use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_view::{en_in, words::desk};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use zeroize::{Zeroize as _, Zeroizing};

use crate::pin::{self, Found, Lockout, Outcome, PIN_LENGTH, PinLock};

/// How often the idle check runs.
pub const IDLE_CHECK: Duration = Duration::from_secs(5);

/// What guards the desk.
#[derive(Clone, Debug)]
pub enum Guard {
    /// No PIN in the workspace: the desk never locks.
    NoPin,
    /// The workspace's PIN.
    Pin(PinLock),
    /// The PIN could not be read: the desk stays locked.
    Unreadable,
}

impl Guard {
    /// The guard for what [`pin::find`] found, with one line for the log.
    /// The line names the database file, never the PIN or its hash.
    #[must_use]
    pub fn from_found(found: Found) -> (Self, String) {
        match found {
            Found::NoWorkspace(None) => (
                Self::NoPin,
                "pin: no workspace found; the desk is not locked by a PIN".into(),
            ),
            Found::NoWorkspace(Some(dir)) => (
                Self::NoPin,
                format!(
                    "pin: no account database in {}; the desk is not locked by a PIN",
                    dir.display()
                ),
            ),
            Found::NoPin(path) => (
                Self::NoPin,
                format!(
                    "pin: no PIN set in {}; the desk is not locked by a PIN",
                    path.display()
                ),
            ),
            Found::Pin(lock) => {
                let line = format!("pin: locked by the PIN in {}", lock.path().display());
                (Self::Pin(lock), line)
            }
            Found::Unreadable(path, e) => (
                Self::Unreadable,
                format!(
                    "pin: cannot read {} ({e}); the desk stays locked",
                    path.display()
                ),
            ),
        }
    }
}

/// Whether the desk is locked, shared by the window, the top bar and the
/// lock screen.
pub struct DeskLock {
    guard: Guard,
    locked: bool,
}

impl DeskLock {
    /// Locked from the start unless there is no PIN.
    #[must_use]
    pub fn new(guard: Guard) -> Self {
        let locked = !matches!(guard, Guard::NoPin);
        Self { guard, locked }
    }

    /// Whether a PIN guards the desk, so that it can be locked.
    #[must_use]
    pub fn has_pin(&self) -> bool {
        !matches!(self.guard, Guard::NoPin)
    }

    /// Whether the panels are hidden behind the lock screen.
    #[must_use]
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// The PIN to check, if it can be read.
    #[must_use]
    pub fn pin(&self) -> Option<&PinLock> {
        match &self.guard {
            Guard::Pin(lock) => Some(lock),
            Guard::NoPin | Guard::Unreadable => None,
        }
    }

    /// Locks the desk, if a PIN guards it.
    pub fn lock(&mut self, cx: &mut Context<'_, Self>) {
        if self.has_pin() && !self.locked {
            self.locked = true;
            cx.notify();
        }
    }

    /// Takes the guard found again after setup gave the account a PIN: the
    /// desk stays open, and can be locked from now on. A desk that already
    /// has a guard keeps it.
    pub fn take_guard(&mut self, guard: Guard, cx: &mut Context<'_, Self>) {
        if !self.has_pin() && matches!(guard, Guard::Pin(_)) {
            self.guard = guard;
            cx.notify();
        }
    }

    fn unlock(&mut self, cx: &mut Context<'_, Self>) {
        if self.locked && self.pin().is_some() {
            self.locked = false;
            cx.notify();
        }
    }

    /// The PIN was removed from the account while the desk was locked: the
    /// desk has nothing left to check, so it opens, as it would on a start.
    fn pin_removed(&mut self, cx: &mut Context<'_, Self>) {
        self.guard = Guard::NoPin;
        self.locked = false;
        cx.notify();
    }
}

/// Digits typed so far, at most six, wiped when taken, cleared or dropped.
#[derive(Default)]
pub struct PinEntry {
    digits: [u8; PIN_LENGTH],
    len: usize,
}

impl PinEntry {
    /// Adds one ASCII digit. Anything else, or a seventh digit, is refused.
    pub fn push(&mut self, c: char) -> bool {
        if !c.is_ascii_digit() || self.len == PIN_LENGTH {
            return false;
        }
        // An ASCII digit is one byte.
        self.digits[self.len] = c as u8;
        self.len += 1;
        true
    }

    /// Removes the last digit.
    pub fn pop(&mut self) {
        if self.len > 0 {
            self.len -= 1;
            self.digits[self.len] = 0;
        }
    }

    /// How many digits are typed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether all six are typed.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.len == PIN_LENGTH
    }

    /// The six digits, leaving the entry empty and wiped. `None` until all
    /// six are typed.
    pub fn take(&mut self) -> Option<Zeroizing<[u8; PIN_LENGTH]>> {
        if !self.is_full() {
            return None;
        }
        let pin = Zeroizing::new(self.digits);
        self.clear();
        Some(pin)
    }

    /// Empties and wipes the entry.
    pub fn clear(&mut self) {
        self.digits.zeroize();
        self.len = 0;
    }
}

impl Drop for PinEntry {
    fn drop(&mut self) {
        self.digits.zeroize();
    }
}

/// The digit a key press types, if it types one: an ASCII digit with no
/// Ctrl, Alt, Cmd or Fn held.
#[must_use]
pub fn typed_digit(keystroke: &Keystroke) -> Option<char> {
    let m = &keystroke.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let text = keystroke.key_char.as_deref().unwrap_or(&keystroke.key);
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_digit() => Some(c),
        _ => None,
    }
}

/// The lockout line: `Too many wrong tries. You can try again at 10:42:07 IST.`
/// The time is rounded up to the whole second, so it is never early.
#[must_use]
pub fn locked_out_line(until: f64) -> String {
    let millis = (until.ceil() * 1000.0) as i64;
    let at = IstDateTime::from_unix_millis(millis)
        .unwrap_or_else(|| IstDateTime::from_offset(time::OffsetDateTime::UNIX_EPOCH));
    format!("{} {}.", desk::PIN_LOCKED_OUT, en_in::clock(at))
}

/// Where the lock screen stands.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    /// Waiting for the PIN.
    Ready,
    /// A try is being checked.
    Checking,
    /// The last try was wrong.
    Wrong,
    /// Too many wrong tries; no try until then (Unix seconds).
    LockedOut(f64),
    /// The PIN could not be read when the desk started: no try is possible.
    Unreadable,
    /// A read or a try failed on the way (the file was busy for too long,
    /// say). Nothing unlocked; another try is allowed.
    Failed,
}

impl Status {
    /// Where a fresh lock stands, by whether there is a PIN to check. It is
    /// asked at each lock: the screen is made when the desk starts, and on a
    /// new FlintTrade the PIN comes later, from setup.
    fn fresh(pin: bool) -> Self {
        if pin { Self::Ready } else { Self::Unreadable }
    }
}

/// The lock screen.
pub struct LockScreen {
    desk_lock: Entity<DeskLock>,
    entry: PinEntry,
    status: Status,
    focus: FocusHandle,
    check: Option<Task<()>>,
    lift: Option<Task<()>>,
}

impl LockScreen {
    /// A lock screen for `desk_lock`, reading the lockout at once.
    pub fn new(desk_lock: Entity<DeskLock>, cx: &mut Context<'_, Self>) -> Self {
        let status = Status::fresh(desk_lock.read(cx).pin().is_some());
        let mut this = Self {
            desk_lock,
            entry: PinEntry::default(),
            status,
            focus: cx.focus_handle(),
            check: None,
            lift: None,
        };
        this.refresh_lockout(cx);
        this
    }

    /// Clears the entry and reads the lockout again, for a fresh lock.
    pub fn reset(&mut self, cx: &mut Context<'_, Self>) {
        self.entry.clear();
        self.check = None;
        self.status = Status::fresh(self.desk_lock.read(cx).pin().is_some());
        self.refresh_lockout(cx);
        cx.notify();
    }

    /// Reads the lockout on a background thread and shows it.
    fn refresh_lockout(&mut self, cx: &mut Context<'_, Self>) {
        let Some(lock) = self.desk_lock.read(cx).pin().cloned() else {
            return;
        };
        let job = cx
            .background_executor()
            .spawn(async move { lock.lockout(pin::unix_now()) });
        self.lift = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| this.show_lockout(result, cx));
        }));
    }

    fn show_lockout(
        &mut self,
        result: Result<Lockout, pin::account::AccountError>,
        cx: &mut Context<'_, Self>,
    ) {
        match result {
            Ok(Lockout::Open) => {
                if matches!(self.status, Status::LockedOut(_)) {
                    self.status = Status::Ready;
                }
            }
            Ok(Lockout::Until(until)) => self.locked_out(until, cx),
            Err(e) => self.failed(&e),
        }
        cx.notify();
    }

    /// Shows the lockout and reads it again when it should lift.
    fn locked_out(&mut self, until: f64, cx: &mut Context<'_, Self>) {
        self.entry.clear();
        self.status = Status::LockedOut(until);
        let wait = Duration::from_secs_f64((until - pin::unix_now()).clamp(0.0, 3600.0))
            + Duration::from_millis(250);
        self.lift = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| this.refresh_lockout(cx));
        }));
    }

    fn failed(&mut self, e: &pin::account::AccountError) {
        // The error names the file or SQLite's complaint, never the PIN.
        crate::logbook::note(&format!("pin: {e}; the desk stays locked"));
        self.entry.clear();
        self.status = Status::Failed;
    }

    /// Whether digits can be typed and sent.
    fn typing(&self) -> bool {
        matches!(self.status, Status::Ready | Status::Wrong | Status::Failed)
    }

    /// Sends the six digits for checking.
    fn submit(&mut self, cx: &mut Context<'_, Self>) {
        if !self.typing() {
            return;
        }
        let Some(lock) = self.desk_lock.read(cx).pin().cloned() else {
            return;
        };
        let Some(digits) = self.entry.take() else {
            return;
        };
        self.status = Status::Checking;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let result = lock.try_pin(digits.as_slice(), pin::unix_now);
            drop(digits);
            result
        });
        self.check = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| this.checked(result, cx));
        }));
    }

    fn checked(
        &mut self,
        result: Result<Outcome, pin::account::AccountError>,
        cx: &mut Context<'_, Self>,
    ) {
        match result {
            Ok(Outcome::Unlocked) => {
                self.status = Status::Ready;
                self.desk_lock.update(cx, |l, cx| l.unlock(cx));
            }
            Ok(
                Outcome::Wrong {
                    lockout: Lockout::Open,
                }
                | Outcome::NotSixDigits,
            ) => self.status = Status::Wrong,
            Ok(
                Outcome::Wrong {
                    lockout: Lockout::Until(until),
                }
                | Outcome::LockedOut { until },
            ) => self.locked_out(until, cx),
            Ok(Outcome::NoPin) => {
                self.status = Status::Ready;
                self.desk_lock.update(cx, |l, cx| l.pin_removed(cx));
            }
            Err(e) => self.failed(&e),
        }
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
        let typing = self.typing();
        let handled = match event.keystroke.key.as_str() {
            "enter" => {
                self.submit(cx);
                true
            }
            "backspace" if typing => {
                self.entry.pop();
                true
            }
            "escape" if typing => {
                self.entry.clear();
                true
            }
            _ => typing && typed_digit(&event.keystroke).is_some_and(|c| self.entry.push(c)),
        };
        // A fresh PIN replaces the last try's message.
        if handled && matches!(self.status, Status::Wrong | Status::Failed) && self.entry.len() > 0
        {
            self.status = Status::Ready;
        }
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn status_line(&self) -> Option<String> {
        match self.status {
            Status::Ready => None,
            Status::Checking => Some(desk::PIN_CHECKING.into()),
            Status::Wrong => Some(desk::PIN_WRONG.into()),
            Status::LockedOut(until) => Some(locked_out_line(until)),
            Status::Unreadable | Status::Failed => Some(desk::PIN_UNREADABLE.into()),
        }
    }
}

impl Focusable for LockScreen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LockScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let typing = self.typing();
        let focused = self.focus.is_focused(window);
        let filled = self.entry.len();
        let cells = (0..PIN_LENGTH).map(|i| {
            let current = typing && focused && i == filled.min(PIN_LENGTH - 1);
            div()
                .id(("pin-cell", i))
                .w(px(40.))
                .h(px(48.))
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .rounded(theme.radius)
                .border_color(if current { theme.ring } else { theme.input })
                .bg(theme.background)
                .text_color(theme.foreground)
                .text_lg()
                .when(!typing, |cell| cell.opacity(0.5))
                .child(if i < filled { "●" } else { "" })
        });
        let status_colour = match self.status {
            Status::Checking | Status::Ready => muted,
            Status::Wrong | Status::LockedOut(_) | Status::Unreadable | Status::Failed => {
                theme.danger
            }
        };

        v_flex()
            .id("lock-screen")
            .key_context("LockScreen")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .items_center()
            .justify_center()
            .bg(theme.background)
            .child(
                v_flex()
                    .w(px(360.))
                    .gap_3()
                    .p_6()
                    .items_center()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius_lg)
                    .bg(theme.popover)
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(desk::LOCKED_TITLE),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .text_center()
                            .child(desk::PIN_PROMPT),
                    )
                    .child(div().text_xs().text_color(muted).child(desk::PIN))
                    .child(
                        h_flex()
                            .id("pin-cells")
                            .gap_2()
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.focus.focus(window, cx);
                                cx.notify();
                            }))
                            .children(cells),
                    )
                    .child(
                        Button::new("unlock")
                            .label(desk::UNLOCK)
                            .primary()
                            .w_full()
                            .disabled(!(typing && self.entry.is_full()))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.focus.focus(window, cx);
                                this.submit(cx);
                            })),
                    )
                    .children(self.status_line().map(|line| {
                        div()
                            .text_sm()
                            .text_center()
                            .text_color(status_colour)
                            .child(line)
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_center()
                            .text_color(muted)
                            .child(desk::PIN_SHARED_NOTE),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.into(),
            key_char: key_char.map(Into::into),
        }
    }

    #[::core::prelude::v1::test]
    fn the_entry_takes_six_digits_and_nothing_else() {
        let mut entry = PinEntry::default();
        for c in "12a3 4５5".chars() {
            entry.push(c);
        }
        assert_eq!(entry.len(), 5);
        assert!(entry.take().is_none(), "five digits are not a PIN");
        assert!(entry.push('7'));
        assert!(!entry.push('8'), "a seventh digit is refused");
        let pin = entry.take().expect("six digits");
        assert_eq!(pin.as_slice(), b"123457");
        assert_eq!(entry.len(), 0);
        assert_eq!(entry.digits, [0; PIN_LENGTH], "taking wipes the buffer");
    }

    #[::core::prelude::v1::test]
    fn backspace_and_clear_wipe_what_they_remove() {
        let mut entry = PinEntry::default();
        for c in "9876".chars() {
            entry.push(c);
        }
        entry.pop();
        assert_eq!(entry.len(), 3);
        assert_eq!(entry.digits, [b'9', b'8', b'7', 0, 0, 0]);
        entry.clear();
        assert_eq!(entry.digits, [0; PIN_LENGTH]);
        entry.pop();
        assert_eq!(entry.len(), 0);
    }

    #[::core::prelude::v1::test]
    fn only_plain_digit_keys_type() {
        let none = Modifiers::none();
        assert_eq!(typed_digit(&key("4", Some("4"), none)), Some('4'));
        assert_eq!(typed_digit(&key("4", None, none)), Some('4'));
        assert_eq!(typed_digit(&key("a", Some("a"), none)), None);
        assert_eq!(typed_digit(&key("enter", None, none)), None);
        // Shift+4 types "$" on most layouts.
        let shift = Modifiers {
            shift: true,
            ..Modifiers::none()
        };
        assert_eq!(typed_digit(&key("4", Some("$"), shift)), None);
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::none()
        };
        assert_eq!(typed_digit(&key("4", None, ctrl)), None);
        assert_eq!(typed_digit(&key("５", Some("５"), none)), None);
    }

    #[::core::prelude::v1::test]
    fn the_lockout_line_reads_in_ist_and_is_never_early() {
        // 14 Dec 2025 05:12:06.2 UTC is 10:42:06.2 IST.
        let until = 1_765_689_126.2;
        let line = locked_out_line(until);
        assert!(line.starts_with(desk::PIN_LOCKED_OUT));
        assert!(line.ends_with(" 10:42:07 IST."), "{line}");
    }

    #[::core::prelude::v1::test]
    fn each_lock_asks_again_whether_there_is_a_pin() {
        // Made at start on a new FlintTrade, locked after setup set the PIN.
        assert_eq!(Status::fresh(false), Status::Unreadable);
        assert_eq!(Status::fresh(true), Status::Ready);
    }

    #[::core::prelude::v1::test]
    fn a_desk_without_a_pin_never_locks() {
        let desk = DeskLock::new(Guard::NoPin);
        assert!(!desk.is_locked() && !desk.has_pin() && desk.pin().is_none());
        let unreadable = DeskLock::new(Guard::Unreadable);
        assert!(unreadable.is_locked() && unreadable.has_pin() && unreadable.pin().is_none());
    }
}
