//! The Scalper widget: call, spot and put charts side by side over a
//! two-sided order panel, in Demo.
//!
//! The call and the put start at the at-the-money strike of the made-up
//! future and stay there until moved with the strike buttons. Their prices
//! come from the core's Black-76, as the option chain's do. Each side has
//! Buy and Sell buttons and its own lots field, from 1 to 500. With the
//! hotkeys on in Settings, Shift with an arrow key buys or sells while the
//! widget has focus. Every order, from a button or a key, goes through the
//! desk's one order function ([`order_gate::submit`]) and is filled in
//! memory: there is no broker, no network and no link to FlintTrade's
//! order path.

use flinttrade_core::{
    Decimal,
    codes::{OptionKind, Side},
};
use flinttrade_ui::{
    chart::{ChartEvent, decimal},
    widgets::{Chip, numbers_family},
};
use flinttrade_view::{
    en_in,
    theme::{DayResult, LinkColour},
    words::{self, desk, glossary},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    input::{InputEvent, InputState, NumberInput},
    menu::PopupMenu,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::{Value, json};

use super::{SaveRequest, chart::LiveChart};
use crate::{
    app::Desk,
    demo::{Book, MODE},
    feed::{LOT, STRIKE_STEP},
    hotkeys::{hotkey_for, hotkey_order},
    instrument::Instrument,
    look::Appearance,
    market::Market,
    order_gate::{self, Account, DemoOrder, Intent, MAX_LOTS, MIN_LOTS, Source, read_lots},
    shortcuts,
    stats::FrameStats,
};

/// The name the layout knows this widget by.
pub const NAME: &str = "Scalper";
/// The name of the order panel it replaced. A layout saved with that panel
/// opens this widget in its place.
pub const OLD_NAME: &str = "Order";

/// The position line: `Net 150 · Avg ₹24,010.05`.
#[must_use]
pub fn position_line(book: &Book) -> String {
    format!(
        "{} {} · {} {}",
        glossary::NET_POSITION,
        en_in::quantity(book.net),
        glossary::AVERAGE_PRICE,
        en_in::rupees(book.avg, 2)
    )
}

/// The P&L line: `P&L +1,234.50`.
#[must_use]
pub fn pnl_line(label: &str, pnl: Decimal) -> String {
    format!("{label} {}", en_in::signed(pnl, 2))
}

/// What `lots` lots cost at `price`: `Value ₹16,852.50`.
#[must_use]
pub fn value_line(lots: u32, price: Decimal) -> String {
    let units = Decimal::from(i64::from(lots) * i64::from(LOT));
    format!("{} {}", desk::VALUE, en_in::rupees(units * price, 2))
}

/// The strike `steps` strikes away from `strike`, never below the first.
#[must_use]
pub fn step_strike(strike: u32, steps: i32) -> u32 {
    let step = STRIKE_STEP as i64;
    let next = i64::from(strike) + i64::from(steps) * step;
    u32::try_from(next.max(step)).unwrap_or(strike)
}

/// The lots each side saved, held to the limits; one where none was saved.
#[must_use]
pub fn saved_lots(saved: Option<&Value>, side: &str) -> u32 {
    saved
        .and_then(|v| v.get("lots")?.get(side)?.as_i64())
        .map_or(MIN_LOTS, order_gate::clamp_lots)
}

/// The at-the-money strike of the made-up future, in rupees.
fn atm_of(market: &Entity<Market>, cx: &App) -> u32 {
    market.read(cx).feed.atm_strike.round() as u32
}

/// One side of the scalper: the call or the put.
struct Leg {
    kind: OptionKind,
    strike: u32,
    lots: u32,
    input: Entity<InputState>,
    live: LiveChart,
}

impl Leg {
    fn instrument(&self) -> Instrument {
        Instrument::option(self.kind, self.strike)
    }

    const fn key(&self) -> &'static str {
        match self.kind {
            OptionKind::Call => "call",
            OptionKind::Put => "put",
        }
    }
}

