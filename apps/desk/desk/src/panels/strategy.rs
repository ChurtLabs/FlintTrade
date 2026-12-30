//! The strategy builder: ten option strategies in four outlooks, built
//! around the at-the-money strike of a chosen expiry, on the underlying its
//! link colour follows or its own while it is not linked, with their payoff,
//! figures and net Greeks, and Add to basket.
//!
//! The legs come from [`crate::strategy_view`] and are priced with
//! [`crate::payoff_view`] as a basket of their own. Add to basket puts them
//! in the basket the options tools share; nothing here places an order.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::basket_margin::Shown;
use flinttrade_screens::tracking::{
    Action, Choice, Choices, Dial, Figure, Group, Screen, Stepper, Tone, payoff::Strategy,
};
use flinttrade_view::words::basket_margin as w;
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary},
};
use gpui_kit::component::{
    WindowExt as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::{Value, json};

use super::WidgetHandles;
use super::basket::{kind_text, side_text};
use super::open_interest::{shown_underlying, underlying_choices};
use super::payoff::Following;
use crate::basket::NewLeg;
use crate::chain_view;
use crate::instrument::Instrument;
use crate::margins::Needed;
use crate::payoff_view::{self, PayoffView};
use crate::screen_host::{self, Mount, OnShow, ScreenPanel};
use crate::strategy_view::{Around, Outlook, StrategySettings};
use crate::underlying::{Underlying, nearest, offered};

/// The name the layout knows this panel by.
pub const NAME: &str = "StrategyBuilder";

/// A leg in words: `Sell 2 × 24,000 CE`.
#[must_use]
pub fn leg_text(leg: &NewLeg) -> String {
    format!(
        "{} {} × {} {}",
        side_text(leg.side),
        en_in::number(Decimal::from(leg.lots), 0),
        leg.strike.label(),
        kind_text(leg.kind)
    )
}

/// The strategy builder panel.
pub struct StrategyPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// What the legs are written on.
    underlying: Underlying,
    settings: StrategySettings,
    expiries: Vec<IstDateTime>,
    /// The widest strike gap the listed strikes leave room for.
    widest: u32,
    legs: Vec<NewLeg>,
    view: Option<PayoffView>,
    /// What the broker would block for the legs.
    needed: Entity<Needed>,
    /// Whether it was drawn since the broker was last asked about them.
    on_show: OnShow,
    follows: Following,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl StrategyPanel {
    /// A strategy builder restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let on_tick = cx.observe(&h.market, |this: &mut Self, _, cx| {
            Following::moved(this, |p| &mut p.follows, Self::rebuild, cx);
        });
        Following::until_closed(h, cx);
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        let on_links = cx.observe(&h.links, |this: &mut Self, _, cx| {
            if this.follow(cx) {
                this.rebuild(cx);
            }
        });
        let settings = StrategySettings::saved(saved);
        let engine = h.practice.read(cx).engine().clone();
        let needed = cx.new(|_| Needed::new(engine));
        let on_needed = cx.observe(&needed, |_, _, cx| cx.notify());
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            underlying: settings.underlying,
            settings,
            widest: 0,
            expiries: Vec::new(),
            legs: Vec::new(),
            view: None,
            needed,
            on_show: OnShow::default(),
            follows: Following::default(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_look, on_links, on_needed],
        };
        panel.follow(cx);
        panel.rebuild(cx);
        panel
    }

    /// Follows the link colour's underlying; `true` when it changed.
    fn follow(&mut self, cx: &App) -> bool {
        let own = self.settings.underlying;
        let shown = shown_underlying(self.h.links.read(cx), self.link, own);
        let changed = shown != self.underlying;
        self.underlying = shown;
        changed
    }

    /// Asks the stream for the legs' strikes.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        // The expiry chosen too: a later one's strikes are read once asked.
        let chosen = self.expiries.get(self.settings.expiry);
        let strikes: Vec<_> = chosen
            .map(|expiry| (*expiry, None))
            .into_iter()
            .chain(self.legs.iter().map(|l| (l.expiry, Some(l.strike))))
            .collect();
        self.follows
            .ask(&self.h, cx.entity_id(), self.underlying, strikes, cx);
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        self.ask(cx);
        let s = self.settings;
        let prices = super::payoff::prices(self.h.market.read(cx), self.underlying);
        let built = prices.and_then(|prices| {
            let expiries = prices.expiries();
            let expiry = *expiries.get(s.expiry).or_else(|| expiries.first())?;
            let chain = prices.chain(expiry)?;
            let listed = prices.listed(expiry);
            let on = Around {
                underlying: prices.underlying(),
                atm: nearest(&listed, flinttrade_desk_core::candles::decimal(chain.atm))?,
                listed: &listed,
                expiry,
            };
            let legs = s.preset.legs(&on, s.gap, s.lots);
            let basket = s.preset.basket(&on, s.gap, s.lots);
            let view = payoff_view::build(&prices, &basket, 0, prices.now());
            let orders = basket.orders(&prices.tradable()).unwrap_or_default();
            Some((expiries, s.preset.widest_gap(&on), legs, view, orders))
        });
        let before = std::mem::take(&mut self.legs);
        let orders;
        (self.expiries, self.widest, self.legs, self.view, orders) = built.unwrap_or_default();
        // One that is not on the screen does not ask the broker.
        if self.on_show.seen() {
            self.needed
                .update(cx, |needed, cx| needed.follow_legs(&self.h, orders, cx));
        }
        if self.legs != before {
            self.ask(cx);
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
        let added = self.h.basket.update(cx, |b, cx| b.add_all(&legs, cx));
        window.push_notification(super::basket::added_notice(added), cx);
    }
}

