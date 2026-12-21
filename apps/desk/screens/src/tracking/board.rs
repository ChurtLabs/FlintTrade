//! Positions, orders and the P&L dashboard: a table of rows under an
//! optional heading, or an empty state, with an optional note at the foot.
//!
//! In Practice the host sends the engine's Practice account (the heading
//! says when it was read); outside it, the desk order gate's journal of
//! today's orders, or the empty state that says where the figures come
//! from. The table is NSH's `DataTable`, its cells drawn here so each can
//! carry its own colour and a second line.

use nsh_base::{DataTableAlign, DataTableCell, DataTableClasses, DataTableColumn, DataTableRows};
use nsh_base::{data_table, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::{Tone, empty_state, foot_note, ink, numbers};

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Board {
    /// The strip across the top: the account's heading and when it was
    /// read.
    pub heading: Option<Heading>,
    /// The rows, or what shows in their place.
    pub body: Body,
    /// The note at the foot.
    pub foot: Option<String>,
}

/// The strip across the top of a board.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Heading {
    /// The heading.
    pub title: String,
    /// When the figures were read: `Read at 10:41:00 IST`.
    pub read_at: Option<String>,
}

/// The rows, or what shows in their place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "body", rename_all = "snake_case")]
pub enum Body {
    /// A table.
    Table(Table),
    /// One quiet line, centred: why there is nothing to show.
    Note {
        /// The line.
        text: String,
    },
    /// A heading and how to fill the widget, centred.
    Empty {
        /// The heading.
        heading: String,
        /// How to fill it.
        detail: String,
    },
}

impl Default for Body {
    fn default() -> Self {
        Self::Note {
            text: String::new(),
        }
    }
}

/// A table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Table {
    /// The columns, left to right.
    pub columns: Vec<Column>,
    /// The rows, each a cell per column.
    pub rows: Vec<Vec<Cell>>,
}

/// A column.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Column {
    /// Its heading.
    pub title: String,
    /// Its width in points; the least, when it grows.
    pub width: f32,
    /// It takes the room the others leave.
    #[serde(default)]
    pub grow: bool,
    /// Its figures line up at the right.
    #[serde(default)]
    pub end: bool,
    /// Its figures are in the numbers typeface.
    #[serde(default)]
    pub numbers: bool,
    /// Its text is small.
    #[serde(default)]
    pub small: bool,
}

/// One cell.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    /// The text.
    pub text: String,
    /// Its colour.
    #[serde(default)]
    pub tone: Tone,
    /// A second, quiet line under it.
    #[serde(default)]
    pub note: Option<String>,
    /// On a page ([`super::page`]): it is a button posting
    /// [`super::Action::Press`] with this id.
    #[serde(default)]
    pub press: Option<String>,
}

impl Cell {
    /// `text` in main text.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// `text` in `tone`.
    #[must_use]
    pub fn toned(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
            note: None,
            press: None,
        }
    }

    /// A button with `label` posting [`super::Action::Press`] `id`, on a
    /// page.
    #[must_use]
    pub fn press(label: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            text: label.into(),
            press: Some(id.into()),
            ..Self::default()
        }
    }
}

/// A row's height: two lines when any cell has a note.
fn row_height(table: &Table) -> f32 {
    if table.rows.iter().flatten().any(|c| c.note.is_some()) {
        44.0
    } else {
        30.0
    }
}

/// Which body is shown, without its figures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Table,
    Note,
    Empty,
}

/// The board `board` holds.
pub(super) fn draw(board: Memo<Board>) -> AnyElement {
    let heading = computed(move || board.with(|b| b.heading.clone()));
    let foot = computed(move || board.with(|b| b.foot.clone()));
    let shape = computed(move || {
        board.with(|b| match b.body {
            Body::Table(_) => Shape::Table,
            Body::Note { .. } => Shape::Note,
            Body::Empty { .. } => Shape::Empty,
        })
    });
    let body = dynamic(move || match shape.get() {
        Shape::Table => table(computed(move || match board.with(|b| b.body.clone()) {
            Body::Table(t) => t,
            _ => Table::default(),
        })),
        Shape::Note => text(move || match board.with(|b| b.body.clone()) {
            Body::Note { text } => text,
            _ => String::new(),
        })
        .flex_1()
        .p_4()
        .text_center()
        .self_center()
        .text_sm()
        .text_color(move || theme().muted_foreground)
        .into_element(),
        Shape::Empty => {
            let words = move || match board.with(|b| b.body.clone()) {
                Body::Empty { heading, detail } => (heading, detail),
                _ => (String::new(), String::new()),
            };
            empty_state(move || words().0, move || words().1).into_element()
        }
    });
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || heading.get().map(strip)))
        .child(view().flex_1().min_h_0().child(body))
        .child(dynamic(move || {
            foot.get().map(|words| foot_note(move || words.clone()))
        }))
        .into_element()
}

