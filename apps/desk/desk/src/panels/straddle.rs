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
//! colour; its colour is kept for when there are more. The desk has no
//! broker price feed yet, so the widget shows its empty state until the
//! market has prices.

use std::rc::Rc;

use flinttrade_core::{
    Decimal,
    codes::{OptionKind, Side},
};
use flinttrade_ui::{
    colour::hsla,
    plot::{Body, Line, Mark, Plot},
    widgets::numbers_family,
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{self, desk, glossary},
};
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
    feed::{CANDLE_SECONDS, Feed, SESSION_SECONDS, STRIKE_STEP},
    look::Appearance,
    market::Market,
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
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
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

/// `(slot, value)` pairs as one value per slot.
fn per_slot(points: &[(f64, f64)], slots: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; slots];
    for &(at, v) in points {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let i = at.round() as usize;
        if let Some(slot) = out.get_mut(i) {
            *slot = Some(v);
        }
    }
    out
}

fn number(value: f64) -> String {
    en_in::number(flinttrade_ui::chart::decimal(value), 2)
}

fn percent(value: f64) -> String {
    en_in::percent(flinttrade_ui::chart::decimal(value), 1)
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

impl StraddlePanel {
    fn plot(&self, v: &StraddleView, forward: f64, cx: &App) -> AnyElement {
        let look = *self.appearance.read(cx);
        let colours = look.chart_colours();
        let palette = look.palette();
        let accent = hsla(palette.accent);
        let scale = look.text_scale();
        match self.settings.tab {
            Tab::Premium => Plot::new(
                "straddle-premium",
                Body::Lines(vec![
                    Line::new(per_slot(&v.future, SESSION_MINUTES), colours.dim)
                        .dashed()
                        .right(),
                    Line::new(
                        per_slot(&v.synthetic, SESSION_MINUTES),
                        hsla(palette.ink_warn),
                    )
                    .right(),
                    Line::new(per_slot(&v.premium, SESSION_MINUTES), accent),
                ]),
                SESSION_MINUTES,
                Rc::new(number),
                colours,
            )
            .right_axis(Rc::new(number))
            .x_labels(v.hours.clone())
            .text_scale(scale)
            .into_any_element(),
            Tab::Iv => {
                if v.iv.is_empty() {
                    return self.unavailable(v.atm_iv_now.clone(), cx);
                }
                Plot::new(
                    "straddle-iv",
                    Body::Lines(vec![Line::new(per_slot(&v.iv, SESSION_MINUTES), accent)]),
                    SESSION_MINUTES,
                    Rc::new(percent),
                    colours,
                )
                .min_span(IV_SPAN)
                .x_labels(v.hours.clone())
                .text_scale(scale)
                .into_any_element()
            }
            Tab::Basis => {
                if v.basis.is_empty() {
                    return self.unavailable(v.basis_now.clone(), cx);
                }
                Plot::new(
                    "straddle-basis",
                    Body::Lines(vec![
                        Line::new(
                            per_slot(&v.synthetic_basis, SESSION_MINUTES),
                            hsla(palette.ink_warn),
                        ),
                        Line::new(per_slot(&v.basis, SESSION_MINUTES), accent),
                    ]),
                    SESSION_MINUTES,
                    Rc::new(number),
                    colours,
                )
                .min_span(BASIS_SPAN)
                .x_labels(v.hours.clone())
                .text_scale(scale)
                .into_any_element()
            }
            Tab::Smile => {
                let points = &v.smile.points;
                if points.is_empty() {
                    return self.unavailable(
                        v.smile
                            .missing
                            .clone()
                            .unwrap_or_else(|| desk::NOT_AVAILABLE.to_owned()),
                        cx,
                    );
                }
                let side = |pick: fn(&(f64, f64, f64, f64)) -> f64| {
                    points
                        .iter()
                        .map(|p| Some(pick(p)).filter(|v| *v > 0.0))
                        .collect::<Vec<_>>()
                };
                let strikes: Vec<f64> = points.iter().map(|p| p.0).collect();
                let mut marks = Vec::new();
                if let Some(i) = strikes
                    .iter()
                    .position(|&k| k >= forward)
                    .filter(|&i| i > 0)
                {
                    let (a, b) = (strikes[i - 1], strikes[i]);
                    #[allow(clippy::cast_precision_loss)]
                    let at = (i - 1) as f64 + (forward - a) / (b - a);
                    marks.push(Mark {
                        at,
                        colour: colours.ink,
                        label: desk::ATM.to_owned(),
                        right: false,
                    });
                }
                #[allow(clippy::cast_precision_loss)]
                let labels = strikes
                    .iter()
                    .enumerate()
                    .map(|(i, k)| {
                        let k = Decimal::try_from(*k).unwrap_or_default().round_dp(0);
                        (i as f64, en_in::number(k, 0))
                    })
                    .collect();
                Plot::new(
                    "straddle-smile",
                    Body::Lines(vec![
                        Line::new(side(|p| p.1), colours.down).dots(),
                        Line::new(side(|p| p.2), colours.up).dots(),
                        Line::new(side(|p| p.3), accent),
                    ]),
                    points.len(),
                    Rc::new(percent),
                    colours,
                )
                .x_labels(labels)
                .upright(marks)
                .text_scale(scale)
                .into_any_element()
            }
        }
    }

    fn unavailable(&self, why: String, cx: &App) -> AnyElement {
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
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(why),
            )
            .into_any_element()
    }

    fn legend(&self, v: &StraddleView, cx: &App) -> Div {
        let look = *self.appearance.read(cx);
        let colours = look.chart_colours();
        let palette = look.palette();
        let key = |colour: Hsla, label: String| {
            h_flex()
                .gap_1()
                .items_center()
                .child(div().w(px(12.)).h(px(2.)).bg(colour))
                .child(label)
        };
        let row = h_flex().gap_3();
        match self.settings.tab {
            Tab::Premium => row
                .child(key(hsla(palette.accent), v.name.clone()))
                .child(key(colours.dim, desk::FUTURE.to_owned()))
                .child(key(
                    hsla(palette.ink_warn),
                    desk::SYNTHETIC_FUTURE.to_owned(),
                )),
            Tab::Iv => row.child(key(hsla(palette.accent), desk::ATM_IV.to_owned())),
            Tab::Basis => row
                .child(key(hsla(palette.accent), desk::BASIS.to_owned()))
                .child(key(
                    hsla(palette.ink_warn),
                    desk::SYNTHETIC_BASIS.to_owned(),
                )),
            Tab::Smile => row
                .child(key(colours.down, desk::CALL_IV.to_owned()))
                .child(key(colours.up, desk::PUT_IV.to_owned()))
                .child(key(hsla(palette.accent), desk::MID_IV.to_owned())),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn controls(&self, (lowest, highest, atm): (u32, u32, u32), cx: &mut Context<'_, Self>) -> Div {
        let settings = self.settings;
        let legs = settings.legs_or(atm);
        let toggle = |id: (&'static str, usize), label: String, chosen: bool| {
            Button::new(id)
                .xsmall()
                .when(chosen, |b| b.primary())
                .when(!chosen, |b| b.ghost())
                .selected(chosen)
                .label(label)
        };
        let tabs = h_flex().gap_1().children(Tab::ALL.iter().map(|&tab| {
            toggle(
                ("straddle-tab", tab as usize),
                tab.name().to_owned(),
                tab == settings.tab,
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.change(Settings { tab, ..settings }, cx);
            }))
        }));
        let strategies = h_flex().gap_1().children(
            [
                (Strategy::Atm, desk::ATM_STRADDLE),
                (Strategy::Custom, desk::CUSTOM_STRADDLE),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (strategy, label))| {
                toggle(
                    ("straddle-strategy", i),
                    label.to_owned(),
                    strategy == settings.strategy,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    // Custom starts on the straddle at the money.
                    let legs = Some(settings.legs_or(atm));
                    this.change(
                        Settings {
                            strategy,
                            legs,
                            ..settings
                        },
                        cx,
                    );
                }))
            }),
        );
        let stepper = |id: &'static str,
                       label: String,
                       value: String,
                       down: Option<Settings>,
                       up: Option<Settings>,
                       cx: &mut Context<'_, Self>| {
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(
                    Button::new((id, 0usize))
                        .xsmall()
                        .ghost()
                        .label("−")
                        .disabled(down.is_none())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(s) = down {
                                this.change(s, cx);
                            }
                        })),
                )
                .child(div().text_xs().font_family(numbers_family(cx)).child(value))
                .child(
                    Button::new((id, 1usize))
                        .xsmall()
                        .ghost()
                        .label("+")
                        .disabled(up.is_none())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(s) = up {
                                this.change(s, cx);
                            }
                        })),
                )
        };
        let move_leg = |call: bool, steps: i32| {
            let strike = if call { legs.call } else { legs.put };
            let moved = step_strike(strike, steps, lowest, highest);
            (moved != strike).then_some(Settings {
                legs: Some(if call {
                    Legs {
                        call: moved,
                        ..legs
                    }
                } else {
                    Legs { put: moved, ..legs }
                }),
                ..settings
            })
        };
        let strike_word = |k: u32| en_in::number(Decimal::from(k), 0);
        let lots = |lots: u32| {
            (1..=MAX_LOTS)
                .contains(&lots)
                .then_some(Settings { lots, ..settings })
        };
        let sides = h_flex().gap_1().children(
            [(Side::Sell, desk::SHORT), (Side::Buy, desk::LONG)]
                .into_iter()
                .enumerate()
                .map(|(i, (side, label))| {
                    toggle(
                        ("straddle-side", i),
                        label.to_owned(),
                        side == settings.side,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.change(Settings { side, ..settings }, cx);
                        },
                    ))
                }),
        );
        let theme = cx.theme().clone();
        v_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(strategies)
                    .child(div().flex_1())
                    .child(tabs),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_center()
                    .when(settings.strategy == Strategy::Custom, |d| {
                        d.child(stepper(
                            "straddle-call",
                            format!(
                                "{} ({})",
                                desk::CALL_STRIKE,
                                words::option_kind(OptionKind::Call)
                            ),
                            strike_word(legs.call),
                            move_leg(true, -1),
                            move_leg(true, 1),
                            cx,
                        ))
                        .child(stepper(
                            "straddle-put",
                            format!(
                                "{} ({})",
                                desk::PUT_STRIKE,
                                words::option_kind(OptionKind::Put)
                            ),
                            strike_word(legs.put),
                            move_leg(false, -1),
                            move_leg(false, 1),
                            cx,
                        ))
                    })
                    .child(div().flex_1())
                    .child(sides)
                    .child(stepper(
                        "straddle-lots",
                        glossary::LOTS.to_owned(),
                        en_in::number(Decimal::from(settings.lots), 0),
                        lots(settings.lots.saturating_sub(1)),
                        lots(settings.lots + 1),
                        cx,
                    )),
            )
    }
}

