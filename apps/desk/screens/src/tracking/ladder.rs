//! The order ladder: one instrument's prices, a row each with the highest
//! first, the units bid at the left and offered at the right, and the user's
//! own resting orders at the outer edges. While one-press orders are on, a
//! press left of a price asks for a buy at it and right of it for a sell; a
//! press on one's own orders asks to cancel them.
//!
//! Each row belongs to its price: its buttons are made once and stay while
//! figures move, so a press never lands on another price than the one shown.
//! Nothing here places an order: the host's order gate decides.

use nsh_base::{button, input, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{self, Choices, glyph_button, pill_words, toggle_pill};
use super::scalper::Side;
use super::{Action, Tone, ink, numbers, post};
use crate::chrome::token;
use crate::icons::Glyph;
use crate::look::{LOOK_TOKENS, size};

/// The lots box's id, in [`Action::Field`].
pub const LOTS: &str = "lots";
/// The one-press switch's id, in [`Action::Check`].
pub const ONE_PRESS: &str = "one-press";
/// The button back to the price, in [`Action::Press`].
pub const CENTRE: &str = "centre";
/// The button that cancels every order listed, in [`Action::Press`].
pub const CANCEL_ALL: &str = "cancel-all";

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ladder {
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
    /// What is held of it, or that nothing is.
    pub held: String,
    /// Something is held.
    pub holds: bool,
    /// The lots, or shares, a press orders, as typed.
    pub lots: String,
    /// That box's name.
    pub lots_name: String,
    /// Fewer can be asked for.
    pub fewer: bool,
    /// More can be asked for.
    pub more: bool,
    /// The products an order can go in.
    pub products: Option<Choices>,
    /// How much a row spans.
    pub spans: Option<Choices>,
    /// One-press orders are on.
    pub on: bool,
    /// The switch's words.
    pub on_label: String,
    /// What a press does, or why it does nothing.
    pub note: String,
    /// The words on the button back to the price.
    pub centre: String,
    /// The five column headings.
    pub columns: Vec<String>,
    /// The rows, highest price first.
    pub rungs: Vec<Rung>,
    /// What is said in place of the rows.
    pub empty: Option<String>,
    /// The bid side's share of the book shown, 0 to 1; none with no book.
    pub bid_share: Option<f32>,
    /// That share in words, the spread, and the ask side's.
    pub shares: (String, String, String),
    /// The words on the button that cancels every order here.
    pub cancel_all: Option<String>,
    /// The orders above and below the rows, in words.
    pub outside: Option<String>,
}

/// One row.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rung {
    /// Its price as an order takes it: `24000.05`.
    pub key: String,
    /// Its price, formatted.
    pub price: String,
    /// Units bid there; empty for none.
    pub bid: String,
    /// Units offered there.
    pub ask: String,
    /// The bid's units against the most of any row, 0 to 1.
    pub bid_fill: f32,
    /// The ask's, the same way.
    pub ask_fill: f32,
    /// The user's own buys there; empty for none.
    pub buys: String,
    /// The user's own sells there.
    pub sells: String,
    /// What a press for a buy, a sell, and on one's own buys and sells does.
    pub names: [String; 4],
    /// The last price is on it.
    pub last: bool,
}

/// The width of the user's own orders' columns.
const MINE: f32 = 42.0;
/// The width of the price column.
const PRICE: f32 = 86.0;
/// How tall a row is.
const ROW: f32 = 22.0;

/// The ladder `ladder` holds, for the widget `key`.
pub(super) fn draw(key: String, ladder: Memo<Ladder>) -> AnyElement {
    let empty = computed(move || ladder.with(|l| l.empty.clone()));
    let k = key.clone();
    view()
        .test_id("ladder")
        .size_full()
        .flex_col()
        .child(top(&key, ladder))
        .child(dynamic(move || match empty.get() {
            Some(words) => text(words)
                .test_id("ladder-none")
                .px_3()
                .py_4()
                .text_center()
                .text_xs()
                .text_color(move || theme().muted_foreground)
                .into_element(),
            None => rows(&k, ladder),
        }))
        .child(foot(&key, ladder))
        .into_element()
}