/// The strip across the top: the heading and when it was read.
fn strip(heading: Heading) -> AnyElement {
    view()
        .test_id("board-heading")
        .flex_none()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_x_2()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            text(heading.title)
                .flex_grow(1.0)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .children(heading.read_at.map(|at| {
            text(at)
                .text_xs()
                .text_color(move || theme().muted_foreground)
        }))
        .into_element()
}

/// The table: NSH's `DataTable` with each cell drawn here. Nothing
/// selects, sorts, moves or resizes, as in the widget it replaced.
fn table(table: Memo<Table>) -> AnyElement {
    let columns = computed(move || {
        table.with(|t| {
            t.columns
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let mut column = DataTableColumn::default();
                    column.key = format!("c{i}").into();
                    column.title = Some(c.title.clone().into());
                    column.width = Some(px(c.width));
                    column.min_width = Some(px(c.width));
                    column.grow = c.grow.then_some(1.0);
                    column.align = if c.end {
                        DataTableAlign::End
                    } else {
                        DataTableAlign::Start
                    };
                    column.selectable = Some(false);
                    column
                })
                .collect::<Vec<_>>()
        })
    });
    let data = computed(move || {
        table.with(|t| {
            (0..t.columns.len()).fold(DataTableRows::new(t.rows.len()), |rows, i| {
                rows.texts(
                    &format!("c{i}"),
                    t.rows
                        .iter()
                        .map(|r| r.get(i).map(|c| c.text.as_str()).unwrap_or_default()),
                )
            })
        })
    });
    let mut classes = DataTableClasses::default();
    classes.header = Some("border-b border-border".into());
    classes.header_cell = Some("px-2 text-xs text-muted-foreground".into());
    classes.cell = Some("px-2".into());
    data_table()
        .test_id("board-table")
        .flex_1()
        .min_h_0()
        .columns(move || columns.get())
        .data(move || data.get())
        .row_height(move || px(table.with(row_height)))
        .header_height(Some(px(26.0)))
        .row_selectable(false)
        .column_selectable(false)
        .resizable_columns(false)
        .movable_columns(false)
        .classes(classes)
        .render_cell(move |at: &DataTableCell| {
            let (row, column) = (at.row as usize, at.column as usize);
            let found = move || {
                table.with(|t| {
                    let cell = t.rows.get(row).and_then(|r| r.get(column)).cloned();
                    let look = t.columns.get(column).cloned().unwrap_or_default();
                    (cell.unwrap_or_default(), look)
                })
            };
            let (cell, look) = found();
            let tone = cell.tone;
            let figure = text(cell.text)
                .when(look.small, |t| t.text_xs())
                .when(!look.small, |t| t.text_sm())
                .when(look.numbers, |t| t.font_family(numbers).tabular_nums())
                .when(look.end, |t| t.text_right())
                .text_color(move || ink(tone));
            view()
                .size_full()
                .justify_center()
                .when(look.end, |v| v.items_end())
                .child(figure)
                .children(cell.note.map(|note| {
                    text(note)
                        .text_xs()
                        .text_color(move || theme().muted_foreground)
                }))
        })
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_round_trips_through_json() {
        let board = Board {
            heading: Some(Heading {
                title: "Practice positions".into(),
                read_at: Some("Read at 10:41:00 IST".into()),
            }),
            body: Body::Table(Table {
                columns: vec![Column {
                    title: "Open P&L".into(),
                    width: 92.0,
                    end: true,
                    numbers: true,
                    ..Column::default()
                }],
                rows: vec![vec![Cell::toned("+1,250.00", Tone::Good)]],
            }),
            foot: None,
        };
        let json = serde_json::to_value(&board).unwrap();
        assert_eq!(json["body"]["body"], "table");
        assert_eq!(serde_json::from_value::<Board>(json).unwrap(), board);
    }

    #[test]
    fn rows_with_a_second_line_stand_taller() {
        let mut table = Table {
            columns: vec![Column::default()],
            rows: vec![vec![Cell::plain("Sent")]],
        };
        let one = row_height(&table);
        table.rows[0][0].note = Some("Engine said placed".into());
        assert!(row_height(&table) > one);
    }
}
