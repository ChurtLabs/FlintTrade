//! A script beside what became of its lines: the whole text at the left,
//! each line numbered with a mark in the colour of its outcome, and at the
//! right the lines worth reading, in groups that fold.
//!
//! A press on a group or on one of its lines only asks the host
//! ([`Action::Press`]). The host answers with the group open, or with the
//! line to show ([`Script::shown`]), which is brought into view and lit.

use nsh_base::{
    DataTable, DataTableAlign, DataTableApi, DataTableCell, DataTableClasses, DataTableColumn,
    DataTableRange, DataTableRows, button, data_table, theme,
};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::{Action, CODE_FEATURES, Tone, code, ink, numbers, post};
use crate::chrome::token;
use crate::look::LOOK_TOKENS;

/// A line's height.
const ROW_H: f32 = 20.0;
/// How wide the numbers' column is.
const NUMBER_W: f32 = 56.0;
/// How wide one character of the code typeface is at this size.
const CHAR_W: f32 = 7.3;
/// The lines kept above the one shown.
const ABOVE: u32 = 4;

/// The script and the groups.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Script {
    /// Every line, in order.
    pub lines: Vec<Line>,
    /// The line to bring into view, from 1.
    #[serde(default)]
    pub shown: Option<u32>,
    /// The groups at the right, top to bottom.
    pub groups: Vec<Findings>,
}

/// One line of the script.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// Its text.
    pub text: String,
    /// The colour of the mark beside it; [`Tone::Plain`] has none, and a
    /// line in [`Tone::Muted`] is quiet itself.
    #[serde(default)]
    pub tone: Tone,
}

/// Lines with the same outcome.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Findings {
    /// What a press on its heading posts.
    pub id: String,
    /// The outcome.
    pub title: String,
    /// How many lines, in words.
    pub count: String,
    /// Its colour, as beside the lines.
    #[serde(default)]
    pub tone: Tone,
    /// Its lines show.
    pub open: bool,
    /// The lines.
    pub items: Vec<Finding>,
    /// What is said of the lines not listed.
    #[serde(default)]
    pub more: Option<String>,
}

/// One line, or some next to each other, and why.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// What a press posts.
    pub id: String,
    /// Which lines, in words.
    pub at: String,
    /// The first one's text.
    pub text: String,
    /// Why, in plain words.
    #[serde(default)]
    pub why: Vec<String>,
    /// It is the one the script shows.
    #[serde(default)]
    pub chosen: bool,
}

/// Draws the script `height` points tall.
pub(super) fn draw(
    key: String,
    script: Memo<Script>,
    height: impl Fn() -> f32 + 'static,
) -> AnyElement {
    let groups = computed(move || script.with(|s| s.groups.clone()));
    let pane = |v: View| {
        v.h_full()
            .min_w_0()
            .rounded_lg()
            .border_1()
            .border_color(move || token(LOOK_TOKENS.pane_line))
            .bg(move || theme().background)
            .overflow_hidden()
    };
    view()
        .w_full()
        .h(move || px(height()))
        .flex_row()
        .gap_3()
        .child(pane(view()).flex_1().child(source(script)))
        .child(
            pane(view())
                .flex_1()
                .child(
                    scroll()
                        .test_id("script-findings")
                        .size_full()
                        .child(dynamic(move || {
                            view()
                                .w_full()
                                .children(
                                    groups
                                        .get()
                                        .into_iter()
                                        .enumerate()
                                        .map(|(i, group)| findings(&key, i > 0, group)),
                                )
                                .into_element()
                        })),
                ),
        )
        .into_element()
}

