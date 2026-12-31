//! The order ticket: one order at a time, in the mode the desk is in.
//!
//! The host sends the whole ticket, already worded and checked, as a
//! [`TicketForm`] in [`super::Screen::Ticket`], each time the form, the
//! mode or a price changes. The screen posts what the user does as a
//! [`TicketAction`] in [`super::Action::Ticket`]: a pick, the side, the
//! lots, the Live limit, leaving a field, and Send. The host decides what
//! each does; the screen places nothing. Send goes to the host's one order
//! function, which decides by the order gate.
//!
//! The mode is shown, never chosen here. In the Live layout the screen
//! shows Live locked with its reason, offers a LIMIT only, and its Send
//! button is disabled: the screen posts no Send in Live, whatever the host
//! sent, and the host sends nothing in Live either.
//!
//! The fields are built once, while the screen stays a ticket, and bound
//! to what the host sent last, so a field keeps the focus and the caret
//! while the host answers each key. The buttons to choose with are built
//! again only when what they offer changes: a press is heard only by the
//! button it began on, and a price can come before it is released.

use nsh_base::{button, theme};
use nsh_core::element::input;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::charges::{self, Charges};
use super::order_note::{self, OrderNote};
use super::{Action, Tone, ink, post};
use crate::chrome::token;
use crate::look::LOOK_TOKENS;
use crate::parts;

/// How the ticket is laid out: the desk's mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// No mode is in effect: laid out as Practice.
    #[default]
    NoMode,
    /// Practice.
    Practice,
    /// Live: a limit within the band. No Send while Live is locked.
    Live,
}

/// Buy or sell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideChoice {
    /// Buy.
    #[default]
    Buy,
    /// Sell.
    Sell,
}

/// The colour of the last order's heading.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeTone {
    /// Refused: nothing was placed.
    Refused,
    /// Filled.
    Filled,
    /// Sent, resting or not known.
    #[default]
    Open,
}

/// An instrument the ticket offers to switch to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// Its label: `FUT`, `ATM CE`.
    pub label: String,
    /// Whether the ticket shows it.
    pub chosen: bool,
}

/// The ticket's last order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    /// The journal's heading: Refused, Sent, Filled, Resting, Not known.
    pub heading: String,
    /// What the order was and when.
    pub what: String,
    /// The gate's refusal or the engine's answer.
    pub detail: String,
    /// The heading's colour.
    pub tone: OutcomeTone,
}

/// A field of what goes with a Live order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitField {
    /// The stop-loss.
    Stop,
    /// The target.
    Target,
    /// The step in which the stop follows the price.
    Trail,
}

/// The stop-loss and target to send with a Live order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exits {
    /// The stop-loss field's label.
    pub stop_label: String,
    /// Its text.
    pub stop: String,
    /// The target field's label.
    pub target_label: String,
    /// Its text.
    pub target: String,
    /// The step field's label.
    pub trail_label: String,
    /// Its text; none when the broker's stop does not follow the price.
    pub trail: Option<String>,
    /// What becomes of them once the order is sent.
    pub note: String,
}

impl Exits {
    /// `field`'s label and text.
    fn field(&self, field: ExitField) -> (String, String) {
        let (label, text) = match field {
            ExitField::Stop => (&self.stop_label, Some(&self.stop)),
            ExitField::Target => (&self.target_label, Some(&self.target)),
            ExitField::Trail => (&self.trail_label, self.trail.as_ref()),
        };
        (label.clone(), text.cloned().unwrap_or_default())
    }
}

