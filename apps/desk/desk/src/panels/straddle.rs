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
//! The options are those of the underlying its link colour follows, or of its
//! own while it is not linked. In Practice with Upstox connected it reads the
//! day's candles from the open for the strikes near the money, and the live
//! prices after them. Its screen is NSH's ([`crate::screen_host`]).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use flinttrade_core::{
    Decimal,
    codes::{OptionKind, Side},
};
use flinttrade_screens::tracking::{
    Action, Chart, Choice, Choices, Dial, Figure, Group, Screen, Stepper, Tone,
    plot::{Ink, Mark, Ring, Series},
    straddle::{Line, Straddle},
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
use super::open_interest::{LIVE_EVERY, live_due, shown_underlying, underlying_choices};
use crate::{
    chain_view::{streamed_strikes, wanted},
    instrument::{Instrument, LinkBus},
    look::Appearance,
    market::Market,
    plot_screen::{PlotSpec, per_slot},
    screen_host::{self, Mount, ScreenPanel},
    straddle_view::{self, Legs, Now, Session, StraddleView, Strategy},
    underlying::{Strike, Underlying, offered, step_along, strike_label},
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
    /// What the options are written on, while the widget is not linked.
    #[serde(default = "default_underlying")]
    pub underlying: Underlying,
    /// The custom legs; none until first picked.
    #[serde(default)]
    pub legs: Option<Legs>,
    /// What the custom legs were picked on.
    #[serde(default = "default_underlying")]
    pub legs_on: Underlying,
    /// Short or long, for the day P&L.
    #[serde(default = "default_side")]
    pub side: Side,
    /// Lots of each leg, for the day P&L.
    #[serde(default = "default_lots")]
    pub lots: u32,
    /// The future beside the premium, on an axis of its own.
    #[serde(default)]
    pub future: bool,
    /// The synthetic future beside the premium, on that axis too.
    #[serde(default)]
    pub synthetic: bool,
    /// A ring where the strike at the money moved.
    #[serde(default = "default_moves")]
    pub moves: bool,
}

const fn default_underlying() -> Underlying {
    Underlying::NIFTY
}

const fn default_moves() -> bool {
    true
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
            underlying: default_underlying(),
            legs: None,
            legs_on: default_underlying(),
            side: default_side(),
            lots: default_lots(),
            future: false,
            synthetic: false,
            moves: default_moves(),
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

    /// The custom legs, or a straddle at the money when none were picked on
    /// this underlying or its options no longer have those strikes.
    #[must_use]
    pub fn legs_for(self, now: &Now) -> Legs {
        let listed = |strike| now.listed.binary_search(&strike).is_ok();
        self.legs
            .filter(|l| self.legs_on == now.underlying && listed(l.call) && listed(l.put))
            .unwrap_or_else(|| Legs::straddle(now.atm()))
    }
}

/// The straddle panel.
pub struct StraddlePanel {
    market: Entity<Market>,
    appearance: Entity<Appearance>,
    save: Entity<SaveRequest>,
    link: LinkColour,
    links: Entity<LinkBus>,
    settings: Settings,
    session: Session,
    /// What the widget shows; none while the market has no prices.
    view: Option<StraddleView>,
    /// The market the view was worked out on.
    now: Option<Now>,
    /// The test market's second the view was worked out on.
    at: u64,
    /// When the view was last worked out on the live prices.
    live_at: Option<Instant>,
    /// Works the view out once [`LIVE_EVERY`] has passed.
    held: Option<Task<()>>,
    /// The strikes the live prices are asked for.
    streamed: BTreeSet<Strike>,
    /// The strikes whose candles since the open are asked for.
    past: BTreeSet<Strike>,
    /// What the widget shows the options of.
    underlying: Underlying,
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
        links: Entity<LinkBus>,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let settings = Settings::saved(saved);
        let on_tick = cx.observe(&market, |this: &mut Self, market, cx| {
            if let Some(seconds) = market.read(cx).feed.as_ref().map(|f| f.seconds) {
                if seconds != this.at {
                    this.at = seconds;
                    this.rebuild(cx);
                }
                return;
            }
            // The live prices' at most every [`LIVE_EVERY`].
            let now = Instant::now();
            if live_due(this.live_at, now) {
                this.rebuild(cx);
            } else if this.held.is_none() {
                let wait = this
                    .live_at
                    .map_or(Duration::ZERO, |at| LIVE_EVERY.saturating_sub(now - at));
                this.held = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |this, cx| {
                        this.held = None;
                        this.rebuild(cx);
                    });
                }));
            }
        });
        // The live prices stop streaming this widget's strikes once it
        // closes.
        let id = cx.entity_id().as_u64();
        let bus = links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| {
                l.chain_shows(id, None, cx);
                l.past_shows(id, None, cx);
            });
        })
        .detach();
        let on_look = cx.observe(&appearance, |_, _, cx| cx.notify());
        let on_links = cx.observe(&links, |this: &mut Self, _, cx| {
            if this.follow(cx) {
                this.rebuild(cx);
            }
        });
        let mut panel = Self {
            market,
            appearance,
            save,
            links,
            link: super::saved_link(saved, default_link),
            settings,
            session: Session::default(),
            view: None,
            now: None,
            at: 0,
            live_at: None,
            held: None,
            streamed: BTreeSet::new(),
            past: BTreeSet::new(),
            underlying: settings.underlying,
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_look, on_links],
        };
        panel.follow(cx);
        panel.rebuild(cx);
        panel
    }

    /// Follows the link colour's underlying; `true` when it changed.
    fn follow(&mut self, cx: &App) -> bool {
        let shown = shown_underlying(self.links.read(cx), self.link, self.settings.underlying);
        let changed = shown != self.underlying;
        self.underlying = shown;
        changed
    }

    /// The view of `now` with `settings`, on `session` brought up to it.
    fn work_out(session: &Session, now: &Now, settings: Settings) -> StraddleView {
        straddle_view::build(
            session,
            now,
            settings.strategy,
            settings.legs_for(now),
            settings.side,
            settings.lots,
        )
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let market = self.market.read(cx);
        let underlying = self.underlying;
        let legs = |now: &Now| self.settings.legs_for(now);
        let test = market.feed.as_ref().filter(|_| underlying.is_nifty());
        let now = if let Some(feed) = test {
            let now = Now::from_feed(feed);
            self.session.update(feed, legs(&now));
            Some(now)
        } else {
            let live = &market.live;
            let now = Now::from_live(live, underlying, crate::top_bar::now());
            if let Some(now) = &now {
                self.session.follow(live, legs(now), now);
            }
            self.live_at = Some(Instant::now());
            // The strikes near the money, and the custom legs.
            let chain = live.book().and_then(|book| book.chain(underlying));
            let mut streamed = match (chain, live.atm_strike(underlying)) {
                (Some(chain), Some(centre)) => {
                    streamed_strikes(&chain.strikes(), centre, EACH_SIDE, &self.streamed)
                }
                _ => BTreeSet::new(),
            };
            self.streamed.clone_from(&streamed);
            // The day is read from the open for the nearest of them.
            let mut past: BTreeSet<Strike> = match (chain, live.atm_strike(underlying)) {
                (Some(chain), Some(centre)) => {
                    streamed_strikes(&chain.strikes(), centre, PAST_EACH_SIDE, &self.past)
                }
                _ => BTreeSet::new(),
            };
            self.past.clone_from(&past);
            if let (Strategy::Custom, Some(now)) = (self.settings.strategy, &now) {
                let legs = legs(now);
                streamed.extend([legs.call, legs.put]);
                past.extend([legs.call, legs.put]);
            }
            let mut past = wanted(underlying, None, &past);
            past.insert(Instrument::future(underlying));
            let wanted = wanted(underlying, None, &streamed);
            let id = cx.entity_id().as_u64();
            self.links.update(cx, |l, cx| {
                l.chain_shows(id, Some(wanted), cx);
                l.past_shows(id, Some(past), cx);
            });
            now
        };
        // A straddle is shown once both legs at the money have had a price.
        let now = now.filter(|_| !self.session.points.is_empty());
        self.view = now
            .as_ref()
            .map(|now| Self::work_out(&self.session, now, self.settings));
        self.now = now;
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
                p.settings.underlying = p.underlying;
                p.link = link;
                if p.follow(cx) {
                    p.rebuild(cx);
                }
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

/// The fewest minutes the plots over time are wide.
const LEAST_MINUTES: usize = 30;

/// Strikes either side of the money the live prices are asked for.
const EACH_SIDE: usize = 8;

/// Strikes either side of the money whose candles since the open are read.
const PAST_EACH_SIDE: usize = 5;

fn number(value: f64) -> String {
    en_in::number(flinttrade_desk_core::candles::decimal(value), 2)
}

fn percent(value: f64) -> String {
    en_in::percent(flinttrade_desk_core::candles::decimal(value), 1)
}

/// The plot of `v` with `settings`, with the future at `forward`, or why
/// there is none.
#[must_use]
pub fn chart(v: &StraddleView, settings: Settings, forward: f64) -> Chart {
    let slots = v.minutes.max(LEAST_MINUTES);
    let line = |values: &[(f64, f64)], ink: Ink| Series {
        values: per_slot(values, slots),
        ink,
        right: true,
        ..Series::default()
    };
    // Where the line is now: a dotted level with its figure on the axis.
    let last = |values: &[(f64, f64)], ink: Ink, words: &dyn Fn(f64) -> String| {
        values
            .last()
            .map(|&(_, at)| Mark {
                at,
                ink,
                label: words(at),
                right: true,
                tag: true,
            })
            .into_iter()
            .collect::<Vec<_>>()
    };
    let unavailable = |why: String| Chart::Unavailable {
        heading: desk::NOT_AVAILABLE.to_owned(),
        detail: Some(why),
    };
    let plot = match settings.tab {
        Tab::Premium => {
            let mut lines = Vec::new();
            if settings.future {
                lines.push(Series {
                    dashed: true,
                    right: false,
                    ..line(&v.future, Ink::Dim)
                });
            }
            if settings.synthetic {
                lines.push(Series {
                    right: false,
                    ..line(&v.synthetic, Ink::Warn)
                });
            }
            lines.push(line(&v.premium, Ink::Up));
            let rings = v
                .moves
                .iter()
                .filter(|_| settings.moves)
                .map(|&(at, value, up)| Ring {
                    at,
                    value,
                    ink: if up { Ink::Up } else { Ink::Down },
                    right: true,
                })
                .collect();
            PlotSpec::lines(slots, lines, &number)
                .right(&number)
                .levels(last(&v.premium, Ink::Up, &number))
                .rings(rings)
                .x_labels(v.hours.clone())
                .finish()
        }
        Tab::Iv => {
            if v.iv.is_empty() {
                return unavailable(v.atm_iv_now.clone());
            }
            PlotSpec::lines(slots, vec![line(&v.iv, Ink::Up)], &percent)
                .right(&percent)
                .min_span(IV_SPAN)
                .levels(last(&v.iv, Ink::Up, &percent))
                .x_labels(v.hours.clone())
                .finish()
        }
        Tab::Basis => {
            if v.basis.is_empty() {
                return unavailable(v.basis_now.clone());
            }
            PlotSpec::lines(
                slots,
                vec![line(&v.synthetic_basis, Ink::Warn), line(&v.basis, Ink::Up)],
                &number,
            )
            .right(&number)
            .min_span(BASIS_SPAN)
            .levels(last(&v.basis, Ink::Up, &number))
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
                right: true,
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
                        ..Mark::default()
                    }
                });
            #[allow(clippy::cast_precision_loss)]
            let labels = strikes
                .iter()
                .enumerate()
                .map(|(i, k)| (i as f64, strike_label(*k)))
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
            .right(&percent)
            .x_labels(labels)
            .live(atm.into_iter().collect())
            .finish()
        }
    };
    Chart::Plot(Box::new(plot))
}

