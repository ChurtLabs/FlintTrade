//! The option chain widget: its controls (the views, the expiries, the
//! Greeks, how open interest is counted, what a press on a price adds and
//! the strikes either side of the money), the synthetic future and the
//! ATM IV, and one of its views:
//!
//! - the table: calls on the left, strikes in the middle, puts on the
//!   right, one row per strike; a press on a price posts
//!   [`Action::Pick`] and the host adds that option to the basket;
//! - the IV smile: the call's and the put's IV by strike, on the options
//!   widgets' plot ([`super::plot`]), the synthetic future's mark drawn
//!   apart as a live mark;
//! - the Greeks heatmap: each Greek on the call and on the put by strike,
//!   each cell shaded from its column's lowest to its highest.
//!
//! The host sends the whole widget, worded and formatted, on every tick.
//! Each part follows its own figures: a tick changes the words of the
//! table's cells and the heatmap's in place and keeps their rows, and the
//! smile keeps its canvases. Nothing here places an order.

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{self, Chart, Choices, Figure, Key, Stepper};
use super::{Action, Tone, explained, ink, numbers, post};
use crate::chrome::token;
use crate::look::LOOK_TOKENS;

/// A number column's width in the table and the heatmap.
const COL_W: f32 = 68.0;
/// The strike column's width.
const STRIKE_W: f32 = 76.0;

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Chain {
    /// The Practice banner.
    #[serde(default)]
    pub banner: Option<String>,
    /// What the options are written on.
    #[serde(default)]
    pub underlyings: Option<Choices>,
    /// The views.
    pub views: Choices,
    /// The expiries.
    pub expiries: Choices,
    /// The switches: the Greeks, the open interest's unit, what a press on
    /// a price adds.
    pub flags: Vec<FlagButton>,
    /// Strikes either side of the money.
    pub strikes: Stepper,
    /// The synthetic future and the ATM IV.
    pub figures: Vec<Figure>,
    /// The view shown.
    pub body: ChainBody,
    /// The notes at the foot.
    pub notes: Vec<String>,
}

/// A switch of the chain's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Flag {
    /// The table shows the Greeks.
    Greeks,
    /// Open interest in lots or in units.
    OiUnit,
    /// A press on a price adds a sold leg, or a bought one.
    ClickSells,
}

impl Flag {
    /// Its name, as a press names it in words.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Greeks => "greeks",
            Self::OiUnit => "oi_unit",
            Self::ClickSells => "click_sells",
        }
    }
}

/// A switch's button.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlagButton {
    /// What it switches.
    pub flag: Flag,
    /// Its words.
    pub label: String,
    /// Drawn as on.
    pub on: bool,
}

/// The view shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "view", rename_all = "snake_case")]
pub enum ChainBody {
    /// Each strike's prices, one row high enough to read at a glance.
    Prices(Ladder),
    /// Calls, strikes and puts in a table.
    Table(ChainTable),
    /// Call and put IV by strike.
    Smile {
        /// The lines' key.
        key: Vec<Key>,
        /// The plot.
        chart: Chart,
    },
    /// The Greeks by strike, shaded.
    Heatmap(HeatGrid),
}

impl Default for ChainBody {
    fn default() -> Self {
        Self::Table(ChainTable::default())
    }
}

/// The prices by strike: the call on the left, the strike in the middle
/// with its open interest drawn under it, the put on the right.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ladder {
    /// The headings: the calls', the strikes' and the puts'.
    pub heads: [String; 3],
    /// One row per strike, lowest first.
    pub rungs: Vec<Rung>,
    /// Where the underlying stands among the strikes.
    #[serde(default)]
    pub money: Option<Money>,
    /// The buttons on a price that add a leg to the basket; none where the
    /// basket does not take these options.
    #[serde(default)]
    pub legs: Option<LegButtons>,
}

/// One strike of a [`Ladder`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rung {
    /// The strike, formatted.
    pub strike: String,
    /// The strike nearest the forward price.
    pub atm: bool,
    /// The call's price.
    pub call: Quoted,
    /// The put's price.
    pub put: Quoted,
    /// The call's open interest against the largest shown, 0 to 1.
    pub call_oi: f32,
    /// The put's open interest against the largest shown, 0 to 1.
    pub put_oi: f32,
}

