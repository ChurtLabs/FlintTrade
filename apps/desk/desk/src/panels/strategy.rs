//! The strategy builder: ten option strategies in four outlooks, built
//! around the at-the-money strike of a chosen expiry, with their payoff,
//! figures and net Greeks, and Add to basket.
//!
//! The legs come from [`crate::strategy_view`] and are priced with
//! [`crate::payoff_view`] as a basket of their own. Add to basket puts them
//! in the basket the options tools share; nothing here places an order.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_screens::tracking::{
    Action, Choice, Choices, Dial, Group, Screen, Stepper, Tone, payoff::Strategy,
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary},
};
use gpui_kit::component::{
    WindowExt as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    notification::Notification,
};
use gpui_kit::*;
use serde_json::{Value, json};

use super::WidgetHandles;
use super::basket::{kind_text, side_text};
use super::payoff::Following;
use crate::basket::NewLeg;
use crate::chain_view;
use crate::payoff_view::{self, PayoffView};
use crate::screen_host::{self, Mount, ScreenPanel};
use crate::strategy_view::{MAX_GAP, Outlook, StrategySettings};

/// The name the layout knows this panel by.
pub const NAME: &str = "StrategyBuilder";

/// A leg in words: `Sell 2 × 24,000 CE`.
#[must_use]
pub fn leg_text(leg: &NewLeg) -> String {
    format!(
        "{} {} × {} {}",
        side_text(leg.side),
        en_in::number(Decimal::from(leg.lots), 0),
        en_in::number(Decimal::from(leg.strike), 0),
        kind_text(leg.kind)
    )
}

/// The strategy builder panel.
pub struct StrategyPanel {
    h: WidgetHandles,
    settings: StrategySettings,
    expiries: Vec<IstDateTime>,
    legs: Vec<NewLeg>,
    view: Option<PayoffView>,
    follows: Following,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl StrategyPanel {
    /// A strategy builder restored from `saved`.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let on_tick = cx.observe(&h.market, |this: &mut Self, _, cx| {
            Following::moved(this, |p| &mut p.follows, Self::rebuild, cx);
        });
        Following::until_closed(h, cx);
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        let mut panel = Self {
            h: h.clone(),
            settings: StrategySettings::saved(saved),
            expiries: Vec::new(),
            legs: Vec::new(),
            view: None,
            follows: Following::default(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_look],
        };
        panel.rebuild(cx);
        panel
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let strikes: Vec<u32> = self.legs.iter().map(|l| l.strike).collect();
        self.follows.ask(&self.h, cx.entity_id(), strikes, cx);
        let s = self.settings;
        let prices = super::payoff::prices(self.h.market.read(cx));
        let built = prices.and_then(|prices| {
            let expiries = prices.expiries();
            let expiry = *expiries.get(s.expiry).or_else(|| expiries.first())?;
            let chain = prices.chain(expiry)?;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let atm = chain.atm.round().max(0.0) as u32;
            let legs = s.preset.legs(atm, s.gap, expiry, s.lots);
            let basket = s.preset.basket(atm, s.gap, expiry, s.lots);
            let view = payoff_view::build(&prices, &basket, 0, prices.now());
            Some((expiries, legs, view))
        });
        let before = std::mem::take(&mut self.legs);
        (self.expiries, self.legs, self.view) = built.unwrap_or_default();
        if self.legs != before {
            let strikes: Vec<u32> = self.legs.iter().map(|l| l.strike).collect();
            self.follows.ask(&self.h, cx.entity_id(), strikes, cx);
        }
        cx.notify();
    }

    fn change(&mut self, settings: StrategySettings, cx: &mut Context<'_, Self>) {
        if settings != self.settings {
            self.settings = settings;
            self.rebuild(cx);
            self.h.save.update(cx, |_, cx| cx.notify());
        }
    }

    fn add_to_basket(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let legs = self.legs.clone();
        let added = self.h.basket.update(cx, |b, cx| {
            let mut added = 0;
            b.change(cx, |basket| added = basket.add_all(&legs));
            added
        });
        let notice = if added == legs.len() {
            Notification::info(desk::LEG_ADDED)
        } else {
            Notification::warning(desk::BASKET_FULL)
        };
        window.push_notification(notice, cx);
    }
}

/// The strategy builder's screen for `settings`, with `expiries` on offer,
/// the strategy's `legs` and their payoff `view`.
#[must_use]
pub fn screen(
    s: StrategySettings,
    expiries: &[IstDateTime],
    legs: &[NewLeg],
    view: Option<&PayoffView>,
) -> Strategy {
    let row = |group: Group, choices: Vec<(String, bool)>| Choices {
        group,
        choices: choices
            .into_iter()
            .map(|(label, chosen)| Choice { label, chosen })
            .collect(),
    };
    let stepper = |dial: Dial, label: &str, value: u32, low: u32, high: u32| Stepper {
        dial,
        label: label.to_owned(),
        value: en_in::number(Decimal::from(value), 0),
        down: value > low,
        up: value < high,
        names: None,
    };
    Strategy {
        rows: vec![
            row(
                Group::Outlook,
                Outlook::ALL
                    .iter()
                    .map(|&o| (o.name().to_owned(), o == s.outlook))
                    .collect(),
            ),
            row(
                Group::Preset,
                s.outlook
                    .presets()
                    .iter()
                    .map(|&p| (p.name().to_owned(), p == s.preset))
                    .collect(),
            ),
            row(
                Group::Expiry,
                expiries
                    .iter()
                    .enumerate()
                    .map(|(i, e)| {
                        (
                            chain_view::expiry_text(*e),
                            i == s.expiry.min(expiries.len() - 1),
                        )
                    })
                    .collect(),
            ),
        ],
        steppers: vec![
            stepper(Dial::Gap, desk::STRIKE_GAP, s.gap, 1, MAX_GAP),
            stepper(
                Dial::Lots,
                glossary::LOTS,
                s.lots,
                crate::basket::MIN_LOTS,
                crate::basket::max_lots(),
            ),
        ],
        legs_label: desk::LEGS.to_owned(),
        legs: legs
            .iter()
            .map(|l| {
                let tone = match l.side {
                    Side::Buy => Tone::Up,
                    Side::Sell => Tone::Down,
                };
                (leg_text(l), tone)
            })
            .collect(),
        add: desk::ADD_TO_BASKET.to_owned(),
        can_add: !legs.is_empty(),
        body: view.map(|v| super::payoff::body(v, desk::NOW)),
        notes: vec![desk::STRATEGY_DETAIL.to_owned()],
    }
}