/// The straddle widget's screen: `v` with `settings`, on the market
/// `now`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn screen(v: &StraddleView, settings: Settings, now: &Now) -> Straddle {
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
    let legs = settings.legs_for(now);
    let leg = |dial: Dial, label: &str, kind: OptionKind, strike: Strike| Stepper {
        dial,
        label: format!("{label} ({})", words::option_kind(kind)),
        value: strike.label(),
        down: step_along(&now.listed, strike, -1) != strike,
        up: step_along(&now.listed, strike, 1) != strike,
        names: None,
    };
    let [(call, call_price), (put, put_price)] = v.legs_now.clone();
    let figures = match settings.tab {
        Tab::Premium => vec![
            Figure::new(desk::PREMIUM, v.premium_now.clone()),
            Figure::new(desk::FUTURE, v.future_now.clone()),
            Figure::new(call, call_price),
            Figure::new(put, put_price),
            Figure::new(desk::STRADDLE_WIDTH, v.width_now.clone()),
            Figure::new(desk::DAYS_TO_EXPIRY, v.days_now.clone()),
            Figure::new(desk::DAY_PNL, v.pnl.clone()).toned(tone(v.pnl_up)),
        ],
        Tab::Iv => vec![
            Figure::new(desk::ATM_IV, v.atm_iv_now.clone()),
            Figure::new(desk::SKEW, v.smile.skew.clone()),
            Figure::new(desk::DAYS_TO_EXPIRY, v.days_now.clone()),
        ],
        Tab::Basis => vec![
            Figure::new(desk::FUTURE, v.future_now.clone()),
            Figure::new(desk::SYNTHETIC_FUTURE, v.synthetic_now.clone()),
            Figure::new(desk::SPOT, v.spot_now.clone()),
            Figure::new(desk::BASIS, v.basis_now.clone()),
            Figure::new(desk::BASIS_PERCENT, v.basis_percent_now.clone()),
            Figure::new(desk::PARITY_GAP, v.parity_gap_now.clone()),
        ],
        Tab::Smile => vec![
            Figure::new(desk::ATM_IV, v.smile.atm_iv.clone()),
            Figure::new(desk::SKEW, v.smile.skew.clone()),
            Figure::new(desk::SYNTHETIC_FUTURE, v.synthetic_now.clone()),
        ],
    };
    let drawn = |label: &str, ink: Ink| Line {
        label: label.to_owned(),
        ink,
        on: true,
        press: None,
    };
    let choice = |index: usize, label: &str, ink: Ink, on: bool| Line {
        label: label.to_owned(),
        ink,
        on,
        press: Some(index),
    };
    let lines = match settings.tab {
        Tab::Premium => {
            let mut lines = vec![
                drawn(desk::PREMIUM, Ink::Up),
                choice(0, desk::FUTURE, Ink::Dim, settings.future),
                choice(1, desk::SYNTHETIC_FUTURE, Ink::Warn, settings.synthetic),
            ];
            if settings.strategy == Strategy::Atm {
                lines.push(choice(2, desk::STRIKE_MOVES, Ink::Ink, settings.moves));
            }
            lines
        }
        Tab::Iv => vec![drawn(desk::ATM_IV, Ink::Up)],
        Tab::Basis => vec![
            drawn(desk::BASIS, Ink::Up),
            drawn(desk::SYNTHETIC_BASIS, Ink::Warn),
        ],
        Tab::Smile => vec![
            drawn(desk::CALL_IV, Ink::Down),
            drawn(desk::PUT_IV, Ink::Up),
            drawn(desk::MID_IV, Ink::Accent),
        ],
    };
    let notes = match settings.tab {
        Tab::Smile => std::iter::once(desk::FORWARD_NOTE.to_owned())
            .chain(v.smile.missing.iter().map(|m| format!("{m}.")))
            .collect(),
        Tab::Basis => vec![desk::BASIS_DETAIL.to_owned()],
        Tab::Iv => vec![desk::FORWARD_NOTE.to_owned()],
        Tab::Premium => vec![desk::DAY_PNL_DETAIL.to_owned()],
    };
    let expiry = Choices {
        group: Group::Expiry,
        choices: vec![Choice {
            label: en_in::date(now.cutoff.date()),
            chosen: true,
        }],
    };
    Straddle {
        underlyings: Some(underlying_choices(now.underlying)),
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
        expiry: Some(expiry),
        title: format!("{} \u{b7} {}", now.underlying.as_str(), v.name),
        change: (settings.tab == Tab::Premium)
            .then(|| (format!("{} {}", v.change, v.since), tone(v.up))),
        figures,
        lines,
        chart: chart(v, settings, now.future),
        notes,
    }
}