/// A price and its change on the day.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quoted {
    /// The last price, formatted.
    pub price: String,
    /// The change on the day, formatted.
    pub change: String,
    /// The change's colour.
    pub tone: Tone,
    /// In the money: drawn on a gold ground.
    pub itm: bool,
}

/// The underlying's price, between the strikes either side of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    /// How many rows stand above it.
    pub after: usize,
    /// Its price and change, in words.
    pub words: String,
}

/// The two buttons on a price: their letters, and what each does.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegButtons {
    /// The buy button's letter and what it does.
    pub buy: (String, String),
    /// The sell button's letter and what it does.
    pub sell: (String, String),
}

/// The table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChainTable {
    /// The heading over the calls, such as `Calls (CE)`.
    pub calls: String,
    /// The heading over the puts, such as `Puts (PE)`.
    pub puts: String,
    /// The strike column's heading.
    pub strike: String,
    /// The number columns' headings on one side, from the strike outwards.
    /// The calls show them mirrored, so both sides read from the strike.
    pub columns: Vec<String>,
    /// Which of [`ChainTable::columns`] is the price a press picks.
    pub price_column: usize,
    /// One row per strike, lowest first.
    pub rows: Vec<Row>,
}

/// One strike's row.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// The strike, formatted.
    pub strike: String,
    /// The strike nearest the forward price.
    pub atm: bool,
    /// The call's cells, in the order of [`ChainTable::columns`].
    pub call: Side,
    /// The put's cells, in the order of [`ChainTable::columns`].
    pub put: Side,
}

/// One option's cells in a row.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Side {
    /// In the money: drawn on a quiet ground.
    pub itm: bool,
    /// The cells, in the order of [`ChainTable::columns`].
    pub cells: Vec<Cell>,
}

/// One figure.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    /// The figure, formatted.
    pub text: String,
    /// Its colour.
    #[serde(default)]
    pub tone: Tone,
}

/// Which option of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionSide {
    /// The call.
    Call,
    /// The put.
    Put,
}

/// The Greeks heatmap.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HeatGrid {
    /// The strike column's heading.
    pub strike: String,
    /// The Greeks' headings, the call's then the put's.
    pub columns: Vec<String>,
    /// One row per strike, lowest first.
    pub rows: Vec<HeatRow>,
}

/// One strike of the heatmap.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HeatRow {
    /// The strike, formatted.
    pub strike: String,
    /// The strike nearest the forward price.
    pub atm: bool,
    /// The cells, in the order of [`HeatGrid::columns`].
    pub cells: Vec<HeatCell>,
}

/// One Greek of a strike.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HeatCell {
    /// The figure, or a dash.
    pub text: String,
    /// How strongly it is shaded, 0 to 1; none without a figure.
    pub shade: Option<f32>,
}

/// Which view is shown, without its figures.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Prices,
    Table,
    Smile,
    Heatmap,
}