/// What the screen draws, worded by the host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketForm {
    /// The layout.
    pub layout: Layout,
    /// The mode line's label.
    pub mode_label: String,
    /// The desk's mode: `Practice`, `No mode`.
    pub mode: String,
    /// Where the mode changes.
    pub mode_note: String,
    /// Whether this desk may trade in Live.
    pub live_open: bool,
    /// The Live lock's label: `Live locked`.
    pub live_lock: String,
    /// Why Live is locked.
    pub live_lock_reason: String,
    /// The instrument: `NIFTY 26,000 CE`.
    pub instrument: String,
    /// The contract and its lot.
    pub contract: String,
    /// The instruments to switch to.
    pub choices: Vec<Choice>,
    /// The side's label.
    pub side_label: String,
    /// The Buy choice's word.
    pub buy: String,
    /// The Sell choice's word.
    pub sell: String,
    /// The side chosen.
    pub side: SideChoice,
    /// The product's label.
    pub product_label: String,
    /// The product: `MIS · Intraday`.
    pub product: String,
    /// The products to choose from, as `product` words them; none when the
    /// instrument has one only.
    #[serde(default)]
    pub products: Vec<String>,
    /// The order type's label.
    pub order_type_label: String,
    /// The order types this layout offers: `LIMIT`.
    pub order_types: Vec<String>,
    /// The order type it uses.
    pub order_type: String,
    /// The lots' label.
    pub lots_label: String,
    /// The lots field's text.
    pub lots: String,
    /// The lots and units.
    pub units: String,
    /// Why the lots were held, when they were.
    pub lots_note: Option<String>,
    /// What the lot buttons say to screen readers.
    pub fewer_lots: String,
    /// What the lot buttons say to screen readers.
    pub more_lots: String,
    /// The price's label.
    pub price_label: String,
    /// The price field's text.
    pub price: String,
    /// Whether the price can be typed.
    pub price_editable: bool,
    /// How the price is set.
    pub price_note: String,
    /// The live price's label.
    pub live_price_label: String,
    /// The live price, or why there is none.
    pub live_price: String,
    /// The band's label.
    pub band_label: String,
    /// The Live layout's band, when known.
    pub band: Option<String>,
    /// The stop-loss and target fields, in the Live layout.
    #[serde(default)]
    pub exits: Option<Exits>,
    /// The value's label.
    pub value_label: String,
    /// The estimated value.
    pub value: String,
    /// What the order will cost.
    #[serde(default)]
    pub charges: Charges,
    /// Why the user places it, for the decision model.
    #[serde(default)]
    pub note: OrderNote,
    /// What stops the order as entered.
    pub problems: Vec<String>,
    /// The gate line's label.
    pub gate_label: String,
    /// The gate's verdict now, or the Live lock's reason.
    pub gate: String,
    /// Whether the gate would send it now.
    pub gate_ready: bool,
    /// The button's label.
    pub send: String,
    /// Whether the button can be pressed.
    pub send_enabled: bool,
    /// The last order's label.
    pub last_label: String,
    /// The last order, once there is one.
    pub outcome: Option<Outcome>,
}

impl TicketForm {
    /// Whether Send may be posted: only when the host enabled it, and
    /// never in the Live layout while Live is locked.
    #[must_use]
    pub fn may_send(&self) -> bool {
        (self.live_open || self.layout != Layout::Live) && self.send_enabled
    }
}

/// What the user did on the ticket, for the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum TicketAction {
    /// Picked the instrument at `index` of [`TicketForm::choices`].
    Pick {
        /// Its place in the list.
        index: usize,
    },
    /// Chose the side.
    Side {
        /// Buy or sell.
        side: SideChoice,
    },
    /// Chose the order type at `index` of [`TicketForm::order_types`].
    OrderType {
        /// Its place in the list.
        index: usize,
    },
    /// Chose the product at `index` of [`TicketForm::products`].
    Product {
        /// Its place in the list.
        index: usize,
    },
    /// Typed in the lots field.
    Lots {
        /// The field's text.
        text: String,
    },
    /// Pressed a lot button: one more (1) or fewer (-1).
    StepLots {
        /// How many lots.
        by: i32,
    },
    /// Typed in the Live limit field.
    Price {
        /// The field's text.
        text: String,
    },
    /// Typed in the stop-loss, target or trail step field.
    Exit {
        /// Which one.
        field: ExitField,
        /// The field's text.
        text: String,
    },
    /// Left a field, or pressed return in it.
    Settle,
    /// Pressed Send.
    Send,
}

/// Posts `action` from the ticket `key`.
fn act(key: &str, action: TicketAction) {
    post(key, Action::Ticket { ticket: action });
}

fn up() -> AdaptiveColor {
    ink(Tone::Up)
}

fn down() -> AdaptiveColor {
    ink(Tone::Down)
}

/// A muted label over a value.
fn label(text_of: impl Fn() -> String + 'static) -> Text {
    text(text_of)
        .text_xs()
        .text_color(move || theme().muted_foreground)
}

