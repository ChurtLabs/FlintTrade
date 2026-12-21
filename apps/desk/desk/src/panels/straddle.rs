//! The straddle widget: the at-the-money straddle's premium through the
//! session, or a custom straddle or strangle on any two strikes, beside the
//! future and the synthetic future from put-call parity; the
//! at-the-money IV over the session, with gaps where there is none; the
//! futures basis over the session (the future and the synthetic future less
//! spot); the IV smile now; and the day P&L of the chosen straddle, short or
//! long, on the lots shown.
//!
//! Every figure is worked out by `flinttrade-core` in
//! [`crate::straddle_view`]; this only draws. Nothing here places an order.
//! There is one underlying, so the widget reads the same on every link
//! colour; its colour is kept for when there are more. The widget does not
//! read the live prices yet, so it shows its empty state outside the
//! tests. Its screen is NSH's ([`crate::screen_host`]).

use flinttrade_core::{
    Decimal,
    codes::{OptionKind, Side},
};
use flinttrade_screens::tracking::{
    Action, Chart, Choice, Choices, Dial, Figure, Group, Key, Screen, Stepper, Swatch, Tone,
    plot::{Ink, Mark, Series},
    straddle::Straddle,
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{self, desk, glossary},
};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::SaveRequest;
use crate::{
    feed::{CANDLE_SECONDS, Feed, SESSION_SECONDS, STRIKE_STEP},
    look::Appearance,
    market::Market,
    plot_screen::{PlotSpec, per_slot},
    screen_host::{self, Mount, ScreenPanel},
    straddle_view::{self, Legs, Session, StraddleView, Strategy},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Straddle";

/// The most lots the day P&L is worked out on.
pub const MAX_LOTS: u32 = 50;

/// The widget's views.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    /// The premium with the future and the synthetic future.
    #[default]
    Premium,
    /// The at-the-money IV through the session.
    Iv,
    /// The future and the synthetic future less spot through the session.
    Basis,
    /// The IV smile now.
    Smile,
}

impl Tab {
    /// Every view, in the widget's order.
    pub const ALL: [Self; 4] = [Self::Premium, Self::Iv, Self::Basis, Self::Smile];

    /// The view's name on its button.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Premium => desk::PREMIUM_CHART,
            Self::Iv => desk::IV_OVER_TIME,
            Self::Basis => desk::BASIS,
            Self::Smile => desk::IV_SMILE,
        }
    }
}

/// What the widget saves besides its link colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// The view shown.
    #[serde(default)]
    pub tab: Tab,
    /// The at-the-money straddle or the custom legs.
    #[serde(default)]
    pub strategy: Strategy,
    /// The custom legs; none until first picked.
    #[serde(default)]
    pub legs: Option<Legs>,
    /// Short or long, for the day P&L.
    #[serde(default = "default_side")]
    pub side: Side,
    /// Lots of each leg, for the day P&L.
    #[serde(default = "default_lots")]
    pub lots: u32,
}

const fn default_side() -> Side {
    Side::Sell
}

const fn default_lots() -> u32 {
    1
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            tab: Tab::default(),
            strategy: Strategy::default(),
            legs: None,
            side: default_side(),
            lots: default_lots(),
        }
    }
}

impl Settings {
    /// The settings a widget saved, or the defaults; lots out of range are
    /// brought into it.
    #[must_use]
    pub fn saved(saved: Option<&Value>) -> Self {
        let mut s: Self = saved
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        s.lots = s.lots.clamp(1, MAX_LOTS);
        s
    }

    /// The custom legs, or a straddle at `atm` when none were picked.
    #[must_use]
    pub fn legs_or(self, atm: u32) -> Legs {
        self.legs.unwrap_or(Legs::straddle(atm))
    }
}

/// `strike` moved `steps` strikes, kept on the chain.
#[must_use]
pub fn step_strike(strike: u32, steps: i32, lowest: u32, highest: u32) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let step = STRIKE_STEP as i64;
    let moved = i64::from(strike) + i64::from(steps) * step;
    u32::try_from(moved.clamp(i64::from(lowest), i64::from(highest))).unwrap_or(strike)
}