/// The strategy builder's screen for `settings` on `underlying`, with
/// `expiries` on offer, the `widest` strike gap there is room for, the
/// strategy's `legs` and their payoff `view`.
#[must_use]
pub fn screen(
    s: StrategySettings,
    underlying: Underlying,
    expiries: &[IstDateTime],
    widest: u32,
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
    let gap = s.gap.min(widest.max(1));
    let missing = view.is_none().then(|| {
        let (heading, detail) = if expiries.is_empty() {
            (desk::NO_CONTRACTS, desk::NO_CONTRACTS_DETAIL)
        } else if legs.is_empty() {
            (desk::NO_STRATEGY_STRIKES, desk::NO_STRATEGY_STRIKES_DETAIL)
        } else {
            (desk::NO_LEG_PRICES, desk::NO_LEG_PRICES_DETAIL)
        };
        (heading.to_owned(), detail.to_owned())
    });
    Strategy {
        underlyings: Some(underlying_choices(underlying)),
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
                            i == s.expiry.min(expiries.len().saturating_sub(1)),
                        )
                    })
                    .collect(),
            ),
        ],
        steppers: vec![
            stepper(Dial::Gap, desk::STRIKE_GAP, gap, 1, widest),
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
        missing,
        notes: vec![desk::STRATEGY_DETAIL.to_owned()],
    }
}

/// `screen` with the margin its legs need among its figures.
fn with_margin(mut screen: Strategy, margin: Option<Shown>) -> Strategy {
    if let (Some(body), Some(margin)) = (screen.body.as_mut(), margin) {
        let mut figure = Figure::new(w::MARGIN, margin.value);
        figure.under = margin.saved.map(|saved| (saved, Tone::Up));
        body.figures.push(figure);
        screen.notes.extend(margin.note);
    }
    screen
}

