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
//! from the test market.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_ui::{
    colour::hsla,
    plot::{Bars as PlotBars, Body, Line, Mark, Plot},
    widgets::numbers_family,
};
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    menu::PopupMenu,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::SaveRequest;
use crate::{
    chain_view,
    instrument::LinkBus,
    look::Appearance,
    market::Market,
    oi_book::STEP_SECONDS,
    oi_view::{self, DEFAULT_EACH_SIDE, Inputs, MAX_EACH_SIDE, MIN_EACH_SIDE, OiView},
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
}

impl Tab {
    /// Every view, in the widget's order.
    pub const ALL: [Self; 5] = [
        Self::Oi,
        Self::Change,
        Self::Gex,
        Self::Density,
        Self::Tracker,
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
        }
    }
}

/// What the widget saves besides its link colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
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
    streamed: BTreeSet<u32>,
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
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_look],
        };
        this.rebuild(cx);
        this
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let market = self.market.read(cx);
        if let Some(feed) = market.feed.as_ref() {
            self.view = Some(oi_view::build(
                &Inputs::from_feed(feed),
                self.settings.each_side,
            ));
            cx.notify();
            return;
        }
        let live = &market.live;
        let view = Inputs::from_live(live, self.settings.each_side, crate::top_bar::now())
            .map(|inputs| oi_view::build(&inputs, self.settings.each_side));
        // The strikes to stream with their open interest, as a chain
        // showing as many would ask for.
        let streamed = match (live.book(), live.atm_strike()) {
            (Some(book), Some(centre)) => chain_view::streamed_strikes(
                &book.strikes(),
                centre,
                self.settings.each_side,
                &self.streamed,
            ),
            _ => BTreeSet::new(),
        };
        self.live_at = Some(Instant::now());
        if streamed != self.streamed {
            self.streamed = streamed;
            let options =
                (!self.streamed.is_empty()).then(|| chain_view::options_at(&self.streamed));
            let id = cx.entity_id().as_u64();
            self.links
                .update(cx, |l, cx| l.chain_shows(id, options, cx));
        }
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
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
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
                p.link = link;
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

fn figure(label: &str, value: String, ink: Option<Hsla>, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .gap_0p5()
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_sm()
                .font_family(numbers_family(cx))
                .when_some(ink, |d, ink| d.text_color(ink))
                .child(value),
        )
}

impl OpenInterestPanel {
    fn plot(&self, v: &OiView, cx: &App) -> AnyElement {
        let look = *self.appearance.read(cx);
        let colours = look.chart_colours();
        let palette = look.palette();
        let (calls, puts) = (colours.down, colours.up);
        let strikes: Vec<f64> = v.bars.iter().map(|b| b.strike).collect();
        let n = strikes.len();
        let mut marks = vec![];
        if let Some(at) = slot_of(&strikes, v.forward) {
            marks.push(Mark {
                at,
                colour: colours.ink,
                label: format!("{} {}", desk::SPOT, en_in::number(decimal(v.forward), 2)),
                right: false,
            });
        }
        let with_pain = |mut marks: Vec<Mark>| {
            if let Some(at) = v.max_pain.and_then(|p| slot_of(&strikes, p)) {
                marks.push(Mark {
                    at,
                    colour: hsla(palette.accent),
                    label: format!("{} {}", desk::MAX_PAIN, v.max_pain_text),
                    right: false,
                });
            }
            marks
        };
        let left: Rc<dyn Fn(f64) -> String> = Rc::new(axis_amount);
        let scale = look.text_scale();
        let plot = match self.settings.tab {
            Tab::Oi | Tab::Change => {
                let change = self.settings.tab == Tab::Change;
                let pick = |b: &oi_view::Bars, call: bool| match (change, call) {
                    (false, true) => Some(b.call),
                    (false, false) => Some(b.put),
                    (true, true) => b.call_change,
                    (true, false) => b.put_change,
                };
                let body = Body::Bars(vec![
                    PlotBars {
                        values: v.bars.iter().map(|b| pick(b, false)).collect(),
                        colour: puts,
                        below: puts.opacity(0.55),
                    },
                    PlotBars {
                        values: v.bars.iter().map(|b| pick(b, true)).collect(),
                        colour: calls,
                        below: calls.opacity(0.55),
                    },
                ]);
                Plot::new("oi-plot", body, n, left, colours).upright(with_pain(marks))
            }
            Tab::Gex => {
                let Some(gex) = &v.gex else {
                    return self.unavailable(desk::OI_UNIT_UNKNOWN, cx);
                };
                if let Some(at) = gex.flip.and_then(|f| slot_of(&strikes, f)) {
                    marks.push(Mark {
                        at,
                        colour: hsla(palette.ink_warn),
                        label: format!("{} {}", desk::GAMMA_FLIP, gex.flip_text),
                        right: false,
                    });
                }
                let body = Body::Bars(vec![PlotBars {
                    values: gex.net.iter().map(|(_, net)| Some(*net)).collect(),
                    colour: colours.up,
                    below: colours.down,
                }]);
                Plot::new("oi-gex", body, n, Rc::new(rupees_axis), colours).upright(marks)
            }
            Tab::Density => {
                let Some(density) = &v.density else {
                    return self.unavailable(desk::NOT_AVAILABLE, cx);
                };
                let line = Line::new(
                    density.values.iter().map(|(_, g)| Some(*g)).collect(),
                    hsla(palette.accent),
                );
                Plot::new("oi-density", Body::Lines(vec![line]), n, left, colours).upright(marks)
            }
            Tab::Tracker => return self.tracker(v, cx),
        };
        plot.x_labels(strike_labels(&strikes))
            .text_scale(scale)
            .into_any_element()
    }

