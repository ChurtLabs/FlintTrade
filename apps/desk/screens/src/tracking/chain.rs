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
use super::{Action, Tone, ink, numbers, post};

/// A number column's width in the table and the heatmap.
const COL_W: f32 = 66.0;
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
            options::controls()
                .children(underlyings.map(|row| options::choices(&k, row)))
                .child(
                    options::row()
                        .child(options::choices(&k, views))
                        .child(options::choices(&k, expiries)),
                )
                .child(
                    options::row()
                        .children(flags.into_iter().map(|f| flag_button(&k, f)))
                        .child(view().flex_1())
                        .child(options::stepper(&k, strikes)),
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

/// A switch's button: outlined, filled while on.
fn flag_button(key: &str, f: FlagButton) -> AnyElement {
    let (key, flag, on) = (key.to_owned(), f.flag, f.on);
    button()
        .test_id(&format!("chain-{}", flag.name()))
        .selected(on)
        .rounded_md()
        .px_2()
        .py_0p5()
        .border_1()
        .border_color(move || theme().border)
        .when(on, |b| b.bg(move || theme().accent))
        .active(|s| s.bg(move || theme().accent))
        .on_press(move || post(&key, Action::Flip { flag }))
        .child(
            text(f.label)
                .text_xs()
                .text_color(move || theme().foreground),
        )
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
                                            .text_color(move || ink(Tone::Down)),
                                    )
                                    .child(view().w(px(STRIKE_W)).flex_none())
                                    .child(
                                        text(puts)
                                            .flex_1()
                                            .text_center()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || ink(Tone::Up)),
                                    ),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(move || theme().border)
                                    .children(columns.iter().rev().map(|c| head(c.clone(), COL_W)))
                                    .child(head(strike, STRIKE_W).text_center())
                                    .children(columns.iter().map(|c| head(c.clone(), COL_W))),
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
                            theme().muted.opacity(0.5)
                        } else {
                            theme().background.opacity(0.0)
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
                            .children(columns.into_iter().map(|c| head(c, COL_W)))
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