impl ScreenPanel for StrategyPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        if !self.h.market.read(cx).has_prices() {
            return super::payoff::no_market_data();
        }
        let shown = screen(
            self.settings,
            self.underlying,
            &self.expiries,
            self.widest,
            &self.legs,
            self.view.as_ref(),
        );
        Screen::Strategy(Box::new(with_margin(shown, self.needed.read(cx).shown())))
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
        let widest = self.widest.max(1);
        let next = match action {
            Action::Choose {
                group: Group::Underlying,
                index,
            } => {
                let Some(&underlying) = offered(self.underlying).get(index) else {
                    return;
                };
                let link = self.link;
                self.h
                    .links
                    .update(cx, |l, cx| l.set(link, Instrument::future(underlying), cx));
                // Set first: an unlinked widget follows its own.
                self.settings.underlying = underlying;
                self.follow(cx);
                self.rebuild(cx);
                self.h.save.update(cx, |_, cx| cx.notify());
                None
            }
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
                gap: step(s.gap.min(widest), by, 1, widest),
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
        state.info = PanelInfo::panel(super::with_link(json!(self.settings), self.link));
        state
    }
}
impl Panel for StrategyPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_STRATEGY_BUILDER,
            self.link,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_STRATEGY_BUILDER.into())
    }
    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> PopupMenu {
        let this = cx.entity().downgrade();
        super::link_menu(menu, self.link, move |link, cx| {
            let _ = this.update(cx, |p, cx| {
                p.settings.underlying = p.underlying;
                p.link = link;
                if p.follow(cx) {
                    p.rebuild(cx);
                }
                p.h.save.update(cx, |_, cx| cx.notify());
                cx.notify();
            });
        })
    }
}
impl Render for StrategyPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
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
    use crate::underlying::Strike;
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
        let listed = feed.listed();
        let on = Around {
            underlying: Underlying::NIFTY,
            atm: Strike::new(flinttrade_desk_core::candles::decimal(chain.atm)).expect("strike"),
            listed: &listed,
            expiry: expiries[0],
        };
        let legs = s.preset.legs(&on, s.gap, s.lots);
        let basket = s.preset.basket(&on, s.gap, s.lots);
        let widest = s.preset.widest_gap(&on);
        let view = payoff_view::build(&(&feed).into(), &basket, 0, feed.now());
        let shown = screen(s, on.underlying, &expiries, widest, &legs, view.as_ref());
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
        assert_eq!(shown.missing, None);
        let needs = |saved: Option<&str>| {
            Some(Shown {
                value: "₹48,200".into(),
                saved: saved.map(Into::into),
                note: Some("From the broker.".into()),
            })
        };
        let figures = |shown: &Strategy| shown.body.clone().expect("body").figures;
        let with = with_margin(shown.clone(), needs(Some("less")));
        assert_eq!(figures(&with).len(), figures(&shown).len() + 1);
        assert_eq!(
            figures(&with).last().expect("one").under,
            Some(("less".to_owned(), Tone::Up))
        );
        assert_eq!(with.notes.len(), shown.notes.len() + 1);
        assert_eq!(with_margin(shown.clone(), None), shown);
        // Nothing to add, nothing pressed, and why.
        let none = screen(s, on.underlying, &expiries, 0, &[], None);
        assert!(!none.can_add && !none.steppers[0].up && !none.steppers[0].down);
        assert_eq!(none.missing.expect("why").0, desk::NO_STRATEGY_STRIKES);
        // Another underlying's contracts not known: it can still be left.
        let bank = Underlying::new("BANKNIFTY").expect("index");
        let none = screen(s, bank, &[], 0, &[], None);
        assert_eq!(none.missing.expect("why").0, desk::NO_CONTRACTS);
        assert!(none.underlyings.expect("choices").choices.len() > 1);
    }

    #[::core::prelude::v1::test]
    fn legs_read_in_words() {
        let leg = NewLeg {
            underlying: Underlying::NIFTY,
            side: Side::Sell,
            kind: LegKind::Call,
            strike: Strike::rupees(24_000),
            expiry: IstDateTime::new(
                Date::from_calendar_date(2026, Month::December, 15).expect("date"),
                Time::from_hms(15, 30, 0).expect("time"),
            ),
            lots: 2,
        };
        assert_eq!(leg_text(&leg), "Sell 2 × 24,000 CE");
    }
}
