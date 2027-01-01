//! The open interest widget: open interest by strike, its change since the
//! open, GEX with the gamma flip, gamma density and the OI tracker, over a
//! strip of the chain's figures (PCR, max pain, net GEX).
//!
//! Every figure is worked out by `flinttrade-core` in [`crate::oi_view`];
//! this only draws. There is one underlying, so the widget reads the same
//! on every link colour; its colour is kept for when there are more. When
//! the open interest's unit is not known, GEX, the flip and max pain say so
//! instead of guessing.
//!
//! In Practice with Upstox connected it reads the live prices the option
//! chain reads: the nearest expiry's strikes around the money, at the
//! `greeks` detail, which carries open interest and volume. It names those
//! strikes on the link bus as a chain does
//! ([`crate::instrument::LinkBus::chain_shows`]), with the same margin, so
//! the stream carries them in the chain's place in the order of priority.
//! The change counts from the first figure the desk saw today for each
//! contract, kept in memory only; the widget says when that was after the
//! open. The figures are worked out again at most once a second
//! ([`LIVE_EVERY`]). With no prices it shows its empty state; once the
//! market closes it keeps the last values. In the tests the figures come
//! from the test market. Its screen is NSH's ([`crate::screen_host`]): a
//! new working-out changes the figures in place, and the spot's mark is
//! drawn apart from the bars.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_core::options::chain::analytics::OiSignal;
use flinttrade_screens::tracking::{
    Action, Chart, Choice, Choices, Dial, Figure, Group, Key, Screen, Stepper, Swatch, Tone,
    open_interest::{
        OiBody, OpenInterest, Signal, SignalRow, Signals, Tracker as TrackerScreen, TrackerRow,
        TrackerSection,
    },
    plot::{Badge, BarSet, Ink, Mark, Series},
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary},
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
    chain_view,
    instrument::{Instrument, LinkBus},
    look::Appearance,
    market::Market,
    oi_book::STEP_SECONDS,
    oi_readings::Reading,
    oi_view::{self, DEFAULT_EACH_SIDE, Inputs, MAX_EACH_SIDE, MIN_EACH_SIDE, OiView},
    plot_screen::PlotSpec,
    screen_host::{self, Mount, ScreenPanel},
    underlying::{Strike, Underlying, offered},
};

/// The shortest time between two workings-out on the live prices: quotes
/// arrive many times a second, and the IVs, GEX and gamma flip need not
/// follow every one.
pub const LIVE_EVERY: Duration = Duration::from_secs(1);

/// Whether the live figures are due to be worked out again at `now`, last
/// worked out at `last`.
#[must_use]
pub fn live_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| now.saturating_duration_since(last) >= LIVE_EVERY)
}

/// The name the layout knows this panel by.
pub const NAME: &str = "OpenInterest";

/// The widget's views.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    /// Call and put open interest by strike.
    #[default]
    Oi,
    /// Their change since the open.
    Change,
    /// Gamma exposure by strike, with the flip.
    Gex,
    /// Gamma density.
    Density,
    /// Change by strike through the day.
    Tracker,
    /// What the changes mean.
    Signals,
}

impl Tab {
    /// Every view, in the widget's order.
    pub const ALL: [Self; 6] = [
        Self::Oi,
        Self::Change,
        Self::Gex,
        Self::Density,
        Self::Tracker,
        Self::Signals,
    ];

    /// The view's name on its button.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Oi => desk::OI_BY_STRIKE,
            Self::Change => desk::OI_CHANGE,
            Self::Gex => desk::GEX,
            Self::Density => desk::GAMMA_DENSITY,
            Self::Tracker => desk::OI_TRACKER,
            Self::Signals => desk::OI_SIGNALS,
        }
    }
}

/// What the widget saves besides its link colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// What the options are written on, while the widget is not linked.
    #[serde(default, skip_serializing_if = "Underlying::is_nifty")]
    pub underlying: Underlying,
    /// The view shown.
    #[serde(default)]
    pub tab: Tab,
    /// Strikes either side of the money.
    #[serde(default = "default_each_side")]
    pub each_side: usize,
}

const fn default_each_side() -> usize {
    DEFAULT_EACH_SIDE
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            underlying: Underlying::NIFTY,
            tab: Tab::default(),
            each_side: DEFAULT_EACH_SIDE,
        }
    }
}

