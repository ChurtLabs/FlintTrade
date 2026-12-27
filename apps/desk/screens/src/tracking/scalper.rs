//! The Scalper on NSH: the call's, the future's and the put's charts side
//! by side over a two-sided order panel.
//!
//! Each side's card has its option's name and price, the strike buttons,
//! Buy and Sell and its lots; the middle says the mode in effect and
//! whether the hotkeys are on. A press only asks the host: the host hands
//! every order, from a button or a hotkey, to its order gate, which
//! decides. With the hotkeys on (they are off until the host says
//! otherwise), Shift with an arrow key buys or sells while the widget has
//! the keyboard ([`hotkey`]); a key the system repeats while it is held
//! sends nothing more, and a lots or note field being typed in keeps its
//! keys.

use nsh_base::{button, input, theme};
use nsh_core::keyboard::KeyEvent;
pub use nsh_core::keymap::Modifiers;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::candles::{self, CandleChart};
use super::options::{self, glyph_button};
use super::order_note::{self, OrderNote};
use super::{Action, Tone, foot_note, ink, numbers, post};

/// The call or the put.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Leg {
    /// The call.
    #[default]
    Call,
    /// The put.
    Put,
}

/// Buy or sell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// Buy.
    #[default]
    Buy,
    /// Sell.
    Sell,
}

/// What the Scalper shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scalper {
    /// The Practice banner, in Practice.
    #[serde(default)]
    pub banner: Option<String>,
    /// The options' expiry, in words.
    pub expiry: String,
    /// The call's, the future's and the put's charts.
    pub charts: Vec<ScalperChart>,
    /// The call's and the put's cards.
    pub cards: Vec<Card>,
    /// The mode in effect.
    pub mode: String,
    /// What the mode means.
    pub mode_detail: String,
    /// The hotkeys are on.
    pub hotkeys: bool,
    /// Whether they are, in words.
    pub hotkeys_line: String,
    /// Why the user places the orders, for the decision model.
    #[serde(default)]
    pub note: OrderNote,
    /// The note at the foot.
    pub foot: String,
}

/// One of the Scalper's charts, under its name and price.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScalperChart {
    /// Its name and price.
    pub label: String,
    /// The chart; none while the market has no price for it.
    pub chart: Option<CandleChart>,
    /// What shows in place of the chart.
    pub no_price: String,
}

/// One side's order card.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    /// Which side.
    pub leg: Leg,
    /// The option's name.
    pub name: String,
    /// Its price, or that there is none.
    pub price: String,
    /// The words on Buy.
    pub buy: String,
    /// The words on Sell.
    pub sell: String,
    /// Buy's hotkey, while the hotkeys are on.
    #[serde(default)]
    pub buy_keys: Option<String>,
    /// Sell's hotkey, while the hotkeys are on.
    #[serde(default)]
    pub sell_keys: Option<String>,
    /// What the strike buttons do, in words: down, to the money, up.
    pub strike_names: [String; 3],
    /// The words on the to-the-money button.
    pub atm: String,
    /// The lots.
    pub lots: String,
    /// The lots field's name.
    pub lots_name: String,
    /// Fewer lots can be asked for.
    pub fewer: bool,
    /// More lots can be asked for.
    pub more: bool,
    /// The lots and the lot size, in words.
    pub lots_line: String,
    /// What the lots cost at the price, when both are known.
    pub value: String,
}

/// The order a key asks for, if any: only with the hotkeys on, only Shift
/// with an arrow and no other modifier, never a key the system repeats
/// while it is held.
#[must_use]
pub fn hotkey(on: bool, key: &str, modifiers: Modifiers, repeat: bool) -> Option<(Leg, Side)> {
    if !on || repeat {
        return None;
    }
    let m = modifiers;
    if !m.shift || m.ctrl || m.alt || m.cmd {
        return None;
    }
    match key {
        "ArrowUp" => Some((Leg::Call, Side::Buy)),
        "ArrowLeft" => Some((Leg::Call, Side::Sell)),
        "ArrowDown" => Some((Leg::Put, Side::Buy)),
        "ArrowRight" => Some((Leg::Put, Side::Sell)),
        _ => None,
    }
}

