//! The payoff widget: the basket's profit or loss at the first expiry among
//! its legs and on a chosen day before it, with the breakevens, the most it
//! can make and lose, the probability of profit and the net Greeks.
//!
//! The figures come from [`crate::payoff_view`], on the core's maths. The
//! widget follows the basket the options tools share and places nothing.
//! Its screen is NSH's ([`crate::screen_host`]); the strategy builder draws
//! its preview with the same parts ([`body`]). The forward's mark moves
//! with every tick and is drawn apart from the curves ([`Plot::live`]).

use flinttrade_screens::tracking::{
    Action, Dial, Figure, Key, Notice, Screen, Stepper, Swatch, Tone,
    payoff::{Payoff, PayoffBody},
    plot::{Ink, Mark, Plot, Series},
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

use super::WidgetHandles;
use crate::chain_view::Greek;
use crate::payoff_view::{self, MAX_IV_CHANGE, PayoffView};
use crate::plot_screen::{PlotSpec, finite};
use crate::pnl_words;
use crate::screen_host::{self, Mount, ScreenPanel};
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

/// The payoff plot: the curve at expiry, the curve on the target day
/// dashed, zero, the breakevens, and the forward's mark, which moves with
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
        right: false,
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
    let every = (view.prices.len() / 6).max(1);
    #[allow(clippy::cast_precision_loss)]
    let labels = view
        .prices
        .iter()
        .enumerate()
        .filter(|(i, _)| i % every == 0)
        .map(|(i, p)| (i as f64, en_in::number(decimal(*p), 0)))
        .collect();
    let axis = |v: f64| pnl_words::pnl_axis(decimal(v));
    PlotSpec::lines(
        view.prices.len().max(2),
        vec![
            Series {
                values: finite(&view.at_expiry),
                ink: Ink::Ink,
                ..Series::default()
            },
            Series {
                values: finite(&view.on_target),
                ink: Ink::Accent,
                dashed: true,
                ..Series::default()
            },
        ],
        &axis,
    )
    .x_labels(labels)
    .upright(breakevens)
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
        swatch: Swatch::None,
    };
    PayoffBody {
        figures: vec![
            Figure::new(desk::MAX_PROFIT, view.max_profit_text()).toned(Tone::Up),
            Figure::new(desk::MAX_LOSS, view.max_loss_text()).toned(Tone::Down),
            Figure::new(desk::BREAKEVENS, view.breakevens_text()),
            Figure::new(desk::POP, view.pop_text()),
            Figure::new(desk::NET_PREMIUM, view.net_premium_text()),
        ],
        greeks_heading: format!("{}, {}", desk::NET_GREEKS, desk::PER_POSITION),
        greeks: Greek::ALL.map(greek).to_vec(),
        key: vec![
            key(
                format!(
                    "{} ({})",
                    desk::AT_EXPIRY,
                    en_in::date(view.reference.date())
                ),
                Ink::Ink,
            ),
            key(format!("{} ({target})", desk::TARGET_DAY), Ink::Accent),
            key(desk::FUTURE_AT_EXPIRY.to_owned(), Ink::Dim),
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

/// The payoff panel.
pub struct PayoffPanel {
    h: WidgetHandles,
    settings: Settings,
    view: Option<PayoffView>,
    /// The target days on offer, now first.
    days: Vec<flinttrade_core::ist::IstDateTime>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PayoffPanel {
    /// A payoff widget on the shared basket, restored from `saved`.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let on_tick = cx.observe(&h.market, |this: &mut Self, _, cx| this.rebuild(cx));
        let on_basket = cx.observe(&h.basket, |this: &mut Self, _, cx| this.rebuild(cx));
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        let mut panel = Self {
            h: h.clone(),
            settings: Settings::saved(saved),
            view: None,
            days: Vec::new(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_basket, on_look],
        };
        panel.rebuild(cx);
        panel
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let Some(feed) = self.h.market.read(cx).feed.as_ref() else {
            self.days.clear();
            self.view = None;
            cx.notify();
            return;
        };
        let basket = &self.h.basket.read(cx).basket;
        self.days = payoff_view::reference_expiry(feed, basket.legs())
            .map_or_else(Vec::new, |r| payoff_view::target_days(feed, r));
        let target = self
            .days
            .get(self.settings.target.min(self.days.len().saturating_sub(1)))
            .copied()
            .unwrap_or_else(|| feed.now());
        self.view = payoff_view::build(feed, basket, self.settings.iv_change, target);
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
        let Some(feed) = self.h.market.read(cx).feed.as_ref() else {
            return no_market_data();
        };
        let Some(view) = self.view.as_ref() else {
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
            |d| payoff_view::target_text(feed, *d),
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
                side: Side::Sell,
                kind,
                strike: atm,
                expiry: feed.expiry,
                lots: 1,
            });
        }
        b
    }

    #[::core::prelude::v1::test]
    fn the_forward_is_drawn_apart_from_the_curves_and_breakevens() {
        let feed = market();
        let view = payoff_view::build(&feed, &straddle(&feed), 0, feed.now()).expect("a payoff");
        let shown = body(&view, desk::NOW);
        let p = &shown.plot;
        assert_eq!(p.lines.len(), 2);
        assert!(p.lines[1].dashed);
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