impl Settings {
    /// The settings a widget saved, or the defaults; a strike count out of
    /// range is brought into it.
    #[must_use]
    pub fn saved(saved: Option<&Value>) -> Self {
        let mut s: Self = saved
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        s.each_side = s.each_side.clamp(MIN_EACH_SIDE, MAX_EACH_SIDE);
        s
    }
}

/// What an option widget on `link` shows the options of: what its colour
/// follows, or `own` while it is not linked or the colour follows a share
/// with none.
#[must_use]
pub fn shown_underlying(links: &LinkBus, link: LinkColour, own: Underlying) -> Underlying {
    links
        .links
        .follow(link, Instrument::future(own))
        .underlying()
        .unwrap_or(own)
}

/// The choices of underlying for a widget showing `shown`.
#[must_use]
pub fn underlying_choices(shown: Underlying) -> Choices {
    Choices {
        group: Group::Underlying,
        choices: offered(shown)
            .into_iter()
            .map(|on| Choice {
                label: on.as_str().to_owned(),
                chosen: on == shown,
            })
            .collect(),
    }
}

/// The open interest panel.
pub struct OpenInterestPanel {
    market: Entity<Market>,
    appearance: Entity<Appearance>,
    save: Entity<SaveRequest>,
    links: Entity<LinkBus>,
    link: LinkColour,
    settings: Settings,
    /// What the widget shows; none while the market has no prices.
    view: Option<OiView>,
    /// The open interest step the view was worked out on.
    step: u64,
    /// When the view was last worked out on the live prices.
    live_at: Option<Instant>,
    /// A working-out held back by [`LIVE_EVERY`], due when it ends, so the
    /// last change before a quiet spell (or the prices clearing) is shown.
    held: Option<Task<()>>,
    /// The strikes whose open interest the live prices are asked for.
    streamed: BTreeSet<Strike>,
    /// What the options shown are written on.
    underlying: Underlying,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl OpenInterestPanel {
    /// An open interest widget on `market`, restored from `saved`, or a new
    /// one on `default_link`.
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
        let feed = market.read(cx).feed.as_ref();
        let step = feed.map_or(0, |feed| feed.seconds / STEP_SECONDS);
        // The test market's open interest moves every few market seconds:
        // work the figures out again only then, not on every tick. The
        // live prices' at most every [`LIVE_EVERY`].
        let on_tick = cx.observe(&market, |this: &mut Self, market, cx| {
            let Some(feed) = market.read(cx).feed.as_ref() else {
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
                return;
            };
            let step = feed.seconds / STEP_SECONDS;
            if step != this.step {
                this.step = step;
                this.rebuild(cx);
            }
        });
        let on_look = cx.observe(&appearance, |_, _, cx| cx.notify());
        let on_links = cx.observe(&links, |this: &mut Self, _, cx| {
            if this.follow(cx) {
                this.rebuild(cx);
                cx.notify();
            }
        });
        // The live prices stop streaming this widget's strikes once it
        // closes.
        let id = cx.entity_id().as_u64();
        let bus = links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.chain_shows(id, None, cx));
        })
        .detach();
        let mut this = Self {
            market,
            appearance,
            save,
            links,
            link: super::saved_link(saved, default_link),
            settings,
            view: None,
            step,
            live_at: None,
            held: None,
            streamed: BTreeSet::new(),
            underlying: settings.underlying,
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_look, on_links],
        };
        this.follow(cx);
        this.rebuild(cx);
        this
    }

    /// Follows the link colour's underlying; `true` when it changed.
    fn follow(&mut self, cx: &App) -> bool {
        let shown = shown_underlying(self.links.read(cx), self.link, self.settings.underlying);
        let changed = shown != self.underlying;
        self.underlying = shown;
        changed
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let underlying = self.underlying;
        let market = self.market.read(cx);
        if let Some(feed) = market.feed.as_ref().filter(|_| underlying.is_nifty()) {
            self.view = Some(oi_view::build(
                &Inputs::from_feed(feed),
                self.settings.each_side,
            ));
            cx.notify();
            return;
        }
        let live = &market.live;
        let view = Inputs::from_live(
            live,
            underlying,
            self.settings.each_side,
            crate::top_bar::now(),
        )
        .map(|inputs| oi_view::build(&inputs, self.settings.each_side));
        // The strikes to stream with their open interest, as a chain
        // showing as many would ask for.
        let chain = live.book().and_then(|book| book.chain(underlying));
        let streamed = match (chain, live.atm_strike(underlying)) {
            (Some(chain), Some(centre)) => chain_view::streamed_strikes(
                &chain.strikes(),
                centre,
                self.settings.each_side,
                &self.streamed,
            ),
            _ => BTreeSet::new(),
        };
        self.live_at = Some(Instant::now());
        self.streamed = streamed;
        let wanted = chain_view::wanted(underlying, None, &self.streamed);
        let id = cx.entity_id().as_u64();
        self.links
            .update(cx, |l, cx| l.chain_shows(id, Some(wanted), cx));
        if view != self.view {
            self.view = view;
            cx.notify();
        }
    }

    fn change(&mut self, settings: Settings, cx: &mut Context<'_, Self>) {
        if settings == self.settings {
            return;
        }
        let rebuild = settings.each_side != self.settings.each_side;
        self.settings = settings;
        if rebuild {
            self.rebuild(cx);
        }
        self.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for OpenInterestPanel {}
impl Focusable for OpenInterestPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for OpenInterestPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(json!(self.settings), self.link));
        state
    }
}
impl Panel for OpenInterestPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_OPEN_INTEREST, self.link, &self.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_OPEN_INTEREST.into())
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

