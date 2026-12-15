//! The scalper's order panel. Demo only: fills are simulated in memory at
//! the made-up market's price. Prices, quantities and the P&L are drawn in
//! the numbers family; labels and buttons in the interface family. It has no broker, no network and no link to
//! FlintTrade's order path.

use flinttrade_core::{Decimal, codes::Side};
use flinttrade_ui::{
    chart::decimal,
    widgets::{Chip, numbers_family, side_button},
};
use flinttrade_view::{
    en_in,
    words::{self, desk, glossary, orders},
};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::Button,
    dock::{BasePanel, Panel, PanelEvent},
    h_flex,
    input::{InputEvent, InputState, NumberInput},
    label::Label,
    v_flex,
};
use gpui_kit::*;

use crate::{
    demo::{Account, Book, Fill, MODE},
    feed::LOT,
    look::Appearance,
    market::Market,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Order";

/// The most lots one order may carry.
pub const MAX_LOTS: u32 = 50;

/// The order panel.
pub struct OrderPanel {
    market: Entity<Market>,
    account: Entity<Account>,
    appearance: Entity<Appearance>,
    lots_input: Entity<InputState>,
    lots: u32,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

/// Lots read from the field, kept between one and [`MAX_LOTS`].
#[must_use]
pub fn read_lots(text: &str) -> Option<u32> {
    let lots = text.trim().parse::<u64>().ok()?;
    u32::try_from(lots.clamp(1, u64::from(MAX_LOTS))).ok()
}

/// A fill as the fills list shows it: `Bought 75 at ₹24,010.05`.
#[must_use]
pub fn fill_line(fill: &Fill) -> String {
    let verb = match fill.side {
        Side::Buy => desk::BOUGHT,
        Side::Sell => desk::SOLD,
    };
    format!(
        "{verb} {} {} {}",
        en_in::quantity(fill.units),
        desk::AT,
        en_in::rupees(fill.price, 2)
    )
}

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
pub fn pnl_line(pnl: Decimal) -> String {
    format!("{} {}", glossary::PNL, en_in::signed(pnl, 2))
}

impl OrderPanel {
    /// An order panel trading `market` into `account`.
    pub fn new(
        market: Entity<Market>,
        account: Entity<Account>,
        appearance: Entity<Appearance>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let lots_input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value("1")
                .step(1.0)
                .min(1.0)
                .max(f64::from(MAX_LOTS))
        });
        let on_lots = cx.subscribe_in(
            &lots_input,
            window,
            |this, input, ev: &InputEvent, _, cx| {
                if let InputEvent::Change = ev {
                    if let Some(lots) = read_lots(&input.read(cx).value()) {
                        this.lots = lots;
                    }
                    cx.notify();
                }
            },
        );
        let on_tick = cx.observe(&market, |_, _, cx| cx.notify());
        let on_account = cx.observe(&account, |_, _, cx| cx.notify());
        Self {
            market,
            account,
            appearance,
            lots_input,
            lots: 1,
            focus: cx.focus_handle(),
            _subs: vec![on_lots, on_tick, on_account],
        }
    }

    fn price(&self, cx: &App) -> Decimal {
        decimal(self.market.read(cx).feed.ltp)
    }

    fn trade(&mut self, side: Side, cx: &mut Context<'_, Self>) {
        let (price, lots) = (self.price(cx), self.lots);
        self.account.update(cx, |a, cx| {
            a.place(side, lots, price);
            cx.notify();
        });
    }

    fn close(&mut self, cx: &mut Context<'_, Self>) {
        let price = self.price(cx);
        self.account.update(cx, |a, cx| {
            a.close(price);
            cx.notify();
        });
    }
}

impl EventEmitter<PanelEvent> for OrderPanel {}
impl Focusable for OrderPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for OrderPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
}
impl Panel for OrderPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            format!("{} · {}", desk::SCALPER, words::mode(MODE)),
            &self.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::SCALPER.into())
    }
}