/// The Scalper widget.
pub struct ScalperPanel {
    market: Entity<Market>,
    account: Entity<Account>,
    appearance: Entity<Appearance>,
    save: Entity<SaveRequest>,
    link: LinkColour,
    spot: LiveChart,
    legs: [Leg; 2],
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl ScalperPanel {
    /// A Scalper restored from `saved`, or a new one on `default_link`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        market: Entity<Market>,
        account: Entity<Account>,
        appearance: Entity<Appearance>,
        save: Entity<SaveRequest>,
        stats: Entity<FrameStats>,
        continuous: bool,
        saved: Option<&Value>,
        default_link: LinkColour,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let chart_state = |name: &str| saved.and_then(|v| v.get("charts")?.get(name));
        let atm = atm_of(&market, cx);
        // The spot chart is the one timed for the frame-rate overlay and
        // the bench, when no chart widget is.
        let spot = LiveChart::new(
            &appearance,
            chart_state("spot"),
            continuous,
            Some(stats),
            cx,
        );
        let mut subs = Vec::new();
        let mut leg = |kind: OptionKind, key: &str, cx: &mut Context<'_, Self>| {
            let lots = saved_lots(saved, key);
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(lots.to_string())
                    .step(1.0)
                    .min(f64::from(MIN_LOTS))
                    .max(f64::from(MAX_LOTS))
            });
            subs.push(cx.subscribe_in(
                &input,
                window,
                move |this: &mut Self, input, ev: &InputEvent, _, cx| {
                    if let InputEvent::Change = ev {
                        if let Some(lots) = read_lots(&input.read(cx).value()) {
                            let leg = this.leg_mut(kind);
                            if leg.lots != lots {
                                leg.lots = lots;
                                this.save.update(cx, |_, cx| cx.notify());
                            }
                        }
                        cx.notify();
                    }
                },
            ));
            let live = LiveChart::new(&appearance, chart_state(key), continuous, None, cx);
            Leg {
                kind,
                strike: atm,
                lots,
                input,
                live,
            }
        };
        let legs = [
            leg(OptionKind::Call, "call", cx),
            leg(OptionKind::Put, "put", cx),
        ];
        for chart in [&spot.chart, &legs[0].live.chart, &legs[1].live.chart] {
            subs.push(
                cx.subscribe(chart, |this: &mut Self, _, ev: &ChartEvent, cx| {
                    if *ev == ChartEvent::Changed {
                        this.save.update(cx, |_, cx| cx.notify());
                    }
                }),
            );
        }
        subs.push(cx.observe(&market, |this, _, cx| this.refresh(cx)));
        subs.push(cx.observe(&account, |_, _, cx| cx.notify()));
        subs.push(cx.observe(&appearance, |this, appearance, cx| {
            let look = *appearance.read(cx);
            this.spot.restyle(look, cx);
            for leg in &this.legs {
                leg.live.restyle(look, cx);
            }
        }));
        // The hotkeys switch lives in the desk's settings.
        subs.push(cx.observe(&Desk::global(cx), |_, _, cx| cx.notify()));
        let mut this = Self {
            market,
            account,
            appearance,
            save,
            link: super::saved_link(saved, default_link),
            spot,
            legs,
            focus: cx.focus_handle(),
            _subs: subs,
        };
        this.refresh(cx);
        this
    }

    fn leg(&self, kind: OptionKind) -> &Leg {
        match kind {
            OptionKind::Call => &self.legs[0],
            OptionKind::Put => &self.legs[1],
        }
    }

    fn leg_mut(&mut self, kind: OptionKind) -> &mut Leg {
        match kind {
            OptionKind::Call => &mut self.legs[0],
            OptionKind::Put => &mut self.legs[1],
        }
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        self.spot.show(&self.market, Instrument::Future, cx);
        for leg in &mut self.legs {
            let instrument = leg.instrument();
            leg.live.show(&self.market, instrument, cx);
        }
        cx.notify();
    }

    fn price(&self, instrument: Instrument, cx: &App) -> Decimal {
        decimal(self.market.read(cx).feed.price(instrument))
    }

    fn hotkeys_on(cx: &App) -> bool {
        Desk::global(cx).read(cx).prefs.scalper_hotkeys
    }

    /// Moves `kind`'s strike `steps` strikes, or back to the money for none.
    fn move_strike(&mut self, kind: OptionKind, steps: i32, cx: &mut Context<'_, Self>) {
        let atm = atm_of(&self.market, cx);
        let leg = self.leg_mut(kind);
        leg.strike = if steps == 0 {
            atm
        } else {
            step_strike(leg.strike, steps)
        };
        self.refresh(cx);
    }

    /// Sends one order through the desk's order function.
    fn send(
        &mut self,
        intent: Intent,
        source: Source,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        order_gate::submit(DemoOrder::new(intent, source), window, cx);
        cx.notify();
    }

    fn trade(
        &mut self,
        kind: OptionKind,
        side: Side,
        source: Source,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let leg = self.leg(kind);
        let intent = Intent::Trade {
            instrument: leg.instrument(),
            side,
            lots: leg.lots,
        };
        self.send(intent, source, window, cx);
    }

    /// A key press: a hotkey order, when hotkeys are on and no lots field
    /// is being typed in.
    fn key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let typing = self
            .legs
            .iter()
            .any(|leg| leg.input.read(cx).focus_handle(cx).is_focused(window));
        if typing {
            return;
        }
        if let Some((kind, side)) = hotkey_order(Self::hotkeys_on(cx), &ev.keystroke, ev.is_held) {
            cx.stop_propagation();
            self.trade(kind, side, Source::Hotkey, window, cx);
        }
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        self.link = link;
        self.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// One option's chart, with its name and price above it.
    fn chart_column(&self, label: String, chart: &LiveChart, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py_0p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .font_family(numbers_family(cx))
                    .child(label),
            )
            .child(div().flex_1().min_h_0().child(chart.chart.clone()))
    }

    /// One side's order card: strike, Buy and Sell, lots, value and the
    /// position.
    fn card(&self, kind: OptionKind, cx: &mut Context<'_, Self>) -> AnyElement {
        let leg = self.leg(kind);
        let instrument = leg.instrument();
        let price = self.price(instrument, cx);
        let account = self.account.read(cx);
        let book = account.book(instrument).cloned().unwrap_or_default();
        let open = book.net != 0;
        let hotkeys = Self::hotkeys_on(cx);
        let mac = cfg!(target_os = "macos");
        let numbers = numbers_family(cx);
        let theme = cx.theme().clone();
        let pnl_colour = match book.day_result(price) {
            DayResult::Profit => theme.success,
            DayResult::Loss => theme.danger,
            DayResult::None => theme.foreground,
        };
        let id = leg.key();
        let side_button = |side: Side, cx: &mut Context<'_, Self>| {
            let label = match (kind, side) {
                (OptionKind::Call, Side::Buy) => desk::BUY_CALL,
                (OptionKind::Call, Side::Sell) => desk::SELL_CALL,
                (OptionKind::Put, Side::Buy) => desk::BUY_PUT,
                (OptionKind::Put, Side::Sell) => desk::SELL_PUT,
            };
            let hint = shortcuts::display(hotkey_for(kind, side).keys, mac);
            let button = Button::new((id, usize::from(side == Side::Sell)))
                .flex_1()
                .label(label)
                .when(hotkeys, |b| b.tooltip(hint))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.trade(kind, side, Source::Button, window, cx);
                }));
            match side {
                Side::Buy => button.success(),
                Side::Sell => button.danger(),
            }
        };
        let strike_button = |suffix: usize, steps: i32, cx: &mut Context<'_, Self>| {
            let button = Button::new((id, 10 + suffix)).xsmall().ghost();
            let button = match steps {
                -1 => button.icon(IconName::Minus).tooltip(desk::STRIKE_DOWN),
                1 => button.icon(IconName::Plus).tooltip(desk::STRIKE_UP),
                _ => button.label(desk::ATM).tooltip(desk::STRIKE_ATM),
            };
            button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.move_strike(kind, steps, cx);
            }))
        };
        let buy = side_button(Side::Buy, cx);
        let sell = side_button(Side::Sell, cx);
        let (down, atm, up) = (
            strike_button(0, -1, cx),
            strike_button(1, 0, cx),
            strike_button(2, 1, cx),
        );
        let close = Button::new((id, 20_usize))
            .xsmall()
            .outline()
            .label(desk::CLOSE_POSITION)
            .disabled(!open)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                let instrument = this.leg(kind).instrument();
                this.send(Intent::Close { instrument }, Source::Button, window, cx);
            }));
        v_flex()
            .flex_1()
            .min_w_0()
            .p_2()
            .gap_1p5()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .font_family(numbers.clone())
                            .child(instrument.short()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_family(numbers.clone())
                            .child(en_in::rupees(price, 2)),
                    )
                    .child(div().flex_1())
                    .child(down)
                    .child(atm)
                    .child(up),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(buy)
                    .child(
                        div()
                            .w(px(120.))
                            .flex_none()
                            .font_family(numbers.clone())
                            .child(NumberInput::new(&leg.input).small()),
                    )
                    .child(sell),
            )
            .child(
                h_flex()
                    .justify_between()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "{} ({} {})",
                        glossary::LOTS,
                        glossary::LOT_SIZE,
                        en_in::quantity(i64::from(LOT))
                    ))
                    .child(
                        div()
                            .font_family(numbers.clone())
                            .child(value_line(leg.lots, price)),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .font_family(numbers.clone())
                    .child(position_line(&book))
                    .child(
                        div()
                            .text_color(pnl_colour)
                            .child(pnl_line(glossary::PNL, book.pnl(price))),
                    )
                    .child(div().flex_1())
                    .child(close),
            )
            .into_any_element()
    }

    /// The middle of the order panel: the Demo P&L, Exit all and the
    /// hotkeys' state.
    fn centre(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let feed = &self.market.read(cx).feed;
        let account = self.account.read(cx);
        let total = account.pnl(|i| decimal(feed.price(i)));
        let open = account.position_open();
        let last = account.last_order().map(|o| o.headline.clone());
        let hotkeys = Self::hotkeys_on(cx);
        let numbers = numbers_family(cx);
        let theme = cx.theme().clone();
        let colour = match total.round_dp(2) {
            p if p.is_zero() => theme.foreground,
            p if p.is_sign_negative() => theme.danger,
            _ => theme.success,
        };
        v_flex()
            .w(px(220.))
            .flex_none()
            .p_2()
            .gap_1p5()
            .items_center()
            .justify_center()
            .child(
                Chip::new(
                    "scalper-mode",
                    words::mode(MODE),
                    theme.warning,
                    theme.warning_foreground,
                )
                .tooltip(words::mode_detail(MODE)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::DEMO_PNL),
            )
            .child(
                div()
                    .text_xl()
                    .text_color(colour)
                    .font_family(numbers.clone())
                    .child(en_in::signed(total, 2)),
            )
            .child(
                Button::new("scalper-exit-all")
                    .small()
                    .danger()
                    .label(desk::EXIT_ALL)
                    .disabled(!open)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.send(Intent::CloseAll, Source::Button, window, cx);
                    })),
            )
            .when_some(last, |this, last| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .text_center()
                        .child(last),
                )
            })
            .child(
                div()
                    .text_xs()
                    .text_center()
                    .text_color(if hotkeys {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    })
                    .child(if hotkeys {
                        desk::HOTKEYS_ON
                    } else {
                        desk::HOTKEYS_OFF
                    }),
            )
            .into_any_element()
    }
}