/// Slot positions of the strikes shown, for marks between them.
fn slot_of(strikes: &[f64], value: f64) -> Option<f64> {
    let (first, last) = (*strikes.first()?, *strikes.last()?);
    if strikes.len() < 2 || value < first || value > last {
        return (strikes.len() == 1 && (value - first).abs() < 1e-9).then_some(0.0);
    }
    let i = strikes.windows(2).position(|w| value <= w[1])?;
    let (a, b) = (strikes[i], strikes[i + 1]);
    #[allow(clippy::cast_precision_loss)]
    Some(i as f64 + (value - a) / (b - a))
}

fn strike_labels(strikes: &[f64]) -> Vec<(f64, String)> {
    #[allow(clippy::cast_precision_loss)]
    strikes
        .iter()
        .enumerate()
        .map(|(i, s)| (i as f64, oi_view::strike_text(*s)))
        .collect()
}

/// An axis figure in lakh or crore, with fewer places the larger it is:
/// `1.5 Cr`, `80 L`, `-2,500 Cr`.
#[must_use]
pub fn axis_amount(value: f64) -> String {
    let d = decimal(value);
    let size = d.abs();
    let scaled = if size >= Decimal::from(10_000_000_i64) {
        size / Decimal::from(10_000_000_i64)
    } else if size >= Decimal::from(100_000_i64) {
        size / Decimal::from(100_000_i64)
    } else {
        size
    };
    let places = if scaled >= Decimal::from(100) || size < Decimal::from(100_000_i64) {
        0
    } else if scaled >= Decimal::from(10) {
        1
    } else {
        2
    };
    en_in::lakh_crore(d.round_dp(places + 7), places)
}

fn rupees_axis(value: f64) -> String {
    let text = axis_amount(value.abs());
    if value < 0.0 {
        format!("-₹{text}")
    } else {
        format!("₹{text}")
    }
}

/// Tags over the most put and the most call open interest shown: where
/// writers are heaviest below and above, read as support and resistance.
fn heaviest(v: &OiView) -> Vec<Badge> {
    let most = |of: &dyn Fn(&oi_view::Bars) -> f64| {
        v.bars
            .iter()
            .enumerate()
            .map(|(slot, b)| (slot, of(b)))
            .filter(|(_, oi)| *oi > 0.0)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(slot, _)| slot)
    };
    let badge = |slot, set, ink, text: &str, name: &str| Badge {
        slot,
        set,
        ink,
        text: text.to_owned(),
        name: name.to_owned(),
    };
    let put =
        most(&|b| b.put).map(|slot| badge(slot, 0, Ink::Up, desk::SUPPORT_TAG, desk::SUPPORT_NAME));
    let call = most(&|b| b.call).map(|slot| {
        badge(
            slot,
            1,
            Ink::Down,
            desk::RESISTANCE_TAG,
            desk::RESISTANCE_NAME,
        )
    });
    put.into_iter().chain(call).collect()
}

