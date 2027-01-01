//! Positions, the portfolio, orders and the P&L dashboard: a table of rows under an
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

use super::options::{self, Choices, Figure};
use super::watchlists::find_field;
use super::{Art, Tone, empty_with, foot_note, ink, numbers};

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Board {
    /// The strip across the top: the account's heading and when it was
    /// read.
    pub heading: Option<Heading>,
    /// The figure the widget is opened for, and those under it.
    #[serde(default)]
    pub summary: Option<Summary>,
    /// The lists to choose from.
    #[serde(default)]
    pub tabs: Option<Choices>,
    /// The account the figures are of, and the others to choose.
    #[serde(default)]
    pub account: Option<Choices>,
    /// The field that looks a row up, by what it says while it is empty.
    /// What is typed is posted as [`super::Action::FindShare`].
    #[serde(default)]
    pub find: Option<String>,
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

/// One large figure, with smaller ones under it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    /// Its label.
    pub label: String,
    /// The figure, formatted.
    pub value: String,
    /// Its colour.
    pub tone: Tone,
    /// When it was read.
    pub read_at: Option<String>,
    /// The figures it is made of, each on a line of its own.
    pub parts: Vec<Figure>,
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
        /// The drawing over them.
        #[serde(default)]
        art: Art,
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
    /// It is a button posting [`super::Action::Press`] with this id: any
    /// cell of a page ([`super::page`]), and the last of a board's row.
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
    /// In a column that grows it is the words alone, as wide as the column.
    #[must_use]
    pub fn press(label: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            text: label.into(),
            press: Some(id.into()),
            ..Self::default()
        }
    }
}

/// The height of a row of one line.
const ONE_LINE: f32 = 30.0;

/// A row's height: two lines when any cell has a note.
fn row_height(table: &Table) -> f32 {
    if table.rows.iter().flatten().any(|c| c.note.is_some()) {
        44.0
    } else {
        ONE_LINE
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
pub(super) fn draw(key: String, board: Memo<Board>) -> AnyElement {
    let summary = computed(move || board.with(|b| b.summary.clone()));
    let bar = computed(move || board.with(|b| (b.tabs.clone(), b.account.clone())));
    let heading = computed(move || board.with(|b| b.heading.clone()));
    let foot = computed(move || board.with(|b| b.foot.clone()));
    let find = computed(move || board.with(|b| b.find.clone()));
    let find_key = key.clone();
    let shape = computed(move || {
        board.with(|b| match b.body {
            Body::Table(_) => Shape::Table,
            Body::Note { .. } => Shape::Note,
            Body::Empty { .. } => Shape::Empty,
        })
    });
    let key_of = key.clone();
    let body = dynamic(move || match shape.get() {
        Shape::Table => fitted(
            key_of.clone(),
            computed(move || match board.with(|b| b.body.clone()) {
                Body::Table(t) => t,
                _ => Table::default(),
            }),
        ),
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
                Body::Empty {
                    heading, detail, ..
                } => (heading, detail),
                _ => (String::new(), String::new()),
            };
            let art = computed(move || {
                board.with(|b| match b.body {
                    Body::Empty { art, .. } => art,
                    _ => Art::default(),
                })
            });
            empty_with(art.get(), move || words().0, move || words().1).into_element()
        }
    });
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || heading.get().map(strip)))
        .child(dynamic(move || {
            let (tabs, account) = bar.get();
            (tabs.is_some() || account.is_some()).then(|| {
                view()
                    .flex_none()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_x_2()
                    .px_2()
                    .border_b_1()
                    .border_color(move || theme().border)
                    .children(tabs.map(|row| options::choices(&key, row)))
                    .children(
                        account.map(|row| {
                            view().flex_none().py_1().child(options::choices(&key, row))
                        }),
                    )
            })
        }))
        .child(dynamic(move || summary.get().map(summary_strip)))
        .child(dynamic(move || {
            find.get().map(|hint| {
                view()
                    .flex_none()
                    .flex_row()
                    .px_2()
                    .pt_2()
                    .child(find_field(
                        find_key.clone(),
                        move || hint.clone(),
                        signal(String::new()),
                    ))
            })
        }))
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

