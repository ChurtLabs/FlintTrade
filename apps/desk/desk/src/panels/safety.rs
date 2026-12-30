//! The safety widget, FlintTrade's own: the desk's kill switch, the MTM
//! breaker against the day's loss limit and the limits the desk order gate
//! enforces.
//!
//! The kill switch and the breaker live in the desk order gate (see
//! [`order_gate::Halt`]): while either is on the gate refuses new trades.
//! Every safety notice stays on screen until it is closed. The breaker
//! watches the Practice account's MTM, so it watches nothing until Practice
//! is in effect; in Practice a card shows the account's figures and the
//! engine's own kill switch ([`crate::practice_sheet`]). An engine that
//! shares its switch and watches the day's loss takes the place of both:
//! the card then has two buttons, and the PIN in Settings turns it off.
//! Live stays locked. Its screen is NSH's ([`crate::screen_host`]): the
//! buttons there only ask this widget, which presses the switch through the
//! order gate.

use flinttrade_core::Decimal;
use flinttrade_desk_core::LIVE_OPEN;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    safety::{Card, KillButton, KillPress, Line, Safety, Word},
};
use flinttrade_view::{
    en_in,
    engine::LossDay,
    practice::Figure,
    theme::LinkColour,
    words::{desk, practice},
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;
use std::time::Duration;

use super::WidgetHandles;
use crate::{
    app::Desk,
    order_gate,
    practice_sheet::SafetyCard,
    risk_limits,
    safety_view::{self, SafetyView},
    screen_host::{self, Mount, ScreenPanel},
    settings_panel::Section,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Safety";

/// How long "Stop and close everything" waits for its second press.
const ASKED_FOR: Duration = Duration::from_secs(5);

/// The safety panel.
pub struct SafetyPanel {
    h: WidgetHandles,
    view: SafetyView,
    /// "Stop and close everything" was pressed once and waits for the
    /// second press.
    asked: Option<Task<()>>,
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
            asked: None,
            mount: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn read(h: &WidgetHandles, cx: &App) -> SafetyView {
        // The breaker watches the Practice account's MTM; outside Practice,
        // and before it is read, there is no loss to show.
        let practice = h.practice.read(cx);
        let mtm = order_gate::watched_mtm(practice).unwrap_or_default();
        let view = safety_view::build(
            h.account.read(cx),
            mtm,
            practice.kill_switch(),
            practice.limits().map(|page| &page.practice_day),
        );
        SafetyView {
            live: practice.in_live(),
            ..view
        }
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let view = Self::read(&self.h, cx);
        if view != self.view {
            self.view = view;
            cx.notify();
        }
    }

    fn press(&mut self, press: KillPress, window: &mut Window, cx: &mut Context<'_, Self>) {
        let asked = self.asked.take().is_some();
        match press {
            KillPress::Stop => order_gate::stop_orders(false, Some(window), cx),
            // It sells and buys back everything, so it takes a second press.
            KillPress::Close if asked => order_gate::stop_orders(true, Some(window), cx),
            KillPress::Close => {
                self.asked = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(ASKED_FOR).await;
                    let _ = this.update(cx, |this, cx| {
                        this.asked = None;
                        cx.notify();
                    });
                }));
            }
            // The switch the engine shares is turned off with the PIN.
            KillPress::TurnOff if self.view.shared => {
                if let Some(desk) = Desk::try_global(cx) {
                    desk.update(cx, |d, cx| d.open_settings_at(Section::Risk, cx));
                }
            }
            // Turning it off clears a tripped breaker, which trips again at
            // once if the loss is still past the limit.
            KillPress::TurnOff => {
                order_gate::take_orders(Some(window), cx);
                order_gate::watch_breaker(Some(window), cx);
            }
        }
        self.refresh(cx);
        cx.notify();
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

/// The Practice account's card. The engine's own kill switch has a line of
/// its own unless the desk's is the same one.
fn practice_card(card: SafetyCard, shared: bool) -> Card {
    let line = |f: Figure| figure(f.label, f.value, screen_host::tone(f.tone));
    let mut lines: Vec<Line> = match card.figures.body {
        Ok(figures) => figures.into_iter().map(line).collect(),
        Err(why) => vec![Line::Note {
            text: why.to_owned(),
            small: false,
        }],
    };
    if shared {
        lines.push(note(practice::SAFETY_SHARED_DETAIL));
    } else {
        lines.push(line(card.engine_kill_switch));
        lines.push(note(card.detail));
    }
    Card {
        title: card.figures.title.to_owned(),
        account: true,
        read_at: card.figures.read_at,
        lines,
        ..Card::default()
    }
}

/// The kill switch's card. `asked`: "Stop and close everything" waits for
/// its second press.
fn kill_card(v: &SafetyView, asked: bool) -> Card {
    let on = v.kill_switch();
    let button = |label: &str, press| KillButton {
        label: label.to_owned(),
        press,
    };
    let mut buttons = Vec::new();
    if !on {
        buttons.push(button(desk::KILL_STOP, KillPress::Stop));
    }
    if v.shared {
        let label = if asked {
            desk::KILL_CLOSE_AGAIN
        } else {
            desk::KILL_CLOSE
        };
        buttons.push(button(label, KillPress::Close));
    }
    if on {
        buttons.push(button(desk::TURN_OFF, KillPress::TurnOff));
    }
    let mut lines = vec![
        Line::Note {
            text: v.switch.to_owned(),
            small: false,
        },
        Line::KillSwitch { buttons },
    ];
    if v.shared {
        lines.push(note(if v.live {
            desk::KILL_CLOSE_REACH_LIVE
        } else {
            desk::KILL_CLOSE_REACH
        }));
        lines.push(note(desk::KILL_SWITCH_SHARED));
    } else {
        lines.push(note(desk::KILL_SWITCH_DETAIL));
    }
    Card {
        title: desk::KILL_SWITCH.to_owned(),
        alert: on,
        lines,
        ..Card::default()
    }
}

/// The card of the day's loss as the engine watches it: the figures and how
/// much of the way to closing everything it has gone.
fn day_card(day: &LossDay) -> Card {
    let stopped = risk_limits::day_words(day);
    let mut lines: Vec<Line> = risk_limits::day_rows(day)
        .into_iter()
        .map(|(label, value)| figure(label, value, Tone::Plain))
        .collect();
    if let Some(limit) = day.closes_at_loss {
        let used = safety_view::used(day.pnl, limit.0);
        lines.push(bar(used, stopped.is_some()));
    }
    lines.extend(stopped.map(note));
    Card {
        title: desk::DAY_LOSS.to_owned(),
        alert: stopped.is_some(),
        lines,
        ..Card::default()
    }
}

/// A bar filled to `used` percent.
fn bar(used: Decimal, stopped: bool) -> Line {
    let share = f32::try_from(used).unwrap_or(0.) / 100.;
    Line::Bar {
        share: share.clamp(0., 1.),
        tone: if stopped { Tone::Bad } else { Tone::Down },
    }
}

/// The card of the desk's own breaker.
fn breaker_card(v: &SafetyView) -> Card {
    let tripped = v.tripped();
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
            bar(v.used, tripped),
        ],
        ..Card::default()
    }
}