/// The instrument and its price, then what a press orders.
fn top(key: &str, ladder: Memo<Ladder>) -> AnyElement {
    let get = move |pick: fn(&Ladder) -> String| move || ladder.with(pick);
    let quiet = move |pick: fn(&Ladder) -> String| {
        text(get(pick))
            .text_xs()
            .text_color(move || theme().muted_foreground)
    };
    let picker = computed(move || ladder.with(|l| l.picker.clone()));
    let change_tone = computed(move || ladder.with(|l| l.change_tone));
    let held = computed(move || ladder.with(|l| l.holds));
    let products = computed(move || ladder.with(|l| l.products.clone()));
    let spans = computed(move || ladder.with(|l| l.spans.clone()));
    let switch = computed(move || ladder.with(|l| (l.on, l.on_label.clone())));
    let steps = computed(move || ladder.with(|l| (l.lots_name.clone(), l.fewer, l.more)));
    let pills = |key: &str, choices: Memo<Option<Choices>>| {
        let key = key.to_owned();
        dynamic(move || {
            view()
                .flex_row()
                .children(choices.get().map(|row| options::choices(&key, row)))
                .into_element()
        })
    };
    let step = |key: &str, glyph: Glyph, by: i32| {
        let key = key.to_owned();
        dynamic(move || {
            let (name, fewer, more) = steps.get();
            let (sign, enabled) = if by < 0 {
                ("\u{2212}", fewer)
            } else {
                ("+", more)
            };
            let dial = options::Dial::Lots;
            glyph_button(
                &key,
                glyph,
                format!("{name} {sign}"),
                enabled,
                Action::Nudge { dial, by },
            )
        })
    };
    let k_lots = key.to_owned();
    let k_switch = key.to_owned();
    view()
        .flex_none()
        .px_3()
        .pt_3()
        .pb_2()
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(pills(key, picker))
                .child(
                    view()
                        .flex_row()
                        .items_baseline()
                        .gap_2()
                        .child(
                            text(get(|l| l.ltp.clone()))
                                .test_id("ladder-ltp")
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .font_family(numbers)
                                .tabular_nums()
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            text(get(|l| l.change.clone()))
                                .text_xs()
                                .font_family(numbers)
                                .tabular_nums()
                                .text_color(move || ink(change_tone.get())),
                        ),
                ),
        )
        // Always one line, so that the rows under it never move when a
        // position opens or closes.
        .child(
            text(get(|l| l.held.clone()))
                .test_id("ladder-held")
                .number_of_lines(1)
                .text_xs()
                .font_family(numbers)
                .text_color(move || {
                    if held.get() {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(quiet(|l| l.lots_name.clone()))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .h(px(size::PILL))
                        .px_1()
                        .rounded_full()
                        .bg(move || token(LOOK_TOKENS.pill))
                        .child(step(key, Glyph::Minus, -1))
                        .child(
                            input()
                                .test_id("ladder-lots")
                                .value(get(|l| l.lots.clone()))
                                .keyboard_type(KeyboardType::Number)
                                .w(px(44.0))
                                .h(px(22.0))
                                .text_sm()
                                .text_center()
                                .font_family(numbers)
                                .text_color(move || theme().foreground)
                                .on_change(move |typed: &str| {
                                    let (id, text) = (LOTS.to_owned(), typed.to_owned());
                                    post(&k_lots, Action::Field { id, text });
                                }),
                        )
                        .child(step(key, Glyph::Plus, 1)),
                )
                .child(pills(key, products))
                .child(pills(key, spans))
                .child(dynamic(move || {
                    let (on, label) = switch.get();
                    let key = k_switch.clone();
                    view()
                        .flex_row()
                        .child(toggle_pill("ladder-one-press", label, on, move || {
                            let id = ONE_PRESS.to_owned();
                            post(&key, Action::Check { id, on: !on });
                        }))
                        .into_element()
                })),
        )
        .child(quiet(|l| l.note.clone()).test_id("ladder-note"))
        .into_element()
}

/// The headings over the rows.
fn rows(key: &str, ladder: Memo<Ladder>) -> AnyElement {
    let columns = computed(move || ladder.with(|l| l.columns.clone()));
    let keys = computed(move || {
        ladder.with(|l| {
            l.rungs
                .iter()
                .map(|rung| rung.key.clone())
                .collect::<Vec<_>>()
        })
    });
    let key = key.to_owned();
    view()
        .flex_1()
        .min_h_0()
        .flex_col()
        .child(dynamic(move || {
            let columns = columns.get();
            let head = |i: usize| {
                text(columns.get(i).cloned().unwrap_or_default())
                    .text_size(px(10.0))
                    .text_color(move || theme().muted_foreground)
            };
            view()
                .flex_none()
                .flex_row()
                .px_2()
                .py_1()
                .child(head(0).w(px(MINE)).text_center())
                .child(head(1).flex_1().text_right().pr_2())
                .child(head(2).w(px(PRICE)).text_center())
                .child(head(3).flex_1().pl_2())
                .child(head(4).w(px(MINE)).text_center())
                .into_element()
        }))
        .child(
            scroll()
                .test_id("ladder-rows")
                .flex_1()
                .min_h_0()
                .child(each(
                    move || keys.get(),
                    |at: &String| at.clone(),
                    move |at, _| rung(&key, ladder, at.get_untracked()),
                )),
        )
        .into_element()
}

/// The row of the price `at`, following its own figures.
fn rung(key: &str, ladder: Memo<Ladder>, at: String) -> AnyElement {
    let price = at.clone();
    let one = computed(move || {
        ladder.with(|l| {
            let one = l.rungs.iter().find(|rung| rung.key == at);
            one.cloned().unwrap_or_default()
        })
    });
    let last = computed(move || one.with(|r| r.last));
    view()
        .test_id(&format!("ladder-{price}"))
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(ROW))
        .px_2()
        .child(mine(key, one, Side::Buy, &price))
        .child(units(key, ladder, one, Side::Buy, &price))
        .child(
            view()
                .w(px(PRICE))
                .h_full()
                .justify_center()
                .bg(move || {
                    if last.get() {
                        token(LOOK_TOKENS.pill_hover)
                    } else {
                        token(LOOK_TOKENS.card)
                    }
                })
                .child(
                    text(move || one.with(|r| r.price.clone()))
                        .text_center()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || theme().foreground),
                ),
        )
        .child(units(key, ladder, one, Side::Sell, &price))
        .child(mine(key, one, Side::Sell, &price))
        .into_element()
}