/// The widget `chain` holds, for the widget `key`.
pub(super) fn draw(key: String, chain: Memo<Chain>) -> AnyElement {
    let banner = computed(move || chain.with(|c| c.banner.clone()));
    let controls = computed(move || {
        chain.with(|c| {
            (
                c.underlyings.clone(),
                c.views.clone(),
                c.expiries.clone(),
                c.flags.clone(),
                c.strikes.clone(),
            )
        })
    });
    let figures = computed(move || chain.with(|c| c.figures.clone()));
    let shape = computed(move || {
        chain.with(|c| match c.body {
            ChainBody::Prices(_) => Shape::Prices,
            ChainBody::Table(_) => Shape::Table,
            ChainBody::Smile { .. } => Shape::Smile,
            ChainBody::Heatmap(_) => Shape::Heatmap,
        })
    });
    let body = computed(move || chain.with(|c| c.body.clone()));
    let k = key.clone();
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || banner.get().map(options::banner)))
        .child(dynamic(move || {
            let (underlyings, views, expiries, flags, strikes) = controls.get();
            // The views first, then what the figures are of, in one row that
            // wraps.
            let views = (!views.choices.is_empty()).then(|| {
                view()
                    .flex_none()
                    .px_1()
                    .border_b_1()
                    .border_color(move || theme().border)
                    .child(options::choices(&k, views))
            });
            let mut strikes = Some(strikes);
            view()
                .flex_none()
                .children(views)
                .child(
                    options::controls().child(
                        options::row()
                            .children(underlyings.map(|row| options::choices(&k, row)))
                            .child(options::choices(&k, expiries))
                            .children(flags.into_iter().map(|f| flag_button(&k, f)))
                            .children(strikes.take().map(|s| options::stepper(&k, s))),
                    ),
                )
                .into_element()
        }))
        .child(
            view()
                .flex_none()
                .border_b_1()
                .border_color(move || theme().border)
                .child(options::figures(figures)),
        )
        .child(
            view()
                .flex_1()
                .min_h_0()
                .child(dynamic(move || match shape.get() {
                    Shape::Prices => ladder(
                        key.clone(),
                        computed(move || match body.get() {
                            ChainBody::Prices(l) => l,
                            _ => Ladder::default(),
                        }),
                    ),
                    Shape::Table => table(
                        key.clone(),
                        computed(move || match body.get() {
                            ChainBody::Table(t) => t,
                            _ => ChainTable::default(),
                        }),
                    ),
                    Shape::Smile => smile(computed(move || match body.get() {
                        ChainBody::Smile { key, chart } => (key, chart),
                        _ => (Vec::new(), Chart::default()),
                    })),
                    Shape::Heatmap => heatmap(computed(move || match body.get() {
                        ChainBody::Heatmap(h) => h,
                        _ => HeatGrid::default(),
                    })),
                })),
        )
        .child(options::notes(computed(move || {
            chain.with(|c| c.notes.clone())
        })))
        .into_element()
}

/// A switch's pill.
fn flag_button(key: &str, f: FlagButton) -> AnyElement {
    let (key, flag) = (key.to_owned(), f.flag);
    options::toggle_pill(
        &format!("chain-{}", flag.name()),
        f.label,
        f.on,
        move || post(&key, Action::Flip { flag }),
    )
}

/// The height of a strike's row in the prices view.
const RUNG_H: f32 = 44.0;
/// The height of the row that says where the underlying stands.
const MONEY_H: f32 = 24.0;
/// The most an open interest line is drawn, either way from the strike.
const OI_LINE: f32 = 40.0;

/// The prices by strike, opened with the money in the middle.
fn ladder(key: String, l: Memo<Ladder>) -> AnyElement {
    let heads = computed(move || l.with(|l| l.heads.clone()));
    let count = computed(move || l.with(|l| l.rungs.len()));
    let after = computed(move || l.with(|l| l.money.as_ref().map(|m| m.after)));
    let list = element_ref();
    let centred = signal(false);
    let rows = each(
        move || {
            // The strikes, and among them the line where the money stands.
            let mut rows: Vec<Option<usize>> = (0..count.get()).map(Some).collect();
            if let Some(at) = after.get() {
                rows.insert(at.min(rows.len()), None);
            }
            rows
        },
        |row: &Option<usize>| *row,
        move |row, _| match row.get_untracked() {
            Some(i) => rung(&key, l, i),
            None => money_line(l),
        },
    );
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || {
            let [calls, strike, puts] = heads.get();
            let head = |words: String| {
                view().flex_1().items_center().child(
                    text(words)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground),
                )
            };
            view()
                .flex_none()
                .flex_row()
                .py_1p5()
                .border_b_1()
                .border_color(move || theme().border)
                .child(head(calls))
                .child(head(strike))
                .child(head(puts))
                .into_element()
        }))
        .child(
            scroll()
                .test_id("chain-prices")
                .element_ref(&list)
                .flex_1()
                .min_h_0()
                .on_layout(move |frame: &Bounds<Points>| {
                    let rows = count.get_untracked();
                    if centred.get_untracked() || rows == 0 {
                        return;
                    }
                    centred.set(true);
                    #[allow(clippy::cast_precision_loss)]
                    let all = rows as f32 * RUNG_H + MONEY_H;
                    let spare = px(all) - frame.size.height;
                    if spare > px(0.0) {
                        list.scroll_to(point(px(0.0), spare / 2.0), false);
                    }
                })
                .child(rows),
        )
        .into_element()
}