/// The screen while there are no prices for `underlying`'s straddle, so
/// another can be chosen: why, by whether its options are known.
#[must_use]
pub fn without_prices(underlying: Underlying, known: bool) -> Straddle {
    let (heading, detail) = if known {
        (desk::NO_LEG_PRICES, desk::NO_LEG_PRICES_DETAIL)
    } else {
        (desk::NO_CONTRACTS, desk::NO_CONTRACTS_DETAIL)
    };
    Straddle {
        underlyings: Some(underlying_choices(underlying)),
        title: underlying.as_str().to_owned(),
        chart: Chart::Unavailable {
            heading: heading.to_owned(),
            detail: Some(detail.to_owned()),
        },
        ..Straddle::default()
    }
}

/// `settings` after `action`, on the market `now`; `None` when the press
/// changes nothing.
#[must_use]
pub fn acted(settings: Settings, action: &Action, now: &Now) -> Option<Settings> {
    let legs = settings.legs_for(now);
    let moved = |strike, by: i32| step_along(&now.listed, strike, i64::from(by.signum()));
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
            legs_on: now.underlying,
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
                call: moved(legs.call, by),
                ..legs
            }),
            legs_on: now.underlying,
            ..settings
        },
        Action::Nudge {
            dial: Dial::PutStrike,
            by,
        } => Settings {
            legs: Some(Legs {
                put: moved(legs.put, by),
                ..legs
            }),
            legs_on: now.underlying,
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
        Action::Choose {
            group: Group::Line,
            index,
        } => match index {
            0 => Settings {
                future: !settings.future,
                ..settings
            },
            1 => Settings {
                synthetic: !settings.synthetic,
                ..settings
            },
            2 => Settings {
                moves: !settings.moves,
                ..settings
            },
            _ => return None,
        },
        _ => return None,
    };
    (next != settings).then_some(next)
}