impl EventEmitter<PanelEvent> for ScalperPanel {}
impl Focusable for ScalperPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for ScalperPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, cx: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(
            json!({
                "lots": { "call": self.legs[0].lots, "put": self.legs[1].lots },
                "charts": {
                    "call": self.legs[0].live.saved_state(cx),
                    "spot": self.spot.saved_state(cx),
                    "put": self.legs[1].live.saved_state(cx),
                },
            }),
            self.link,
        ));
        state
    }
}
impl Panel for ScalperPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            format!("{} · {}", desk::SCALPER, words::mode(MODE)),
            self.link,
            &self.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::SCALPER.into())
    }
    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> PopupMenu {
        let this = cx.entity().downgrade();
        super::link_menu(menu, self.link, move |link, cx| {
            let _ = this.update(cx, |p, cx| p.set_link(link, cx));
        })
    }
}

impl ScalperPanel {
    fn render_demo(&mut self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let feed = &self.market.read(cx).feed;
        let spot_price = decimal(feed.ltp);
        let expiry = en_in::date_time(feed.expiry);
        let labels: Vec<String> = self
            .legs
            .iter()
            .map(|leg| {
                let instrument = leg.instrument();
                format!(
                    "{} · {}",
                    instrument.short(),
                    en_in::rupees(decimal(feed.price(instrument)), 2)
                )
            })
            .collect();
        let spot_label = format!(
            "{} · {} · {}",
            desk::SPOT,
            desk::DEMO_INSTRUMENT,
            en_in::rupees(spot_price, 2)
        );
        let theme = cx.theme().clone();
        let charts = h_flex()
            .flex_1()
            .min_h_0()
            .gap_1()
            .child(self.chart_column(labels[0].clone(), &self.legs[0].live, cx))
            .child(self.chart_column(spot_label, &self.spot, cx))
            .child(self.chart_column(labels[1].clone(), &self.legs[1].live, cx));
        let call = self.card(OptionKind::Call, cx);
        let centre = self.centre(cx);
        let put = self.card(OptionKind::Put, cx);
        v_flex()
            .id("scalper")
            .key_context(NAME)
            .track_focus(&self.focus)
            .size_full()
            // A click anywhere in the widget gives it the keyboard, unless a
            // field inside took it.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    if !this.focus.contains_focused(window, cx) {
                        this.focus.focus(window, cx);
                    }
                }),
            )
            .on_key_down(cx.listener(Self::key_down))
            .child(
                h_flex()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("{} {}", glossary::EXPIRY, expiry)),
            )
            .child(charts)
            .child(
                h_flex()
                    .flex_none()
                    .p_1()
                    .gap_1()
                    .items_stretch()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(call)
                    .child(centre)
                    .child(put),
            )
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::DEMO_FILLS_NOTE),
            )
    }
}