/// The line across the ladder where the underlying stands, with its price.
fn money_line(l: Memo<Ladder>) -> AnyElement {
    let line = || {
        view()
            .flex_1()
            .h(px(1.0))
            .bg(move || theme().foreground.opacity(0.5))
    };
    view()
        .test_id("chain-money")
        .h(px(MONEY_H))
        .flex_row()
        .items_center()
        .child(line())
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .h(px(20.0))
                .px_4()
                .rounded_full()
                .bg(move || theme().foreground)
                .child(
                    text(move || {
                        l.with(|l| {
                            l.money
                                .as_ref()
                                .map(|m| m.words.clone())
                                .unwrap_or_default()
                        })
                    })
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_family(numbers)
                    .tabular_nums()
                    .text_color(move || theme().background),
                ),
        )
        .child(line())
        .into_element()
}

/// Strike `i` of the ladder, each part following its own figures.
fn rung(key: &str, l: Memo<Ladder>, i: usize) -> AnyElement {
    let rung = computed(move || l.with(|l| l.rungs.get(i).cloned().unwrap_or_default()));
    let legs = computed(move || l.with(|l| l.legs.clone()));
    let quoted = |which: OptionSide| {
        computed(move || {
            rung.with(|r| match which {
                OptionSide::Call => r.call.clone(),
                OptionSide::Put => r.put.clone(),
            })
        })
    };
    let atm = computed(move || rung.with(|r| r.atm));
    let half = |start: bool, share: fn(&Rung) -> f32, tone: Tone| {
        let line = view()
            .h(px(2.0))
            .rounded_full()
            .w(move || px((rung.with(share).clamp(0.0, 1.0) * OI_LINE).max(1.0)))
            .bg(move || ink(tone));
        let half = view().w(px(OI_LINE)).flex_row();
        if start { half } else { half.justify_end() }.child(line)
    };
    view()
        .test_id(&format!("chain-row-{i}"))
        .h(px(RUNG_H))
        .flex_row()
        .child(price_cell(
            key,
            quoted(OptionSide::Call),
            legs,
            i,
            OptionSide::Call,
        ))
        .child(
            view()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_1()
                .child(
                    text(move || rung.with(|r| r.strike.clone()))
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || {
                            if atm.get() {
                                theme().primary
                            } else {
                                theme().foreground
                            }
                        }),
                )
                .child(
                    view()
                        .flex_row()
                        .child(half(false, |r| r.call_oi, Tone::Down))
                        .child(half(true, |r| r.put_oi, Tone::Up)),
                ),
        )
        .child(price_cell(
            key,
            quoted(OptionSide::Put),
            legs,
            i,
            OptionSide::Put,
        ))
        .into_element()
}

/// One option's price over its change. A press picks it; under the pointer,
/// two small buttons add it to the basket as a bought or a sold leg.
fn price_cell(
    key: &str,
    quoted: Memo<Quoted>,
    legs: Memo<Option<LegButtons>>,
    row: usize,
    side: OptionSide,
) -> AnyElement {
    let (press, leg_key) = (key.to_owned(), key.to_owned());
    let price = button()
        .size_full()
        .items_center()
        .justify_center()
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill)))
        .on_press(move || post(&press, Action::Pick { row, side }))
        .child(
            text(move || quoted.with(|q| q.price.clone()))
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
        .child(
            text(move || quoted.with(|q| q.change.clone()))
                .text_xs()
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || ink(quoted.with(|q| q.tone))),
        );
    let buttons = dynamic(move || {
        let key = leg_key.clone();
        legs.get().map(|legs| {
            let one = |(letter, name): (String, String), sell: bool| {
                let key = key.clone();
                let ground = move || ink(if sell { Tone::Down } else { Tone::Up });
                button()
                    .accessibility_label(name.clone())
                    .tooltip(text(name))
                    .w(px(32.0))
                    .h(px(18.0))
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(ground)
                    .on_press(move || post(&key, Action::AddLeg { row, side, sell }))
                    .child(
                        text(letter)
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || theme().background),
                    )
            };
            let holder = view()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .justify_center()
                .gap_0p5()
                .app_class("opacity-0 group-hover:opacity-100 focus-within:opacity-100");
            match side {
                OptionSide::Call => holder.right(px(4.0)),
                OptionSide::Put => holder.left(px(4.0)),
            }
            .child(one(legs.buy, false))
            .child(one(legs.sell, true))
        })
    });
    view()
        .app_class("group")
        .relative()
        .flex_1()
        .bg(move || {
            if quoted.with(|q| q.itm) {
                token(LOOK_TOKENS.in_money)
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .child(price)
        .child(buttons)
        .into_element()
}

/// The smile's key over its plot.
fn smile(smile: Memo<(Vec<Key>, Chart)>) -> AnyElement {
    let keys = computed(move || smile.with(|(k, _)| k.clone()));
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || options::key_row(keys.get())))
        .child(view().flex_1().min_h_0().p_2().child(options::chart(
            "chain-smile",
            computed(move || smile.with(|(_, c)| c.clone())),
        )))
        .into_element()
}