const fn tone_of(side: Side) -> Tone {
    match side {
        Side::Buy => Tone::Up,
        Side::Sell => Tone::Down,
    }
}

const fn name_of(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

/// The units on one side of a price, over their bar; a press orders there.
fn units(key: &str, ladder: Memo<Ladder>, one: Memo<Rung>, side: Side, price: &str) -> AnyElement {
    let buy = side == Side::Buy;
    let tone = tone_of(side);
    let on = computed(move || ladder.with(|l| l.on));
    let name = computed(move || one.with(|r| r.names[usize::from(!buy)].clone()));
    let (key, price) = (key.to_owned(), price.to_owned());
    let fill = move || {
        let part = one.with(|r| if buy { r.bid_fill } else { r.ask_fill });
        relative(part)
    };
    view()
        .flex_1()
        .h_full()
        .relative()
        .child(
            view()
                .absolute()
                .top(px(1.0))
                .bottom(px(1.0))
                .when(buy, |v| v.right(px(0.0)))
                .when(!buy, |v| v.left(px(0.0)))
                .w(fill)
                .bg(move || ink(tone).opacity(0.16)),
        )
        .child(dynamic(move || {
            // Made again only when the switch or the count to order changes.
            let (on, name) = (on.get(), name.get());
            let (key, price) = (key.clone(), price.clone());
            button()
                .test_id(&format!("ladder-{}-{price}", name_of(side)))
                .accessibility_label(name)
                .disabled(!on)
                .size_full()
                .justify_center()
                .when(on, |b| {
                    b.hover(|s| s.bg(move || ink(tone).opacity(0.28)))
                        .active(|s| s.bg(move || ink(tone).opacity(0.45)))
                })
                .on_press(move || {
                    let price = price.clone();
                    post(&key, Action::Rung { side, price });
                })
                .child(
                    text(move || one.with(|r| if buy { r.bid.clone() } else { r.ask.clone() }))
                        .w_full()
                        .px_2()
                        .when(buy, |t| t.text_right())
                        .text_xs()
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || ink(tone)),
                )
                .into_element()
        }))
        .into_element()
}