impl Render for OrderPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ltp = self.price(cx);
        let account = self.account.read(cx);
        let book = &account.book;
        let pnl = book.pnl(ltp);
        let numbers = numbers_family(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let pnl_colour = match pnl.round_dp(2) {
            p if p.is_zero() => theme.foreground,
            p if p.is_sign_negative() => theme.danger,
            _ => theme.success,
        };
        let fills: Vec<_> = book
            .fills
            .iter()
            .rev()
            .take(6)
            .map(|fill| {
                Label::new(fill_line(fill))
                    .text_xs()
                    .text_color(muted)
                    .font_family(numbers.clone())
            })
            .collect();
        let last_order = account.last_order.clone().map(|order| {
            v_flex()
                .gap_0p5()
                .child(Label::new(order.headline).text_sm())
                .child(
                    Label::new(format!(
                        "{} · {} · {}",
                        order.quantity, order.price, order.product
                    ))
                    .text_xs()
                    .text_color(muted)
                    .font_family(numbers.clone()),
                )
                .child(Label::new(order.mode_notice).text_xs().text_color(muted))
                .child(
                    Label::new(orders::SIMULATED_FILL)
                        .text_xs()
                        .text_color(muted),
                )
        });
        let lots_label = format!(
            "{} ({} {})",
            glossary::LOTS,
            glossary::LOT_SIZE,
            en_in::quantity(i64::from(LOT))
        );

        v_flex()
            .gap_2()
            .p_2()
            .size_full()
            .child(
                h_flex()
                    .justify_between()
                    .child(Label::new(desk::DEMO_INSTRUMENT).text_sm())
                    .child(
                        Chip::new(
                            "order-mode",
                            words::mode(MODE),
                            theme.warning,
                            theme.warning_foreground,
                        )
                        .tooltip(words::mode_detail(MODE)),
                    ),
            )
            .child(
                Label::new(en_in::rupees(ltp, 2))
                    .text_xl()
                    .font_family(numbers.clone()),
            )
            .child(Label::new(lots_label).text_xs().text_color(muted))
            .child(
                div()
                    .flex_none()
                    .font_family(numbers.clone())
                    .child(NumberInput::new(&self.lots_input).small()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(side_button("order-buy", Side::Buy).flex_1().on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.trade(Side::Buy, cx)),
                    ))
                    .child(side_button("order-sell", Side::Sell).flex_1().on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.trade(Side::Sell, cx)),
                    )),
            )
            .child(
                Button::new("order-close")
                    .label(desk::CLOSE_POSITION)
                    .small()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
            )
            .child(
                Label::new(position_line(book))
                    .text_sm()
                    .font_family(numbers.clone()),
            )
            .child(
                Label::new(pnl_line(pnl))
                    .text_sm()
                    .text_color(pnl_colour)
                    .font_family(numbers),
            )
            .children(last_order)
            .children(fills)
            .child(div().flex_1())
            .child(
                Label::new(desk::DEMO_FILLS_NOTE)
                    .text_xs()
                    .text_color(muted),
            )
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
        assert_eq!(fill_line(&book.fills[0]), "Bought 150 at ₹24,010.05");
        book.fill(Side::Sell, 150_000, d("124010"));
        assert_eq!(position_line(&book), "Net -1,49,850 · Avg ₹1,24,010.00");
        assert_eq!(pnl_line(d("-1234.5")), "P&L -1,234.50");
        assert_eq!(pnl_line(d("0.001")), "P&L 0.00");
    }

    #[::core::prelude::v1::test]
    fn lots_stay_in_range() {
        assert_eq!(read_lots("3"), Some(3));
        assert_eq!(read_lots(" 0 "), Some(1));
        assert_eq!(read_lots("900"), Some(MAX_LOTS));
        assert_eq!(read_lots("1.5"), None);
        assert_eq!(read_lots(""), None);
    }
}