/// A heading of the table or the heatmap.
fn head(words: String, width: f32) -> Text {
    text(words)
        .w(px(width))
        .flex_none()
        .px_1()
        .text_right()
        .text_xs()
        .text_color(move || theme().muted_foreground)
}

/// The table: its headings drawn again only when they change, its rows
/// kept by their place and each cell following its own figure.
fn table(key: String, t: Memo<ChainTable>) -> AnyElement {
    let heads = computed(move || {
        t.with(|t| {
            (
                t.calls.clone(),
                t.puts.clone(),
                t.strike.clone(),
                t.columns.clone(),
            )
        })
    });
    let width = computed(move || {
        #[allow(clippy::cast_precision_loss)]
        let n = t.with(|t| t.columns.len()) as f32;
        2.0 * n * COL_W + STRIKE_W
    });
    let rows = computed(move || t.with(|t| t.rows.clone()));
    let price = computed(move || t.with(|t| t.price_column));
    let count = computed(move || t.with(|t| t.columns.len()));
    scroll()
        .test_id("chain-table")
        .flex_1()
        .child(
            scroll().horizontal().child(
                view()
                    .w(move || px(width.get()))
                    .child(dynamic(move || {
                        let (calls, puts, strike, columns) = heads.get();
                        view()
                            .child(
                                view()
                                    .flex_row()
                                    .child(
                                        text(calls)
                                            .flex_1()
                                            .text_center()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || theme().foreground),
                                    )
                                    .child(view().w(px(STRIKE_W)).flex_none())
                                    .child(
                                        text(puts)
                                            .flex_1()
                                            .text_center()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || theme().foreground),
                                    ),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(move || theme().border)
                                    .children(
                                        columns
                                            .iter()
                                            .rev()
                                            .map(|c| explained(c, head(c.clone(), COL_W))),
                                    )
                                    .child(explained(
                                        &strike.clone(),
                                        head(strike, STRIKE_W).text_center(),
                                    ))
                                    .children(
                                        columns
                                            .iter()
                                            .map(|c| explained(c, head(c.clone(), COL_W))),
                                    ),
                            )
                            .into_element()
                    }))
                    .child(each(
                        move || (0..rows.with(Vec::len)).collect::<Vec<_>>(),
                        |i: &usize| *i,
                        move |i, _| strike_row(&key, rows, price, count, i.get_untracked()),
                    )),
            ),
        )
        .into_element()
}

/// Row `i` of the table, following its own figures.
fn strike_row(
    key: &str,
    rows: Memo<Vec<Row>>,
    price: Memo<usize>,
    count: Memo<usize>,
    i: usize,
) -> AnyElement {
    let row = computed(move || rows.with(|r| r.get(i).cloned().unwrap_or_default()));
    let atm = computed(move || row.with(|r| r.atm));
    let (kc, kp) = (key.to_owned(), key.to_owned());
    view()
        .test_id(&format!("chain-row-{i}"))
        .flex_row()
        .py_0p5()
        .border_b_1()
        .border_color(move || theme().border.opacity(0.4))
        .bg(move || {
            if atm.get() {
                theme().primary.opacity(0.12)
            } else {
                theme().background.opacity(0.0)
            }
        })
        .child(side_cells(kc, row, OptionSide::Call, i, price, count))
        .child(strike_cell(row, atm, true))
        .child(side_cells(kp, row, OptionSide::Put, i, price, count))
        .into_element()
}