/// The chain's lowest and highest strikes, and the strike at the money.
fn strikes(feed: &Feed) -> (u32, u32, u32) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let whole = |s: f64| s.round() as u32;
    let lowest = feed.chain.first().map_or(0, |r| whole(r.strike));
    let highest = feed.chain.last().map_or(0, |r| whole(r.strike));
    (lowest, highest, whole(feed.atm_strike))
}

/// The straddle panel.
pub struct StraddlePanel {
    market: Entity<Market>,
    appearance: Entity<Appearance>,
    save: Entity<SaveRequest>,
    link: LinkColour,
    settings: Settings,
    session: Session,
    /// What the widget shows; none while the market has no prices.
    view: Option<StraddleView>,
    /// The market second the view was worked out on.
    at: u64,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl StraddlePanel {
    /// A straddle widget on `market`, restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        market: Entity<Market>,
        appearance: Entity<Appearance>,
        save: Entity<SaveRequest>,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let settings = Settings::saved(saved);
        let (session, view, at) = match market.read(cx).feed.as_ref() {
            Some(feed) => {
                let (session, view) = Self::work_out(feed, settings, Session::default());
                (session, Some(view), feed.seconds)
            }
            None => (Session::default(), None, 0),
        };
        let on_tick = cx.observe(&market, |this: &mut Self, market, cx| {
            let Some(seconds) = market.read(cx).feed.as_ref().map(|f| f.seconds) else {
                return;
            };
            if seconds != this.at {
                this.at = seconds;
                this.rebuild(cx);
            }
        });
        let on_look = cx.observe(&appearance, |_, _, cx| cx.notify());
        Self {
            market,
            appearance,
            save,
            link: super::saved_link(saved, default_link),
            settings,
            session,
            view,
            at,
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_look],
        }
    }

    fn work_out(feed: &Feed, settings: Settings, mut session: Session) -> (Session, StraddleView) {
        let (_, _, atm) = strikes(feed);
        let legs = settings.legs_or(atm);
        session.update(feed, legs);
        let view = straddle_view::build(
            &session,
            feed,
            settings.strategy,
            legs,
            settings.side,
            settings.lots,
        );
        (session, view)
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let Some(feed) = self.market.read(cx).feed.as_ref() else {
            return;
        };
        let session = std::mem::take(&mut self.session);
        let (session, view) = Self::work_out(feed, self.settings, session);
        self.session = session;
        self.view = Some(view);
        cx.notify();
    }

    fn change(&mut self, settings: Settings, cx: &mut Context<'_, Self>) {
        if settings == self.settings {
            return;
        }
        self.settings = settings;
        self.rebuild(cx);
        self.save.update(cx, |_, cx| cx.notify());
    }
}

impl EventEmitter<PanelEvent> for StraddlePanel {}
impl Focusable for StraddlePanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for StraddlePanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(json!(self.settings), self.link));
        state
    }
}
impl Panel for StraddlePanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            self.view.as_ref().map_or_else(
                || desk::WIDGET_STRADDLE.to_owned(),
                |v| format!("{} · {}", desk::WIDGET_STRADDLE, v.name),
            ),
            self.link,
            &self.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_STRADDLE.into())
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
                p.link = link;
                p.save.update(cx, |_, cx| cx.notify());
                cx.notify();
            });
        })
    }
}

/// The least the IV-over-time axis covers, in IV points, so the 0.05 price
/// step's wobble is not drawn as a swing.
const IV_SPAN: f64 = 1.0;

/// The least the basis axis covers, in points, so the parity line's 0.05
/// steps are not drawn as a swing.
const BASIS_SPAN: f64 = 2.0;

/// Minutes in a session, the premium and IV plots' width.
#[allow(clippy::cast_possible_truncation)]
const SESSION_MINUTES: usize = (SESSION_SECONDS / CANDLE_SECONDS) as usize;

fn number(value: f64) -> String {
    en_in::number(flinttrade_desk_core::candles::decimal(value), 2)
}

fn percent(value: f64) -> String {
    en_in::percent(flinttrade_desk_core::candles::decimal(value), 1)
}