impl ScreenPanel for StrategyPanel {
    fn screen(&self, cx: &App) -> Screen {
        if !self.h.market.read(cx).has_prices() {
            return super::payoff::no_market_data();
        }
        if self.legs.is_empty() {
            return super::payoff::waiting();
        }
        Screen::Strategy(Box::new(screen(
            self.settings,
            &self.expiries,
            &self.legs,
            self.view.as_ref(),
        )))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        let s = self.settings;
        let step = |value: u32, by: i32, low: u32, high: u32| {
            if by < 0 {
                value.saturating_sub(1).max(low)
            } else {
                (value + 1).min(high)
            }
        };
        let next = match action {
            Action::Choose {
                group: Group::Outlook,
                index,
            } => Outlook::ALL.get(index).map(|&o| {
                let mut next = s;
                next.show(o);
                next
            }),
            Action::Choose {
                group: Group::Preset,
                index,
            } => s
                .outlook
                .presets()
                .get(index)
                .map(|&preset| StrategySettings { preset, ..s }),
            Action::Choose {
                group: Group::Expiry,
                index,
            } => (index < self.expiries.len()).then_some(StrategySettings { expiry: index, ..s }),
            Action::Nudge {
                dial: Dial::Gap,
                by,
            } => Some(StrategySettings {
                gap: step(s.gap, by, 1, MAX_GAP),
                ..s
            }),
            Action::Nudge {
                dial: Dial::Lots,
                by,
            } => Some(StrategySettings {
                lots: step(
                    s.lots,
                    by,
                    crate::basket::MIN_LOTS,
                    crate::basket::max_lots(),
                ),
                ..s
            }),
            Action::AddToBasket => {
                self.add_to_basket(window, cx);
                None
            }
            _ => None,
        };
        if let Some(next) = next {
            self.change(next, cx);
        }
    }
}

impl EventEmitter<PanelEvent> for StrategyPanel {}
impl Focusable for StrategyPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for StrategyPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(json!(self.settings), LinkColour::Unlinked));
        state
    }
}
impl Panel for StrategyPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_STRATEGY_BUILDER,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_STRATEGY_BUILDER.into())
    }
}
impl Render for StrategyPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_STRATEGY_BUILDER,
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
    use flinttrade_core::options::payoff::LegKind;
    use time::{Date, Month, Time};

    #[::core::prelude::v1::test]
    fn the_screen_offers_every_outlook_and_colours_legs_by_side() {
        let feed = crate::feed::Feed::test_market(
            5,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        );
        let s = StrategySettings::saved(None);
        let expiries = feed.expiries();
        let chain = chain_view::build(&feed, expiries[0], chain_view::MIN_EACH_SIDE);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let atm = chain.atm.round().max(0.0) as u32;
        let legs = s.preset.legs(atm, s.gap, expiries[0], s.lots);
        let basket = s.preset.basket(atm, s.gap, expiries[0], s.lots);
        let view = payoff_view::build(&(&feed).into(), &basket, 0, feed.now());
        let shown = screen(s, &expiries, &legs, view.as_ref());
        assert_eq!(shown.rows[0].choices.len(), Outlook::ALL.len());
        assert_eq!(shown.rows[2].choices.len(), expiries.len());
        assert!(shown.rows[2].choices[0].chosen);
        assert_eq!(shown.legs.len(), legs.len());
        for ((words, tone), leg) in shown.legs.iter().zip(&legs) {
            assert_eq!(*words, leg_text(leg));
            assert_eq!(
                *tone,
                if leg.side == Side::Buy {
                    Tone::Up
                } else {
                    Tone::Down
                }
            );
        }
        assert!(shown.can_add);
        assert!(shown.body.is_some());
        // Nothing to add, nothing pressed.
        assert!(!screen(s, &expiries, &[], None).can_add);
    }

    #[::core::prelude::v1::test]
    fn legs_read_in_words() {
        let leg = NewLeg {
            side: Side::Sell,
            kind: LegKind::Call,
            strike: 24_000,
            expiry: IstDateTime::new(
                Date::from_calendar_date(2026, Month::December, 15).expect("date"),
                Time::from_hms(15, 30, 0).expect("time"),
            ),
            lots: 2,
        };
        assert_eq!(leg_text(&leg), "Sell 2 × 24,000 CE");
    }
}