/// One labelled line: the label on the left, the value on the right.
fn line(label_of: impl Fn() -> String + 'static, value_of: impl Fn() -> String + 'static) -> View {
    view()
        .flex_row()
        .items_baseline()
        .gap_2()
        .child(label(label_of).w(px(96.0)).flex_none())
        .child(
            text(value_of)
                .flex_1()
                .text_sm()
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
}

/// A chip that is chosen or not; pressing it posts `action`.
fn chip(
    key: String,
    id: &str,
    label_of: impl Fn() -> String + 'static,
    chosen: impl Fn() -> bool + Clone + 'static,
    ink: fn() -> AdaptiveColor,
    action: TicketAction,
) -> impl IntoElement {
    let ground = chosen.clone();
    let colour = chosen.clone();
    button()
        .test_id(id)
        .selected(chosen)
        .rounded_full()
        .px_3()
        .py_1()
        .border_1()
        .border_color(move || {
            if ground() {
                ink()
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .bg(move || {
            if colour() {
                ink().opacity(0.15)
            } else {
                token(LOOK_TOKENS.pill)
            }
        })
        .on_press(move || act(&key, action.clone()))
        .child(
            text(label_of)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
}

/// The stop-loss and target fields, when the ticket has them. They are built
/// again only when a field comes or goes, so that a price keeps the caret in
/// its place.
fn exits(key: &str, shown: Memo<TicketForm>) -> impl IntoElement + use<> {
    let fields = computed(move || {
        shown.with(|t| {
            t.exits.as_ref().map(|exits| {
                let trail = exits.trail.is_some().then_some(ExitField::Trail);
                [ExitField::Stop, ExitField::Target]
                    .into_iter()
                    .chain(trail)
                    .collect::<Vec<_>>()
            })
        })
    });
    let of = move |field| {
        shown.with(|t| {
            t.exits
                .as_ref()
                .map(|exits| exits.field(field))
                .unwrap_or_default()
        })
    };
    let key = key.to_owned();
    dynamic(move || {
        let rows = fields.with(Clone::clone)?;
        let note = move || {
            shown.with(|t| {
                t.exits
                    .as_ref()
                    .map(|exits| exits.note.clone())
                    .unwrap_or_default()
            })
        };
        Some(
            view()
                .test_id("ticket-exits")
                .gap_1()
                .children(rows.into_iter().map(|field| {
                    let id = match field {
                        ExitField::Stop => "ticket-stop",
                        ExitField::Target => "ticket-target",
                        ExitField::Trail => "ticket-trail",
                    };
                    let (typed, sent, left) = (key.clone(), key.clone(), key.clone());
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(label(move || of(field).0).w(px(96.0)).flex_none())
                        .child(
                            input()
                                .test_id(id)
                                .value(move || of(field).1)
                                .keyboard_type(KeyboardType::Decimal)
                                .on_change(move |text: &str| {
                                    act(
                                        &typed,
                                        TicketAction::Exit {
                                            field,
                                            text: text.to_owned(),
                                        },
                                    );
                                })
                                .on_submit(move |_: &str| act(&sent, TicketAction::Settle))
                                .on_blur(move || act(&left, TicketAction::Settle))
                                .w(px(120.0))
                                .h(px(28.0))
                                .px_2()
                                .rounded_md()
                                .border_1()
                                .border_color(move || token(LOOK_TOKENS.card_line))
                                .bg(move || token(LOOK_TOKENS.card))
                                .text_sm()
                                .text_right()
                                .tabular_nums()
                                .text_color(move || theme().foreground),
                        )
                        .into_element()
                }))
                .child(
                    text(note)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                ),
        )
    })
}

/// The ticket `form` holds, for the widget `key`.
#[allow(clippy::too_many_lines)]
pub(super) fn draw(key: String, form: Memo<TicketForm>) -> AnyElement {
    let shown = form;
    let get = move |f: fn(&TicketForm) -> String| move || shown.with(f);
    let live = move || shown.with(|t| t.layout == Layout::Live);

    // The mode, as the desk has it, and the Live lock with its reason.
    let mode = view()
        .gap_1()
        .child(line(get(|t| t.mode_label.clone()), get(|t| t.mode.clone())).test_id("ticket-mode"))
        .child(
            text(get(|t| t.mode_note.clone()))
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .child(dynamic(move || {
            let shows = shown.with(|t| !t.live_lock.is_empty());
            view().children(shows.then(|| {
                view()
                    .test_id("ticket-live-lock")
                    .flex_row()
                    .gap_2()
                    .items_baseline()
                    .rounded_lg()
                    .p_2()
                    .border_1()
                    .border_color(move || {
                        if live() {
                            theme().destructive
                        } else {
                            token(LOOK_TOKENS.card_line)
                        }
                    })
                    .bg(move || {
                        if live() {
                            parts::soft(Tone::Bad)
                        } else {
                            token(LOOK_TOKENS.card)
                        }
                    })
                    .child(
                        text(get(|t| t.live_lock.clone()))
                            .flex_none()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || theme().destructive),
                    )
                    .child(
                        text(get(|t| t.live_lock_reason.clone()))
                            .flex_1()
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                    )
            }))
        }));

    // The instrument and the ones to switch to.
    let picks = {
        let key = key.clone();
        let choices = computed(move || {
            shown.with(|t| {
                t.choices
                    .iter()
                    .map(|c| c.label.clone())
                    .collect::<Vec<_>>()
            })
        });
        dynamic(move || {
            let choices = choices.get();
            view()
                .flex_row()
                .flex_wrap()
                .gap_1()
                .children(choices.into_iter().enumerate().map(|(index, name)| {
                    chip(
                        key.clone(),
                        &format!("ticket-pick-{index}"),
                        move || name.clone(),
                        move || shown.with(|t| t.choices.get(index).is_some_and(|c| c.chosen)),
                        || theme().primary,
                        TicketAction::Pick { index },
                    )
                    .into_element()
                }))
        })
    };
    let instrument = view()
        .gap_1()
        .child(
            text(get(|t| t.instrument.clone()))
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(
            text(get(|t| t.contract.clone()))
                .text_xs()
                .tabular_nums()
                .text_color(move || theme().muted_foreground),
        )
        .child(picks);

    // Buy or sell.
    let side = view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(label(get(|t| t.side_label.clone())).w(px(96.0)).flex_none())
        .child(chip(
            key.clone(),
            "ticket-buy",
            get(|t| t.buy.clone()),
            move || shown.with(|t| t.side == SideChoice::Buy),
            up,
            TicketAction::Side {
                side: SideChoice::Buy,
            },
        ))
        .child(chip(
            key.clone(),
            "ticket-sell",
            get(|t| t.sell.clone()),
            move || shown.with(|t| t.side == SideChoice::Sell),
            down,
            TicketAction::Side {
                side: SideChoice::Sell,
            },
        ));

    // The product and the order types this layout offers.
    let products_key = key.clone();
    let products = computed(move || shown.with(|t| t.products.clone()));
    let product = dynamic(move || {
        let products = products.get();
        if products.len() < 2 {
            return line(get(|t| t.product_label.clone()), get(|t| t.product.clone()))
                .test_id("ticket-product");
        }
        view()
            .flex_row()
            .items_center()
            .gap_2()
            .test_id("ticket-product")
            .child(
                label(get(|t| t.product_label.clone()))
                    .w(px(96.0))
                    .flex_none(),
            )
            .child(view().flex_row().flex_wrap().flex_1().gap_1().children(
                products.into_iter().enumerate().map(|(index, name)| {
                    let word = name.clone();
                    chip(
                        products_key.clone(),
                        &format!("ticket-product-{index}"),
                        move || word.clone(),
                        move || shown.with(|t| t.product == name),
                        || theme().primary,
                        TicketAction::Product { index },
                    )
                    .into_element()
                }),
            ))
    });
    let types_key = key.clone();
    let types = computed(move || shown.with(|t| t.order_types.clone()));
    let order_type = view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            label(get(|t| t.order_type_label.clone()))
                .w(px(96.0))
                .flex_none(),
        )
        .child(dynamic(move || {
            let types = types.get();
            view()
                .flex_row()
                .gap_1()
                .test_id("ticket-order-types")
                .children(types.into_iter().enumerate().map(|(index, kind)| {
                    let (key, own) = (types_key.clone(), kind.clone());
                    button()
                        .accessibility_label(kind.clone())
                        .on_press(move || act(&key, TicketAction::OrderType { index }))
                        .rounded_full()
                        .px_3()
                        .py_1()
                        .bg(move || {
                            if shown.with(|t| t.order_type == own) {
                                token(LOOK_TOKENS.accent_soft)
                            } else {
                                token(LOOK_TOKENS.pill)
                            }
                        })
                        .child(
                            text(kind)
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().foreground),
                        )
                        .into_element()
                }))
        }));

    // The lots: a field between one fewer and one more.
    let step = |id: &'static str, glyph: &'static str, by: i32, name: fn(&TicketForm) -> String| {
        let key = key.clone();
        button()
            .test_id(id)
            .accessibility_label(move || Some(SharedString::from(shown.with(name))))
            .rounded_full()
            .w(px(28.0))
            .h(px(28.0))
            .items_center()
            .justify_center()
            .bg(move || token(LOOK_TOKENS.pill))
            .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
            .on_press(move || act(&key, TicketAction::StepLots { by }))
            .child(text(glyph).text_color(move || theme().foreground))
    };
    let lots = view()
        .gap_1()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(label(get(|t| t.lots_label.clone())).w(px(96.0)).flex_none())
                .child(step("ticket-fewer", "\u{2212}", -1, |t| {
                    t.fewer_lots.clone()
                }))
                .child(
                    input()
                        .test_id("ticket-lots")
                        .value(get(|t| t.lots.clone()))
                        .keyboard_type(KeyboardType::Number)
                        .on_change({
                            let key = key.clone();
                            move |text: &str| {
                                act(
                                    &key,
                                    TicketAction::Lots {
                                        text: text.to_owned(),
                                    },
                                );
                            }
                        })
                        .on_submit({
                            let key = key.clone();
                            move |_: &str| act(&key, TicketAction::Settle)
                        })
                        .on_blur({
                            let key = key.clone();
                            move || act(&key, TicketAction::Settle)
                        })
                        .w(px(72.0))
                        .h(px(28.0))
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(move || token(LOOK_TOKENS.card_line))
                        .bg(move || token(LOOK_TOKENS.card))
                        .text_sm()
                        .text_right()
                        .tabular_nums()
                        .text_color(move || theme().foreground),
                )
                .child(step("ticket-more", "+", 1, |t| t.more_lots.clone()))
                .child(
                    text(get(|t| t.units.clone()))
                        .flex_1()
                        .text_sm()
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(dynamic(move || {
            shown.with(|t| t.lots_note.clone()).map(|note| {
                text(note)
                    .text_xs()
                    .text_color(move || theme().muted_foreground)
            })
        }));

    // The price: the live price in Practice, a typed limit in Live.
    let price = view()
        .gap_1()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    label(get(|t| t.price_label.clone()))
                        .w(px(96.0))
                        .flex_none(),
                )
                .child(
                    input()
                        .test_id("ticket-price")
                        .value(get(|t| t.price.clone()))
                        .readonly(move || shown.with(|t| !t.price_editable))
                        .keyboard_type(KeyboardType::Decimal)
                        .on_change({
                            let key = key.clone();
                            move |text: &str| {
                                if shown.with(|t| t.price_editable) {
                                    act(
                                        &key,
                                        TicketAction::Price {
                                            text: text.to_owned(),
                                        },
                                    );
                                }
                            }
                        })
                        .on_submit({
                            let key = key.clone();
                            move |_: &str| act(&key, TicketAction::Settle)
                        })
                        .on_blur({
                            let key = key.clone();
                            move || act(&key, TicketAction::Settle)
                        })
                        .w(px(120.0))
                        .h(px(28.0))
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(move || token(LOOK_TOKENS.card_line))
                        .bg(move || token(LOOK_TOKENS.card))
                        .text_sm()
                        .text_right()
                        .tabular_nums()
                        .text_color(move || theme().foreground),
                ),
        )
        .child(
            text(get(|t| t.price_note.clone()))
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .child(line(
            get(|t| t.live_price_label.clone()),
            get(|t| t.live_price.clone()),
        ))
        .child(dynamic(move || {
            shown
                .with(|t| t.band.clone().map(|b| (t.band_label.clone(), b)))
                .map(|(l, b)| line(move || l.clone(), move || b.clone()).test_id("ticket-band"))
        }))
        .child(
            line(get(|t| t.value_label.clone()), get(|t| t.value.clone())).test_id("ticket-value"),
        )
        .child(dynamic(move || {
            let Charges { figures, notes } = shown.with(|t| t.charges.clone());
            (!figures.is_empty()).then(|| {
                view()
                    .test_id("ticket-charges")
                    .gap_1()
                    .children(figures.into_iter().map(|(label, value)| {
                        line(move || label.clone(), move || value.clone()).into_element()
                    }))
                    .child(charges::notes(notes))
            })
        }));

    let exits = exits(&key, shown);

    let note = order_note::draw(
        key.clone(),
        computed(move || shown.with(|t| t.note.clone())),
    );

    // What stops the order as entered, the gate's verdict, and Send.
    let problems = dynamic(move || {
        let problems = shown.with(|t| t.problems.clone());
        view().gap_1().children(problems.into_iter().map(|p| {
            text(p)
                .text_xs()
                .text_color(move || theme().destructive)
                .into_element()
        }))
    });
    let gate = view()
        .gap_1()
        .child(label(get(|t| t.gate_label.clone())))
        .child(
            text(get(|t| t.gate.clone()))
                .test_id("ticket-gate")
                .text_sm()
                .text_color(move || {
                    if shown.with(|t| t.gate_ready) {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        );
    let send = button()
        .test_id("ticket-send")
        .disabled(move || shown.with(|t| !t.may_send()))
        .rounded_full()
        .h(px(36.0))
        .items_center()
        .justify_center()
        .bg(move || {
            shown.with(|t| {
                if !t.may_send() {
                    theme().muted
                } else if t.side == SideChoice::Sell {
                    down()
                } else {
                    up()
                }
            })
        })
        .on_press(move || {
            // The screen's own lock: no Send in Live while that is
            // locked, nor while disabled.
            if shown.with(|t| t.may_send()) {
                act(&key, TicketAction::Send);
            }
        })
        .child(
            text(get(|t| t.send.clone()))
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if shown.with(|t| t.may_send()) {
                        theme().primary_foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        );

    // The last order and what became of it.
    let outcome = dynamic(move || {
        shown
            .with(|t| t.outcome.clone().map(|o| (t.last_label.clone(), o)))
            .map(|(last, o)| {
                let tone = o.tone;
                view()
                    .test_id("ticket-outcome")
                    .gap_1()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(move || token(LOOK_TOKENS.card_line))
                    .bg(move || token(LOOK_TOKENS.card))
                    .child(label(move || last.clone()))
                    .child(
                        text(o.heading)
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || match tone {
                                OutcomeTone::Refused => down(),
                                OutcomeTone::Filled => up(),
                                OutcomeTone::Open => theme().foreground,
                            }),
                    )
                    .child(
                        text(o.what)
                            .text_xs()
                            .tabular_nums()
                            .text_color(move || theme().foreground),
                    )
                    .child(
                        text(o.detail)
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                    )
            })
    });

    scroll()
        .flex_1()
        .child(
            view()
                .p_3()
                .gap_3()
                .child(mode)
                .child(instrument)
                .child(side)
                .child(product)
                .child(order_type)
                .child(lots)
                .child(price)
                .child(exits)
                .child(note)
                .child(problems)
                .child(gate)
                .child(send)
                .child(outcome),
        )
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_name_themselves_in_words() {
        for (action, json) in [
            (TicketAction::Send, serde_json::json!({ "action": "send" })),
            (
                TicketAction::Settle,
                serde_json::json!({ "action": "settle" }),
            ),
            (
                TicketAction::Pick { index: 2 },
                serde_json::json!({ "action": "pick", "index": 2 }),
            ),
            (
                TicketAction::Side {
                    side: SideChoice::Sell,
                },
                serde_json::json!({ "action": "side", "side": "sell" }),
            ),
            (
                TicketAction::Lots { text: "3".into() },
                serde_json::json!({ "action": "lots", "text": "3" }),
            ),
            (
                TicketAction::StepLots { by: -1 },
                serde_json::json!({ "action": "step_lots", "by": -1 }),
            ),
            (
                TicketAction::Price {
                    text: "181.10".into(),
                },
                serde_json::json!({ "action": "price", "text": "181.10" }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&action).unwrap(), json);
            assert_eq!(
                serde_json::from_value::<TicketAction>(json).unwrap(),
                action
            );
        }
    }

    #[test]
    fn live_may_send_only_once_it_is_open() {
        let mut form = TicketForm {
            layout: Layout::Live,
            send_enabled: true,
            ..TicketForm::default()
        };
        assert!(!form.may_send());
        form.live_open = true;
        assert!(form.may_send());
        form.live_open = false;
        form.layout = Layout::Practice;
        assert!(form.may_send());
        form.send_enabled = false;
        assert!(!form.may_send());
        let json = serde_json::to_value(&form).unwrap();
        assert_eq!(json["layout"], "practice");
        assert_eq!(serde_json::from_value::<TicketForm>(json).unwrap(), form);
    }
}