/// The plot of `v` on `tab`, with the future at `forward`, or why there
/// is none.
#[must_use]
pub fn chart(v: &StraddleView, tab: Tab, forward: f64) -> Chart {
    let line = |values: &[(f64, f64)], ink: Ink| Series {
        values: per_slot(values, SESSION_MINUTES),
        ink,
        ..Series::default()
    };
    let unavailable = |why: String| Chart::Unavailable {
        heading: desk::NOT_AVAILABLE.to_owned(),
        detail: Some(why),
    };
    let plot = match tab {
        Tab::Premium => PlotSpec::lines(
            SESSION_MINUTES,
            vec![
                Series {
                    dashed: true,
                    right: true,
                    ..line(&v.future, Ink::Dim)
                },
                Series {
                    right: true,
                    ..line(&v.synthetic, Ink::Warn)
                },
                line(&v.premium, Ink::Accent),
            ],
            &number,
        )
        .right(&number)
        .x_labels(v.hours.clone())
        .finish(),
        Tab::Iv => {
            if v.iv.is_empty() {
                return unavailable(v.atm_iv_now.clone());
            }
            PlotSpec::lines(SESSION_MINUTES, vec![line(&v.iv, Ink::Accent)], &percent)
                .min_span(IV_SPAN)
                .x_labels(v.hours.clone())
                .finish()
        }
        Tab::Basis => {
            if v.basis.is_empty() {
                return unavailable(v.basis_now.clone());
            }
            PlotSpec::lines(
                SESSION_MINUTES,
                vec![
                    line(&v.synthetic_basis, Ink::Warn),
                    line(&v.basis, Ink::Accent),
                ],
                &number,
            )
            .min_span(BASIS_SPAN)
            .x_labels(v.hours.clone())
            .finish()
        }
        Tab::Smile => {
            let points = &v.smile.points;
            if points.is_empty() {
                return unavailable(
                    v.smile
                        .missing
                        .clone()
                        .unwrap_or_else(|| desk::NOT_AVAILABLE.to_owned()),
                );
            }
            let side = |pick: fn(&(f64, f64, f64, f64)) -> f64, ink: Ink, dots: bool| Series {
                values: points
                    .iter()
                    .map(|p| Some(pick(p)).filter(|v| *v > 0.0))
                    .collect(),
                ink,
                dots,
                ..Series::default()
            };
            let strikes: Vec<f64> = points.iter().map(|p| p.0).collect();
            let atm = strikes
                .iter()
                .position(|&k| k >= forward)
                .filter(|&i| i > 0)
                .map(|i| {
                    let (a, b) = (strikes[i - 1], strikes[i]);
                    #[allow(clippy::cast_precision_loss)]
                    let at = (i - 1) as f64 + (forward - a) / (b - a);
                    Mark {
                        at,
                        ink: Ink::Ink,
                        label: desk::ATM.to_owned(),
                        right: false,
                    }
                });
            #[allow(clippy::cast_precision_loss)]
            let labels = strikes
                .iter()
                .enumerate()
                .map(|(i, k)| {
                    let k = Decimal::try_from(*k).unwrap_or_default().round_dp(0);
                    (i as f64, en_in::number(k, 0))
                })
                .collect();
            PlotSpec::lines(
                points.len(),
                vec![
                    side(|p| p.1, Ink::Down, true),
                    side(|p| p.2, Ink::Up, true),
                    side(|p| p.3, Ink::Accent, false),
                ],
                &percent,
            )
            .x_labels(labels)
            .live(atm.into_iter().collect())
            .finish()
        }
    };
    Chart::Plot(Box::new(plot))
}

