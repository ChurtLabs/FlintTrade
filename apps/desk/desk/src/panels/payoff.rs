//! The payoff widget: the basket's profit or loss at the first expiry among
//! its legs and on a chosen day before it, with the breakevens, the most it
//! can make and lose, the probability of profit and the net Greeks.
//!
//! The figures come from [`crate::payoff_view`], on the core's maths. The
//! widget follows the basket the options tools share and places nothing.
//! Its screen is NSH's ([`crate::screen_host`]); the strategy builder draws
//! its preview with the same parts ([`body`]). The forward's mark moves
//! with every tick and is drawn apart from the curves ([`Plot::live`]).

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use flinttrade_core::ist::IstDateTime;
use flinttrade_screens::tracking::{
    Action, Dial, Figure, Key, Notice, Screen, Stepper, Swatch, Tone,
    payoff::{Payoff, PayoffBody},
    plot::{Ink, Mark, Plot, Ring, Series},
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary},
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::Date;

use super::WidgetHandles;
use super::open_interest::{LIVE_EVERY, live_due};
use crate::basket::BasketLeg;
use crate::chain_view::{self, Greek, near_money};
use crate::market::Market;
use crate::payoff_view::{self, MAX_IV_CHANGE, PayoffView, Prices};
use crate::plot_screen::{PlotSpec, finite};
use crate::pnl_words;
use crate::screen_host::{self, Mount, ScreenPanel};
use crate::underlying::{Strike, Underlying};
use flinttrade_desk_core::candles::decimal;

/// The name the layout knows this panel by.
pub const NAME: &str = "Payoff";

/// What the widget saves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Every leg's IV moved by this many points.
    pub iv_change: i32,
    /// The target day, by its place among the days before the first
    /// expiry (0 is now).
    pub target: usize,
}

impl Settings {
    /// The settings a widget saved, or the defaults, brought into range.
    #[must_use]
    pub fn saved(saved: Option<&Value>) -> Self {
        let mut s: Self = saved
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        s.iv_change = s.iv_change.clamp(-MAX_IV_CHANGE, MAX_IV_CHANGE);
        s
    }
}

/// Four to eight round prices across `prices`, for the labels under them.
fn round_prices(prices: &[f64]) -> Vec<f64> {
    let (Some(first), Some(last)) = (prices.first(), prices.last()) else {
        return Vec::new();
    };
    let span = last - first;
    if !span.is_finite() || span <= 0.0 {
        return Vec::new();
    }
    let ten = 10_f64.powf((span / 4.0).log10().floor());
    let step = [5.0, 2.0, 1.0]
        .into_iter()
        .map(|n| n * ten)
        .find(|step| span / step >= 4.0)
        .unwrap_or(ten);
    let from = (first / step).ceil();
    (0..9)
        .map(|i| (from + f64::from(i)) * step)
        .take_while(|p| p <= last)
        .collect()
}

/// `values` where `keep` holds and one either side, so that the profit's
/// and the loss's lines meet at zero.
fn one_side(values: &[f64], keep: impl Fn(f64) -> bool) -> Vec<Option<f64>> {
    let kept = |i: usize| values.get(i).is_some_and(|v| v.is_finite() && keep(*v));
    values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let near = kept(i) || kept(i + 1) || (i > 0 && kept(i - 1));
            (near && v.is_finite()).then_some(*v)
        })
        .collect()
}