impl Render for StraddlePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let look = *self.appearance.read(cx);
        let colours = look.chart_colours();
        let ink = |up: Option<bool>| up.map(|u| if u { colours.up } else { colours.down });
        let market = self
            .market
            .read(cx)
            .feed
            .as_ref()
            .map(|f| (strikes(f), f.ltp));
        let (Some(v), Some((strikes, forward))) = (self.view.as_ref(), market) else {
            return super::empty_state(desk::NO_MARKET_DATA, desk::NO_MARKET_DATA_DETAIL, cx)
                .into_any_element();
        };
        let controls = self.controls(strikes, cx);
        let figures = h_flex().flex_wrap().gap_x_4().gap_y_1().px_2().py_1();
        let figures = if self.settings.tab == Tab::Basis {
            figures
                .child(figure(desk::FUTURE, v.future_now.clone(), None, cx))
                .child(figure(
                    desk::SYNTHETIC_FUTURE,
                    v.synthetic_now.clone(),
                    None,
                    cx,
                ))
                .child(figure(desk::SPOT, v.spot_now.clone(), None, cx))
                .child(figure(desk::BASIS, v.basis_now.clone(), None, cx))
                .child(figure(
                    desk::BASIS_PERCENT,
                    v.basis_percent_now.clone(),
                    None,
                    cx,
                ))
                .child(figure(desk::PARITY_GAP, v.parity_gap_now.clone(), None, cx))
        } else {
            figures
                .child(
                    figure(desk::PREMIUM, v.premium_now.clone(), None, cx).child(
                        div()
                            .text_xs()
                            .font_family(numbers_family(cx))
                            .when_some(ink(v.up), |d, ink| d.text_color(ink))
                            .child(format!("{} {}", v.change, desk::SINCE_OPEN)),
                    ),
                )
                .child(figure(glossary::STRIKE, v.strike_now.clone(), None, cx))
                .child(figure(desk::FUTURE, v.future_now.clone(), None, cx))
                .child(figure(
                    desk::SYNTHETIC_FUTURE,
                    v.synthetic_now.clone(),
                    None,
                    cx,
                ))
                .child(figure(desk::ATM_IV, v.atm_iv_now.clone(), None, cx))
                .child(figure(desk::SKEW, v.smile.skew.clone(), None, cx))
                .child(figure(desk::DAY_PNL, v.pnl.clone(), ink(v.pnl_up), cx))
        };
        let theme = cx.theme();
        let note = match self.settings.tab {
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
        v_flex()
            .size_full()
            .child(controls)
            .child(
                div()
                    .flex_none()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(figures),
            )
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .pt_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.legend(v, cx)),
            )
            .child(div().flex_1().min_h_0().child(self.plot(v, forward, cx)))
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note),
            )
            .into_any_element()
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
