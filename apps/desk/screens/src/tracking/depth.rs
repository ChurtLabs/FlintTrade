//! The depth widget: the five-level book of one instrument, bids beside
//! asks with their quantities and orders, each side's quantity as a bar
//! growing out from the middle, the totals, the spread, the bid side's
//! share, and the day's open and previous close over a bar of its range.
//!
//! The five levels are kept by their place in the book: a tick changes a
//! level's figures and bars in place. A press on an instrument asks the
//! host to show it. Nothing here places an order.

use nsh_base::theme;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{self, Choices, Figure};
use super::{Tone, ink, numbers};

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Depth {
    /// The words before the instrument's choices.
    pub picker_label: String,
    /// The instruments it can show.
    pub picker: Option<Choices>,
    /// The instrument's name.
    pub name: String,
    /// The last price.
    pub ltp: String,
    /// The change from the previous close, and in percent.
    pub change: String,
    /// The change's colour.
    pub change_tone: Tone,
    /// The day's open and previous close, then its low and high.
    pub day: Vec<Figure>,
    /// Where the price stands between the day's low (0) and high (1).
    #[serde(default)]
    pub in_day: Option<f32>,
    /// What is said in place of the book, while there is none.
    #[serde(default)]
    pub note: Option<String>,
    /// The book counts orders, so its columns show.
    #[serde(default)]
    pub orders: bool,
    /// The book's six column headings, bid side first.
    pub columns: Vec<String>,
    /// The levels, best first.
    pub rows: Vec<Level>,
    /// Total bid, spread, total ask.
    pub totals: Vec<Figure>,
    /// The bid side's share of both totals, 0 to 1.
    pub bid_share: f32,
    /// That share in words, and the ask side's.
    pub shares: (String, String),
}

/// One level of the book.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Level {
    /// Orders at the bid, or a dash.
    pub bid_orders: String,
    /// Quantity at the bid.
    pub bid_quantity: String,
    /// The bid.
    pub bid: String,
    /// The ask.
    pub ask: String,
    /// Quantity at the ask.
    pub ask_quantity: String,
    /// Orders at the ask, or a dash.
    pub ask_orders: String,
    /// The bid's quantity against the book's largest, 0 to 1.
    pub bid_fill: f32,
    /// The ask's, the same way.
    pub ask_fill: f32,
}

/// A cell of the book, `end` lined up at the right.
fn cell(words: impl Fn() -> String + 'static, end: bool, tone: Tone) -> Text {
    text(words)
        .flex_1()
        .min_w(px(44.0))
        .when(end, |t| t.text_right())
        .text_sm()
        .font_family(numbers)
        .tabular_nums()
        .text_color(move || ink(tone))
}

/// The depth `depth` holds, for the widget `key`.
pub(super) fn draw(key: String, depth: Memo<Depth>) -> AnyElement {
    let picker = computed(move || depth.with(|d| d.picker.clone()));
    let head = computed(move || {
        depth.with(|d| {
            (
                d.name.clone(),
                d.ltp.clone(),
                d.change.clone(),
                d.change_tone,
            )
        })
    });
    let day = computed(move || depth.with(|d| (d.day.clone(), d.in_day)));
    let note = computed(move || depth.with(|d| d.note.clone()));
    view()
        .size_full()
        .flex_col()
        .child(
            view()
                .flex_none()
                .px_3()
                .pt_3()
                .gap_2()
                .child(dynamic(move || {
                    view()
                        .flex_row()
                        .children(picker.get().map(|r| options::choices(&key, r)))
                        .into_element()
                }))
                .child(
                    text(move || head.get().0)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_baseline()
                        .gap_x_2()
                        .child(
                            text(move || head.get().1)
                                .test_id("depth-ltp")
                                .text_xl()
                                .font_weight(FontWeight::SEMIBOLD)
                                .font_family(numbers)
                                .tabular_nums()
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            text(move || head.get().2)
                                .text_sm()
                                .font_family(numbers)
                                .tabular_nums()
                                .text_color(move || ink(head.get().3)),
                        ),
                ),
        )
        .child(dynamic(move || {
            let (figures, at) = day.get();
            day_range(figures, at)
        }))
        .child(dynamic(move || match note.get() {
            Some(words) => text(words)
                .test_id("depth-none")
                .px_3()
                .py_4()
                .text_center()
                .text_xs()
                .text_color(move || theme().muted_foreground)
                .into_element(),
            None => book(depth),
        }))
        .into_element()
}

/// The day: its open and the close before side by side, then a bar from its
/// low to its high with a mark at the price.
fn day_range(figures: Vec<Figure>, at: Option<f32>) -> AnyElement {
    let figure = |f: Option<&Figure>, end: bool| {
        let f = f.cloned().unwrap_or_default();
        view()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .when(end, |v| v.items_end())
            .child(
                text(f.label)
                    .text_xs()
                    .text_color(move || theme().muted_foreground),
            )
            .child(
                text(f.value)
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .font_family(numbers)
                    .tabular_nums()
                    .text_color(move || theme().foreground),
            )
    };
    let pair = |i: usize| {
        view()
            .flex_row()
            .gap_3()
            .child(figure(figures.get(i), false))
            .child(figure(figures.get(i + 1), true))
    };
    view()
        .test_id("depth-day")
        .flex_none()
        .px_3()
        .py_3()
        .gap_3()
        .border_b_1()
        .border_color(move || theme().border)
        .child(pair(0))
        .child(pair(2))
        .children(at.map(|at| {
            view()
                .relative()
                .h(px(8.0))
                .justify_center()
                .child(
                    view()
                        .h(px(3.0))
                        .w_full()
                        .rounded_full()
                        .bg(move || theme().accent),
                )
                .child(
                    view()
                        .absolute()
                        .top(px(0.0))
                        .left(relative(at))
                        .ml(px(-4.0))
                        .size(px(8.0))
                        .rounded_full()
                        .bg(move || theme().foreground),
                )
        }))
        .into_element()
}