/// The payoff plot: the curve at expiry, its profit and its loss each in
/// their colour, the curve on the target day dashed, zero, the breakevens, and the forward's mark, which moves with
/// every tick.
#[must_use]
pub fn plot(view: &PayoffView) -> Plot {
    let live = view.forward_slot().map(|at| Mark {
        at,
        ink: Ink::Ink,
        label: format!(
            "{} {}",
            glossary::LTP,
            en_in::number(decimal(view.forward), 2)
        ),
        tag: true,
        ..Mark::default()
    });
    let breakevens = view
        .breakeven_slots()
        .into_iter()
        .map(|at| Mark {
            at,
            ink: Ink::Dim,
            ..Mark::default()
        })
        .collect();
    let rings = view
        .breakeven_slots()
        .into_iter()
        .map(|at| Ring {
            at,
            value: 0.0,
            ink: Ink::Ink,
            right: false,
        })
        .collect();
    let round = round_prices(&view.prices);
    // A share at a low price has labels between whole rupees.
    let places = if round.iter().all(|p| p.fract().abs() < 1e-9) {
        0
    } else {
        2
    };
    let labels = round
        .into_iter()
        .filter_map(|p| {
            let at = payoff_view::slot_of(&view.prices, p)?;
            Some((at, en_in::number(decimal(p), places)))
        })
        .collect();
    let axis = |v: f64| pnl_words::pnl_axis(decimal(v));
    PlotSpec::lines(
        view.prices.len().max(2),
        vec![
            Series {
                values: one_side(&view.at_expiry, |v| v >= 0.0),
                ink: Ink::Up,
                ..Series::default()
            },
            Series {
                values: one_side(&view.at_expiry, |v| v <= 0.0),
                ink: Ink::Down,
                ..Series::default()
            },
            Series {
                values: finite(&view.on_target),
                ink: Ink::Ink,
                dashed: true,
                ..Series::default()
            },
        ],
        &axis,
    )
    .x_labels(labels)
    .upright(breakevens)
    .rings(rings)
    .live(live.into_iter().collect())
    .levels(vec![Mark {
        at: 0.0,
        ink: Ink::Dim,
        ..Mark::default()
    }])
    .finish()
}

/// The payoff's figures (max profit and loss, breakevens, the chance of
/// profit, the net premium), the net Greeks per position, the two curves'
/// key (the second on `target`) and the plot.
#[must_use]
pub fn body(view: &PayoffView, target: &str) -> PayoffBody {
    let greek = |g: Greek| {
        let unit = match g {
            Greek::Theta => format!(" ({})", desk::PER_DAY),
            Greek::Vega => format!(" ({})", desk::PER_IV_POINT),
            Greek::Delta | Greek::Gamma => String::new(),
        };
        Figure::new(format!("{}{unit}", g.name()), view.greek_text(g))
    };
    let key = |label: String, ink: Ink| Key {
        label,
        ink,
        swatch: Swatch::Square,
    };
    let mut breakevens = Figure::new(desk::BREAKEVENS, view.breakevens_text());
    breakevens.under = view.breakevens_away_text().map(|away| (away, Tone::Muted));
    PayoffBody {
        figures: vec![
            Figure::new(desk::MAX_PROFIT, view.max_profit_text()).toned(Tone::Up),
            Figure::new(desk::MAX_LOSS, view.max_loss_text()).toned(Tone::Down),
            Figure::new(desk::POP, view.pop_text()),
            Figure::new(desk::REWARD_RISK, view.reward_risk_text()),
            breakevens,
        ],
        premium: Figure::new(desk::NET_PREMIUM, view.net_premium_text()),
        greeks_heading: format!("{}, {}", desk::NET_GREEKS, desk::PER_POSITION),
        greeks: Greek::ALL.map(greek).to_vec(),
        key: vec![
            key(
                format!(
                    "{} ({})",
                    desk::AT_EXPIRY,
                    en_in::date(view.reference.date())
                ),
                Ink::Up,
            ),
            key(format!("{} ({target})", desk::TARGET_DAY), Ink::Ink),
        ],
        plot: plot(view),
    }
}

/// The widget's notice when the market has no prices.
#[must_use]
pub fn no_market_data() -> Screen {
    Screen::Notice(Notice {
        heading: desk::NO_MARKET_DATA.to_owned(),
        detail: desk::NO_MARKET_DATA_DETAIL.to_owned(),
        ..Notice::default()
    })
}

