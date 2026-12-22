//! The safety widget, FlintTrade's own: the desk's kill switch, the MTM
//! breaker against the day's loss limit and the limits the desk order gate
//! enforces.
//!
//! The kill switch and the breaker live in the desk order gate (see
//! [`order_gate::Halt`]): while either is on the gate refuses new trades.
//! Every safety notice stays on screen until it is closed. The breaker
//! watches the Practice account's MTM, so it watches nothing until Practice
//! is in effect; in Practice a card shows the account's figures and the
//! engine's own kill switch ([`crate::practice_sheet`]). Live stays locked.
//! Its screen is NSH's ([`crate::screen_host`]): the switch there only
//! asks this widget, which turns it through the order gate.

use flinttrade_core::Decimal;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    safety::{Card, Line, Safety, Word},
};
use flinttrade_view::{en_in, practice::Figure, theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    order_gate,
    practice_sheet::SafetyCard,
    safety_view::{self, SafetyView},
    screen_host::{self, Mount, ScreenPanel},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Safety";

/// The safety panel.
pub struct SafetyPanel {
    h: WidgetHandles,
    view: SafetyView,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl SafetyPanel {
    /// A safety widget.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let subs = vec![
            cx.observe(&h.account, |this, _, cx| this.refresh(cx)),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
            cx.observe(&h.practice, |this, _, cx| this.refresh(cx)),
        ];
        let view = Self::read(h, cx);
        Self {
            h: h.clone(),
            view,
            mount: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn read(h: &WidgetHandles, cx: &App) -> SafetyView {
        // The breaker watches the Practice account's MTM; outside Practice,
        // and before it is read, there is no loss to show.
        let mtm = order_gate::watched_mtm(h.practice.read(cx)).unwrap_or_default();
        safety_view::build(h.account.read(cx), mtm)
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let view = Self::read(&self.h, cx);
        if view != self.view {
            self.view = view;
            cx.notify();
        }
    }

    fn set_kill_switch(&mut self, on: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        order_gate::kill_switch(on, window, cx);
        // Turning it off clears a tripped breaker, which trips again at once
        // if the loss is still past the limit.
        if !on {
            order_gate::watch_breaker(Some(window), cx);
        }
        self.refresh(cx);
    }
}

impl EventEmitter<PanelEvent> for SafetyPanel {}
impl Focusable for SafetyPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for SafetyPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, LinkColour::Unlinked));
        state
    }
}
impl Panel for SafetyPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_SAFETY,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_SAFETY.into())
    }
}

/// The colour of the day's MTM: none at nothing, a fall's below it, a
/// rise's above it.
fn mtm_tone(value: Decimal) -> Tone {
    if value.round_dp(2).is_zero() {
        Tone::Plain
    } else if value.is_sign_negative() {
        Tone::Down
    } else {
        Tone::Up
    }
}

fn figure(label: &str, value: String, tone: Tone) -> Line {
    Line::Figure {
        label: label.to_owned(),
        value,
        tone,
        word: false,
    }
}

fn note(text: &str) -> Line {
    Line::Note {
        text: text.to_owned(),
        small: true,
    }
}

/// The Practice account's card.
fn practice_card(card: SafetyCard) -> Card {
    let line = |f: Figure| figure(f.label, f.value, screen_host::tone(f.tone));
    let mut lines: Vec<Line> = match card.figures.body {
        Ok(figures) => figures.into_iter().map(line).collect(),
        Err(why) => vec![Line::Note {
            text: why.to_owned(),
            small: false,
        }],
    };
    lines.push(line(card.engine_kill_switch));
    lines.push(note(card.detail));
    Card {
        title: card.figures.title.to_owned(),
        account: true,
        read_at: card.figures.read_at,
        lines,
        ..Card::default()
    }
}