impl ScreenPanel for StraddlePanel {
    fn screen(&self, cx: &App) -> Screen {
        let market = self.market.read(cx);
        match (self.view.as_ref(), self.now.as_ref()) {
            (Some(v), Some(now)) => Screen::Straddle(Box::new(screen(v, self.settings, now))),
            _ if !market.has_prices() => super::payoff::no_market_data(),
            _ => {
                let known = market
                    .live
                    .book()
                    .is_some_and(|book| book.chain(self.underlying).is_some());
                Screen::Straddle(Box::new(without_prices(self.underlying, known)))
            }
        }
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::Choose {
            group: Group::Underlying,
            index,
        } = action
        {
            let Some(&underlying) = offered(self.underlying).get(index) else {
                return;
            };
            let link = self.link;
            self.links
                .update(cx, |l, cx| l.set(link, Instrument::future(underlying), cx));
            self.settings.underlying = underlying;
            self.save.update(cx, |_, cx| cx.notify());
            if self.follow(cx) {
                self.rebuild(cx);
            }
            return;
        }
        let Some(next) = self
            .now
            .as_ref()
            .and_then(|now| acted(self.settings, &action, now))
        else {
            return;
        };
        self.change(next, cx);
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
                call: Strike::rupees(24_200),
                put: Strike::rupees(23_800),
            }),
            side: Side::Buy,
            lots: 3,
            ..Settings::default()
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
    }

    fn market() -> Now {
        Now::from_feed(&crate::feed::Feed::test_market(
            5,
            time::Date::from_calendar_date(2026, time::Month::December, 14).expect("date"),
        ))
    }

    #[::core::prelude::v1::test]
    fn custom_legs_hold_on_the_underlying_they_were_picked_on() {
        let now = market();
        let atm = Legs::straddle(now.atm());
        assert_eq!(Settings::default().legs_for(&now), atm);
        let picked = Legs {
            call: now.listed[2],
            put: now.listed[1],
        };
        let s = Settings {
            legs: Some(picked),
            ..Settings::default()
        };
        assert_eq!(s.legs_for(&now), picked);
        // Another underlying's, or a strike no longer listed: at the money.
        let bank = Settings {
            legs_on: Underlying::new("BANKNIFTY").expect("index"),
            ..s
        };
        assert_eq!(bank.legs_for(&now), atm);
        let gone = Settings {
            legs: Some(Legs::straddle(Strike::rupees(1))),
            ..s
        };
        assert_eq!(gone.legs_for(&now), atm);
    }

    #[::core::prelude::v1::test]
    fn presses_change_the_settings_within_the_chain() {
        let now = market();
        let atm = now.atm();
        let top = *now.listed.last().expect("strikes");
        let s = Settings::default();
        let choose = |group, index| Action::Choose { group, index };
        let nudge = |dial, by| Action::Nudge { dial, by };
        assert_eq!(
            acted(s, &choose(Group::Tab, 3), &now).map(|s| s.tab),
            Some(Tab::Smile)
        );
        // Custom starts on the straddle at the money.
        let custom = acted(s, &choose(Group::Strategy, 1), &now).expect("custom");
        assert_eq!(custom.strategy, Strategy::Custom);
        assert_eq!(custom.legs, Some(Legs::straddle(atm)));
        let up = acted(custom, &nudge(Dial::CallStrike, 1), &now).expect("a strike up");
        assert_eq!(
            up.legs.map(|l| (l.call, l.put)),
            Some((step_along(&now.listed, atm, 1), atm))
        );
        assert_eq!(
            acted(s, &choose(Group::Side, 1), &now).map(|s| s.side),
            Some(Side::Buy)
        );
        // Out of range or unchanged: nothing.
        assert_eq!(acted(s, &nudge(Dial::Lots, -1), &now), None);
        assert_eq!(acted(s, &choose(Group::Tab, 9), &now), None);
        let last = Settings {
            legs: Some(Legs {
                call: top,
                put: atm,
            }),
            ..custom
        };
        assert_eq!(acted(last, &nudge(Dial::CallStrike, 1), &now), None);
        assert_eq!(
            acted(s, &nudge(Dial::Lots, 1), &now).map(|s| s.lots),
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
        let now = Now::from_feed(&feed);
        let view = StraddlePanel::work_out(&Session::default(), &now, s);
        for tab in Tab::ALL {
            let shown = screen(&view, Settings { tab, ..s }, &now);
            assert!(shown.legs.is_empty(), "no strikes to move at the money");
            match (tab, &shown.chart) {
                (Tab::Premium, Chart::Plot(p)) => {
                    assert!(p.slots >= LEAST_MINUTES);
                    // The premium has the axis; the future keeps its own scale.
                    assert_eq!(p.right.is_some(), !view.premium.is_empty());
                    assert!(!shown.lines.is_empty());
                }
                (Tab::Smile, Chart::Plot(p)) => {
                    assert!(p.lines[0].dots);
                    assert!(p.live.iter().all(|m| m.label == desk::ATM));
                }
                (_, Chart::Plot(_) | Chart::Unavailable { .. }) => {}
            }
            let count = match tab {
                Tab::Premium => 7,
                Tab::Basis => 6,
                Tab::Iv | Tab::Smile => 3,
            };
            assert_eq!(shown.figures.len(), count, "{tab:?}");
        }
        let custom = Settings {
            strategy: Strategy::Custom,
            ..s
        };
        assert_eq!(screen(&view, custom, &now).legs.len(), 2);
    }

    #[::core::prelude::v1::test]
    fn another_underlying_can_be_chosen_while_one_has_no_prices() {
        let bank = Underlying::new("BANKNIFTY").expect("index");
        for (known, heading) in [(true, desk::NO_LEG_PRICES), (false, desk::NO_CONTRACTS)] {
            let shown = without_prices(bank, known);
            let choices = shown.underlyings.expect("underlyings").choices;
            assert!(choices.iter().any(|c| c.chosen && c.label == "BANKNIFTY"));
            assert!(matches!(shown.chart, Chart::Unavailable { heading: h, .. } if h == heading));
        }
    }

    #[::core::prelude::v1::test]
    fn the_plots_fill_the_session_from_the_left() {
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