/// The plot of `v` on `tab` (not the tracker), or why there is none.
#[must_use]
pub fn chart(v: &OiView, tab: Tab) -> Chart {
    let strikes: Vec<f64> = v.bars.iter().map(|b| b.strike).collect();
    let n = strikes.len();
    let spot = slot_of(&strikes, v.forward).map(|at| Mark {
        at,
        ink: Ink::Ink,
        label: format!("{} {}", desk::SPOT, en_in::number(decimal(v.forward), 2)),
        tag: true,
        ..Mark::default()
    });
    let pain = v
        .max_pain
        .and_then(|p| slot_of(&strikes, p))
        .map(|at| Mark {
            at,
            ink: Ink::Accent,
            // Named among the figures over the plot.
            label: String::new(),
            ..Mark::default()
        });
    let unavailable = |detail: Option<&str>| Chart::Unavailable {
        heading: desk::NOT_AVAILABLE.to_owned(),
        detail: detail.map(str::to_owned),
    };
    let left = |v: f64| axis_amount(v);
    let spec = match tab {
        Tab::Oi | Tab::Change => {
            let change = tab == Tab::Change;
            let pick = |b: &oi_view::Bars, call: bool| match (change, call) {
                (false, true) => Some(b.call),
                (false, false) => Some(b.put),
                (true, true) => b.call_change,
                (true, false) => b.put_change,
            };
            let set = |call: bool, ink: Ink| BarSet {
                values: v.bars.iter().map(|b| pick(b, call)).collect(),
                ink,
                below: ink,
                faint_below: true,
            };
            PlotSpec::bars(n, vec![set(false, Ink::Up), set(true, Ink::Down)], &left)
                .upright(pain.into_iter().collect())
                .badges(if change { Vec::new() } else { heaviest(v) })
        }
        Tab::Gex => {
            let Some(gex) = &v.gex else {
                return unavailable(Some(desk::OI_UNIT_UNKNOWN));
            };
            let flip = gex.flip.and_then(|f| slot_of(&strikes, f)).map(|at| Mark {
                at,
                ink: Ink::Warn,
                label: format!("{} {}", desk::GAMMA_FLIP, gex.flip_text),
                ..Mark::default()
            });
            let set = BarSet {
                values: gex.net.iter().map(|(_, net)| Some(*net)).collect(),
                ink: Ink::Up,
                below: Ink::Down,
                faint_below: false,
            };
            return Chart::Plot(Box::new(
                PlotSpec::bars(n, vec![set], &rupees_axis)
                    .upright(flip.into_iter().collect())
                    .live(spot.into_iter().collect())
                    .x_labels(strike_labels(&strikes))
                    .finish(),
            ));
        }
        Tab::Density => {
            let Some(density) = &v.density else {
                return unavailable(None);
            };
            let line = Series {
                values: density.values.iter().map(|(_, g)| Some(*g)).collect(),
                ink: Ink::Accent,
                ..Series::default()
            };
            PlotSpec::lines(n, vec![line], &left)
        }
        Tab::Tracker | Tab::Signals => return unavailable(None),
    };
    Chart::Plot(Box::new(
        spec.live(spot.into_iter().collect())
            .x_labels(strike_labels(&strikes))
            .finish(),
    ))
}

/// The tracker of `v`: strikes across, times down, calls then puts.
#[must_use]
pub fn tracker(v: &OiView) -> TrackerScreen {
    let t = &v.tracker;
    let tone = |c: Option<i64>| match c.map(i64::signum) {
        Some(1) => Tone::Up,
        Some(-1) => Tone::Down,
        _ => Tone::Plain,
    };
    let section = |heading: &str, calls: bool| TrackerSection {
        heading: heading.to_owned(),
        rows: t
            .rows
            .iter()
            .map(|r| TrackerRow {
                time: r.time.clone(),
                cells: if calls { &r.calls } else { &r.puts }
                    .iter()
                    .map(|c| (oi_view::change_or_dash(*c), tone(*c)))
                    .collect(),
            })
            .collect(),
    };
    TrackerScreen {
        strikes: t.strikes.iter().map(|s| oi_view::strike_text(*s)).collect(),
        sections: vec![section(desk::CALLS, true), section(desk::PUTS, false)],
        note: if v.live {
            desk::OI_TRACKER_LIVE_DETAIL
        } else {
            desk::TRACKER_DETAIL
        }
        .to_owned(),
    }
}

