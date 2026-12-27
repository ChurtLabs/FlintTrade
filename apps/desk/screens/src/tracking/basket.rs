//! The basket widget: the legs the option chain and the strategy builder
//! gathered, each editable (buy or sell; call, put or the future; strike;
//! expiry; lots), the multiplier, the net premium at market, and Clear and
//! Place basket.
//!
//! Each leg is kept by its id: a tick changes its price in place. Every
//! press asks the host: an edit changes the shared basket, and Place
//! basket asks the host to hand each leg to its order gate, which decides.
//! Nothing here places an order itself.

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{self, Figure, LegEdit, Stepper};
use super::order_note::{self, OrderNote};
use super::{Action, Tone, foot_note, ink, numbers, post};

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Basket {
    /// The Practice banner.
    pub banner: Option<String>,
    /// The column headings: side, instrument, strike, expiry, lots, price.
    pub columns: Vec<String>,
    /// The legs.
    pub legs: Vec<LegRow>,
    /// The multiplier.
    pub multiplier: Stepper,
    /// The net premium.
    pub premium: Figure,
    /// Why the user places it, for the decision model.
    #[serde(default)]
    pub note: OrderNote,
    /// The words on the clear button.
    pub clear: String,
    /// The words on the place button.
    pub place: String,
    /// The note at the foot.
    pub foot: String,
}

/// One leg.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegRow {
    /// The leg's id in the basket: what keeps its row and what a press
    /// names.
    pub id: u64,
    /// Buy or Sell.
    pub side: String,
    /// It buys.
    pub buy: bool,
    /// CE, PE or FUT.
    pub kind: String,
    /// The strike; none for the future.
    pub strike: Option<String>,
    /// The expiry; none for the future.
    pub expiry: Option<String>,
    /// Why the leg cannot be placed yet, when it is on a later expiry.
    pub later: Option<String>,
    /// The lots, with the multiplier.
    pub lots: String,
    /// A lot fewer can be pressed.
    pub fewer: bool,
    /// The price at market.
    pub price: String,
    /// The price's colour.
    pub tone: Tone,
    /// What the strike's, lots' and remove buttons do, in words.
    pub names: LegNames,
}

/// What a leg's small buttons do, in words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegNames {
    /// A strike lower and higher.
    pub strike: (String, String),
    /// A lot fewer and more.
    pub lots: (String, String),
    /// Out of the basket.
    pub remove: String,
}

/// The widths of the columns, as the GPUI Kit widget had them.
const SIDE_W: f32 = 44.0;
const STRIKE_W: f32 = 124.0;
const EXPIRY_W: f32 = 96.0;
const LOTS_W: f32 = 96.0;

/// The basket `basket` holds, for the widget `key`.
pub(super) fn draw(key: String, basket: Memo<Basket>) -> AnyElement {
    let (k1, k2, k_note) = (key.clone(), key.clone(), key);
    let note = computed(move || basket.with(|b| b.note.clone()));
    let banner = computed(move || basket.with(|b| b.banner.clone()));
    let columns = computed(move || basket.with(|b| b.columns.clone()));
    let legs = computed(move || basket.with(|b| b.legs.clone()));
    let foot = computed(move || {
        basket.with(|b| {
            (
                b.multiplier.clone(),
                b.premium.clone(),
                b.clear.clone(),
                b.place.clone(),
            )
        })
    });
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || banner.get().map(options::banner)))
        .child(
            scroll().test_id("basket-legs").flex_1().min_h_0().child(
                scroll().horizontal().child(
                    view()
                        .min_w(px(560.0))
                        .child(dynamic(move || header(&columns.get())))
                        .child(each(
                            move || legs.get(),
                            |l: &LegRow| l.id,
                            move |leg, _| leg_row(k1.clone(), leg),
                        )),
                ),
            ),
        )
        .child(order_note::draw(k_note, note).flex_none().px_2().py_1())
        .child(dynamic(move || {
            let (multiplier, premium, clear, place) = foot.get();
            let (kc, kp) = (k2.clone(), k2.clone());
            options::row()
                .flex_none()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(move || theme().border)
                .child(options::stepper(&k2, multiplier))
                .child(options::figure(premium))
                .child(view().flex_1())
                .child(
                    button()
                        .test_id("basket-clear")
                        .rounded_md()
                        .px_3()
                        .py_1()
                        .hover(|s| s.bg(move || theme().accent))
                        .on_press(move || post(&kc, Action::ClearBasket))
                        .child(text(clear).text_sm().text_color(move || theme().foreground)),
                )
                .child(
                    button()
                        .test_id("basket-place")
                        .rounded_md()
                        .px_3()
                        .py_1()
                        .bg(move || theme().primary)
                        .active(|s| s.opacity(0.8))
                        .on_press(move || post(&kp, Action::PlaceBasket))
                        .child(
                            text(place)
                                .text_sm()
                                .text_color(move || theme().primary_foreground),
                        ),
                )
                .into_element()
        }))
        .child(foot_note(move || basket.with(|b| b.foot.clone())))
        .into_element()
}

/// A cell `width` wide, or taking the room left when `None`.
fn column(width: Option<f32>) -> View {
    match width {
        Some(w) => view().w(px(w)).flex_none(),
        None => view().flex_1().min_w(px(72.0)),
    }
}

/// The column headings.
fn header(columns: &[String]) -> AnyElement {
    let at = |i: usize| columns.get(i).cloned().unwrap_or_default();
    let head = |words: String| {
        text(words)
            .text_xs()
            .text_color(move || theme().muted_foreground)
    };
    view()
        .flex_row()
        .gap_1()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(move || theme().border)
        .child(column(Some(SIDE_W)).child(head(at(0))))
        .child(column(Some(SIDE_W)).child(head(at(1))))
        .child(column(Some(STRIKE_W)).items_center().child(head(at(2))))
        .child(column(Some(EXPIRY_W)).child(head(at(3))))
        .child(column(Some(LOTS_W)).items_center().child(head(at(4))))
        .child(column(None).items_end().child(head(at(5))))
        .child(column(Some(28.0)))
        .into_element()
}