/// The straddle widget's screen: `v` with `settings`, on a chain of
/// `(lowest, highest, atm)` strikes with the future at `forward`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn screen(
    v: &StraddleView,
    settings: Settings,
    (lowest, highest, atm): (u32, u32, u32),
    forward: f64,
) -> Straddle {
    let tone = |up: Option<bool>| match up {
        Some(true) => Tone::Up,
        Some(false) => Tone::Down,
        None => Tone::Plain,
    };
    let row = |group: Group, choices: Vec<(&str, bool)>| Choices {
        group,
        choices: choices
            .into_iter()
            .map(|(label, chosen)| Choice {
                label: label.to_owned(),
                chosen,
            })
            .collect(),
    };
    let legs = settings.legs_or(atm);
    let leg = |dial: Dial, label: &str, kind: OptionKind, strike: u32| Stepper {
        dial,
        label: format!("{label} ({})", words::option_kind(kind)),
        value: en_in::number(Decimal::from(strike), 0),
        down: step_strike(strike, -1, lowest, highest) != strike,
        up: step_strike(strike, 1, lowest, highest) != strike,
        names: None,
    };
    let figures = if settings.tab == Tab::Basis {
        vec![
            Figure::new(desk::FUTURE, v.future_now.clone()),
            Figure::new(desk::SYNTHETIC_FUTURE, v.synthetic_now.clone()),
            Figure::new(desk::SPOT, v.spot_now.clone()),
            Figure::new(desk::BASIS, v.basis_now.clone()),
            Figure::new(desk::BASIS_PERCENT, v.basis_percent_now.clone()),
            Figure::new(desk::PARITY_GAP, v.parity_gap_now.clone()),
        ]
    } else {
        vec![
            Figure {
                under: Some((format!("{} {}", v.change, desk::SINCE_OPEN), tone(v.up))),
                ..Figure::new(desk::PREMIUM, v.premium_now.clone())
            },
            Figure::new(glossary::STRIKE, v.strike_now.clone()),
            Figure::new(desk::FUTURE, v.future_now.clone()),
            Figure::new(desk::SYNTHETIC_FUTURE, v.synthetic_now.clone()),
            Figure::new(desk::ATM_IV, v.atm_iv_now.clone()),
            Figure::new(desk::SKEW, v.smile.skew.clone()),
            Figure::new(desk::DAY_PNL, v.pnl.clone()).toned(tone(v.pnl_up)),
        ]
    };
    let key = |label: &str, ink: Ink| Key {
        label: label.to_owned(),
        ink,
        swatch: Swatch::Line,
    };
    let keys = match settings.tab {
        Tab::Premium => vec![
            key(&v.name, Ink::Accent),
            key(desk::FUTURE, Ink::Dim),
            key(desk::SYNTHETIC_FUTURE, Ink::Warn),
        ],
        Tab::Iv => vec![key(desk::ATM_IV, Ink::Accent)],
        Tab::Basis => vec![
            key(desk::BASIS, Ink::Accent),
            key(desk::SYNTHETIC_BASIS, Ink::Warn),
        ],
        Tab::Smile => vec![
            key(desk::CALL_IV, Ink::Down),
            key(desk::PUT_IV, Ink::Up),
            key(desk::MID_IV, Ink::Accent),
        ],
    };
    let note = match settings.tab {
        Tab::Smile => v
            .smile
            .missing
            .clone()
            .map_or(desk::FORWARD_NOTE.to_owned(), |m| {
                format!("{} {m}.", desk::FORWARD_NOTE)
            }),
        Tab::Basis => desk::BASIS_DETAIL.to_owned(),
        _ => format!("{} · {}", v.legs_now, desk::DAY_PNL_DETAIL),
    };
    Straddle {
        strategies: row(
            Group::Strategy,
            vec![
                (desk::ATM_STRADDLE, settings.strategy == Strategy::Atm),
                (desk::CUSTOM_STRADDLE, settings.strategy == Strategy::Custom),
            ],
        ),
        tabs: row(
            Group::Tab,
            Tab::ALL
                .iter()
                .map(|&t| (t.name(), t == settings.tab))
                .collect(),
        ),
        legs: if settings.strategy == Strategy::Custom {
            vec![
                leg(
                    Dial::CallStrike,
                    desk::CALL_STRIKE,
                    OptionKind::Call,
                    legs.call,
                ),
                leg(Dial::PutStrike, desk::PUT_STRIKE, OptionKind::Put, legs.put),
            ]
        } else {
            Vec::new()
        },
        sides: row(
            Group::Side,
            vec![
                (desk::SHORT, settings.side == Side::Sell),
                (desk::LONG, settings.side == Side::Buy),
            ],
        ),
        lots: Stepper {
            dial: Dial::Lots,
            label: glossary::LOTS.to_owned(),
            value: en_in::number(Decimal::from(settings.lots), 0),
            down: settings.lots > 1,
            up: settings.lots < MAX_LOTS,
            names: None,
        },
        figures,
        key: keys,
        chart: chart(v, settings.tab, forward),
        note,
    }
}

