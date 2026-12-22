//! The depth widget: the five-level book of one instrument, bids beside
//! asks with their quantities and orders, each side's quantity as a bar
//! growing out from the middle, the totals, the spread, the bid side's
//! share, and the day's open, high, low and previous close.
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
    /// The day's open, high, low and previous close.
    pub day: Vec<Figure>,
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
    let picker = computed(move || depth.with(|d| (d.picker_label.clone(), d.picker.clone())));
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
    let day = computed(move || depth.with(|d| d.day.clone()));
    let columns = computed(move || depth.with(|d| d.columns.clone()));
    let rows = computed(move || depth.with(|d| d.rows.clone()));
    let totals = computed(move || depth.with(|d| d.totals.clone()));
    let share = computed(move || depth.with(|d| (d.bid_share, d.shares.clone())));
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || {
            let (label, row) = picker.get();
            options::row()
                .flex_none()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(move || theme().border)
                .child(
                    text(label)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .children(row.map(|r| options::choices(&key, r)))
                .into_element()
        }))
        .child(
            options::row()
                .flex_none()
                .items_end()
                .px_2()
                .py_1()
                .child(
                    view()
                        .child(
                            text(move || head.get().0)
                                .text_xs()
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            text(move || head.get().1)
                                .test_id("depth-ltp")
                                .text_lg()
                                .font_family(numbers)
                                .tabular_nums()
                                .text_color(move || theme().foreground),
                        ),
                )
                .child(
                    text(move || head.get().2)
                        .pb_0p5()
                        .text_sm()
                        .font_family(numbers)
                        .text_color(move || ink(head.get().3)),
                )
                .child(view().flex_1())
                .child(view().flex_none().child(options::figures(day))),
        )
        .child(
            scroll()
                .test_id("depth-book")
                .flex_1()
                .min_h_0()
                .child(dynamic(move || {
                    let c = columns.get();
                    let at = |i: usize| c.get(i).cloned().unwrap_or_default();
                    let head = |i: usize, end: bool| {
                        let words = at(i);
                        cell(move || words.clone(), end, Tone::Muted).text_xs()
                    };
                    view()
                        .flex_row()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .border_b_1()
                        .border_color(move || theme().border)
                        .child(head(0, false))
                        .child(head(1, true))
                        .child(head(2, true))
                        .child(head(3, false))
                        .child(head(4, false))
                        .child(head(5, true))
                        .into_element()
                }))
                .child(each(
                    move || (0..rows.with(Vec::len)).collect::<Vec<_>>(),
                    |i: &usize| *i,
                    move |i, _| level(rows, i.get_untracked()),
                ))
                .child(
                    view()
                        .flex_row()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .border_t_1()
                        .border_color(move || theme().border)
                        .child(options::figures(totals)),
                )
                .child(
                    view()
                        .px_2()
                        .gap_0p5()
                        .child(
                            view()
                                .flex_row()
                                .h(px(6.0))
                                .w_full()
                                .rounded_sm()
                                .overflow_hidden()
                                .child(
                                    view()
                                        .h_full()
                                        .w(move || relative(share.get().0))
                                        .bg(move || ink(Tone::Up)),
                                )
                                .child(view().h_full().flex_1().bg(move || ink(Tone::Down))),
                        )
                        .child(
                            view()
                                .flex_row()
                                .child(
                                    text(move || share.get().1.0)
                                        .flex_1()
                                        .text_xs()
                                        .font_family(numbers)
                                        .text_color(move || theme().muted_foreground),
                                )
                                .child(
                                    text(move || share.get().1.1)
                                        .text_xs()
                                        .font_family(numbers)
                                        .text_color(move || theme().muted_foreground),
                                ),
                        ),
                ),
        )
        .into_element()
}

/// Level `i` of the book, following its own figures.
fn level(rows: Memo<Vec<Level>>, i: usize) -> AnyElement {
    let l = computed(move || rows.with(|r| r.get(i).cloned().unwrap_or_default()));
    let half = move |fill: Memo<f32>, tone: Tone, from_right: bool| {
        view()
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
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
        .px_2()
        .py_0p5()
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
        .child(cell(field(|l| l.bid_orders.clone()), false, Tone::Muted))
        .child(cell(field(|l| l.bid_quantity.clone()), true, Tone::Plain))
        .child(cell(field(|l| l.bid.clone()), true, Tone::Up))
        .child(cell(field(|l| l.ask.clone()), false, Tone::Down))
        .child(cell(field(|l| l.ask_quantity.clone()), false, Tone::Plain))
        .child(cell(field(|l| l.ask_orders.clone()), true, Tone::Muted))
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
