//! The option chain: calls on the left, strikes in the middle, puts on the
//! right, one row per strike.
//!
//! The host sends the whole table, already worded and formatted, as
//! [`ChainTable`] in event [`CHAIN_EVENT`], each time a price moves or a
//! setting changes. A press on a price posts [`Pick`] as
//! [`PICK_POST`]; the host decides what it does (the desk adds that
//! option to the basket). Nothing here places an order.

use nsh_base::{button, theme};
use nsh_core::JsonValue;
use nsh_core::element::Root;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

/// The event that carries a [`ChainTable`] from the host.
pub const CHAIN_EVENT: &str = "flinttrade.chain";

/// The post that carries a [`Pick`] to the host.
pub const PICK_POST: &str = "flinttrade.chain.pick";

/// The chain as an NSH app root, for a host to load. It declares the one
/// host post it makes, [`PICK_POST`]: NSH refuses a post its root has not
/// declared, and this root may make no other.
#[must_use]
pub fn root() -> Root {
    let mut capabilities = nsh_core::access::Capabilities::default();
    capabilities.host = vec![PICK_POST.to_owned()];
    Root::of::<OptionChain>().capabilities(capabilities)
}

/// What the screen draws.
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

/// The colour of a figure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    /// Main text.
    #[default]
    Plain,
    /// A rise.
    Up,
    /// A fall.
    Down,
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

/// A press on a price: the row's index in [`ChainTable::rows`] and the
/// option.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    /// The row's index.
    pub row: usize,
    /// The option.
    pub side: OptionSide,
}

/// A number column's width.
const COL_W: f32 = 66.0;
/// The strike column's width.
const STRIKE_W: f32 = 76.0;

/// What the host sent last, if anything; one per surface.
#[derive(Clone, Default)]
struct Shown(Option<ChainTable>);

/// The option chain screen: the root of the surface the host shows it on.
#[component]
pub fn OptionChain() -> impl IntoElement {
    let shown = global::<Shown>();
    on_host_event(
        CHAIN_EVENT,
        move |data: &JsonValue| match serde_json::from_value::<ChainTable>(data.clone()) {
            Ok(table) => shown.set(Shown(Some(table))),
            Err(e) => log::warn!("{CHAIN_EVENT}: {e}"),
        },
    );
    view()
        .flex_1()
        .bg(move || theme().background)
        .child(dynamic(move || {
            shown.with(|Shown(table)| table.clone()).map(table)
        }))
}

fn up() -> AdaptiveColor {
    let theme = theme();
    theme.color("up").unwrap_or(theme.primary)
}

fn down() -> AdaptiveColor {
    let theme = theme();
    theme.color("down").unwrap_or(theme.destructive)
}

fn ink(tone: Tone) -> AdaptiveColor {
    match tone {
        Tone::Plain => theme().foreground,
        Tone::Up => up(),
        Tone::Down => down(),
    }
}

fn table(table: ChainTable) -> AnyElement {
    let n = table.columns.len();
    #[allow(clippy::cast_precision_loss)]
    let width = (2 * n) as f32 * COL_W + STRIKE_W;
    let head = |label: &str| {
        text(label.to_owned())
            .w(px(COL_W))
            .flex_none()
            .px_1()
            .text_right()
            .text_xs()
            .text_color(move || theme().muted_foreground)
    };
    let sides = view()
        .flex_row()
        .child(
            text(table.calls.clone())
                .flex_1()
                .text_center()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(down),
        )
        .child(view().w(px(STRIKE_W)).flex_none())
        .child(
            text(table.puts.clone())
                .flex_1()
                .text_center()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(up),
        );
    let header = view()
        .flex_row()
        .py_1()
        .border_b_1()
        .border_color(move || theme().border)
        .children(table.columns.iter().rev().map(|c| head(c)))
        .child(
            text(table.strike.clone())
                .w(px(STRIKE_W))
                .flex_none()
                .text_center()
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .children(table.columns.iter().map(|c| head(c)));
    let price = table.price_column;
    let rows = table
        .rows
        .into_iter()
        .enumerate()
        .map(move |(i, row)| strike_row(i, row, price));
    scroll()
        .flex_1()
        .child(
            scroll().horizontal().child(
                view()
                    .w(px(width))
                    .child(sides)
                    .child(header)
                    .children(rows),
            ),
        )
        .into_element()
}

fn strike_row(i: usize, row: Row, price: usize) -> AnyElement {
    let atm = row.atm;
    let calls = side_cells(i, row.call, OptionSide::Call, price);
    let puts = side_cells(i, row.put, OptionSide::Put, price);
    view()
        .flex_row()
        .py_0p5()
        .border_b_1()
        .border_color(move || theme().border.opacity(0.4))
        .when(atm, |v| v.bg(move || theme().primary.opacity(0.12)))
        .children(calls)
        .child(
            text(row.strike)
                .w(px(STRIKE_W))
                .flex_none()
                .text_center()
                .text_sm()
                .tabular_nums()
                .font_weight(if atm {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(move || {
                    if atm {
                        theme().primary
                    } else {
                        theme().foreground
                    }
                }),
        )
        .children(puts)
        .into_element()
}

fn side_cells(i: usize, side: Side, which: OptionSide, price: usize) -> Vec<AnyElement> {
    let itm = side.itm;
    let mut cells: Vec<AnyElement> = side
        .cells
        .into_iter()
        .enumerate()
        .map(|(c, cell)| {
            let tone = cell.tone;
            let figure = text(cell.text)
                .text_sm()
                .tabular_nums()
                .text_right()
                .text_color(move || ink(tone));
            let base = view()
                .w(px(COL_W))
                .flex_none()
                .px_1()
                .items_end()
                .when(itm, |v| v.bg(move || theme().muted.opacity(0.5)));
            if c == price {
                let pick = Pick {
                    row: i,
                    side: which,
                };
                base.child(
                    button()
                        .rounded_sm()
                        .px_1()
                        .active(|s| s.bg(move || theme().primary.opacity(0.2)))
                        .on_press(move || {
                            if let Ok(args) = serde_json::to_value(pick) {
                                host_post(PICK_POST, args);
                            }
                        })
                        .child(figure.font_weight(FontWeight::SEMIBOLD)),
                )
                .into_element()
            } else {
                base.child(figure).into_element()
            }
        })
        .collect();
    if which == OptionSide::Call {
        cells.reverse();
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_round_trips_through_json() {
        let table = ChainTable {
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
        };
        let json = serde_json::to_value(&table).unwrap();
        assert_eq!(json["rows"][0]["call"]["cells"][1]["tone"], "up");
        assert_eq!(serde_json::from_value::<ChainTable>(json).unwrap(), table);
    }

    #[test]
    fn a_pick_names_its_side_in_words() {
        let pick = Pick {
            row: 3,
            side: OptionSide::Put,
        };
        assert_eq!(
            serde_json::to_value(pick).unwrap(),
            serde_json::json!({ "row": 3, "side": "put" })
        );
    }
}