/// `settings` after `action`, on a chain of `(lowest, highest, atm)`
/// strikes; `None` when the press changes nothing.
#[must_use]
pub fn acted(
    settings: Settings,
    action: &Action,
    (lowest, highest, atm): (u32, u32, u32),
) -> Option<Settings> {
    let legs = settings.legs_or(atm);
    let next = match *action {
        Action::Choose {
            group: Group::Tab,
            index,
        } => Settings {
            tab: *Tab::ALL.get(index)?,
            ..settings
        },
        Action::Choose {
            group: Group::Strategy,
            index,
        } => Settings {
            strategy: *[Strategy::Atm, Strategy::Custom].get(index)?,
            // Custom starts on the straddle at the money.
            legs: Some(legs),
            ..settings
        },
        Action::Choose {
            group: Group::Side,
            index,
        } => Settings {
            side: *[Side::Sell, Side::Buy].get(index)?,
            ..settings
        },
        Action::Nudge {
            dial: Dial::CallStrike,
            by,
        } => Settings {
            legs: Some(Legs {
                call: step_strike(legs.call, by.signum(), lowest, highest),
                ..legs
            }),
            ..settings
        },
        Action::Nudge {
            dial: Dial::PutStrike,
            by,
        } => Settings {
            legs: Some(Legs {
                put: step_strike(legs.put, by.signum(), lowest, highest),
                ..legs
            }),
            ..settings
        },
        Action::Nudge {
            dial: Dial::Lots,
            by,
        } => Settings {
            lots: settings
                .lots
                .saturating_add_signed(by.signum())
                .clamp(1, MAX_LOTS),
            ..settings
        },
        _ => return None,
    };
    (next != settings).then_some(next)
}

impl ScreenPanel for StraddlePanel {
    fn screen(&self, cx: &App) -> Screen {
        let market = self
            .market
            .read(cx)
            .feed
            .as_ref()
            .map(|f| (strikes(f), f.ltp));
        match (self.view.as_ref(), market) {
            (Some(v), Some((strikes, forward))) => {
                Screen::Straddle(Box::new(screen(v, self.settings, strikes, forward)))
            }
            _ => super::payoff::no_market_data(),
        }
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(chain) = self.market.read(cx).feed.as_ref().map(strikes) else {
            return;
        };
        if let Some(next) = acted(self.settings, &action, chain) {
            self.change(next, cx);
        }
    }
}

