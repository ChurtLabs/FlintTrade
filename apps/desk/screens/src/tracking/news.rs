//! The news widget: its topic tabs and its linked-instrument filter over
//! the stories, or over the empty state that says where news comes from.
//! The desk has no news source yet and never makes up a headline, so the
//! host sends the empty state until it has one.

use nsh_base::{checkbox, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::{Action, Tone, empty_state, numbers, post, tab_button};
use crate::chrome::token;
use crate::look::LOOK_TOKENS;
use crate::parts;

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct News {
    /// The topics' names, in tab order.
    pub topics: Vec<String>,
    /// The index of the topic shown.
    pub topic: usize,
    /// The filter's label.
    pub linked_label: String,
    /// Only the linked instrument's news.
    pub linked_only: bool,
    /// The stories, or the empty state.
    pub body: Stories,
}

/// The stories, or the empty state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "body", rename_all = "snake_case")]
pub enum Stories {
    /// Nothing to show: a heading and where news comes from.
    Empty {
        /// The heading.
        title: String,
        /// Where news comes from.
        detail: String,
    },
    /// The stories, newest first.
    Stories {
        /// The stories.
        rows: Vec<Story>,
    },
}

impl Default for Stories {
    fn default() -> Self {
        Self::Stories { rows: Vec::new() }
    }
}

/// One story.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Story {
    /// The headline.
    pub headline: String,
    /// When, in IST.
    pub time: String,
    /// Who sent it.
    pub source: String,
    /// Its topic.
    pub topic: String,
}

/// The news screen `news` holds, for the widget `key`.
pub(super) fn draw(key: String, news: Memo<News>) -> AnyElement {
    let tabs = computed(move || news.with(|n| (n.topics.clone(), n.topic)));
    let on = computed(move || news.with(|n| n.linked_only));
    let body = computed(move || news.with(|n| n.body.clone()));
    let (k1, k2) = (key.clone(), key);
    let topics = scroll().horizontal().flex_1().min_w_0().child(
        view()
            .test_id("news-topics")
            .flex_row()
            .items_center()
            .gap_1()
            .child(dynamic(move || {
                let (names, chosen) = tabs.get();
                names
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| {
                        let key = k1.clone();
                        tab_button(name, index == chosen, move || {
                            post(&key, Action::Topic { index });
                        })
                    })
                    .collect::<Vec<_>>()
            })),
    );
    let linked = checkbox()
        .test_id("news-linked")
        .checked(move || on.get())
        .flex_row()
        .items_center()
        .gap_1p5()
        .indicator_class(
            "size-3.5 rounded-sm border border-input checked:bg-primary checked:border-primary",
        )
        .on_change(move |next: &bool| post(&k2, Action::LinkedOnly { on: *next }))
        .child(
            text(move || news.with(|n| n.linked_label.clone()))
                .text_xs()
                .text_color(move || theme().foreground),
        );
    let head = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(move || token(LOOK_TOKENS.pane_line))
        .child(topics)
        .child(linked);
    view()
        .size_full()
        .flex_col()
        .child(head)
        .child(dynamic(move || match body.get() {
            Stories::Empty { title, detail } => {
                empty_state(move || title.clone(), move || detail.clone()).into_element()
            }
            Stories::Stories { rows } => scroll()
                .test_id("news-stories")
                .flex_1()
                .min_h_0()
                .child(view().p_2().gap_2().children(rows.into_iter().map(story)))
                .into_element(),
        }))
        .into_element()
}

/// One story's row.
fn story(story: Story) -> AnyElement {
    parts::card(false)
        .child(
            text(story.headline)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    text(story.time)
                        .text_xs()
                        .font_family(numbers)
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(story.source)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .child(parts::chip(story.topic, Tone::Muted)),
        )
        .into_element()
}
