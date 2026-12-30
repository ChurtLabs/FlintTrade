//! Settings, Risk and safety: the kill switch and turning it off.
//!
//! The engine's switch, one for Practice and Live, takes the account's PIN,
//! or the desk in Live when Live accounts were closed with it. The PIN is
//! masked and never sent text, held in a wiped buffer ([`SecretEntry`])
//! until Turn off, and emptied then and whenever another section is shown.
//! With an engine that does not share its switch, the desk's own is turned
//! off with no PIN, as in the Safety widget.

use flinttrade_screens::tracking::{Tone, page::Field, page::Look};
use flinttrade_view::words::{desk, settings as w};
use gpui_kit::*;
use zeroize::Zeroize as _;

use super::{SettingsView, press, section_heading};
use crate::engine::{
    client::{KillAnswer, LinkError},
    entry::{Kind, SecretEntry},
};
use crate::order_gate::{self, Halt};
use crate::page::{Builder, button};
use crate::safety_view;
use crate::settings_panel::Section;

/// The PIN typed to turn the switch off, and the ask on its way.
pub struct KillForm {
    pin: SecretEntry,
    /// Moves when the PIN's box should empty.
    pin_reset: u64,
    note: Option<String>,
    asking: Option<Task<()>>,
}

/// The switch as the section shows it.
struct KillShown {
    on: bool,
    words: &'static str,
    /// The engine shares it.
    shared: bool,
    /// Turning it off takes the Live mode.
    needs_live: bool,
    /// The desk is in Live.
    in_live: bool,
    /// Live accounts closed with it may still hold something.
    live_left: bool,
}

impl KillForm {
    pub fn new() -> Self {
        Self {
            pin: SecretEntry::new(Kind::Code),
            pin_reset: 0,
            note: None,
            asking: None,
        }
    }

    fn drop_pin(&mut self) {
        self.pin.clear();
        self.pin_reset += 1;
    }
}

impl SettingsView {
    /// Forgets the PIN and what was said when another section is shown.
    pub(super) fn sync_kill(&mut self, cx: &Context<'_, Self>) {
        if self.section(cx) != Section::Risk {
            self.kill.note = None;
            if !self.kill.pin.is_empty() {
                self.kill.drop_pin();
            }
        }
    }

    /// The PIN's box changed: the buffer takes what it holds now, and the
    /// posted copy is wiped.
    pub(super) fn kill_pin_typed(&mut self, mut text: String, cx: &mut Context<'_, Self>) {
        self.kill.pin.fill(&text);
        text.zeroize();
        cx.notify();
    }

    fn kill_shown(&self, cx: &App) -> KillShown {
        let desk = self.desk.read(cx);
        let account = desk.account.read(cx);
        let practice = desk.practice.read(cx);
        let page = practice.kill_switch();
        KillShown {
            on: account.halt() == Some(Halt::KillSwitch),
            words: safety_view::switch_words(account, page),
            shared: page.is_some(),
            needs_live: page.is_some_and(|page| page.reset_needs.as_deref() == Some("live")),
            in_live: practice.in_live(),
            live_left: page.is_some_and(|page| page.live_closed == Some(false)),
        }
    }