/// The large figure at the top, and those it is made of.
fn summary_strip(s: Summary) -> AnyElement {
    let tone = s.tone;
    let quiet = |words: String| {
        text(words)
            .text_xs()
            .text_color(move || theme().muted_foreground)
    };
    view()
        .test_id("board-summary")
        .flex_none()
        .px_2()
        .pt_3()
        .pb_2()
        .gap_1()
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            view()
                .flex_row()
                .items_center()
                .child(
                    text(s.label)
                        .flex_grow(1.0)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .children(s.read_at.map(quiet)),
        )
        .child(
            text(s.value)
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || ink(tone)),
        )
        .children(s.parts.into_iter().map(|f| {
            let tone = f.tone;
            view()
                .flex_row()
                .items_center()
                .child(quiet(f.label).flex_grow(1.0))
                .child(
                    text(f.value)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || ink(tone)),
                )
        }))
        .into_element()
}

/// The rows as a table where its columns fit, or else each row as two
/// lines: its first and last cells, then the ones between by name.
fn fitted(key: String, rows: Memo<Table>) -> AnyElement {
    let room = signal(0.0_f32);
    let stacked = computed(move || {
        let needed: f32 = rows.with(|t| t.columns.iter().map(|c| c.width).sum());
        room.get() > 0.0 && room.get() < needed
    });
    view()
        .size_full()
        .on_layout(move |b: &Bounds<Points>| room.set(b.size.width.0))
        .child(dynamic(move || {
            if stacked.get() {
                stack(key.clone(), rows)
            } else {
                table(key.clone(), rows)
            }
        }))
        .into_element()
}

/// The rows as two lines each.
fn stack(key: String, rows: Memo<Table>) -> AnyElement {
    scroll()
        .test_id("board-stack")
        .flex_1()
        .min_h_0()
        .child(each(
            move || rows.with(|t| (0..t.rows.len()).collect::<Vec<_>>()),
            |i: &usize| *i,
            move |i, _| {
                let cells = computed(move || {
                    rows.with(|t| t.rows.get(i.get()).cloned().unwrap_or_default())
                });
                let names = computed(move || {
                    rows.with(|t| t.columns.iter().map(|c| c.title.clone()).collect())
                });
                stacked_row(key.clone(), names, cells)
            },
        ))
        .into_element()
}

/// The buttons among a row's cells but its last, for its first line.
fn presses(cells: &[Cell]) -> Vec<(String, String)> {
    let between = cells.get(1..cells.len().saturating_sub(1));
    between
        .unwrap_or_default()
        .iter()
        .filter_map(|cell| Some((cell.press.clone()?, cell.text.clone())))
        .collect()
}

/// What a cell between the first and the last says on the second line: its
/// figure, or beside its button what its note says.
fn said(cell: &Cell) -> Option<Cell> {
    let text = match cell.press {
        Some(_) => cell.note.clone()?,
        None => cell.text.clone(),
    };
    (!text.is_empty()).then(|| Cell {
        text,
        tone: cell.tone,
        ..Cell::default()
    })
}

/// One row as two lines. Its buttons are drawn apart from its figures: they
/// move with the prices, and a button replaced under a press would never
/// hear it.
fn stacked_row(key: String, names: Memo<Vec<String>>, cells: Memo<Vec<Cell>>) -> AnyElement {
    let first = computed(move || cells.with(|c| c.first().cloned().unwrap_or_default()));
    let last = computed(move || cells.with(|c| c.last().cloned().unwrap_or_default()));
    let between = computed(move || cells.with(|c| presses(c)));
    let other = key.clone();
    view()
        .flex_none()
        .px_3()
        .py_2()
        .gap_1()
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            view()
                .flex_row()
                .items_baseline()
                .gap_2()
                .child(dynamic(move || {
                    small_figure(&first.get())
                        .flex_1()
                        .min_w_0()
                        .number_of_lines(1)
                        .font_weight(FontWeight::SEMIBOLD)
                        .into_element()
                }))
                .child(dynamic(move || {
                    let pills = between
                        .get()
                        .into_iter()
                        .map(|(id, label)| super::page::pill(&other, id, label));
                    view()
                        .flex_row()
                        .flex_none()
                        .gap_2()
                        .children(pills)
                        .into_element()
                }))
                .child(dynamic(move || {
                    let last = last.get();
                    match last.press.clone() {
                        Some(id) => super::page::pill(&key, id, last.text),
                        None => small_figure(&last)
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .into_element(),
                    }
                })),
        )
        .child(dynamic(move || second_line(&names.get(), &cells.get())))
        .into_element()
}