/// What each strike's changes mean.
#[must_use]
pub fn signals(v: &OiView) -> Signals {
    let side = |r: Option<&Reading>| {
        r.map_or_else(
            || Signal {
                words: desk::NO_VALUE.to_owned(),
                ..Signal::default()
            },
            |r| Signal {
                words: r.words.to_owned(),
                tone: reading_tone(r),
                figures: r.figures.clone(),
                mark: r.unusual.then(|| desk::OI_UNUSUAL.to_owned()),
            },
        )
    };
    Signals {
        headings: [desk::CALLS, glossary::STRIKE, desk::PUTS].map(str::to_owned),
        rows: v
            .readings
            .rows
            .iter()
            .map(|r| SignalRow {
                strike: oi_view::strike_text(r.strike),
                nearest: (r.strike - v.atm).abs() < 1e-6,
                call: side(r.call.as_ref()),
                put: side(r.put.as_ref()),
            })
            .collect(),
    }
}

/// The colour of a reading: which way the contract's own price went with it.
const fn reading_tone(r: &Reading) -> Tone {
    match r.signal {
        OiSignal::LongBuildup | OiSignal::ShortCovering => Tone::Up,
        OiSignal::ShortBuildup | OiSignal::LongUnwinding => Tone::Down,
        _ => Tone::Muted,
    }
}

/// The views' buttons.
fn tabs(settings: Settings) -> Choices {
    Choices {
        group: Group::Tab,
        choices: Tab::ALL
            .iter()
            .map(|&t| Choice {
                label: t.name().to_owned(),
                chosen: t == settings.tab,
            })
            .collect(),
    }
}

/// How many strikes are shown either side of the money.
fn strikes(settings: Settings) -> Stepper {
    Stepper {
        dial: Dial::Strikes,
        label: String::new(),
        value: format!(
            "{} {}",
            en_in::number(Decimal::from(settings.each_side), 0),
            desk::STRIKES_EACH_SIDE
        ),
        down: settings.each_side > MIN_EACH_SIDE,
        up: settings.each_side < MAX_EACH_SIDE,
        names: Some((
            desk::FEWER_STRIKES.to_owned(),
            desk::MORE_STRIKES.to_owned(),
        )),
    }
}

/// The screen while the prices have no options of `underlying`, so another
/// can be chosen.
#[must_use]
pub fn no_contracts(underlying: Underlying, settings: Settings) -> OpenInterest {
    OpenInterest {
        underlyings: Some(underlying_choices(underlying)),
        tabs: tabs(settings),
        strikes: strikes(settings),
        figures: Vec::new(),
        key: Vec::new(),
        body: OiBody::Chart(Chart::Unavailable {
            heading: desk::NO_CONTRACTS.to_owned(),
            detail: Some(desk::NO_CONTRACTS_DETAIL.to_owned()),
        }),
        notes: Vec::new(),
    }
}

/// The open interest widget's screen: `v` with `settings`.
#[must_use]
pub fn screen(v: &OiView, settings: Settings) -> OpenInterest {
    let not_known = |text: &str| {
        if v.unit_known {
            text.to_owned()
        } else {
            desk::NOT_AVAILABLE.to_owned()
        }
    };
    let gex = v.gex.as_ref();
    let known =
        |text: Option<&String>| text.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), Clone::clone);
    // Each view has the figures it is read with.
    let figures = match settings.tab {
        Tab::Oi => vec![
            Figure::new(desk::PUT_OI, v.put_oi.clone()).toned(Tone::Up),
            Figure::new(desk::CALL_OI, v.call_oi.clone()).toned(Tone::Down),
            Figure::new(desk::PCR, v.pcr.clone()),
            Figure::new(desk::PCR_VOLUME, v.pcr_volume.clone()),
            Figure::new(desk::MAX_PAIN, not_known(&v.max_pain_text)),
        ],
        Tab::Change | Tab::Tracker => vec![
            Figure::new(desk::PUT_OI_CHANGE, v.put_change.clone()),
            Figure::new(desk::CALL_OI_CHANGE, v.call_change.clone()),
            Figure::new(desk::PCR, v.pcr.clone()),
        ],
        Tab::Signals => {
            let future = v.readings.future.as_ref();
            let words = future.map(|f| format!("{} ({})", f.words, f.figures));
            vec![
                Figure::new(desk::OI_SIGNAL_FUTURE, known(words.as_ref()))
                    .toned(future.map_or(Tone::Plain, reading_tone)),
                Figure::new(desk::PCR_TODAY, known(v.readings.pcr.as_ref())),
            ]
        }
        Tab::Gex => vec![
            Figure::new(desk::NET_GEX, known(gex.map(|g| &g.total))),
            Figure::new(desk::GAMMA_FLIP, known(gex.map(|g| &g.flip_text))).toned(
                if gex.and_then(|g| g.flip).is_some() {
                    Tone::Warn
                } else {
                    Tone::Plain
                },
            ),
        ],
        Tab::Density => v.density.as_ref().map_or_else(Vec::new, |density| {
            vec![
                Figure::new(desk::PEAK_GAMMA, density.peak.clone()),
                Figure::new(desk::EXPECTED_MOVE, density.band.clone()),
            ]
        }),
    };
    let key = match settings.tab {
        Tab::Oi | Tab::Change => vec![
            Key {
                label: desk::PUT_OI.to_owned(),
                ink: Ink::Up,
                swatch: Swatch::Square,
            },
            Key {
                label: desk::CALL_OI.to_owned(),
                ink: Ink::Down,
                swatch: Swatch::Square,
            },
        ],
        _ => Vec::new(),
    };
    OpenInterest {
        underlyings: None,
        tabs: tabs(settings),
        strikes: strikes(settings),
        figures,
        key,
        body: match settings.tab {
            Tab::Tracker => OiBody::Tracker(tracker(v)),
            Tab::Signals => OiBody::Signals(signals(v)),
            tab => OiBody::Chart(chart(v, tab)),
        },
        notes: notes(v, settings.tab),
    }
}