/// The Scalper `scalper` holds, for the widget `key`.
pub(super) fn draw(key: String, scalper: Memo<Scalper>) -> AnyElement {
    let me = element_ref();
    let banner = computed(move || scalper.with(|s| s.banner.clone()));
    let expiry = computed(move || scalper.with(|s| s.expiry.clone()));
    let hotkeys = computed(move || scalper.with(|s| s.hotkeys));
    let centre = computed(move || {
        scalper.with(|s| {
            (
                s.mode.clone(),
                s.mode_detail.clone(),
                s.hotkeys,
                s.hotkeys_line.clone(),
            )
        })
    });
    let foot = computed(move || scalper.with(|s| s.foot.clone()));
    let note = computed(move || scalper.with(|s| s.note.clone()));
    let k_keys = key.clone();
    let k_note = key.clone();
    let chart = |place: usize| {
        let key = key.clone();
        let one =
            computed(move || scalper.with(|s| s.charts.get(place).cloned().unwrap_or_default()));
        chart_column(key, one, me)
    };
    let card_at = |place: usize| {
        let one =
            computed(move || scalper.with(|s| s.cards.get(place).cloned().unwrap_or_default()));
        // Drawn again only if the side changes, which it does not.
        let leg = computed(move || one.with(|c| c.leg));
        let key = key.clone();
        dynamic(move || {
            leg.get();
            card(key.clone(), one)
        })
    };
    view()
        .test_id("scalper")
        .element_ref(&me)
        .size_full()
        .flex_col()
        .focusable(true)
        .on_press(move || me.focus())
        .on_key_down(move |e: &KeyEvent| {
            if let Some((leg, side)) =
                hotkey(hotkeys.get_untracked(), &e.key, e.modifiers, e.repeat)
            {
                post(
                    &k_keys,
                    Action::Trade {
                        leg,
                        side,
                        hotkey: true,
                    },
                );
            }
        })
        .child(dynamic(move || banner.get().map(options::banner)))
        .child(
            text(move || expiry.get())
                .flex_none()
                .px_2()
                .py_1()
                .text_xs()
                .border_b_1()
                .border_color(move || theme().border)
                .text_color(move || theme().muted_foreground),
        )
        .child(
            view()
                .flex_1()
                .min_h_0()
                .flex_row()
                .gap_1()
                .child(chart(0))
                .child(chart(1))
                .child(chart(2)),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_stretch()
                .p_1()
                .gap_1()
                .border_t_1()
                .border_color(move || theme().border)
                .child(card_at(0))
                .child(dynamic(move || {
                    let (mode, detail, on, line) = centre.get();
                    middle(mode, detail, on, line)
                }))
                .child(card_at(1)),
        )
        .child(order_note::draw(k_note, note).flex_none().px_2().py_1())
        .child(foot_note(move || foot.get()))
        .into_element()
}

/// One chart under its name and price, or why there is none.
fn chart_column(key: String, one: Memo<ScalperChart>, me: ElementRef) -> AnyElement {
    let label = computed(move || one.with(|c| c.label.clone()));
    let shown = computed(move || one.with(|c| c.chart.is_some()));
    view()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex_col()
        .child(
            text(move || label.get())
                .flex_none()
                .px_2()
                .py_0p5()
                .text_xs()
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || theme().muted_foreground),
        )
        .child(dynamic(move || {
            if shown.get() {
                let first = one.with_untracked(|c| c.chart.clone()).unwrap_or_default();
                return candles::draw_chart(
                    key.clone(),
                    computed(move || one.with(|c| c.chart.clone()).unwrap_or(first.clone())),
                    Some(me),
                );
            }
            view()
                .flex_1()
                .items_center()
                .justify_center()
                .child(
                    text(move || one.with(|c| c.no_price.clone()))
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .into_element()
        }))
        .into_element()
}

