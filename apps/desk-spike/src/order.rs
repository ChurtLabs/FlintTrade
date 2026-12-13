//! Scalper's order panel. Demo only: fills are simulated in memory at the
//! synthetic last price. It has no broker, no network and no link to
//! FlintTrade's order path.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent},
    h_flex,
    input::{InputEvent, InputState, NumberInput},
    label::Label,
    v_flex,
};
use gpui_kit::*;

use crate::{feed::LOT, market::Market};

/// Net position built from simulated fills.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Book {
    pub net: i64,
    pub avg: f64,
    pub realised: f64,
    pub fills: Vec<(i64, f64)>,
}

impl Book {
    /// Applies a fill of `qty` contracts (negative to sell) at `price`.
    pub fn fill(&mut self, qty: i64, price: f64) {
        self.fills.push((qty, price));
        if self.net == 0 || self.net.signum() == qty.signum() {
            let total = self.net + qty;
            self.avg =
                (self.avg * self.net.abs() as f64 + price * qty.abs() as f64) / total.abs() as f64;
            self.net = total;
            return;
        }
        let closing = qty.abs().min(self.net.abs());
        self.realised += closing as f64 * (price - self.avg) * self.net.signum() as f64;
        let left = self.net + qty;
        if left == 0 {
            self.avg = 0.0;
        } else if left.signum() != self.net.signum() {
            self.avg = price;
        }
        self.net = left;
    }

    pub fn unrealised(&self, ltp: f64) -> f64 {
        self.net as f64 * (ltp - self.avg)
    }
}

pub struct OrderPanel {
    market: Entity<Market>,
    qty: Entity<InputState>,
    lots: i64,
    book: Book,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl OrderPanel {
    pub fn new(market: Entity<Market>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let qty = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(LOT.to_string())
                .step(f64::from(LOT))
                .min(f64::from(LOT))
                .max(f64::from(LOT) * 24.0)
        });
        let on_qty = cx.subscribe_in(&qty, window, |this, qty, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                if let Ok(q) = qty.read(cx).value().trim().parse::<i64>() {
                    this.lots = (q / i64::from(LOT)).max(1);
                }
                cx.notify();
            }
        });
        let on_tick = cx.observe(&market, |_, _, cx| cx.notify());
        Self {
            market,
            qty,
            lots: 1,
            book: Book::default(),
            focus: cx.focus_handle(),
            _subs: vec![on_qty, on_tick],
        }
    }

    fn trade(&mut self, side: i64, cx: &mut Context<Self>) {
        let price = self.market.read(cx).feed.ltp;
        self.book.fill(side * self.lots * i64::from(LOT), price);
        cx.notify();
    }

    fn flatten(&mut self, cx: &mut Context<Self>) {
        if self.book.net != 0 {
            let price = self.market.read(cx).feed.ltp;
            self.book.fill(-self.book.net, price);
            cx.notify();
        }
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
        "Order"
    }
}
impl Panel for OrderPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Scalper · demo"
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Order".into())
    }
}

impl Render for OrderPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ltp = self.market.read(cx).feed.ltp;
        let theme = cx.theme();
        let pnl = self.book.realised + self.book.unrealised(ltp);
        let pnl_color = if pnl >= 0.0 { theme.green } else { theme.red };
        let fills = self.book.fills.iter().rev().take(6).map(|&(q, p)| {
            let side = if q > 0 { "Bought" } else { "Sold" };
            Label::new(format!("{side} {} at {p:.2}", q.abs()))
                .text_xs()
                .text_color(theme.muted_foreground)
        });

        v_flex()
            .gap_2()
            .p_2()
            .size_full()
            .child(
                h_flex()
                    .justify_between()
                    .child(Label::new("NIFTY FUT · synthetic").text_sm())
                    .child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(theme.warning)
                            .text_color(theme.warning_foreground)
                            .text_xs()
                            .child("Demo"),
                    ),
            )
            .child(Label::new(format!("{ltp:.2}")).text_xl())
            .child(
                Label::new(format!("Quantity (lot of {LOT})"))
                    .text_xs()
                    .text_color(theme.muted_foreground),
            )
            .child(div().flex_none().child(NumberInput::new(&self.qty).small()))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("buy")
                            .success()
                            .label("Buy")
                            .flex_1()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.trade(1, cx))),
                    )
                    .child(
                        Button::new("sell")
                            .danger()
                            .label("Sell")
                            .flex_1()
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.trade(-1, cx)),
                            ),
                    ),
            )
            .child(
                Button::new("flat")
                    .label("Close position")
                    .small()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.flatten(cx))),
            )
            .child(
                Label::new(format!(
                    "Net {}  ·  avg {:.2}",
                    self.book.net, self.book.avg
                ))
                .text_sm(),
            )
            .child(
                Label::new(format!("P&L {pnl:+.2}"))
                    .text_sm()
                    .text_color(pnl_color),
            )
            .children(fills)
            .child(div().flex_1())
            .child(
                Label::new("Fills are simulated in this window only. Nothing is sent anywhere.")
                    .text_xs()
                    .text_color(theme.muted_foreground),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_round_trip_books_its_profit() {
        let mut book = Book::default();
        book.fill(75, 100.0);
        book.fill(75, 110.0);
        assert_eq!((book.net, book.avg), (150, 105.0));
        book.fill(-150, 120.0);
        assert_eq!(book.net, 0);
        assert!((book.realised - 150.0 * 15.0).abs() < 1e-9);
    }

    #[::core::prelude::v1::test]
    fn reversing_through_zero_opens_at_the_fill_price() {
        let mut book = Book::default();
        book.fill(75, 100.0);
        book.fill(-150, 90.0);
        assert_eq!((book.net, book.avg), (-75, 90.0));
        assert!((book.realised + 750.0).abs() < 1e-9);
        assert!((book.unrealised(80.0) - 750.0).abs() < 1e-9);
    }
}