/// A cell's figure, small, in its colour.
fn small_figure(cell: &Cell) -> nsh_core::prelude::Text {
    let tone = cell.tone;
    text(cell.text.clone())
        .text_xs()
        .font_family(numbers)
        .tabular_nums()
        .text_color(move || ink(tone))
}

/// The cells between a row's first and last, each after its column's name,
/// and the quiet lines under those two.
fn second_line(names: &[String], cells: &[Cell]) -> AnyElement {
    let between = names
        .iter()
        .zip(cells)
        .skip(1)
        .take(cells.len().saturating_sub(2))
        .filter_map(|(name, cell)| Some((name, said(cell)?)))
        .map(|(name, cell)| {
            view()
                .flex_row()
                .items_baseline()
                .gap_1()
                .child(
                    text(name.clone())
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .child(small_figure(&cell))
        });
    let last = cells.get(1..).and_then(<[Cell]>::last);
    view()
        .flex_row()
        .flex_wrap()
        .gap_x_3()
        .gap_y_0p5()
        .children(between)
        .children(
            [last, cells.first()]
                .into_iter()
                .filter_map(|cell| cell?.note.clone())
                .map(|note| {
                    text(note)
                        .text_xs()
                        .text_color(move || theme().muted_foreground)
                }),
        )
        .into_element()
}

/// The table: NSH's `DataTable` with each cell drawn here. Nothing
/// selects, sorts, moves or resizes, as in the widget it replaced.
fn table(key: String, table: Memo<Table>) -> AnyElement {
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
    // Only how many rows there are: the table draws a whole row again when
    // its text here changes, and each cell below follows its own.
    let data = computed(move || DataTableRows::new(table.with(|t| t.rows.len())));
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
            // Drawn again only when this cell changes: figures move with the
            // prices, and a button replaced under a press would never hear
            // it.
            let found = computed(move || {
                table.with(|t| {
                    let cell = t.rows.get(row).and_then(|r| r.get(column)).cloned();
                    let look = t.columns.get(column).cloned().unwrap_or_default();
                    (cell.unwrap_or_default(), look, row_height(t) > ONE_LINE)
                })
            });
            let key = key.clone();
            dynamic(move || {
                let (cell, look, tall) = found.get();
                let pressed = cell
                    .press
                    .clone()
                    .map(|id| super::page::pill(&key, id, cell.text.clone()));
                let tone = cell.tone;
                // In a table of two lines every figure sits on the first.
                let note = cell.note.or_else(|| tall.then(|| " ".to_owned()));
                let figure = text(cell.text)
                    .number_of_lines(1)
                    .when(look.small, |t| t.text_xs())
                    .when(!look.small, |t| t.text_sm())
                    .when(look.numbers, |t| t.font_family(numbers).tabular_nums())
                    .when(look.end, |t| t.text_right())
                    .text_color(move || ink(tone));
                view()
                    .size_full()
                    .justify_center()
                    .when(look.end, |v| v.items_end())
                    .child(pressed.unwrap_or_else(|| figure.into_element()))
                    .children(note.map(|note| {
                        text(note)
                            .number_of_lines(1)
                            .text_xs()
                            .text_color(move || theme().muted_foreground)
                    }))
                    .into_element()
            })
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
            summary: None,
            tabs: None,
            account: None,
            find: None,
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

    #[test]
    fn a_narrow_row_keeps_every_button_and_what_its_note_says() {
        let stop = Cell {
            note: Some("5 until today's close".into()),
            ..Cell::press("Add a stop", "stop:x")
        };
        let row = [
            Cell::press("SBIN", "name"),
            Cell::plain("20"),
            stop.clone(),
            Cell::press("Close", "close:x"),
        ];
        let between = [("stop:x".to_owned(), "Add a stop".to_owned())];
        assert_eq!(presses(&row), between);
        assert_eq!(said(&stop).unwrap().text, "5 until today's close");
        assert_eq!(said(&Cell::press("Add a stop", "stop:x")), None);
        assert_eq!(said(&row[1]).unwrap().text, "20");
        assert_eq!(said(&Cell::default()), None);
        assert!(presses(&row[..1]).is_empty() && presses(&[]).is_empty());
    }
}