impl Render for ScalperPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let practice =
            crate::practice::PracticeDesk::global(cx).is_some_and(|p| p.read(cx).in_practice());
        if practice {
            return v_flex()
                .size_full()
                .child(crate::practice_view::banner(
                    flinttrade_view::words::practice::DEMO_ONLY,
                    cx,
                ))
                .child(div().flex_1().min_h_0().child(self.render_demo(cx)))
                .into_any_element();
        }
        self.render_demo(cx).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    #[::core::prelude::v1::test]
    fn lines_read_in_en_in() {
        let mut book = Book::default();
        book.fill(Side::Buy, 150, d("24010.05"));
        assert_eq!(position_line(&book), "Net 150 · Avg ₹24,010.05");
        book.fill(Side::Sell, 150_000, d("124010"));
        assert_eq!(position_line(&book), "Net -1,49,850 · Avg ₹1,24,010.00");
        assert_eq!(pnl_line(glossary::PNL, d("-1234.5")), "P&L -1,234.50");
        assert_eq!(pnl_line(glossary::PNL, d("0.001")), "P&L 0.00");
        assert_eq!(value_line(2, d("112.35")), "Value ₹16,852.50");
        assert_eq!(value_line(500, d("300")), "Value ₹1,12,50,000.00");
    }

    #[::core::prelude::v1::test]
    fn strikes_step_by_the_chain_and_stay_above_zero() {
        assert_eq!(step_strike(24_000, 1), 24_050);
        assert_eq!(step_strike(24_000, -3), 23_850);
        assert_eq!(step_strike(100, -5), 50);
    }

    #[::core::prelude::v1::test]
    fn lots_saved_by_each_side_are_held_to_the_limits() {
        let saved = json!({ "lots": { "call": 7, "put": 9000 } });
        assert_eq!(saved_lots(Some(&saved), "call"), 7);
        assert_eq!(saved_lots(Some(&saved), "put"), MAX_LOTS);
        assert_eq!(
            saved_lots(Some(&json!({ "lots": { "call": 0 } })), "call"),
            1
        );
        // The order panel this replaced saved nothing: one lot each.
        assert_eq!(saved_lots(Some(&Value::Null), "call"), 1);
        assert_eq!(saved_lots(None, "put"), 1);
    }
}