/// The script's text, drawn only where it is in view.
fn source(script: Memo<Script>) -> AnyElement {
    let table = component_ref::<DataTable>();
    let lines = computed(move || script.with(|s| s.lines.clone()));
    let shown = computed(move || script.with(|s| s.shown));
    let columns = computed(move || {
        let longest = lines.with(|l| {
            l.iter()
                .map(|line| line.text.chars().count())
                .max()
                .unwrap_or(0)
        });
        #[allow(clippy::cast_precision_loss)]
        let width = longest.min(2_000) as f32 * CHAR_W + 24.0;
        let mut number = DataTableColumn::default();
        number.key = "number".into();
        number.title = Some("".into());
        number.width = Some(px(NUMBER_W));
        number.min_width = Some(px(NUMBER_W));
        number.align = DataTableAlign::Start;
        number.selectable = Some(false);
        let mut text = DataTableColumn::default();
        text.key = "text".into();
        text.title = Some("".into());
        text.width = Some(px(width));
        text.min_width = Some(px(width));
        text.grow = Some(1.0);
        text.align = DataTableAlign::Start;
        text.selectable = Some(false);
        vec![number, text]
    });
    let data = computed(move || {
        lines.with(|l| {
            DataTableRows::new(l.len()).texts("text", l.iter().map(|line| line.text.as_str()))
        })
    });
    // The line last scrolled to. A new table has no rows laid out yet, so its
    // first line waits for them.
    let placed = signal(None::<u32>);
    let reveal = move || {
        let line = shown.get_untracked();
        if line == placed.get_untracked() {
            return;
        }
        if let Some(api) = table.api::<DataTableApi>()
            && api.visible_rows().end > 0
        {
            placed.set(line);
            if let Some(line) = line {
                api.scroll_to_row(line.saturating_sub(1 + ABOVE), Some(false));
            }
        }
    };
    effect(move || {
        let _ = shown.get();
        reveal();
    });
    let mut classes = DataTableClasses::default();
    classes.cell = Some("p-0".into());
    data_table()
        .component_ref(&table)
        .test_id("script-source")
        .size_full()
        .columns(move || columns.get())
        .data(move || data.get())
        .row_height(px(ROW_H))
        .header_height(Some(px(0.0)))
        .row_selectable(false)
        .column_selectable(false)
        .resizable_columns(false)
        .movable_columns(false)
        .classes(classes)
        .on_visible_rows_change(move |_: &DataTableRange| reveal())
        .render_cell(move |at: &DataTableCell| {
            let row = at.row;
            let line = lines.with(|l| l.get(row as usize).cloned().unwrap_or_default());
            let lit = move || shown.get() == Some(row + 1);
            let cell = view().size_full().flex_row().items_center().bg(move || {
                if lit() {
                    token(LOOK_TOKENS.accent_soft)
                } else {
                    theme().background
                }
            });
            if at.column > 0 {
                let quiet = line.tone == Tone::Muted;
                return cell
                    .pl_2()
                    .child(
                        text(line.text)
                            .number_of_lines(1)
                            .text_xs()
                            .font_family(code)
                            .font_feature_settings(CODE_FEATURES)
                            .text_color(move || {
                                if quiet {
                                    theme().muted_foreground
                                } else {
                                    theme().foreground
                                }
                            }),
                    )
                    .into_element();
            }
            let tone = line.tone;
            cell.gap_2()
                .child(
                    view()
                        .flex_none()
                        .w(px(3.0))
                        .h_full()
                        .when(!matches!(tone, Tone::Plain | Tone::Muted), |v| {
                            v.bg(move || ink(tone))
                        }),
                )
                .child(
                    text((row + 1).to_string())
                        .flex_1()
                        .pr_1()
                        .text_right()
                        .text_xs()
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                )
                .into_element()
        })
        .into_element()
}

/// One group: its heading, a press on which folds it, and its lines.
fn findings(key: &str, ruled: bool, group: Findings) -> AnyElement {
    let Findings {
        id,
        title,
        count,
        tone,
        open,
        items,
        more,
    } = group;
    let press = {
        let (key, id) = (key.to_owned(), id.clone());
        move || post(&key, Action::Press { id: id.clone() })
    };
    view()
        .w_full()
        .when(ruled, |v| {
            v.border_t_1()
                .border_color(move || token(LOOK_TOKENS.pane_line))
        })
        .child(
            button()
                .test_id(&format!("press-{id}"))
                .w_full()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .hover(|s| s.bg(move || token(LOOK_TOKENS.tab_hover)))
                .on_press(press)
                .child(
                    view()
                        .flex_none()
                        .w(px(8.0))
                        .h(px(8.0))
                        .rounded_full()
                        .bg(move || ink(tone)),
                )
                .child(
                    text(title)
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(count)
                        .flex_none()
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(if open { "\u{2212}" } else { "+" })
                        .flex_none()
                        .w(px(12.0))
                        .text_right()
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .when(open, |v| {
            v.child(
                view()
                    .w_full()
                    .pb_2()
                    .children(items.into_iter().map(|item| finding(key, item)))
                    .children(more.map(|words| {
                        text(words)
                            .px_3()
                            .py_1()
                            .text_xs()
                            .text_color(move || theme().muted_foreground)
                    })),
            )
        })
        .into_element()
}

fn finding(key: &str, item: Finding) -> AnyElement {
    let key = key.to_owned();
    let Finding {
        id,
        at,
        text: source,
        why,
        chosen,
    } = item;
    button()
        .test_id(&format!("press-{id}"))
        .selected(chosen)
        .w_full()
        .items_start()
        .gap_0p5()
        .pl_7()
        .pr_3()
        .py_1()
        .when(chosen, |b| b.bg(move || token(LOOK_TOKENS.accent_soft)))
        .when(!chosen, |b| {
            b.hover(|s| s.bg(move || token(LOOK_TOKENS.tab_hover)))
        })
        .on_press(move || post(&key, Action::Press { id: id.clone() }))
        .child(
            view()
                .w_full()
                .flex_row()
                .gap_2()
                .child(
                    text(at)
                        .flex_none()
                        .text_xs()
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(source)
                        .flex_1()
                        .min_w_0()
                        .number_of_lines(1)
                        .text_xs()
                        .font_family(code)
                        .font_feature_settings(CODE_FEATURES)
                        .text_color(move || theme().foreground),
                ),
        )
        .children(why.into_iter().map(|words| {
            text(words)
                .w_full()
                .text_xs()
                .text_color(move || theme().muted_foreground)
        }))
        .into_element()
}