    fn unavailable(&self, why: &'static str, cx: &App) -> AnyElement {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_1()
            .p_4()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(desk::NOT_AVAILABLE),
            )
            .when(why != desk::NOT_AVAILABLE, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(why),
                )
            })
            .into_any_element()
    }

    fn tracker(&self, v: &OiView, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let look = *self.appearance.read(cx);
        let colours = look.chart_colours();
        let t = &v.tracker;
        let numbers = numbers_family(cx);
        let cell = |text: String, ink: Option<Hsla>| {
            div()
                .flex_1()
                .min_w(px(56.))
                .text_right()
                .when_some(ink, |d, ink| d.text_color(ink))
                .child(text)
        };
        let ink = |v: Option<i64>| match v.map(i64::signum) {
            Some(1) => Some(colours.up),
            Some(-1) => Some(colours.down),
            _ => None,
        };
        let header = h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().w(px(48.)).child(desk::NOW.to_owned()).invisible())
            .children(
                t.strikes
                    .iter()
                    .map(|s| cell(oi_view::strike_text(*s), None)),
            );
        let side = |label: &'static str, calls: bool| {
            v_flex()
                .child(
                    div()
                        .px_2()
                        .pt_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(label),
                )
                .children(t.rows.iter().map(|r| {
                    let values = if calls { &r.calls } else { &r.puts };
                    h_flex()
                        .gap_2()
                        .px_2()
                        .text_xs()
                        .font_family(numbers.clone())
                        .child(div().w(px(48.)).child(r.time.clone()))
                        .children(
                            values
                                .iter()
                                .map(|v| cell(oi_view::change_or_dash(*v), ink(*v))),
                        )
                }))
        };
        v_flex()
            .id("oi-tracker")
            .size_full()
            .overflow_y_scroll()
            .child(header)
            .child(side(desk::CALLS, true))
            .child(side(desk::PUTS, false))
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(if v.live {
                        desk::OI_TRACKER_LIVE_DETAIL
                    } else {
                        desk::TRACKER_DETAIL
                    }),
            )
            .into_any_element()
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
    } else if !view.unit_known {
        notes.push(desk::OI_UNIT_UNKNOWN.to_owned());
    }
    if view.live {
        notes.push(desk::OI_LIVE_DETAIL.to_owned());
    }
    notes
}

fn decimal(value: f64) -> Decimal {
    flinttrade_ui::chart::decimal(value)
}