/// The desk's cards: the kill switch, the breaker and the limits.
#[must_use]
pub fn desk_cards(v: &SafetyView) -> Vec<Card> {
    let on = v.kill_switch();
    let tripped = v.tripped();
    let used = f32::try_from(v.used).unwrap_or(0.) / 100.;
    vec![
        Card {
            title: desk::KILL_SWITCH.to_owned(),
            alert: on,
            lines: vec![
                Line::Switch {
                    label: if on { desk::TURN_OFF } else { desk::TURN_ON }.to_owned(),
                    on,
                },
                note(desk::KILL_SWITCH_DETAIL),
            ],
            ..Card::default()
        },
        Card {
            title: desk::MTM_BREAKER.to_owned(),
            badge: Some(Word {
                text: v.breaker_word().to_owned(),
                tone: if tripped { Tone::Bad } else { Tone::Up },
            }),
            alert: tripped,
            lines: vec![
                figure(desk::DAY_MTM, en_in::signed(v.mtm, 2), mtm_tone(v.mtm)),
                figure(desk::DAY_LOSS_LIMIT, en_in::rupees(v.limit, 0), Tone::Plain),
                figure(desk::LIMIT_USED, v.used_text(), Tone::Plain),
                Line::Bar {
                    share: used.clamp(0., 1.),
                    tone: if tripped { Tone::Bad } else { Tone::Down },
                },
            ],
            ..Card::default()
        },
        Card {
            title: desk::RISK_LIMITS.to_owned(),
            lines: vec![
                figure(desk::LOTS_PER_ORDER, SafetyView::lots_text(), Tone::Plain),
                Line::Figure {
                    label: desk::OTHER_MODES.to_owned(),
                    value: desk::LOCKED.to_owned(),
                    tone: Tone::Muted,
                    word: true,
                },
            ],
            ..Card::default()
        },
    ]
}

impl ScreenPanel for SafetyPanel {
    fn screen(&self, cx: &App) -> Screen {
        let practice = self.h.practice.read(cx);
        let card = practice.in_practice().then(|| {
            practice_card(crate::practice_sheet::safety_card(
                practice.book(),
                practice.reading(),
            ))
        });
        Screen::Safety(Safety {
            practice: card,
            cards: desk_cards(&self.view),
            detail: desk::SAFETY_DETAIL.to_owned(),
        })
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::KillSwitch { on } = action {
            self.set_kill_switch(on, window, cx);
        }
    }
}

impl Render for SafetyPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_SAFETY,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::order_gate::Account;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    #[::core::prelude::v1::test]
    fn the_cards_say_what_the_gate_says() {
        let v = safety_view::build(&Account::default(), d("-10625"));
        let cards = desk_cards(&v);
        assert_eq!(cards.len(), 3);
        assert!(!cards[0].alert);
        assert_eq!(
            cards[0].lines[0],
            Line::Switch {
                label: desk::TURN_ON.to_owned(),
                on: false
            }
        );
        assert_eq!(
            cards[1].badge.as_ref().map(|b| (b.text.as_str(), b.tone)),
            Some((desk::ARMED, Tone::Up))
        );
        assert_eq!(
            cards[1].lines[0],
            figure(desk::DAY_MTM, en_in::signed(d("-10625"), 2), Tone::Down)
        );
        assert_eq!(
            cards[1].lines[3],
            Line::Bar {
                share: 0.425,
                tone: Tone::Down
            }
        );
        let mut account = Account::default();
        order_gate::set_kill_switch(&mut account, true);
        let cards = desk_cards(&safety_view::build(&account, d("-30000")));
        assert!(cards[0].alert && cards[1].alert);
        assert_eq!(cards[1].badge.as_ref().map(|b| b.tone), Some(Tone::Bad));
    }

    #[::core::prelude::v1::test]
    fn the_day_mtm_is_coloured_by_its_sign() {
        assert_eq!(mtm_tone(d("0.004")), Tone::Plain);
        assert_eq!(mtm_tone(d("-1")), Tone::Down);
        assert_eq!(mtm_tone(d("12.5")), Tone::Up);
    }
}
