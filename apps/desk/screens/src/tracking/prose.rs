//! Reading text on a page: paragraphs, lists, small tables and words with
//! their meanings, at a width the eye can follow.

use nsh_base::theme;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use crate::chrome::token;
use crate::look::LOOK_TOKENS;

/// The widest a line of text runs: about 80 characters.
const READING_W: f32 = 620.0;
/// How wide a list's marks are.
const MARK_W: f32 = 18.0;
/// How wide the words with meanings are.
const WORD_W: f32 = 180.0;
/// A line's height.
const LINE_H: f32 = 22.0;

/// One part of a text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "para", rename_all = "snake_case")]
pub enum Para {
    /// A paragraph.
    Text {
        /// Its words.
        text: String,
    },
    /// A line of a list.
    Item {
        /// Its mark: a dot or a number.
        mark: String,
        /// Its words.
        text: String,
    },
    /// A small table; its cells wrap.
    Grid {
        /// The headings.
        head: Vec<String>,
        /// The rows, a cell per heading.
        rows: Vec<Vec<String>>,
    },
    /// A word and what it means.
    Term {
        /// The word.
        word: String,
        /// What it means.
        meaning: String,
    },
}

/// The text, top to bottom.
pub(super) fn draw(paras: impl Fn() -> Vec<Para> + 'static) -> View {
    view().w_full().child(dynamic(move || {
        view()
            .w_full()
            .max_w(px(READING_W))
            .gap(px(10.0))
            .children(paras().into_iter().map(para))
            .into_element()
    }))
}

fn body(words: String) -> Text {
    text(words)
        .selectable(true)
        .text_sm()
        .line_height(px(LINE_H))
        .text_color(move || theme().foreground)
}

fn quiet(words: String) -> Text {
    text(words)
        .text_xs()
        .text_color(move || theme().muted_foreground)
}

fn para(para: Para) -> View {
    match para {
        Para::Text { text } => view().w_full().child(body(text)),
        Para::Item { mark, text } => view()
            .w_full()
            .flex_row()
            .items_start()
            .child(
                view()
                    .flex_none()
                    .w(px(MARK_W))
                    .child(body(mark).text_color(move || theme().muted_foreground)),
            )
            .child(view().flex_1().min_w_0().child(body(text))),
        Para::Grid { head, rows } => grid(head, rows),
        Para::Term { word, meaning } => view()
            .w_full()
            .flex_row()
            .items_start()
            .gap_4()
            .child(
                view()
                    .flex_none()
                    .w(px(WORD_W))
                    .child(body(word).font_weight(FontWeight::MEDIUM)),
            )
            .child(
                view()
                    .flex_1()
                    .min_w_0()
                    .child(body(meaning).text_color(move || theme().muted_foreground)),
            ),
    }
}

fn grid(head: Vec<String>, rows: Vec<Vec<String>>) -> View {
    let line = |cells: Vec<Text>| {
        view()
            .w_full()
            .flex_row()
            .items_start()
            .gap_4()
            .px_3()
            .py_2()
            .children(
                cells
                    .into_iter()
                    .map(|cell| view().flex_1().min_w_0().child(cell)),
            )
    };
    view()
        .w_full()
        .my_1()
        .rounded_lg()
        .border_1()
        .border_color(move || token(LOOK_TOKENS.card_line))
        .bg(move || token(LOOK_TOKENS.card))
        .child(line(head.into_iter().map(quiet).collect()))
        .children(rows.into_iter().map(|row| {
            line(row.into_iter().map(body).collect())
                .border_t_1()
                .border_color(move || token(LOOK_TOKENS.pane_line))
        }))
}