/// One leg's row, following its own figures.
fn leg_row(key: String, leg: ReadSignal<LegRow>) -> AnyElement {
    let id = leg.with_untracked(|l| l.id);
    let edit = move |e: LegEdit| Action::EditLeg { id, edit: e };
    let (k1, k2, k3) = (key.clone(), key.clone(), key.clone());
    view()
        .test_id(&format!("basket-leg-{id}"))
        .flex_row()
        .items_center()
        .gap_1()
        .px_2()
        .py_0p5()
        .child(
            button()
                .test_id(&format!("basket-side-{id}"))
                .w(px(SIDE_W))
                .rounded_sm()
                .py_0p5()
                .items_center()
                .bg(move || {
                    ink(if leg.with(|l| l.buy) {
                        Tone::Up
                    } else {
                        Tone::Down
                    })
                })
                .on_press(move || post(&k1, edit(LegEdit::FlipSide)))
                .child(
                    text(move || leg.with(|l| l.side.clone()))
                        .text_xs()
                        .text_color(move || theme().primary_foreground),
                ),
        )
        .child(
            button()
                .test_id(&format!("basket-kind-{id}"))
                .w(px(SIDE_W))
                .rounded_sm()
                .py_0p5()
                .items_center()
                .border_1()
                .border_color(move || theme().border)
                .on_press(move || post(&k2, edit(LegEdit::NextKind)))
                .child(
                    text(move || leg.with(|l| l.kind.clone()))
                        .text_xs()
                        .text_color(move || theme().foreground),
                ),
        )
        .child(dynamic(move || {
            let l = leg.get();
            let key = key.clone();
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(column(Some(STRIKE_W)).flex_row().items_center().children(
                    l.strike.clone().map(|strike| {
                        view()
                            .flex_1()
                            .flex_row()
                            .items_center()
                            .child(options::glyph_button(
                                &key,
                                "\u{2212}",
                                l.names.strike.0.clone(),
                                true,
                                edit(LegEdit::Strike { by: -1 }),
                            ))
                            .child(
                                text(strike)
                                    .flex_1()
                                    .text_center()
                                    .text_sm()
                                    .font_family(numbers)
                                    .text_color(move || theme().foreground),
                            )
                            .child(options::glyph_button(
                                &key,
                                "+",
                                l.names.strike.1.clone(),
                                true,
                                edit(LegEdit::Strike { by: 1 }),
                            ))
                    }),
                ))
                .child(
                    column(Some(EXPIRY_W)).children(l.expiry.clone().map(|expiry| {
                        let k = key.clone();
                        let later = l.later.clone();
                        let muted = later.is_some();
                        button()
                            .rounded_sm()
                            .px_1()
                            .hover(|s| s.bg(move || theme().accent))
                            .when_some(later, |b, why| b.tooltip(text(why)))
                            .on_press(move || post(&k, edit(LegEdit::NextExpiry)))
                            .child(text(expiry).text_xs().text_color(move || {
                                if muted {
                                    theme().muted_foreground
                                } else {
                                    theme().foreground
                                }
                            }))
                    })),
                )
                .child(
                    column(Some(LOTS_W))
                        .flex_row()
                        .items_center()
                        .child(options::glyph_button(
                            &key,
                            "\u{2212}",
                            l.names.lots.0.clone(),
                            l.fewer,
                            edit(LegEdit::Lots { by: -1 }),
                        ))
                        .child(
                            text(l.lots.clone())
                                .flex_1()
                                .text_center()
                                .text_sm()
                                .font_family(numbers)
                                .text_color(move || theme().foreground),
                        )
                        .child(options::glyph_button(
                            &key,
                            "+",
                            l.names.lots.1.clone(),
                            true,
                            edit(LegEdit::Lots { by: 1 }),
                        )),
                )
                .into_element()
        }))
        .child(
            column(None).items_end().child(
                text(move || leg.with(|l| l.price.clone()))
                    .test_id(&format!("basket-price-{id}"))
                    .text_sm()
                    .font_family(numbers)
                    .tabular_nums()
                    .text_color(move || ink(leg.with(|l| l.tone))),
            ),
        )
        .child(dynamic(move || {
            let name = leg.with(|l| l.names.remove.clone());
            options::glyph_button(&k3, "\u{d7}", name, true, edit(LegEdit::Remove))
        }))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracking::options::Dial;

    #[test]
    fn a_basket_round_trips_through_json() {
        let basket = Basket {
            banner: Some("Practice".into()),
            columns: vec!["Side".into()],
            legs: vec![LegRow {
                id: 3,
                side: "Sell".into(),
                kind: "CE".into(),
                strike: Some("24,000".into()),
                price: "120.50".into(),
                tone: Tone::Down,
                ..LegRow::default()
            }],
            multiplier: Stepper {
                dial: Dial::Multiplier,
                label: "Multiplier".into(),
                value: "×1".into(),
                down: false,
                up: true,
                names: None,
            },
            premium: Figure::new("Net premium", "Credit ₹6,018.75"),
            note: OrderNote::default(),
            clear: "Clear".into(),
            place: "Place basket (1)".into(),
            foot: String::new(),
        };
        let json = serde_json::to_value(&basket).unwrap();
        assert_eq!(serde_json::from_value::<Basket>(json).unwrap(), basket);
    }
}