/// The desk's cards: the kill switch, the day's loss as the engine watches
/// it or the desk's own breaker, and the limits.
#[must_use]
pub fn desk_cards(v: &SafetyView, asked: bool) -> Vec<Card> {
    vec![
        kill_card(v, asked),
        v.day.as_ref().map_or_else(|| breaker_card(v), day_card),
        Card {
            title: desk::RISK_LIMITS.to_owned(),
            lines: [
                Some(figure(
                    desk::LOTS_PER_ORDER,
                    SafetyView::lots_text(),
                    Tone::Plain,
                )),
                (!LIVE_OPEN).then(|| Line::Figure {
                    label: desk::OTHER_MODES.to_owned(),
                    value: desk::LOCKED.to_owned(),
                    tone: Tone::Muted,
                    word: true,
                }),
            ]
            .into_iter()
            .flatten()
            .collect(),
            ..Card::default()
        },
    ]
}

impl ScreenPanel for SafetyPanel {
    fn screen(&self, cx: &App) -> Screen {
        let account = self.h.practice.read(cx);
        let card = account.in_practice().then(|| {
            practice_card(
                crate::practice_sheet::safety_card(account.book(), account.reading()),
                self.view.shared,
            )
        });
        Screen::Safety(Safety {
            practice: card,
            cards: desk_cards(&self.view, self.asked.is_some()),
            detail: if self.view.shared {
                desk::SAFETY_SHARED_DETAIL
            } else {
                desk::SAFETY_DETAIL
            }
            .to_owned(),
        })
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::KillSwitch { press } = action {
            self.press(press, window, cx);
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
    use flinttrade_view::engine::{KillSwitchPage, LimitValue};
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    fn presses(card: &Card) -> Vec<(String, KillPress)> {
        card.lines
            .iter()
            .filter_map(|line| match line {
                Line::KillSwitch { buttons } => Some(buttons),
                _ => None,
            })
            .flatten()
            .map(|b| (b.label.clone(), b.press))
            .collect()
    }

    #[::core::prelude::v1::test]
    fn a_shared_switch_has_two_buttons_and_the_engine_watches_the_day() {
        let day = LossDay {
            opening: d("1000000"),
            pnl: d("-31000"),
            pauses_at_loss: Some(LimitValue(d("30000"))),
            closes_at_loss: Some(LimitValue(d("50000"))),
            paused: true,
            closed: false,
        };
        let mut account = Account::default();
        let page = KillSwitchPage::default();
        let v = safety_view::build(&account, d("-31000"), Some(&page), Some(&day));
        let cards = desk_cards(&v, false);
        let kinds = |card| presses(card).iter().map(|b| b.1).collect::<Vec<_>>();
        assert_eq!(kinds(&cards[0]), [KillPress::Stop, KillPress::Close]);
        assert_eq!(cards[1].title, desk::DAY_LOSS);
        assert!(cards[1].alert);
        assert!(cards[1].lines.contains(&Line::Bar {
            share: 0.62,
            tone: Tone::Bad
        }));
        let off = LossDay {
            closes_at_loss: None,
            ..day.clone()
        };
        let no_bar = day_card(&off);
        assert!(!no_bar.lines.iter().any(|l| matches!(l, Line::Bar { .. })));
        assert_eq!(
            presses(&desk_cards(&v, true)[0])[1].0,
            desk::KILL_CLOSE_AGAIN
        );
        // What closing everything reaches depends on the mode.
        let says = |v: &SafetyView, words| kill_card(v, false).lines.contains(&note(words));
        assert!(says(&v, desk::KILL_CLOSE_REACH));
        let live = SafetyView {
            live: true,
            ..v.clone()
        };
        assert!(says(&live, desk::KILL_CLOSE_REACH_LIVE));
        assert!(!says(&live, desk::KILL_CLOSE_REACH));
        // Once stopped, everything can still be closed.
        order_gate::press_kill_switch(&mut account, false);
        let v = safety_view::build(&account, d("0"), Some(&page), Some(&day));
        let cards = desk_cards(&v, false);
        assert!(cards[0].alert);
        assert_eq!(kinds(&cards[0]), [KillPress::Close, KillPress::TurnOff]);
    }

    #[::core::prelude::v1::test]
    fn the_cards_say_what_the_gate_says() {
        let v = safety_view::build(&Account::default(), d("-10625"), None, None);
        let cards = desk_cards(&v, false);
        assert_eq!(cards.len(), 3);
        assert!(!cards[0].alert);
        assert_eq!(
            presses(&cards[0]),
            [(desk::KILL_STOP.to_owned(), KillPress::Stop)]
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
        let cards = desk_cards(
            &safety_view::build(&account, d("-30000"), None, None),
            false,
        );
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