/// The user's own orders on one side of a price; a press cancels them.
fn mine(key: &str, one: Memo<Rung>, side: Side, price: &str) -> AnyElement {
    let buy = side == Side::Buy;
    let tone = tone_of(side);
    let held = computed(move || {
        one.with(|r| {
            let words = if buy { &r.buys } else { &r.sells };
            (!words.is_empty()).then(|| (words.clone(), r.names[2 + usize::from(!buy)].clone()))
        })
    });
    let (key, price) = (key.to_owned(), price.to_owned());
    view()
        .w(px(MINE))
        .h_full()
        .px_0p5()
        .justify_center()
        .child(dynamic(move || {
            let Some((words, name)) = held.get() else {
                return view().into_element();
            };
            let (key, price) = (key.clone(), price.clone());
            button()
                .test_id(&format!("ladder-cancel-{}-{price}", name_of(side)))
                .accessibility_label(name.clone())
                .tooltip(text(name))
                .w_full()
                .h(px(18.0))
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(move || ink(tone))
                .hover(|s| s.opacity(0.8))
                .on_press(move || {
                    let price = price.clone();
                    post(&key, Action::RungCancel { side, price });
                })
                .child(
                    text(format!("{words} \u{d7}"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(numbers)
                        .text_color(move || theme().background),
                )
                .into_element()
        }))
        .into_element()
}

/// Both sides of the book against each other, and the buttons for the whole
/// ladder.
fn foot(key: &str, ladder: Memo<Ladder>) -> AnyElement {
    let share = computed(move || ladder.with(|l| l.bid_share));
    let words = computed(move || ladder.with(|l| l.shares.clone()));
    let buttons = computed(move || {
        ladder.with(|l| {
            let shown = l.empty.is_none();
            (shown.then(|| l.centre.clone()), l.cancel_all.clone())
        })
    });
    let outside = computed(move || ladder.with(|l| l.outside.clone()));
    let key = key.to_owned();
    let side = move |pick: fn(&(String, String, String)) -> String, tone: Tone| {
        text(move || words.with(pick))
            .text_xs()
            .font_family(numbers)
            .text_color(move || ink(tone))
    };
    view()
        .flex_none()
        .px_3()
        .py_2()
        .gap_2()
        .border_t_1()
        .border_color(move || theme().border)
        .child(dynamic(move || {
            if share.with(Option::is_none) {
                return view().into_element();
            }
            view()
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
                                .w(move || relative(share.get().unwrap_or(0.5)))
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
                        .justify_between()
                        .child(side(|w| w.0.clone(), Tone::Up))
                        .child(side(|w| w.1.clone(), Tone::Muted))
                        .child(side(|w| w.2.clone(), Tone::Down)),
                )
                .into_element()
        }))
        .child(dynamic(move || {
            let (centre, cancel) = buttons.get();
            let press = |id: &'static str, words: String| {
                let key = key.clone();
                button()
                    .test_id(&format!("ladder-{id}"))
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .h(px(size::PILL))
                    .px_3()
                    .rounded_full()
                    .bg(move || token(LOOK_TOKENS.pill))
                    .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
                    .on_press(move || post(&key, Action::Press { id: id.to_owned() }))
                    .child(pill_words(words, move || theme().foreground))
            };
            view()
                .flex_row()
                .gap_2()
                .children(centre.map(|words| press(CENTRE, words)))
                .children(cancel.map(|words| press(CANCEL_ALL, words)))
                .into_element()
        }))
        .child(dynamic(move || {
            view()
                .children(outside.get().map(|words| {
                    text(words)
                        .text_xs()
                        .text_color(move || theme().muted_foreground)
                }))
                .into_element()
        }))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_press_names_its_side_and_price() {
        assert_eq!(
            serde_json::to_value(Action::Rung {
                side: Side::Sell,
                price: "24000.05".into()
            })
            .unwrap(),
            json!({ "action": "rung", "side": "sell", "price": "24000.05" })
        );
    }

    #[test]
    fn one_press_orders_are_off_unless_the_host_says_so() {
        assert!(!Ladder::default().on);
    }
}