/// `market`'s prices of `underlying`'s contracts as the widgets that price
/// legs read them: the live ones, or the test market's, which has only
/// NIFTY's.
#[must_use]
pub fn prices(market: &Market, underlying: Underlying) -> Option<Prices<'_>> {
    match market.feed.as_ref() {
        Some(feed) => underlying.is_nifty().then(|| feed.into()),
        None => Prices::live(&market.live, underlying, crate::top_bar::now()),
    }
}

/// How a widget that prices legs keeps up with the live prices: it works
/// its figures out at most every [`LIVE_EVERY`], and has the strikes near
/// the money and its legs' streamed.
#[derive(Default)]
pub struct Following {
    at: Option<Instant>,
    held: Option<Task<()>>,
    /// By expiry, `None` for the nearest.
    streamed: BTreeMap<Option<Date>, BTreeSet<Strike>>,
}

/// Strikes either side of the money a widget that prices legs asks for, so
/// that it has the forward and the at-the-money IV.
const NEAR: usize = 5;

impl Following {
    /// The market moved: `rebuild` now when it is due, else once it is.
    pub fn moved<P: 'static>(
        this: &mut P,
        follows: fn(&mut P) -> &mut Self,
        rebuild: fn(&mut P, &mut Context<'_, P>),
        cx: &mut Context<'_, P>,
    ) {
        let now = Instant::now();
        let f = follows(this);
        if live_due(f.at, now) {
            f.at = Some(now);
            rebuild(this, cx);
        } else if f.held.is_none() {
            let wait =
                f.at.map_or(Duration::ZERO, |at| LIVE_EVERY.saturating_sub(now - at));
            f.held = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    let f = follows(this);
                    f.held = None;
                    f.at = Some(Instant::now());
                    rebuild(this, cx);
                });
            }));
        }
    }

    /// Asks the stream for widget `id`: `underlying`'s strikes near the
    /// money of the nearest expiry and of each that `legs` name, and the
    /// strikes of `legs`. A leg without a strike asks for its expiry.
    pub fn ask(
        &mut self,
        h: &WidgetHandles,
        id: EntityId,
        underlying: Underlying,
        legs: impl IntoIterator<Item = (IstDateTime, Option<Strike>)>,
        cx: &mut App,
    ) {
        let market = h.market.read(cx);
        if market.feed.is_some() {
            return;
        }
        let live = &market.live;
        let chain = live.book().and_then(|book| book.chain(underlying));
        let mut asked = BTreeMap::from([(None, BTreeSet::new())]);
        for (expiry, strike) in legs {
            let day = chain.and_then(|chain| chain.named(expiry.date()));
            asked.entry(day).or_default().extend(strike);
        }
        let held = std::mem::take(&mut self.streamed);
        let none = BTreeSet::new();
        let mut wanted = BTreeSet::new();
        for (day, mut strikes) in asked {
            let held = held.get(&day).unwrap_or(&none);
            let near = near_money(live, underlying, day, NEAR, held);
            strikes.extend(&near);
            wanted.extend(chain_view::wanted(underlying, day, &strikes));
            self.streamed.insert(day, near);
        }
        h.links
            .update(cx, |l, cx| l.chain_shows(id.as_u64(), Some(wanted), cx));
    }

    /// Stops the stream for a widget once it closes.
    pub fn until_closed<P: 'static>(h: &WidgetHandles, cx: &mut Context<'_, P>) {
        let id = cx.entity_id().as_u64();
        let bus = h.links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.chain_shows(id, None, cx));
        })
        .detach();
    }
}

/// The expiry and strike of each option among `legs`.
#[must_use]
pub fn option_strikes(legs: &[BasketLeg]) -> Vec<(IstDateTime, Option<Strike>)> {
    legs.iter()
        .filter(|l| l.kind.option_kind().is_some())
        .map(|l| (l.expiry, Some(l.strike)))
        .collect()
}

/// The notice while a leg has no price.
#[must_use]
pub fn waiting() -> Screen {
    Screen::Notice(Notice {
        heading: desk::NO_LEG_PRICES.to_owned(),
        detail: desk::NO_LEG_PRICES_DETAIL.to_owned(),
        ..Notice::default()
    })
}

