//! The news widget: its topic tabs and its linked-instrument filter over
//! the stories, or over the empty state that says where news comes from.
//! The desk has no news source yet and never makes up a headline, so the
//! host sends the empty state until it has one.

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::{Action, empty_state, numbers, post, underline_tab};
use crate::chrome::token;
use crate::icons::{Glyph, icon_in};
use crate::look::{LOOK_TOKENS, size};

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
            .child(dynamic(move || {
                let (names, chosen) = tabs.get();
                names
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| {
                        let key = k1.clone();
                        underline_tab(name, index == chosen, move || {
                            post(&key, Action::Topic { index });
                        })
                    })
                    .collect::<Vec<_>>()
            })),
    );
    let linked = dynamic(move || {
        let (key, on) = (k2.clone(), on.get());
        button()
            .test_id("news-linked")
            .selected(on)
            .accessibility_label(news.with(|n| n.linked_label.clone()))
            .size(px(size::PILL))
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_full()
            .when(on, |b| b.bg(move || token(LOOK_TOKENS.pill)))
            .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
            .on_press(move || post(&key, Action::LinkedOnly { on: !on }))
            .child(icon_in(Glyph::Linked, 16.0, move || {
                if on {
                    theme().primary
                } else {
                    theme().muted_foreground
                }
            }))
            .into_element()
    });
    let head = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .pt_1()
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
                .children(
                    rows.into_iter()
                        .enumerate()
                        .map(|(i, row)| story(row, i % 2 == 1)),
                )
                .into_element(),
        }))
        .into_element()
}

/// One story's row: who sent it and when over the headline, its topic at
/// the right; every other row on a raised ground.
fn story(story: Story, raised: bool) -> AnyElement {
    let quiet = |words: String| {
        text(words)
            .text_xs()
            .font_family(numbers)
            .tabular_nums()
            .text_color(move || theme().muted_foreground)
    };
    view()
        .flex_none()
        .px_3()
        .py_2p5()
        .gap_1p5()
        .when(raised, |v| {
            v.bg(move || token(LOOK_TOKENS.pill).opacity(0.5))
        })
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(quiet(story.source))
                .child(quiet(story.time).flex_1())
                .child(
                    view()
                        .flex_none()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(move || theme().border)
                        .child(
                            text(story.topic)
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                ),
        )
        .child(
            text(story.headline)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
        .into_element()
}