impl Render for StraddlePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.appearance.clone();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &appearance,
            desk::WIDGET_STRADDLE,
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

    #[::core::prelude::v1::test]
    fn settings_come_back_as_saved() {
        assert_eq!(Settings::saved(None), Settings::default());
        let d = Settings::default();
        assert_eq!(
            (d.strategy, d.side, d.lots, d.legs),
            (Strategy::Atm, Side::Sell, 1, None)
        );
        let s = Settings {
            tab: Tab::Smile,
            strategy: Strategy::Custom,
            legs: Some(Legs {
                call: 24_200,
                put: 23_800,
            }),
            side: Side::Buy,
            lots: 3,
        };
        let saved = super::super::with_link(json!(s), LinkColour::Purple);
        assert_eq!(saved["link"], json!("purple"));
        assert_eq!(saved["strategy"], json!("custom"));
        assert_eq!(Settings::saved(Some(&saved)), s);
        // Lots out of range are brought in; nonsense starts afresh.
        assert_eq!(Settings::saved(Some(&json!({ "lots": 0 }))).lots, 1);
        assert_eq!(
            Settings::saved(Some(&json!({ "lots": 900 }))).lots,
            MAX_LOTS
        );
        assert_eq!(
            Settings::saved(Some(&json!({ "strategy": "butterfly" }))),
            Settings::default()
        );
        assert_eq!(d.legs_or(24_000), Legs::straddle(24_000));
        assert_eq!(
            s.legs_or(24_000),
            Legs {
                call: 24_200,
                put: 23_800
            }
        );
    }

    #[::core::prelude::v1::test]
    fn presses_change_the_settings_within_the_chain() {
        let chain = (23_000, 25_000, 24_000);
        let s = Settings::default();
        let choose = |group, index| Action::Choose { group, index };
        let nudge = |dial, by| Action::Nudge { dial, by };
        assert_eq!(
            acted(s, &choose(Group::Tab, 3), chain).map(|s| s.tab),
            Some(Tab::Smile)
        );
        // Custom starts on the straddle at the money.
        let custom = acted(s, &choose(Group::Strategy, 1), chain).expect("custom");
        assert_eq!(custom.strategy, Strategy::Custom);
        assert_eq!(custom.legs, Some(Legs::straddle(24_000)));
        let up = acted(custom, &nudge(Dial::CallStrike, 1), chain).expect("a strike up");
        assert_eq!(up.legs.map(|l| (l.call, l.put)), Some((24_050, 24_000)));
        assert_eq!(
            acted(s, &choose(Group::Side, 1), chain).map(|s| s.side),
            Some(Side::Buy)
        );
        // Out of range or unchanged: nothing.
        assert_eq!(acted(s, &nudge(Dial::Lots, -1), chain), None);
        assert_eq!(acted(s, &choose(Group::Tab, 9), chain), None);
        let top = Settings {
            legs: Some(Legs {
                call: 25_000,
                put: 24_000,
            }),
            ..custom
        };
        assert_eq!(acted(top, &nudge(Dial::CallStrike, 1), chain), None);
        assert_eq!(
            acted(s, &nudge(Dial::Lots, 1), chain).map(|s| s.lots),
            Some(2)
        );
    }

    #[::core::prelude::v1::test]
    fn the_screen_shows_each_view_with_the_smile_money_mark_apart() {
        let feed = crate::feed::Feed::test_market(
            5,
            time::Date::from_calendar_date(2026, time::Month::December, 14).expect("date"),
        );
        let s = Settings::default();
        let (_, view) = StraddlePanel::work_out(&feed, s, Session::default());
        for tab in Tab::ALL {
            let shown = screen(&view, Settings { tab, ..s }, strikes(&feed), feed.ltp);
            assert!(shown.legs.is_empty(), "no strikes to move at the money");
            match (tab, &shown.chart) {
                (Tab::Premium, Chart::Plot(p)) => {
                    assert_eq!(p.slots, SESSION_MINUTES);
                    assert!(p.right.is_some(), "the future on the right");
                    assert_eq!(shown.key.len(), 3);
                }
                (Tab::Smile, Chart::Plot(p)) => {
                    assert!(p.lines[0].dots);
                    assert!(p.live.iter().all(|m| m.label == desk::ATM));
                }
                (_, Chart::Plot(_) | Chart::Unavailable { .. }) => {}
            }
            assert_eq!(shown.figures.len(), if tab == Tab::Basis { 6 } else { 7 });
        }
        let custom = Settings {
            strategy: Strategy::Custom,
            ..s
        };
        assert_eq!(
            screen(&view, custom, strikes(&feed), feed.ltp).legs.len(),
            2
        );
    }

    #[::core::prelude::v1::test]
    fn strikes_step_on_the_chain() {
        assert_eq!(step_strike(24_000, 1, 23_000, 25_000), 24_050);
        assert_eq!(step_strike(24_000, -3, 23_000, 25_000), 23_850);
        assert_eq!(step_strike(24_950, 4, 23_000, 25_000), 25_000);
        assert_eq!(step_strike(23_050, -4, 23_000, 25_000), 23_000);
    }

    #[::core::prelude::v1::test]
    fn the_plots_fill_the_session_from_the_left() {
        assert_eq!(SESSION_MINUTES, 375);
        let slots = per_slot(&[(0.0, 10.0), (2.0, 12.0), (500.0, 1.0)], 4);
        assert_eq!(slots, vec![Some(10.0), None, Some(12.0), None]);
        let names: Vec<&str> = Tab::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(names, vec!["Premium", "IV over time", "Basis", "IV smile"]);
        // The basis view saves by name, beside the views saved before it.
        assert_eq!(json!(Tab::Basis), json!("basis"));
        assert_eq!(
            Settings::saved(Some(&json!({ "tab": "basis" }))).tab,
            Tab::Basis
        );
        assert_eq!(Settings::saved(Some(&json!({ "tab": "iv" }))).tab, Tab::Iv);
    }
}