/// The payoff panel.
pub struct PayoffPanel {
    h: WidgetHandles,
    settings: Settings,
    view: Option<PayoffView>,
    /// The target days on offer, now first.
    days: Vec<flinttrade_core::ist::IstDateTime>,
    follows: Following,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PayoffPanel {
    /// A payoff widget on the shared basket, restored from `saved`.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let on_tick = cx.observe(&h.market, |this: &mut Self, _, cx| {
            Following::moved(this, |p| &mut p.follows, Self::rebuild, cx);
        });
        Following::until_closed(h, cx);
        let on_basket = cx.observe(&h.basket, |this: &mut Self, _, cx| this.rebuild(cx));
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        let mut panel = Self {
            h: h.clone(),
            settings: Settings::saved(saved),
            view: None,
            days: Vec::new(),
            follows: Following::default(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_basket, on_look],
        };
        panel.rebuild(cx);
        panel
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let basket = &self.h.basket.read(cx).basket;
        let (underlying, strikes) = (basket.underlying(), option_strikes(basket.legs()));
        self.follows
            .ask(&self.h, cx.entity_id(), underlying, strikes, cx);
        let basket = &self.h.basket.read(cx).basket;
        let (days, view) = prices(self.h.market.read(cx), underlying).map_or_else(
            || (Vec::new(), None),
            |prices| {
                let days = payoff_view::reference_expiry(&prices, basket.legs())
                    .map_or_else(Vec::new, |r| payoff_view::target_days(prices.now(), r));
                let target = days
                    .get(self.settings.target.min(days.len().saturating_sub(1)))
                    .copied()
                    .unwrap_or_else(|| prices.now());
                let view = payoff_view::build(&prices, basket, self.settings.iv_change, target);
                (days, view)
            },
        );
        self.days = days;
        self.view = view;
        cx.notify();
    }

    fn change(&mut self, settings: Settings, cx: &mut Context<'_, Self>) {
        if settings != self.settings {
            self.settings = settings;
            self.rebuild(cx);
            self.h.save.update(cx, |_, cx| cx.notify());
        }
    }
}