/// The notes at the widget's foot on `tab`: from when the change counts,
/// when that is after the open; what the view shows or why figures are
/// missing; and, on the live prices, where the figures come from.
#[must_use]
pub fn notes(view: &OiView, tab: Tab) -> Vec<String> {
    let mut notes: Vec<String> = view.counted_from.iter().cloned().collect();
    if tab == Tab::Gex && view.gex.is_some() {
        notes.push(desk::GEX_DETAIL.to_owned());
    } else if tab == Tab::Signals {
        notes.push(desk::OI_SIGNALS_DETAIL.to_owned());
    } else if !view.unit_known {
        notes.push(desk::OI_UNIT_UNKNOWN.to_owned());
    }
    if view.live {
        notes.push(desk::OI_LIVE_DETAIL.to_owned());
    }
    notes
}

fn decimal(value: f64) -> Decimal {
    flinttrade_desk_core::candles::decimal(value)
}

impl ScreenPanel for OpenInterestPanel {
    fn screen(&self, cx: &App) -> Screen {
        match self.view.as_ref() {
            Some(v) => {
                let mut shown = screen(v, self.settings);
                shown.underlyings = Some(underlying_choices(self.underlying));
                Screen::OpenInterest(Box::new(shown))
            }
            None if self.underlying.is_nifty() || !self.market.read(cx).has_prices() => {
                super::payoff::no_market_data()
            }
            None => Screen::OpenInterest(Box::new(no_contracts(self.underlying, self.settings))),
        }
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let s = self.settings;
        match action {
            Action::Choose {
                group: Group::Tab,
                index,
            } => {
                if let Some(&tab) = Tab::ALL.get(index) {
                    self.change(Settings { tab, ..s }, cx);
                }
            }
            Action::Choose {
                group: Group::Underlying,
                index,
            } => {
                let Some(&underlying) = offered(self.underlying).get(index) else {
                    return;
                };
                let link = self.link;
                self.links
                    .update(cx, |l, cx| l.set(link, Instrument::future(underlying), cx));
                self.change(Settings { underlying, ..s }, cx);
                if self.follow(cx) {
                    self.rebuild(cx);
                    cx.notify();
                }
            }
            Action::Nudge {
                dial: Dial::Strikes,
                by,
            } => {
                let each_side = if by < 0 {
                    s.each_side.saturating_sub(1).max(MIN_EACH_SIDE)
                } else {
                    (s.each_side + 1).min(MAX_EACH_SIDE)
                };
                self.change(Settings { each_side, ..s }, cx);
            }
            _ => {}
        }
    }
}