/// A row's strike: in the main colour and bold at the money. Its words
/// follow the row; it is drawn again only when it comes to or leaves the
/// money.
fn strike_cell<R: StrikeOf + Clone + Default + PartialEq + 'static>(
    row: Memo<R>,
    atm: Memo<bool>,
    centred: bool,
) -> AnyElement {
    view()
        .w(px(STRIKE_W))
        .flex_none()
        .child(dynamic(move || {
            let at = atm.get();
            text(move || row.with(|r| r.strike().to_owned()))
                .when(centred, Text::text_center)
                .text_sm()
                .font_family(numbers)
                .tabular_nums()
                .font_weight(if at {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(move || {
                    if at {
                        theme().primary
                    } else {
                        theme().foreground
                    }
                })
                .into_element()
        }))
        .into_element()
}

/// A row with a strike.
trait StrikeOf {
    fn strike(&self) -> &str;
}

impl StrikeOf for Row {
    fn strike(&self) -> &str {
        &self.strike
    }
}

impl StrikeOf for HeatRow {
    fn strike(&self) -> &str {
        &self.strike
    }
}

/// One side's cells of a row, kept by their column: the calls' mirrored,
/// so both sides read from the strike.
fn side_cells(
    key: String,
    row: Memo<Row>,
    which: OptionSide,
    i: usize,
    price: Memo<usize>,
    count: Memo<usize>,
) -> AnyElement {
    let side = computed(move || {
        row.with(|r| match which {
            OptionSide::Call => r.call.clone(),
            OptionSide::Put => r.put.clone(),
        })
    });
    view()
        .flex_row()
        .child(each(
            move || {
                let n = count.get();
                let mut columns: Vec<usize> = (0..n).collect();
                if which == OptionSide::Call {
                    columns.reverse();
                }
                columns
            },
            |c: &usize| *c,
            move |c, _| {
                let c = c.get_untracked();
                let cell =
                    computed(move || side.with(|s| s.cells.get(c).cloned().unwrap_or_default()));
                let itm = computed(move || side.with(|s| s.itm));
                let figure = text(move || cell.with(|c| c.text.clone()))
                    .text_sm()
                    .font_family(numbers)
                    .tabular_nums()
                    .text_right()
                    .text_color(move || ink(cell.with(|c| c.tone)));
                let base = view()
                    .w(px(COL_W))
                    .flex_none()
                    .px_1()
                    .items_end()
                    .bg(move || {
                        if itm.get() {
                            token(LOOK_TOKENS.in_money)
                        } else {
                            AdaptiveColor::TRANSPARENT
                        }
                    });
                if c != price.get_untracked() {
                    return base.child(figure).into_element();
                }
                let key = key.clone();
                base.child(
                    button()
                        .rounded_sm()
                        .px_1()
                        .active(|s| s.bg(move || theme().primary.opacity(0.2)))
                        .on_press(move || {
                            post(
                                &key,
                                Action::Pick {
                                    row: i,
                                    side: which,
                                },
                            )
                        })
                        .child(figure.font_weight(FontWeight::SEMIBOLD)),
                )
                .into_element()
            },
        ))
        .into_element()
}

/// The heatmap: its rows kept by their place, each cell following its own
/// figure and shade.
fn heatmap(h: Memo<HeatGrid>) -> AnyElement {
    let heads = computed(move || h.with(|h| (h.strike.clone(), h.columns.clone())));
    let rows = computed(move || h.with(|h| h.rows.clone()));
    let count = computed(move || h.with(|h| h.columns.len()));
    scroll()
        .test_id("chain-heatmap")
        .flex_1()
        .child(
            scroll().horizontal().child(
                view()
                    .p_2()
                    .child(dynamic(move || {
                        let (strike, columns) = heads.get();
                        view()
                            .flex_row()
                            .py_1()
                            .border_b_1()
                            .border_color(move || theme().border)
                            .child(
                                text(strike)
                                    .w(px(STRIKE_W))
                                    .flex_none()
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground),
                            )
                            .children(
                                columns
                                    .into_iter()
                                    .map(|c| explained(&c.clone(), head(c, COL_W))),
                            )
                            .into_element()
                    }))
                    .child(each(
                        move || (0..rows.with(Vec::len)).collect::<Vec<_>>(),
                        |i: &usize| *i,
                        move |i, _| heat_row(rows, count, i.get_untracked()),
                    )),
            ),
        )
        .into_element()
}

/// Row `i` of the heatmap.
fn heat_row(rows: Memo<Vec<HeatRow>>, count: Memo<usize>, i: usize) -> AnyElement {
    let row = computed(move || rows.with(|r| r.get(i).cloned().unwrap_or_default()));
    let atm = computed(move || row.with(|r| r.atm));
    view()
        .test_id(&format!("chain-heat-row-{i}"))
        .flex_row()
        .child(strike_cell(row, atm, false))
        .child(each(
            move || (0..count.get()).collect::<Vec<_>>(),
            |c: &usize| *c,
            move |c, _| {
                let c = c.get_untracked();
                let cell =
                    computed(move || row.with(|r| r.cells.get(c).cloned().unwrap_or_default()));
                view()
                    .w(px(COL_W))
                    .flex_none()
                    .px_1()
                    .py_0p5()
                    .items_end()
                    .bg(move || match cell.with(|c| c.shade) {
                        Some(shade) => theme().primary.opacity(0.08 + 0.62 * shade),
                        None => theme().background.opacity(0.0),
                    })
                    .child(
                        text(move || cell.with(|c| c.text.clone()))
                            .text_right()
                            .text_sm()
                            .font_family(numbers)
                            .tabular_nums()
                            .text_color(move || theme().foreground),
                    )
                    .into_element()
            },
        ))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracking::options::{Choice, Group};
    use serde_json::json;

    #[test]
    fn a_table_round_trips_through_json() {
        let chain = Chain {
            underlyings: Some(Choices {
                group: Group::Underlying,
                choices: vec![Choice {
                    label: "BANKNIFTY".into(),
                    chosen: true,
                }],
            }),
            body: ChainBody::Table(ChainTable {
                calls: "Calls (CE)".into(),
                puts: "Puts (PE)".into(),
                strike: "Strike".into(),
                columns: vec!["LTP".into(), "Chg %".into()],
                price_column: 0,
                rows: vec![Row {
                    strike: "24,000".into(),
                    atm: true,
                    call: Side {
                        itm: true,
                        cells: vec![
                            Cell {
                                text: "212.40".into(),
                                tone: Tone::Plain,
                            },
                            Cell {
                                text: "+3.1%".into(),
                                tone: Tone::Up,
                            },
                        ],
                    },
                    put: Side::default(),
                }],
            }),
            flags: vec![FlagButton {
                flag: Flag::OiUnit,
                label: "OI in lots".into(),
                on: false,
            }],
            ..Chain::default()
        };
        let value = serde_json::to_value(&chain).unwrap();
        assert_eq!(value["body"]["view"], "table");
        assert_eq!(value["body"]["rows"][0]["call"]["cells"][1]["tone"], "up");
        assert_eq!(value["flags"][0]["flag"], "oi_unit");
        assert_eq!(value["underlyings"]["group"], "underlying");
        assert_eq!(serde_json::from_value::<Chain>(value).unwrap(), chain);
    }

    #[test]
    fn a_pick_and_a_flip_name_themselves_in_words() {
        assert_eq!(
            serde_json::to_value(Action::Pick {
                row: 3,
                side: OptionSide::Put
            })
            .unwrap(),
            json!({ "action": "pick", "row": 3, "side": "put" })
        );
        assert_eq!(
            serde_json::to_value(Action::Flip {
                flag: Flag::ClickSells
            })
            .unwrap(),
            json!({ "action": "flip", "flag": "click_sells" })
        );
    }

    #[test]
    fn a_heatmap_crosses_with_its_shades() {
        let body = ChainBody::Heatmap(HeatGrid {
            strike: "Strike".into(),
            columns: vec!["CE Delta".into()],
            rows: vec![HeatRow {
                strike: "24,000".into(),
                atm: false,
                cells: vec![
                    HeatCell {
                        text: "0.52".into(),
                        shade: Some(0.5),
                    },
                    HeatCell {
                        text: "—".into(),
                        shade: None,
                    },
                ],
            }],
        });
        let value = serde_json::to_value(&body).unwrap();
        assert_eq!(value["view"], "heatmap");
        assert_eq!(serde_json::from_value::<ChainBody>(value).unwrap(), body);
    }
}
