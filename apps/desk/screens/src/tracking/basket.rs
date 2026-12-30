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

use super::charges::{self, Charges};
use super::options::{self, Figure, LegEdit, Stepper};
use super::order_note::{self, OrderNote};
use super::{Action, Tone, ink, numbers, post};
use crate::chrome::token;
use crate::icons::{Glyph, icon_in};
use crate::look::{LOOK_TOKENS, size};
use flinttrade_view::words::glossary;

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Basket {
    /// The Practice banner.
    pub banner: Option<String>,
    /// What the legs are written on.
    #[serde(default)]
    pub name: String,
    /// The column headings: side, expiry, strike, instrument, lots, price.
    pub columns: Vec<String>,
    /// The legs.
    pub legs: Vec<LegRow>,
    /// The multiplier.
    pub multiplier: Stepper,
    /// The net premium.
    pub premium: Figure,
    /// What placing it will cost.
    #[serde(default)]
    pub charges: Charges,
    /// Why the user places it, for the decision model.
    #[serde(default)]
    pub note: OrderNote,
    /// Why it cannot be placed now: the button is off and says so.
    #[serde(default)]
    pub blocked: Option<String>,
    /// What to know before placing it, which does not stop the press.
    pub warning: Option<String>,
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

/// The widths of the columns.
const SIDE_W: f32 = 48.0;
const EXPIRY_W: f32 = 92.0;
const STRIKE_W: f32 = 124.0;
const KIND_W: f32 = 56.0;
const LOTS_W: f32 = 92.0;
const PRICE_W: f32 = 72.0;
const REMOVE_W: f32 = 32.0;

/// The least width with room for a leg's columns; under it a leg takes two
/// lines.
const COLUMNS_W: f32 = SIDE_W + EXPIRY_W + STRIKE_W + KIND_W + LOTS_W + PRICE_W + REMOVE_W;

/// The basket `basket` holds, for the widget `key`.
pub(super) fn draw(key: String, basket: Memo<Basket>) -> AnyElement {
    let (k_head, k_legs, k_note, k_place) = (key.clone(), key.clone(), key.clone(), key);
    let note = computed(move || basket.with(|b| b.note.clone()));
    let banner = computed(move || basket.with(|b| b.banner.clone()));
    let columns = computed(move || basket.with(|b| b.columns.clone()));
    let legs = computed(move || basket.with(|b| b.legs.clone()));
    let head =
        computed(move || basket.with(|b| (b.name.clone(), b.multiplier.clone(), b.clear.clone())));
    let room = signal(0.0_f32);
    let wide = computed(move || room.get() == 0.0 || room.get() >= COLUMNS_W);
    view()
        .size_full()
        .flex_col()
        .on_layout(move |b: &Bounds<Points>| room.set(b.size.width.0))
        .child(dynamic(move || banner.get().map(options::banner)))
        .child(dynamic(move || {
            let (name, multiplier, clear) = head.get();
            name_row(&k_head, name, multiplier, clear)
        }))
        .child(dynamic(move || wide.get().then(|| header(&columns.get()))))
        .child(
            scroll()
                .test_id("basket-legs")
                .flex_1()
                .min_h_0()
                .child(each(
                    move || legs.get(),
                    |l: &LegRow| l.id,
                    move |leg, _| {
                        let key = k_legs.clone();
                        dynamic(move || {
                            if wide.get() {
                                leg_row(&key, leg)
                            } else {
                                leg_lines(&key, leg)
                            }
                        })
                    },
                )),
        )
        .child(order_note::draw(k_note, note).flex_none().px_3().py_1())
        .child(place_row(k_place, basket))
        .child(options::notes(computed(move || {
            basket.with(|b| vec![b.foot.clone()])
        })))
        .into_element()
}

/// What the legs are on, how many times over, and the press that empties
/// the basket.
fn name_row(key: &str, name: String, multiplier: Stepper, clear: String) -> AnyElement {
    let k = key.to_owned();
    options::row()
        .flex_none()
        .px_3()
        .py_2()
        .child(
            text(name)
                .flex_1()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(options::stepper(key, multiplier))
        .child(
            button()
                .test_id("basket-clear")
                .flex_none()
                .flex_row()
                .items_center()
                .h(px(size::PILL))
                .px_3()
                .gap_1p5()
                .rounded_full()
                .bg(move || token(LOOK_TOKENS.pill))
                .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
                .on_press(move || post(&k, Action::ClearBasket))
                .child(icon_in(Glyph::Bin, 14.0, move || theme().foreground))
                .child(options::pill_words(clear, move || theme().foreground)),
        )
        .into_element()
}

/// The premium and the press that places the basket, under why it cannot
/// be placed when it cannot, or what to know first. The press is drawn apart
/// from the figures: they move with every price, and a button replaced
/// under a press would never hear it.
fn place_row(key: String, basket: Memo<Basket>) -> AnyElement {
    let why = computed(move || basket.with(|b| b.blocked.clone().or_else(|| b.warning.clone())));
    let figures = computed(move || basket.with(|b| (b.premium.clone(), b.charges.clone())));
    let place = computed(move || basket.with(|b| (b.place.clone(), b.blocked.is_none())));
    view()
        .flex_none()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2()
        .child(dynamic(move || {
            why.get().map(|why| {
                text(why)
                    .test_id("basket-blocked")
                    .text_xs()
                    .text_center()
                    .text_color(move || ink(Tone::Warn))
            })
        }))
        .child(dynamic(move || {
            let (premium, charges) = figures.get();
            view()
                .flex_col()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_x_4()
                        .child(options::figure(premium))
                        .children(
                            charges
                                .figures
                                .into_iter()
                                .map(|(label, value)| options::figure(Figure::new(&label, value))),
                        ),
                )
                .children((!charges.notes.is_empty()).then(|| charges::notes(charges.notes)))
                .into_element()
        }))
        .child(dynamic(move || {
            let (words, enabled) = place.get();
            let key = key.clone();
            options::main_pill("basket-place", words, enabled, move || {
                post(&key, Action::PlaceBasket);
            })
            .w_full()
            .into_element()
        }))
        .into_element()
}

/// A cell `width` wide, or taking the room left when `None`, a hairline
/// before every one but the first.
fn cell(width: Option<f32>, first: bool) -> View {
    match width {
        Some(w) => view().w(px(w)).flex_none(),
        None => view().flex_1().min_w(px(PRICE_W)),
    }
    .h_full()
    .flex_row()
    .items_center()
    .justify_center()
    .when(!first, |v| {
        v.border_l_1().border_color(move || theme().border)
    })
}

/// The column headings.
fn header(columns: &[String]) -> AnyElement {
    let widths = [
        Some(SIDE_W),
        Some(EXPIRY_W),
        Some(STRIKE_W),
        Some(KIND_W),
        Some(LOTS_W),
        None,
        Some(REMOVE_W),
    ];
    view()
        .flex_none()
        .flex_row()
        .h(px(32.0))
        .border_t_1()
        .border_b_1()
        .border_color(move || theme().border)
        .children(widths.into_iter().enumerate().map(|(i, w)| {
            let words = columns.get(i).cloned().unwrap_or_default();
            // The bin has no heading, so no line before it either.
            cell(w, i == 0 || i == 6).child(
                text(words)
                    .text_xs()
                    .text_color(move || theme().muted_foreground),
            )
        }))
        .into_element()
}

/// One leg in the columns.
fn leg_row(key: &str, leg: ReadSignal<LegRow>) -> AnyElement {
    let id = leg.with_untracked(|l| l.id);
    view()
        .test_id(&format!("basket-leg-{id}"))
        .flex_row()
        .items_center()
        .h(px(40.0))
        .border_b_1()
        .border_color(move || theme().border)
        .child(cell(Some(SIDE_W), true).child(side_badge(key, leg)))
        .child(cell(Some(EXPIRY_W), false).child(expiry_part(key, leg)))
        .child(cell(Some(STRIKE_W), false).child(strike_part(key, leg)))
        .child(cell(Some(KIND_W), false).child(kind_badge(key, leg)))
        .child(cell(Some(LOTS_W), false).child(lots_part(key, leg)))
        .child(cell(None, false).child(price_part(leg)))
        .child(cell(Some(REMOVE_W), true).child(remove_part(key, leg)))
        .into_element()
}

/// One leg on two lines, where the columns do not fit.
fn leg_lines(key: &str, leg: ReadSignal<LegRow>) -> AnyElement {
    let id = leg.with_untracked(|l| l.id);
    let line = || view().flex_row().items_center().gap_2();
    view()
        .test_id(&format!("basket-leg-{id}"))
        .flex_col()
        .gap_1()
        .px_3()
        .py_1p5()
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            line()
                .child(side_badge(key, leg))
                .child(kind_badge(key, leg))
                .child(expiry_part(key, leg))
                .child(view().flex_1())
                .child(price_part(leg))
                .child(remove_part(key, leg)),
        )
        .child(
            line()
                .child(strike_part(key, leg))
                .child(view().flex_1())
                .child(
                    text(glossary::LOTS)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .child(lots_part(key, leg)),
        )
        .into_element()
}

/// What a press on the leg `leg` changes.
fn edit(leg: ReadSignal<LegRow>, edit: LegEdit) -> Action {
    Action::EditLeg {
        id: leg.with_untracked(|l| l.id),
        edit,
    }
}

/// Buy or Sell, in its colour on a tint of it; a press turns it over.
fn side_badge(key: &str, leg: ReadSignal<LegRow>) -> AnyElement {
    let key = key.to_owned();
    let id = leg.with_untracked(|l| l.id);
    let colour = move || {
        ink(if leg.with(|l| l.buy) {
            Tone::Up
        } else {
            Tone::Down
        })
    };
    button()
        .test_id(&format!("basket-side-{id}"))
        .rounded_md()
        .px_1p5()
        .py_0p5()
        .bg(move || colour().opacity(0.16))
        .hover(move |s| s.bg(move || colour().opacity(0.28)))
        .on_press(move || post(&key, edit(leg, LegEdit::FlipSide)))
        .child(options::live_words(
            move || leg.with(|l| l.side.clone()),
            colour,
        ))
        .into_element()
}

/// CE, PE or FUT on a quiet badge; a press goes to the next.
fn kind_badge(key: &str, leg: ReadSignal<LegRow>) -> AnyElement {
    let key = key.to_owned();
    let id = leg.with_untracked(|l| l.id);
    button()
        .test_id(&format!("basket-kind-{id}"))
        .rounded_md()
        .px_1p5()
        .py_0p5()
        .bg(move || token(LOOK_TOKENS.pill))
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .on_press(move || post(&key, edit(leg, LegEdit::NextKind)))
        .child(options::live_words(
            move || leg.with(|l| l.kind.clone()),
            move || theme().foreground,
        ))
        .into_element()
}

/// The expiry; a press goes to the next. Nothing for the future.
fn expiry_part(key: &str, leg: ReadSignal<LegRow>) -> AnyElement {
    let key = key.to_owned();
    let expiry = computed(move || leg.with(|l| (l.expiry.clone(), l.later.clone())));
    dynamic(move || {
        let (Some(words), later) = expiry.get() else {
            return view().into_element();
        };
        let key = key.clone();
        let muted = later.is_some();
        button()
            .rounded_md()
            .px_1p5()
            .py_0p5()
            .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
            .when_some(later, |b, why| b.tooltip(text(why)))
            .on_press(move || post(&key, edit(leg, LegEdit::NextExpiry)))
            .child(options::pill_words(words, move || {
                if muted {
                    theme().muted_foreground
                } else {
                    theme().foreground
                }
            }))
            .into_element()
    })
}

/// A figure between a minus and a plus.
fn between(
    key: &str,
    words: String,
    names: (String, String),
    fewer: bool,
    actions: (Action, Action),
) -> AnyElement {
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .child(options::glyph_button(
            key,
            Glyph::Minus,
            names.0,
            fewer,
            actions.0,
        ))
        .child(options::pill_words(words, move || theme().foreground))
        .child(options::glyph_button(
            key,
            Glyph::Plus,
            names.1,
            true,
            actions.1,
        ))
        .into_element()
}

/// The strike and its steps. Nothing for the future.
fn strike_part(key: &str, leg: ReadSignal<LegRow>) -> AnyElement {
    let key = key.to_owned();
    let strike = computed(move || leg.with(|l| (l.strike.clone(), l.names.strike.clone())));
    dynamic(move || {
        let (Some(words), names) = strike.get() else {
            return view().into_element();
        };
        let step = |by| edit(leg, LegEdit::Strike { by });
        between(&key, words, names, true, (step(-1), step(1)))
    })
}

/// The lots and their steps.
fn lots_part(key: &str, leg: ReadSignal<LegRow>) -> AnyElement {
    let key = key.to_owned();
    let lots = computed(move || leg.with(|l| (l.lots.clone(), l.names.lots.clone(), l.fewer)));
    dynamic(move || {
        let (words, names, fewer) = lots.get();
        let step = |by| edit(leg, LegEdit::Lots { by });
        between(&key, words, names, fewer, (step(-1), step(1)))
    })
}

/// The price at market, which a tick changes in place.
fn price_part(leg: ReadSignal<LegRow>) -> AnyElement {
    let id = leg.with_untracked(|l| l.id);
    text(move || leg.with(|l| l.price.clone()))
        .test_id(&format!("basket-price-{id}"))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .font_family(numbers)
        .tabular_nums()
        .text_color(move || ink(leg.with(|l| l.tone)))
        .into_element()
}

/// Takes the leg out.
fn remove_part(key: &str, leg: ReadSignal<LegRow>) -> AnyElement {
    let key = key.to_owned();
    let name = computed(move || leg.with(|l| l.names.remove.clone()));
    dynamic(move || {
        options::glyph_button(
            &key,
            Glyph::Bin,
            name.get(),
            true,
            edit(leg, LegEdit::Remove),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracking::options::Dial;

    #[test]
    fn a_basket_round_trips_through_json() {
        let basket = Basket {
            banner: Some("Practice".into()),
            name: "NIFTY".into(),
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
            charges: Charges {
                figures: vec![("Estimated charges".into(), "₹52.10".into())],
                notes: vec!["GST ₹7.20".into()],
            },
            note: OrderNote::default(),
            blocked: None,
            warning: None,
            clear: "Clear".into(),
            place: "Place basket (1)".into(),
            foot: String::new(),
        };
        let json = serde_json::to_value(&basket).unwrap();
        assert_eq!(serde_json::from_value::<Basket>(json).unwrap(), basket);
    }
}