impl Render for OpenInterestPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.view.is_none() {
            return super::empty_state(desk::NO_MARKET_DATA, desk::NO_MARKET_DATA_DETAIL, cx)
                .into_any_element();
        }
        let look = *self.appearance.read(cx);
        let colours = look.chart_colours();
        let palette = look.palette();
        let settings = self.settings;
        let tabs = h_flex().gap_1().children(Tab::ALL.iter().map(|&tab| {
            let chosen = tab == settings.tab;
            Button::new(("oi-tab", tab as usize))
                .xsmall()
                .when(chosen, |b| b.primary())
                .when(!chosen, |b| b.ghost())
                .selected(chosen)
                .label(tab.name())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.change(Settings { tab, ..settings }, cx);
                }))
        }));
        let strikes = h_flex()
            .gap_1()
            .items_center()
            .child(
                Button::new("oi-fewer")
                    .xsmall()
                    .ghost()
                    .label("−")
                    .tooltip(desk::FEWER_STRIKES)
                    .disabled(settings.each_side <= MIN_EACH_SIDE)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let each_side = settings.each_side.saturating_sub(1).max(MIN_EACH_SIDE);
                        this.change(
                            Settings {
                                each_side,
                                ..settings
                            },
                            cx,
                        );
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(numbers_family(cx))
                    .child(format!(
                        "{} {}",
                        en_in::number(Decimal::from(settings.each_side), 0),
                        desk::STRIKES_EACH_SIDE
                    )),
            )
            .child(
                Button::new("oi-more")
                    .xsmall()
                    .ghost()
                    .label("+")
                    .tooltip(desk::MORE_STRIKES)
                    .disabled(settings.each_side >= MAX_EACH_SIDE)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let each_side = (settings.each_side + 1).min(MAX_EACH_SIDE);
                        this.change(
                            Settings {
                                each_side,
                                ..settings
                            },
                            cx,
                        );
                    })),
            );
        let Some(v) = self.view.as_ref() else {
            return div().into_any_element();
        };
        let not_known = |text: &str| {
            if v.unit_known {
                text.to_owned()
            } else {
                desk::NOT_AVAILABLE.to_owned()
            }
        };
        let gex = v.gex.as_ref();
        let figures = h_flex()
            .flex_wrap()
            .gap_x_4()
            .gap_y_1()
            .px_2()
            .py_1()
            .child(figure(desk::PCR, v.pcr.clone(), None, cx))
            .child(figure(desk::PCR_VOLUME, v.pcr_volume.clone(), None, cx))
            .child(figure(
                desk::MAX_PAIN,
                not_known(&v.max_pain_text),
                None,
                cx,
            ))
            .child(figure(
                desk::CALL_OI,
                v.call_oi.clone(),
                Some(colours.down),
                cx,
            ))
            .child(figure(desk::PUT_OI, v.put_oi.clone(), Some(colours.up), cx))
            .child(figure(
                desk::CALL_OI_CHANGE,
                v.call_change.clone(),
                None,
                cx,
            ))
            .child(figure(desk::PUT_OI_CHANGE, v.put_change.clone(), None, cx))
            .child(figure(
                desk::NET_GEX,
                gex.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), |g| g.total.clone()),
                None,
                cx,
            ))
            .child(figure(
                desk::GAMMA_FLIP,
                gex.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), |g| g.flip_text.clone()),
                gex.and_then(|g| g.flip).map(|_| hsla(palette.ink_warn)),
                cx,
            ))
            .when_some(v.density.as_ref(), |d, density| {
                d.child(figure(desk::PEAK_GAMMA, density.peak.clone(), None, cx))
                    .child(figure(desk::EXPECTED_MOVE, density.band.clone(), None, cx))
            });
        let legend = match settings.tab {
            Tab::Oi | Tab::Change => Some((colours.up, colours.down)),
            _ => None,
        };
        let theme = cx.theme();
        let notes = notes(v, settings.tab);
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(tabs)
                    .child(div().flex_1())
                    .child(strikes),
            )
            .child(
                div()
                    .flex_none()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(figures),
            )
            .when_some(legend, |d, (puts, calls)| {
                let key = |colour: Hsla, label: &'static str| {
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(div().size(px(8.)).bg(colour))
                        .child(label)
                };
                d.child(
                    h_flex()
                        .flex_none()
                        .px_2()
                        .pt_1()
                        .gap_3()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(key(puts, desk::PUT_OI))
                        .child(key(calls, desk::CALL_OI)),
                )
            })
            .child(div().flex_1().min_h_0().child(self.plot(v, cx)))
            .children(notes.into_iter().map(|note| {
                div()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note)
            }))
            .into_any_element()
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
                tab: Tab::Gex,
                each_side: 12
            }
        );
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
    fn views_have_their_words() {
        let names: Vec<&str> = Tab::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(
            names,
            vec![
                "OI by strike",
                "OI change",
                "GEX",
                "Gamma density",
                "OI tracker"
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