/// The middle of the order panel: the mode and the hotkeys' state.
fn middle(mode: String, detail: String, on: bool, line: String) -> AnyElement {
    view()
        .w(px(220.0))
        .flex_none()
        .p_2()
        .gap_1p5()
        .items_center()
        .justify_center()
        .child(
            text(mode)
                .test_id("scalper-mode")
                .tooltip(text(detail))
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .bg(move || ink(Tone::Warn))
                .text_color(move || theme().background),
        )
        .child(
            text(line)
                .test_id("scalper-hotkeys")
                .text_xs()
                .text_center()
                .text_color(move || {
                    if on {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .into_element()
}

/// One side's card: drawn once, its words and figures following the host.
fn card(key: String, one: Memo<Card>) -> AnyElement {
    let leg = one.with_untracked(|c| c.leg);
    let name = computed(move || one.with(|c| c.name.clone()));
    let price = computed(move || one.with(|c| c.price.clone()));
    let lots = computed(move || one.with(|c| c.lots.clone()));
    let lots_line = computed(move || one.with(|c| c.lots_line.clone()));
    let value = computed(move || one.with(|c| c.value.clone()));
    let sides = computed(move || {
        one.with(|c| {
            (
                c.buy.clone(),
                c.sell.clone(),
                c.buy_keys.clone(),
                c.sell_keys.clone(),
            )
        })
    });
    let strikes = computed(move || one.with(|c| (c.strike_names.clone(), c.atm.clone())));
    let steps = computed(move || one.with(|c| (c.lots_name.clone(), c.fewer, c.more)));
    let (k1, k2, k3, k4, k5, k6) = (
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
        key,
    );
    view()
        .test_id(&format!("scalper-card-{}", leg_name(leg)))
        .flex_1()
        .min_w_0()
        .p_2()
        .gap_1p5()
        .rounded_md()
        .border_1()
        .border_color(move || theme().border)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                    text(move || name.get())
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(numbers)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(move || price.get())
                        .test_id(&format!("scalper-{}-price", leg_name(leg)))
                        .text_sm()
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || theme().foreground),
                )
                .child(view().flex_1())
                .child(dynamic(move || {
                    let ([down, money, up], atm) = strikes.get();
                    let k = k1.clone();
                    view()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(glyph_button(
                            &k,
                            "\u{2212}",
                            down,
                            true,
                            Action::Strike { leg, steps: -1 },
                        ))
                        .child(
                            button()
                                .accessibility_label(money)
                                .px_1()
                                .rounded_sm()
                                .hover(|s| s.bg(move || theme().accent))
                                .on_press({
                                    let k = k.clone();
                                    move || post(&k, Action::Strike { leg, steps: 0 })
                                })
                                .child(text(atm).text_xs().text_color(move || theme().foreground)),
                        )
                        .child(glyph_button(
                            &k,
                            "+",
                            up,
                            true,
                            Action::Strike { leg, steps: 1 },
                        ))
                        .into_element()
                })),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(dynamic(move || {
                    let (buy, _, keys, _) = sides.get();
                    side_button(&k2, leg, Side::Buy, buy, keys)
                }))
                .child(
                    view()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap_0p5()
                        .child(dynamic(move || {
                            let (name, fewer, _) = steps.get();
                            glyph_button(
                                &k3,
                                "\u{2212}",
                                format!("{name} \u{2212}"),
                                fewer,
                                Action::LotsBy { leg, by: -1 },
                            )
                        }))
                        .child(
                            input()
                                .test_id(&format!("scalper-{}-lots", leg_name(leg)))
                                .value(move || lots.get())
                                .keyboard_type(KeyboardType::Number)
                                .w(px(56.0))
                                .h(px(24.0))
                                .px_2()
                                .rounded_md()
                                .border_1()
                                .border_color(move || theme().input)
                                .text_xs()
                                .text_center()
                                .font_family(numbers)
                                .text_color(move || theme().foreground)
                                .on_change(move |typed: &str| {
                                    post(
                                        &k4,
                                        Action::Lots {
                                            leg,
                                            text: typed.to_owned(),
                                        },
                                    );
                                }),
                        )
                        .child(dynamic(move || {
                            let (name, _, more) = steps.get();
                            glyph_button(
                                &k5,
                                "+",
                                format!("{name} +"),
                                more,
                                Action::LotsBy { leg, by: 1 },
                            )
                        })),
                )
                .child(dynamic(move || {
                    let (_, sell, _, keys) = sides.get();
                    side_button(&k6, leg, Side::Sell, sell, keys)
                })),
        )
        .child(
            view()
                .flex_row()
                .justify_between()
                .child(
                    text(move || lots_line.get())
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(move || value.get())
                        .test_id(&format!("scalper-{}-value", leg_name(leg)))
                        .text_xs()
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .into_element()
}

/// Buy or Sell on one side's card, with its hotkey as its tip while the
/// hotkeys are on.
fn side_button(key: &str, leg: Leg, side: Side, words: String, keys: Option<String>) -> AnyElement {
    let key = key.to_owned();
    let tone = match side {
        Side::Buy => Tone::Up,
        Side::Sell => Tone::Down,
    };
    button()
        .test_id(&format!("scalper-{}-{}", leg_name(leg), side_name(side)))
        .accessibility_label(words.clone())
        .when_some(keys, |b, keys| b.tooltip(text(keys)))
        .flex_1()
        .h(px(28.0))
        .items_center()
        .justify_center()
        .rounded_md()
        .bg(move || ink(tone))
        .active(|s| s.opacity(0.8))
        .on_press(move || {
            post(
                &key,
                Action::Trade {
                    leg,
                    side,
                    hotkey: false,
                },
            );
        })
        .child(
            text(words)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().background),
        )
        .into_element()
}

const fn leg_name(leg: Leg) -> &'static str {
    match leg {
        Leg::Call => "call",
        Leg::Put => "put",
    }
}

const fn side_name(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shift() -> Modifiers {
        Modifiers {
            shift: true,
            ..Modifiers::default()
        }
    }

    #[test]
    fn shift_and_an_arrow_buy_and_sell_the_call_and_the_put() {
        for (key, order) in [
            ("ArrowUp", (Leg::Call, Side::Buy)),
            ("ArrowLeft", (Leg::Call, Side::Sell)),
            ("ArrowDown", (Leg::Put, Side::Buy)),
            ("ArrowRight", (Leg::Put, Side::Sell)),
        ] {
            assert_eq!(hotkey(true, key, shift(), false), Some(order), "{key}");
        }
    }

    #[test]
    fn hotkeys_off_repeats_and_other_keys_send_nothing() {
        assert_eq!(hotkey(false, "ArrowUp", shift(), false), None);
        assert_eq!(hotkey(true, "ArrowUp", shift(), true), None);
        assert_eq!(hotkey(true, "ArrowUp", Modifiers::default(), false), None);
        for extra in [
            Modifiers {
                ctrl: true,
                ..shift()
            },
            Modifiers {
                alt: true,
                ..shift()
            },
            Modifiers {
                cmd: true,
                ..shift()
            },
        ] {
            assert_eq!(hotkey(true, "ArrowUp", extra, false), None);
        }
        assert_eq!(hotkey(true, "a", shift(), false), None);
        assert_eq!(hotkey(true, "PageUp", shift(), false), None);
        // The hotkeys are off unless the host says so.
        assert!(!Scalper::default().hotkeys);
    }

    #[test]
    fn a_trade_names_its_leg_side_and_source_in_words() {
        assert_eq!(
            serde_json::to_value(Action::Trade {
                leg: Leg::Put,
                side: Side::Sell,
                hotkey: false
            })
            .unwrap(),
            json!({ "action": "trade", "leg": "put", "side": "sell", "hotkey": false })
        );
        assert_eq!(
            serde_json::to_value(Action::Lots {
                leg: Leg::Call,
                text: "12".into()
            })
            .unwrap(),
            json!({ "action": "lots", "leg": "call", "text": "12" })
        );
    }
}