    /// Turns the switch off: the desk's own at once, the engine's with the
    /// PIN.
    pub(super) fn turn_kill_off(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.kill_shown(cx);
        if self.desk.read(cx).desk_lock.read(cx).is_locked()
            || self.kill.asking.is_some()
            || !shown.on
            || (shown.needs_live && !shown.in_live)
        {
            return;
        }
        self.kill.note = None;
        if !shown.shared {
            cx.defer(|cx| order_gate::take_orders(None, cx));
            return;
        }
        let link = self.engine_link(cx);
        let Some(reader) = link.read(cx).reader() else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        let pin = self.kill.pin.take();
        self.kill.drop_pin();
        let generation = reader.generation;
        let presses = self.desk.read(cx).account.read(cx).presses();
        // The button said so.
        let left_open = shown.needs_live && shown.live_left;
        let job = cx.background_executor().spawn(async move {
            reader
                .client
                .turn_off_kill_switch(&reader.session, &pin, left_open)
        });
        self.kill.asking = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.kill.asking = None;
                this.kill_answer(generation, presses, result, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn kill_answer(
        &mut self,
        generation: u64,
        presses: u64,
        result: Result<KillAnswer, LinkError>,
        cx: &mut Context<'_, Self>,
    ) {
        match result {
            Ok(KillAnswer::Done(_)) => {
                let practice = self.desk.read(cx).practice.clone();
                cx.defer(move |cx| {
                    order_gate::engine_took_it_off(presses, None, cx);
                    practice.update(cx, |practice, cx| practice.kill_switch_is_off(cx));
                });
            }
            Ok(KillAnswer::Refused(why)) => {
                self.kill.note = Some(why.unwrap_or_else(|| w::KILL_REFUSED.to_owned()));
            }
            Err(error) => {
                self.kill.note = Some(w::KILL_NOT_KNOWN.to_owned());
                let link = self.engine_link(cx);
                link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
            }
        }
    }

    /// The switch's part of the section.
    pub(super) fn kill_part(&self, b: &mut Builder, cx: &App) {
        kill_blocks(b, &self.kill_shown(cx), &self.kill);
    }
}

fn kill_blocks(b: &mut Builder, shown: &KillShown, form: &KillForm) {
    section_heading(b, "kill-switch", desk::KILL_SWITCH);
    b.small(
        "kill-switch-state",
        shown.words,
        if shown.on { Tone::Bad } else { Tone::Plain },
    );
    b.quiet(
        "kill-switch-detail",
        if shown.shared {
            desk::KILL_SWITCH_SHARED
        } else {
            desk::KILL_SWITCH_DETAIL
        },
    );
    if !shown.on {
        return;
    }
    if shown.needs_live && !shown.in_live {
        b.warning("kill-switch-live", desk::KILL_NEEDS_LIVE);
        return;
    }
    let left_open = shown.needs_live && shown.live_left;
    if left_open {
        b.warning("kill-switch-left", desk::KILL_LIVE_LEFT);
    }
    // Live was unlocked with the PIN already.
    if shown.shared && !shown.needs_live {
        b.field(
            press::KILL_PIN,
            Field {
                label: Some(w::KILL_PIN.to_owned()),
                masked: true,
                numeric: true,
                no_paste: true,
                submit: Some(press::KILL_OFF.to_owned()),
                reset: form.pin_reset,
                width: Some(260.0),
                ..Field::default()
            },
        );
    }
    let asking = form.asking.is_some();
    b.controls(
        "kill-switch-off",
        vec![button(
            press::KILL_OFF,
            if asking {
                w::KILL_TURNING_OFF
            } else if left_open {
                desk::KILL_OFF_ANYWAY
            } else {
                desk::TURN_OFF
            },
            Look::Outline,
            asking,
        )],
    );
    if let Some(note) = &form.note {
        b.small("kill-switch-note", note.clone(), Tone::Bad);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(shown: &KillShown, form: &KillForm, id: &str) -> bool {
        let mut b = Builder::window();
        kill_blocks(&mut b, shown, form);
        let page = b.finish();
        let sent = serde_json::to_string(&page).expect("json");
        assert!(!sent.contains("482100"), "the PIN is never sent");
        page.blocks.iter().any(|b| b.id == id)
    }

    #[::core::prelude::v1::test]
    fn the_pin_is_asked_for_only_where_it_turns_the_switch_off() {
        let mut form = KillForm::new();
        form.pin.fill("482100");
        let shown = |on, shared, needs_live| KillShown {
            on,
            words: desk::KILL_STOPPED,
            shared,
            needs_live,
            in_live: false,
            live_left: false,
        };
        let off = "kill-switch-off";
        for (state, pin, button) in [
            (shown(false, true, false), false, false),
            (shown(true, true, false), true, true),
            (shown(true, false, false), false, true),
            (shown(true, true, true), false, false),
        ] {
            assert_eq!(has(&state, &form, press::KILL_PIN), pin);
            assert_eq!(has(&state, &form, off), button);
        }
        // Once in Live, a switch that closed Live accounts needs no PIN, and
        // says so when something may still be open there.
        for left in [false, true] {
            let state = KillShown {
                in_live: true,
                live_left: left,
                ..shown(true, true, true)
            };
            assert!(!has(&state, &form, press::KILL_PIN) && has(&state, &form, off));
            assert_eq!(has(&state, &form, "kill-switch-left"), left);
        }
        form.drop_pin();
        assert!(form.pin.is_empty());
    }
}