/// The five levels, the totals and the bar of the two sides.
fn book(depth: Memo<Depth>) -> AnyElement {
    let columns = computed(move || depth.with(|d| (d.columns.clone(), d.orders)));
    let rows = computed(move || depth.with(|d| d.rows.clone()));
    let totals = computed(move || depth.with(|d| d.totals.clone()));
    let share = computed(move || depth.with(|d| (d.bid_share, d.shares.clone())));
    let orders = computed(move || depth.with(|d| d.orders));
    scroll()
        .test_id("depth-book")
        .flex_1()
        .min_h_0()
        .child(dynamic(move || {
            let (c, orders) = columns.get();
            let head = |i: usize, end: bool| {
                let words = c.get(i).cloned().unwrap_or_default();
                cell(move || words.clone(), end, Tone::Muted).text_xs()
            };
            view()
                .flex_row()
                .gap_2()
                .px_3()
                .py_1p5()
                .children(orders.then(|| head(0, false)))
                .child(head(1, orders))
                .child(head(2, true))
                .child(head(3, false))
                .child(head(4, !orders))
                .children(orders.then(|| head(5, true)))
                .into_element()
        }))
        .child(each(
            move || {
                let orders = orders.get();
                (0..rows.with(Vec::len))
                    .map(|i| (i, orders))
                    .collect::<Vec<_>>()
            },
            |at: &(usize, bool)| *at,
            move |at, _| {
                let (i, orders) = at.get_untracked();
                level(rows, i, orders)
            },
        ))
        .child(
            view()
                .px_3()
                .pt_3()
                .gap_1()
                .child(
                    view()
                        .flex_row()
                        .gap_0p5()
                        .h(px(4.0))
                        .w_full()
                        .child(
                            view()
                                .h_full()
                                .rounded_full()
                                .w(move || relative(share.get().0))
                                .bg(move || ink(Tone::Up)),
                        )
                        .child(
                            view()
                                .h_full()
                                .flex_1()
                                .rounded_full()
                                .bg(move || ink(Tone::Down)),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .child(
                            text(move || share.get().1.0)
                                .flex_1()
                                .text_xs()
                                .font_family(numbers)
                                .text_color(move || ink(Tone::Up)),
                        )
                        .child(
                            text(move || share.get().1.1)
                                .text_xs()
                                .font_family(numbers)
                                .text_color(move || ink(Tone::Down)),
                        ),
                ),
        )
        .child(options::figures(totals))
        .into_element()
}

/// Level `i` of the book, following its own figures; `orders` shows the
/// count of orders at each price.
fn level(rows: Memo<Vec<Level>>, i: usize, orders: bool) -> AnyElement {
    let l = computed(move || rows.with(|r| r.get(i).cloned().unwrap_or_default()));
    let half = move |fill: Memo<f32>, tone: Tone, from_right: bool| {
        view()
            .absolute()
            .top(px(1.0))
            .bottom(px(1.0))
            .when(from_right, |v| v.right(relative(0.5)))
            .when(!from_right, |v| v.left(relative(0.5)))
            .w(move || relative(fill.get() * 0.5))
            .bg(move || ink(tone).opacity(0.14))
    };
    let field = move |pick: fn(&Level) -> String| move || l.with(pick);
    view()
        .test_id(&format!("depth-level-{i}"))
        .relative()
        .flex_row()
        .gap_2()
        .px_3()
        .py_1()
        .child(half(
            computed(move || l.with(|l| l.bid_fill)),
            Tone::Up,
            true,
        ))
        .child(half(
            computed(move || l.with(|l| l.ask_fill)),
            Tone::Down,
            false,
        ))
        .children(orders.then(|| cell(field(|l| l.bid_orders.clone()), false, Tone::Muted)))
        .child(cell(field(|l| l.bid_quantity.clone()), orders, Tone::Plain))
        .child(cell(field(|l| l.bid.clone()), true, Tone::Up))
        .child(cell(field(|l| l.ask.clone()), false, Tone::Down))
        .child(cell(
            field(|l| l.ask_quantity.clone()),
            !orders,
            Tone::Plain,
        ))
        .children(orders.then(|| cell(field(|l| l.ask_orders.clone()), true, Tone::Muted)))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_book_round_trips_through_json() {
        let depth = Depth {
            name: "FUT".into(),
            ltp: "24,012.35".into(),
            rows: vec![Level {
                bid: "24,012.30".into(),
                bid_fill: 0.5,
                ..Level::default()
            }],
            bid_share: 0.55,
            ..Depth::default()
        };
        let json = serde_json::to_value(&depth).unwrap();
        assert_eq!(serde_json::from_value::<Depth>(json).unwrap(), depth);
    }
}