impl Render for OpenInterestPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.appearance.clone();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &appearance,
            desk::WIDGET_OPEN_INTEREST,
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
    fn settings_come_back_as_saved_and_in_range() {
        assert_eq!(Settings::saved(None), Settings::default());
        assert_eq!(Settings::default().each_side, DEFAULT_EACH_SIDE);
        let saved = json!({ "tab": "gex", "each_side": 12, "link": "blue" });
        assert_eq!(
            Settings::saved(Some(&saved)),
            Settings {
                underlying: Underlying::NIFTY,
                tab: Tab::Gex,
                each_side: 12
            }
        );
        let bank = Underlying::new("BANKNIFTY").expect("index");
        let saved = json!({ "tab": "oi", "each_side": 10, "underlying": "BANKNIFTY" });
        assert_eq!(Settings::saved(Some(&saved)).underlying, bank);
        // Out of range is brought in; an unknown view starts on the first.
        assert_eq!(
            Settings::saved(Some(&json!({ "each_side": 500 }))).each_side,
            MAX_EACH_SIDE
        );
        assert_eq!(
            Settings::saved(Some(&json!({ "each_side": 0 }))).each_side,
            MIN_EACH_SIDE
        );
        assert_eq!(
            Settings::saved(Some(&json!({ "tab": "radar" }))),
            Settings::default()
        );
        // Saved with the link colour beside it.
        assert_eq!(
            super::super::with_link(json!(Settings::default()), LinkColour::Green),
            json!({ "tab": "oi", "each_side": DEFAULT_EACH_SIDE, "link": "green" })
        );
    }

    #[::core::prelude::v1::test]
    fn the_underlying_follows_the_link_colour_or_is_the_widgets_own() {
        let bank = Underlying::new("BANKNIFTY").expect("index");
        let mut links = LinkBus::default();
        let shown = |links: &LinkBus, link| shown_underlying(links, link, bank);
        assert_eq!(shown(&links, LinkColour::Unlinked), bank);
        // A share on the colour: its own options.
        let amber = Instrument::test_share(0);
        links.links.set(LinkColour::Blue, amber);
        assert_eq!(Some(shown(&links, LinkColour::Blue)), amber.underlying());
        assert_eq!(shown(&links, LinkColour::Unlinked), bank);
        // The choices: a share's own first, then the indices.
        let offered = underlying_choices(amber.underlying().expect("NSE share"));
        assert_eq!(offered.choices.len(), 8);
        assert!(offered.choices[0].chosen);
        assert_eq!(offered.choices[1].label, "NIFTY");
        // Without contracts the choices stay, so another can be picked.
        let empty = no_contracts(bank, Settings::default());
        assert!(empty.underlyings.is_some());
        assert!(matches!(
            empty.body,
            OiBody::Chart(Chart::Unavailable { .. })
        ));
    }

    #[::core::prelude::v1::test]
    fn live_figures_are_worked_out_at_most_once_a_second() {
        let start = Instant::now();
        assert!(live_due(None, start));
        assert!(!live_due(Some(start), start));
        assert!(!live_due(Some(start), start + Duration::from_millis(999)));
        assert!(live_due(Some(start), start + LIVE_EVERY));
    }

    fn view(live: bool, counted_from: Option<&str>, unit_known: bool) -> OiView {
        OiView {
            forward: 26_000.0,
            atm: 26_000.0,
            unit_known,
            bars: Vec::new(),
            call_oi: String::new(),
            put_oi: String::new(),
            call_change: desk::NO_VALUE.to_owned(),
            put_change: desk::NO_VALUE.to_owned(),
            counted_from: counted_from.map(str::to_owned),
            live,
            pcr: String::new(),
            pcr_volume: String::new(),
            most_call: String::new(),
            most_put: String::new(),
            max_pain: None,
            max_pain_text: desk::NOT_AVAILABLE.to_owned(),
            gex: None,
            density: None,
            tracker: oi_view::Tracker {
                strikes: Vec::new(),
                rows: Vec::new(),
            },
            readings: crate::oi_readings::Readings::default(),
        }
    }

    #[::core::prelude::v1::test]
    fn the_notes_say_where_the_change_counts_from() {
        // The test market: nothing to add.
        assert!(notes(&view(false, None, true), Tab::Oi).is_empty());
        // Live: where the figures come from, and from when the change
        // counts when that is after the open, first.
        let from = desk::oi_counted_from("11:00", true);
        assert_eq!(
            notes(&view(true, Some(&from), true), Tab::Change),
            vec![from.clone(), desk::OI_LIVE_DETAIL.to_owned()]
        );
        assert_eq!(
            notes(&view(true, None, true), Tab::Oi),
            vec![desk::OI_LIVE_DETAIL.to_owned()]
        );
        // An unknown unit still says what it holds back.
        assert_eq!(
            notes(&view(false, None, false), Tab::Oi),
            vec![desk::OI_UNIT_UNKNOWN.to_owned()]
        );
    }

    #[::core::prelude::v1::test]
    fn each_view_has_its_screen_and_the_spot_moves_apart() {
        let mut feed = crate::feed::Feed::test_market(
            5,
            time::Date::from_calendar_date(2026, time::Month::December, 14).expect("date"),
        );
        for _ in 0..4_501 {
            feed.step();
        }
        feed.reprice();
        let v = oi_view::build(&Inputs::from_feed(&feed), DEFAULT_EACH_SIDE);
        for tab in Tab::ALL {
            let shown = screen(
                &v,
                Settings {
                    tab,
                    ..Settings::default()
                },
            );
            assert_eq!(
                shown.tabs.choices.iter().position(|c| c.chosen),
                Tab::ALL.iter().position(|t| *t == tab)
            );
            match (tab, &shown.body) {
                (Tab::Tracker, OiBody::Tracker(t)) => {
                    assert_eq!(t.sections.len(), 2);
                    assert_eq!(t.strikes.len(), v.tracker.strikes.len());
                }
                (Tab::Signals, OiBody::Signals(s)) => {
                    assert_eq!(s.rows.len(), v.bars.len());
                    assert_eq!(s.rows.iter().filter(|r| r.nearest).count(), 1);
                    // The day's first figures and yesterday's prices are
                    // both there, so every option has a reading.
                    assert!(s.rows.iter().all(|r| !r.call.figures.is_empty()));
                    assert_eq!(shown.figures.len(), 2);
                    assert_ne!(shown.figures[1].value, desk::NOT_AVAILABLE);
                }
                (Tab::Oi | Tab::Change, OiBody::Chart(Chart::Plot(p))) => {
                    assert_eq!(p.bars.len(), 2);
                    assert_eq!(p.slots, v.bars.len());
                    assert_eq!(shown.key.len(), 2);
                    assert!(p.live.iter().all(|m| m.label.starts_with(desk::SPOT)));
                }
                (Tab::Gex | Tab::Density, OiBody::Chart(_)) => assert!(shown.key.is_empty()),
                (tab, body) => panic!("{tab:?}: {body:?}"),
            }
        }
        // An unknown unit says so on GEX instead of guessing.
        let unknown = OiView {
            gex: None,
            ..v.clone()
        };
        assert_eq!(
            chart(&unknown, Tab::Gex),
            Chart::Unavailable {
                heading: desk::NOT_AVAILABLE.to_owned(),
                detail: Some(desk::OI_UNIT_UNKNOWN.to_owned()),
            }
        );
        let s = screen(&v, Settings::default()).strikes;
        assert_eq!((s.down, s.up), (true, true));
    }

    #[::core::prelude::v1::test]
    fn views_have_their_words() {
        let names: Vec<&str> = Tab::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(
            names,
            vec![
                "OI by strike",
                "OI change",
                "GEX",
                "Gamma density",
                "OI tracker",
                "Signals"
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn axis_figures_are_short() {
        assert_eq!(axis_amount(0.0), "0");
        assert_eq!(axis_amount(2_500.0), "2,500");
        assert_eq!(axis_amount(8_000_000.0), "80.0 L");
        assert_eq!(axis_amount(250_000.0), "2.50 L");
        assert_eq!(axis_amount(15_000_000.0), "1.50 Cr");
        assert_eq!(axis_amount(-50_000_000_000.0), "-5,000 Cr");
        assert_eq!(rupees_axis(-50_000_000_000.0), "-₹5,000 Cr");
        assert_eq!(rupees_axis(0.0), "₹0");
    }

    #[::core::prelude::v1::test]
    fn marks_sit_between_strikes() {
        let strikes = [23_900.0, 23_950.0, 24_000.0, 24_050.0];
        assert_eq!(slot_of(&strikes, 23_900.0), Some(0.0));
        assert_eq!(slot_of(&strikes, 23_975.0), Some(1.5));
        assert_eq!(slot_of(&strikes, 24_050.0), Some(3.0));
        // Off the strikes shown: no mark.
        assert_eq!(slot_of(&strikes, 23_800.0), None);
        assert_eq!(slot_of(&strikes, 24_100.0), None);
        assert_eq!(slot_of(&[], 24_000.0), None);
        assert_eq!(slot_of(&[24_000.0], 24_000.0), Some(0.0));
    }
}