impl ScreenPanel for PayoffPanel {
    fn screen(&self, cx: &App) -> Screen {
        if !self.h.market.read(cx).has_prices() {
            return no_market_data();
        }
        let Some(view) = self.view.as_ref() else {
            if !self.h.basket.read(cx).basket.is_empty() {
                return waiting();
            }
            return Screen::Notice(Notice {
                heading: desk::EMPTY_PAYOFF.to_owned(),
                detail: desk::EMPTY_PAYOFF_DETAIL.to_owned(),
                foot: Some(desk::PAYOFF_DETAIL.to_owned()),
                banner: None,
            });
        };
        let s = self.settings;
        let last = self.days.len().saturating_sub(1);
        let target = s.target.min(last);
        let target_text = self.days.get(target).map_or_else(
            || desk::NOW.to_owned(),
            |d| payoff_view::target_text(self.days[0], *d),
        );
        let notes = view
            .nearest_iv
            .then(|| desk::NEAREST_IV_NOTE.to_owned())
            .into_iter()
            .chain([desk::PAYOFF_DETAIL.to_owned()])
            .collect();
        Screen::Payoff(Box::new(Payoff {
            steppers: vec![
                Stepper {
                    dial: Dial::TargetDay,
                    label: desk::TARGET_DAY.to_owned(),
                    value: target_text.clone(),
                    down: target > 0,
                    up: target < last,
                    names: None,
                },
                Stepper {
                    dial: Dial::IvChange,
                    label: desk::IV_CHANGE.to_owned(),
                    value: payoff_view::iv_change_text(s.iv_change),
                    down: s.iv_change > -MAX_IV_CHANGE,
                    up: s.iv_change < MAX_IV_CHANGE,
                    names: None,
                },
            ],
            body: body(view, &target_text),
            notes,
        }))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let s = self.settings;
        let last = self.days.len().saturating_sub(1);
        match action {
            Action::Nudge {
                dial: Dial::TargetDay,
                by,
            } => {
                let now = s.target.min(last);
                let target = if by < 0 {
                    now.saturating_sub(1)
                } else {
                    (now + 1).min(last)
                };
                self.change(Settings { target, ..s }, cx);
            }
            Action::Nudge {
                dial: Dial::IvChange,
                by,
            } => {
                let iv_change = (s.iv_change + by).clamp(-MAX_IV_CHANGE, MAX_IV_CHANGE);
                self.change(Settings { iv_change, ..s }, cx);
            }
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for PayoffPanel {}
impl Focusable for PayoffPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for PayoffPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(json!(self.settings), LinkColour::Unlinked));
        state
    }
}
impl Panel for PayoffPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_PAYOFF,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_PAYOFF.into())
    }
}
impl Render for PayoffPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_PAYOFF,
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
    use crate::basket::{Basket, NewLeg};
    use crate::feed::Feed;
    use flinttrade_core::codes::Side;
    use flinttrade_core::options::payoff::LegKind;

    fn market() -> Feed {
        Feed::test_market(
            5,
            time::Date::from_calendar_date(2026, time::Month::December, 14).expect("date"),
        )
    }

    /// A short straddle at the money on the nearest expiry.
    fn straddle(feed: &Feed) -> Basket {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let atm = feed.atm_strike.round() as u32;
        let mut b = Basket::default();
        for kind in [LegKind::Call, LegKind::Put] {
            b.add(NewLeg {
                underlying: Underlying::NIFTY,
                side: Side::Sell,
                kind,
                strike: Strike::rupees(atm),
                expiry: feed.expiry,
                lots: 1,
            })
            .expect("added");
        }
        b
    }

    #[::core::prelude::v1::test]
    fn the_forward_is_drawn_apart_from_the_curves_and_breakevens() {
        let feed = market();
        let view =
            payoff_view::build(&(&feed).into(), &straddle(&feed), 0, feed.now()).expect("a payoff");
        let shown = body(&view, desk::NOW);
        let p = &shown.plot;
        // At expiry, its profits and its losses, then the target day.
        assert_eq!(
            p.lines.iter().map(|l| l.dashed).collect::<Vec<_>>(),
            [false, false, true]
        );
        assert_eq!(p.live.len(), 1, "the forward's mark");
        assert!(p.live[0].label.starts_with(glossary::LTP));
        assert_eq!(p.upright.len(), view.breakeven_slots().len());
        assert!(p.upright.iter().all(|m| m.label.is_empty()));
        let axis = p.left.as_ref().expect("an axis");
        assert!(
            axis.ticks
                .iter()
                .any(|t| t.text == pnl_words::pnl_axis(0.into()))
        );
        assert_eq!(shown.figures[0].label, desk::MAX_PROFIT);
        assert_eq!(shown.figures[0].value, view.max_profit_text());
        assert_eq!(shown.greeks.len(), Greek::ALL.len());
        // The forward moving alone moves only the live mark: the still
        // canvas keeps its drawing.
        let mut moved = view.clone();
        moved.forward += 5.0;
        let moved = body(&moved, desk::NOW).plot;
        assert_eq!(moved.still(), p.still());
        assert_ne!(moved.live, p.live);
    }

    #[::core::prelude::v1::test]
    fn settings_come_back_as_saved_and_in_range() {
        assert_eq!(Settings::saved(None), Settings::default());
        assert_eq!(
            Settings::saved(Some(
                &json!({ "iv_change": 3, "target": 2, "link": "none" })
            )),
            Settings {
                iv_change: 3,
                target: 2
            }
        );
        assert_eq!(
            Settings::saved(Some(&json!({ "iv_change": -90 }))).iv_change,
            -MAX_IV_CHANGE
        );
    }
}
