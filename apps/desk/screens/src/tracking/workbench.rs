//! A strategy as blocks and as code: every block at the left, indented as
//! it stands, and at the right either the boxes of the block chosen or the
//! whole code.
//!
//! Nothing is worked out here. A press posts [`Action::Press`] with what was
//! pressed, a box and the code post [`Action::Field`] with their text, and
//! the host answers with the blocks as they then are.

use std::ops::Range;
use std::time::Duration;

use nsh_base::editor::{
    EditorCompletionItem, EditorCompletionKind, EditorCompletionRequest, EditorHighlighter,
    EditorLanguage, EditorText, EditorTextEdit, EditorTokens, register_highlighter,
    register_language,
};
use nsh_base::{
    Editor, EditorApi, EditorClasses, EditorDiagnostic, EditorPosition, EditorRange,
    EditorSelection, EditorToken, SelectItem, SelectValue, button, editor, select, theme,
};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::page::{Control, Field, Part, control, field};
use super::{Action, CODE_FEATURES, Tone, code, ink, post};
use crate::chrome::token;
use crate::icons::{Glyph, icon_in};
use crate::look::LOOK_TOKENS;

/// How far each step in stands.
const INDENT: f32 = 18.0;
/// The name the code's language is registered under.
const LANGUAGE: &str = "flinttrade-strategy";
/// The list a choice opens.
const POPUP: &str = "bg-popover border border-border rounded-md p-1 shadow-md";
/// One choice in it.
const POPUP_ITEM: &str = "rounded-sm px-2 py-1 text-xs text-foreground focus:bg-accent";

/// The blocks and what stands beside them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Workbench {
    /// Every block, top to bottom.
    pub blocks: Vec<BlockRow>,
    /// The buttons under them, which add one.
    #[serde(default)]
    pub add: Vec<Control>,
    /// The tabs over the right side.
    #[serde(default)]
    pub tabs: Vec<Control>,
    /// The right side.
    pub side: Side,
}

/// One block.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockRow {
    /// What a press posts; without one it takes no presses.
    #[serde(default)]
    pub id: Option<String>,
    /// How far in it stands.
    #[serde(default)]
    pub depth: usize,
    /// What it does, in a word or two.
    pub lead: String,
    /// The colour of those words.
    #[serde(default)]
    pub tone: Tone,
    /// With what.
    #[serde(default)]
    pub detail: String,
    /// The person's comment.
    #[serde(default)]
    pub comment: Option<String>,
    /// It heads a part.
    #[serde(default)]
    pub heading: bool,
    /// It is the one chosen.
    #[serde(default)]
    pub chosen: bool,
}

/// What stands beside the blocks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "side", rename_all = "snake_case")]
pub enum Side {
    /// The block chosen.
    Block(Inspector),
    /// The whole code.
    Code(CodeBox),
}

impl Default for Side {
    fn default() -> Self {
        Self::Block(Inspector::default())
    }
}

/// The boxes of one block.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Inspector {
    /// What the block does.
    pub title: String,
    /// What to know about it.
    #[serde(default)]
    pub detail: Option<String>,
    /// Its boxes.
    pub lines: Vec<BoxLine>,
    /// What can be done with it.
    #[serde(default)]
    pub tools: Vec<Control>,
    /// Over the words.
    #[serde(default)]
    pub words_title: String,
    /// The words the box being typed in can use; a press puts one in it.
    #[serde(default)]
    pub words: Vec<Word>,
}

/// Boxes beside each other.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoxLine {
    /// Which line, unique in the strategy.
    pub id: String,
    /// Left to right.
    pub slots: Vec<Slot>,
    /// The press that takes the line away, and its name.
    #[serde(default)]
    pub remove: Option<(String, String)>,
}

/// One box, choice or line of words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// Which one, unique in the strategy.
    pub id: String,
    /// A quiet line under it.
    #[serde(default)]
    pub note: Option<String>,
    /// How much of the line it takes, beside the others.
    #[serde(default = "one")]
    pub share: f32,
    /// What it is.
    #[serde(flatten)]
    pub kind: SlotKind,
}

const fn one() -> f32 {
    1.0
}

/// What a slot is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "slot", rename_all = "snake_case")]
pub enum SlotKind {
    /// A box to type in.
    Box {
        /// The box.
        field: Field,
    },
    /// One of a few.
    Pick {
        /// Its label; also its name for screen readers.
        label: String,
        /// The label shows over it.
        #[serde(default)]
        labelled: bool,
        /// What each is saved as, and its words.
        options: Vec<(String, String)>,
        /// The one chosen.
        value: String,
        /// It takes no presses.
        #[serde(default)]
        disabled: bool,
    },
    /// Words that can't be changed.
    Shown {
        /// Their label.
        label: String,
        /// The words.
        text: String,
        /// In the code typeface.
        #[serde(default)]
        code: bool,
    },
}

/// A word a value may use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    /// What a press posts.
    #[serde(default)]
    pub id: String,
    /// The word.
    pub name: String,
    /// What is put in.
    pub insert: String,
    /// What it means.
    pub help: String,
}

/// The code.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeBox {
    /// What typing posts.
    pub id: String,
    /// The text it takes when it first shows and each time
    /// [`CodeBox::reset`] moves.
    pub text: String,
    /// When it moves, the box takes [`CodeBox::text`].
    #[serde(default)]
    pub reset: u64,
    /// The line to bring into view and put the caret on, from 1.
    #[serde(default)]
    pub shown: Option<u32>,
    /// What the caret's line posts, before the line's number.
    #[serde(default)]
    pub caret: String,
    /// What is wrong.
    #[serde(default)]
    pub mistakes: Vec<CodeMistake>,
    /// What the list shown while typing offers.
    #[serde(default)]
    pub words: Vec<Word>,
}

/// Something wrong in the code.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeMistake {
    /// What a press posts.
    pub id: String,
    /// Its line, from 1, when it has one.
    #[serde(default)]
    pub line: Option<u32>,
    /// The line in words.
    #[serde(default)]
    pub at: String,
    /// What is wrong.
    pub message: String,
}

/// Draws the workbench `height` points tall.
pub(super) fn draw(
    key: String,
    bench: Memo<Workbench>,
    height: impl Fn() -> f32 + 'static,
) -> AnyElement {
    let rows = computed(move || bench.with(|b| b.blocks.clone()));
    let add = computed(move || bench.with(|b| b.add.clone()));
    let tabs = computed(move || bench.with(|b| b.tabs.clone()));
    let in_code = computed(move || bench.with(|b| matches!(b.side, Side::Code(_))));
    let pane = || {
        view()
            .flex_1()
            .h_full()
            .min_w_0()
            .rounded_lg()
            .border_1()
            .border_color(move || token(LOOK_TOKENS.pane_line))
            .overflow_hidden()
    };
    let bar = |below: bool| {
        view()
            .flex_none()
            .w_full()
            .px_3()
            .py_2()
            .border_color(move || token(LOOK_TOKENS.pane_line))
            .when(below, |v| v.border_b_1())
            .when(!below, |v| v.border_t_1())
    };
    let (add_key, tab_key, row_key) = (key.clone(), key.clone(), key.clone());
    view()
        .w_full()
        .h(move || px(height()))
        .flex_row()
        .gap_3()
        .child(
            pane()
                .child(
                    scroll()
                        .test_id("blocks")
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(view().w_full().py_1().child(each(
                            move || (0..rows.with(Vec::len)).collect::<Vec<_>>(),
                            |at: &usize| *at,
                            move |at, _| {
                                let at = at.get_untracked();
                                let row = computed(move || {
                                    rows.with(|r| r.get(at).cloned().unwrap_or_default())
                                });
                                let key = row_key.clone();
                                dynamic(move || block_row(&key, row.get())).into_element()
                            },
                        ))),
                )
                .child(bar(false).child(strip(add_key, add))),
        )
        .child(
            pane()
                .child(bar(true).child(strip(tab_key, tabs)))
                .child(dynamic(move || {
                    let key = key.clone();
                    if in_code.get() {
                        let shown = computed(move || {
                            bench.with(|b| match &b.side {
                                Side::Code(code) => code.clone(),
                                Side::Block(_) => CodeBox::default(),
                            })
                        });
                        code_side(key, shown)
                    } else {
                        let shown = computed(move || {
                            bench.with(|b| match &b.side {
                                Side::Block(block) => block.clone(),
                                Side::Code(_) => Inspector::default(),
                            })
                        });
                        block_side(key, shown)
                    }
                })),
        )
        .into_element()
}

/// Controls in a row that wraps.
fn strip(key: String, controls: Memo<Vec<Control>>) -> impl IntoElement {
    dynamic(move || {
        view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(controls.get().into_iter().map(|c| control(&key, c, false)))
            .into_element()
    })
}

fn block_row(key: &str, row: BlockRow) -> AnyElement {
    let BlockRow {
        id,
        depth,
        lead,
        tone,
        detail,
        comment,
        heading,
        chosen,
    } = row;
    #[allow(clippy::cast_precision_loss)]
    let inset = px(12.0 + INDENT * depth.min(12) as f32);
    let has_detail = !detail.is_empty();
    let words = view()
        .w_full()
        .flex_row()
        .items_start()
        .gap_2()
        .when(!lead.is_empty(), |v| {
            v.child(
                text(lead)
                    .flex_none()
                    .max_w(relative(0.6))
                    .number_of_lines(1)
                    .text_sm()
                    .font_weight(if heading {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(move || ink(tone)),
            )
        })
        .when(has_detail, |v| {
            v.child(
                text(detail)
                    .flex_1()
                    .min_w_0()
                    .pt(px(if heading { 2.0 } else { 3.0 }))
                    .text_xs()
                    .when(!heading, |t| {
                        t.font_family(code).font_feature_settings(CODE_FEATURES)
                    })
                    .text_color(move || {
                        if heading {
                            theme().muted_foreground
                        } else {
                            theme().foreground
                        }
                    }),
            )
        });
    let comment = comment.map(|words| {
        text(words)
            .w_full()
            .number_of_lines(2)
            .text_xs()
            .text_color(move || theme().muted_foreground)
    });
    let Some(id) = id else {
        return view()
            .w_full()
            .pl(inset)
            .pr_3()
            .when(heading, |v| v.pt_3())
            .pb_1()
            .child(words)
            .children(comment)
            .into_element();
    };
    let key = key.to_owned();
    button()
        .test_id(&format!("press-{id}"))
        .selected(chosen)
        .w_full()
        .items_start()
        .pl(inset)
        .pr_3()
        .when(heading, |b| b.mt_2())
        .py_1()
        .when(chosen, |b| b.bg(move || token(LOOK_TOKENS.accent_soft)))
        .when(!chosen, |b| {
            b.hover(|s| s.bg(move || token(LOOK_TOKENS.tab_hover)))
        })
        .on_press(move || post(&key, Action::Press { id: id.clone() }))
        .child(words)
        .children(comment)
        .into_element()
}

/// The boxes of the block chosen, what can be done with it, and the words
/// its values can use.
fn block_side(key: String, shown: Memo<Inspector>) -> AnyElement {
    let title = computed(move || shown.with(|i| i.title.clone()));
    let detail = computed(move || shown.with(|i| i.detail.clone()));
    let lines = computed(move || shown.with(|i| i.lines.clone()));
    let tools = computed(move || shown.with(|i| i.tools.clone()));
    let words = computed(move || shown.with(|i| (i.words_title.clone(), i.words.clone())));
    let (line_key, tool_key) = (key.clone(), key.clone());
    scroll()
        .test_id("block-boxes")
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            view()
                .w_full()
                .p_4()
                .gap_3()
                .child(
                    text(move || title.get())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(dynamic(move || {
                    detail.get().map(|words| {
                        text(words)
                            .text_sm()
                            .text_color(move || theme().muted_foreground)
                            .into_element()
                    })
                }))
                .child(each(
                    move || lines.with(|l| l.iter().map(|l| l.id.clone()).collect::<Vec<_>>()),
                    String::clone,
                    move |id, _| {
                        let id = id.get_untracked();
                        let line = computed(move || {
                            lines.with(|l| {
                                l.iter().find(|l| l.id == id).cloned().unwrap_or_default()
                            })
                        });
                        box_line(line_key.clone(), line)
                    },
                ))
                .child(strip(tool_key, tools))
                .child(dynamic(move || {
                    let (title, words) = words.get();
                    if words.is_empty() {
                        return view().into_element();
                    }
                    word_list(&key, title, words)
                })),
        )
        .into_element()
}

fn box_line(key: String, line: Memo<BoxLine>) -> AnyElement {
    let remove = computed(move || line.with(|l| l.remove.clone()));
    let slot_key = key.clone();
    view()
        .w_full()
        .flex_row()
        .items_start()
        .gap_2()
        .child(each(
            move || line.with(|l| l.slots.iter().map(|s| s.id.clone()).collect::<Vec<_>>()),
            String::clone,
            move |id, _| {
                let id = id.get_untracked();
                let own =
                    computed(move || line.with(|l| l.slots.iter().find(|s| s.id == id).cloned()));
                slot(slot_key.clone(), own)
            },
        ))
        .child(dynamic(move || {
            remove.get().map(|(id, name)| {
                let key = key.clone();
                button()
                    .test_id(&format!("press-{id}"))
                    .accessibility_label(name)
                    .flex_none()
                    .h(px(28.0))
                    .w(px(28.0))
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
                    .on_press(move || post(&key, Action::Press { id: id.clone() }))
                    .child(icon_in(Glyph::Close, 14.0, move || {
                        theme().muted_foreground
                    }))
                    .into_element()
            })
        }))
        .into_element()
}

/// One slot, drawn again only when what it is changes, so that a box keeps
/// what is typed.
fn slot(key: String, own: Memo<Option<Slot>>) -> AnyElement {
    #[derive(Clone, Copy, PartialEq)]
    enum Is {
        Box,
        Pick,
        Shown,
    }
    let (id, share) = own.with_untracked(|s| {
        s.as_ref()
            .map_or((String::new(), 1.0), |s| (s.id.clone(), s.share))
    });
    let is = computed(move || {
        own.with(|s| {
            s.as_ref().map(|s| match s.kind {
                SlotKind::Box { .. } => Is::Box,
                SlotKind::Pick { .. } => Is::Pick,
                SlotKind::Shown { .. } => Is::Shown,
            })
        })
    });
    let note = computed(move || {
        own.with(|s| {
            s.as_ref()
                .filter(|s| !matches!(&s.kind, SlotKind::Box { field } if field.error.is_some()))
                .and_then(|s| s.note.clone())
        })
    });
    view()
        .flex_grow(share)
        .flex_shrink(1.0)
        .basis(px(0.0))
        .min_w_0()
        .gap_1()
        .child(dynamic(move || {
            let (key, id) = (key.clone(), id.clone());
            match is.get() {
                None => view().into_element(),
                Some(Is::Box) => field(
                    key,
                    id,
                    computed(move || match own.get()?.kind {
                        SlotKind::Box { field } => Some(Part::Field { field }),
                        _ => None,
                    }),
                )
                .into_element(),
                Some(Is::Pick) => pick(key, id, own),
                Some(Is::Shown) => {
                    let words = own.with_untracked(Clone::clone);
                    let Some(SlotKind::Shown {
                        label,
                        text: words,
                        code: is_code,
                    }) = words.map(|s| s.kind)
                    else {
                        return view().into_element();
                    };
                    view()
                        .gap_1()
                        .child(label_over(label))
                        .child(
                            text(words)
                                .text_sm()
                                .when(is_code, |t| {
                                    t.text_xs()
                                        .font_family(code)
                                        .font_feature_settings(CODE_FEATURES)
                                })
                                .text_color(move || theme().foreground),
                        )
                        .into_element()
                }
            }
        }))
        .child(dynamic(move || {
            note.get().map(|words| {
                text(words)
                    .text_xs()
                    .text_color(move || theme().muted_foreground)
                    .into_element()
            })
        }))
        .into_element()
}

fn label_over(words: String) -> impl IntoElement {
    text(words)
        .text_xs()
        .text_color(move || theme().muted_foreground)
}

/// A choice of a few: a pill with the one chosen, which opens the rest.
fn pick(key: String, id: String, own: Memo<Option<Slot>>) -> AnyElement {
    let read = computed(move || match own.get().map(|s| s.kind) {
        Some(SlotKind::Pick {
            label,
            labelled,
            options,
            value,
            disabled,
        }) => (label, labelled, options, value, disabled),
        _ => (String::new(), false, Vec::new(), String::new(), true),
    });
    let words = computed(move || {
        read.with(|(_, _, options, value, _)| {
            options
                .iter()
                .find(|(code, _)| code == value)
                .map_or_else(|| value.clone(), |(_, words)| words.clone())
        })
    });
    let off = computed(move || read.with(|r| r.4));
    let name = id.clone();
    view()
        .w_full()
        .gap_1()
        .child(dynamic(move || {
            read.with(|(label, labelled, ..)| labelled.then(|| label.clone()))
                .map(|label| label_over(label).into_element())
        }))
        .child(
            select()
                .test_id(&format!("pick-{name}"))
                .accessibility_label(move || SharedString::from(read.with(|r| r.0.clone())))
                .items(move || {
                    read.with(|r| {
                        r.2.iter()
                            .map(|(code, words)| SelectItem::new(code.clone(), words.clone()))
                            .collect::<Vec<_>>()
                    })
                })
                .value(move || SelectValue::Controlled(Some(read.with(|r| r.3.clone()).into())))
                .disabled(move || off.get())
                .popup_class(POPUP)
                .item_class(POPUP_ITEM)
                .trigger(
                    view()
                        .w_full()
                        .h(px(28.0))
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .pl_2()
                        .pr_1()
                        .rounded_lg()
                        .border_1()
                        .border_color(move || theme().input)
                        .bg(move || token(LOOK_TOKENS.pill))
                        .child(
                            text(move || words.get())
                                .flex_1()
                                .min_w_0()
                                .number_of_lines(1)
                                .text_sm()
                                .text_color(move || {
                                    if off.get() {
                                        theme().muted_foreground
                                    } else {
                                        theme().foreground
                                    }
                                }),
                        )
                        .child(icon_in(Glyph::Down, 14.0, move || theme().muted_foreground)),
                )
                .on_change(move |value: &Option<SharedString>| {
                    if let Some(value) = value {
                        post(
                            &key,
                            Action::Field {
                                id: id.clone(),
                                text: value.to_string(),
                            },
                        );
                    }
                }),
        )
        .into_element()
}

fn word_list(key: &str, title: String, words: Vec<Word>) -> AnyElement {
    view()
        .w_full()
        .pt_3()
        .gap_1()
        .border_t_1()
        .border_color(move || token(LOOK_TOKENS.pane_line))
        .child(label_over(title))
        .children(words.into_iter().map(|word| {
            let key = key.to_owned();
            let Word { id, name, help, .. } = word;
            button()
                .test_id(&format!("press-{id}"))
                .w_full()
                .flex_row()
                .items_start()
                .gap_2()
                .rounded_md()
                .px_2()
                .py_1()
                .hover(|s| s.bg(move || token(LOOK_TOKENS.tab_hover)))
                .on_press(move || post(&key, Action::Press { id: id.clone() }))
                .child(
                    text(name)
                        .flex_none()
                        .w(px(130.0))
                        .number_of_lines(1)
                        .text_xs()
                        .font_family(code)
                        .font_feature_settings(CODE_FEATURES)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(help)
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
        }))
        .into_element()
}

/// The code, with its mistakes under it.
fn code_side(key: String, shown: Memo<CodeBox>) -> AnyElement {
    let api = component_ref::<Editor>();
    let draft = signal(shown.with_untracked(|c| c.text.clone()));
    let reset = computed(move || shown.with(|c| c.reset));
    let seen = signal(reset.get_untracked());
    effect(move || {
        let now = reset.get();
        if now != seen.get_untracked() {
            seen.set(now);
            draft.set(shown.with_untracked(|c| c.text.clone()));
        }
    });
    let mistakes = computed(move || shown.with(|c| c.mistakes.clone()));
    let diagnostics = computed(move || {
        mistakes.with(|m| {
            m.iter()
                .filter_map(|m| {
                    let line = m.line?.saturating_sub(1);
                    let length = draft.with(|text| {
                        text.lines()
                            .nth(line as usize)
                            .map_or(0, |l| l.encode_utf16().count())
                    });
                    let mut at = EditorDiagnostic::default();
                    at.range = EditorRange::new(
                        EditorPosition::new(line, 0),
                        EditorPosition::new(line, u32::try_from(length).unwrap_or(0)),
                    );
                    at.message = m.message.clone().into();
                    Some(at)
                })
                .collect::<Vec<_>>()
        })
    });
    // The line the host asked for last, brought into view once.
    let line = computed(move || shown.with(|c| c.shown));
    let placed = signal(None::<u32>);
    let reveal = move || {
        let line = line.get_untracked();
        if line == placed.get_untracked() {
            return;
        }
        if let Some(api) = api.api::<EditorApi>() {
            placed.set(line);
            if let Some(line) = line {
                let at = EditorPosition::new(line.saturating_sub(1), 0);
                api.set_selections(vec![EditorSelection::caret(at)]);
                api.scroll_to_line(line.saturating_sub(1));
            }
        }
    };
    effect(move || {
        let _ = line.get();
        // The editor may only now be coming on screen, and has no line to
        // go to until it has been laid out.
        for wait in [0, 60, 250] {
            drop(set_timeout(Duration::from_millis(wait), reveal));
        }
    });
    let caret = signal(None::<u32>);
    let (type_key, caret_key, list_key) = (key.clone(), key.clone(), key);
    let mut classes = EditorClasses::default();
    classes.completion_documentation = Some("text-xs".into());
    view()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            editor()
                .component_ref(&api)
                .test_id("strategy-code")
                .flex_1()
                .min_h_0()
                .w_full()
                .language(SharedString::from(LANGUAGE))
                .value(move || SharedString::from(draft.get()))
                .font_family(code)
                .font_feature_settings(CODE_FEATURES)
                .font_size(px(12.5))
                .completion(true)
                .classes(classes)
                .diagnostics(move || diagnostics.get())
                .on_change(move |typed: &SharedString| {
                    draft.set(typed.to_string());
                    post(
                        &type_key,
                        Action::Field {
                            id: shown.with_untracked(|c| c.id.clone()),
                            text: typed.to_string(),
                        },
                    );
                })
                .on_selection_change(move |at: &Vec<EditorSelection>| {
                    let Some(line) = at.last().map(|s| s.head.line + 1) else {
                        return;
                    };
                    if caret.get_untracked() != Some(line) {
                        caret.set(Some(line));
                        let before = shown.with_untracked(|c| c.caret.clone());
                        post(
                            &caret_key,
                            Action::Press {
                                id: format!("{before}{line}"),
                            },
                        );
                    }
                })
                .on_completion_request(move |ask: &EditorCompletionRequest| {
                    if let Some(api) = api.api::<EditorApi>() {
                        api.present_completions(
                            ask.id,
                            shown.with_untracked(|c| c.words.iter().map(completion).collect()),
                            None,
                        );
                    }
                }),
        )
        .child(dynamic(move || {
            let list = mistakes.get();
            if list.is_empty() {
                return view().into_element();
            }
            mistake_list(&list_key, list)
        }))
        .into_element()
}

fn completion(word: &Word) -> EditorCompletionItem {
    let mut item = EditorCompletionItem::new(word.name.clone());
    item.kind = Some(if word.insert.ends_with('(') {
        EditorCompletionKind::Function
    } else {
        EditorCompletionKind::Variable
    });
    item.insert_text = Some(word.insert.clone().into());
    item.documentation = Some(word.help.clone().into());
    item
}

fn mistake_list(key: &str, list: Vec<CodeMistake>) -> AnyElement {
    scroll()
        .test_id("code-mistakes")
        .flex_none()
        .w_full()
        .max_h(px(140.0))
        .border_t_1()
        .border_color(move || token(LOOK_TOKENS.pane_line))
        .child(
            view()
                .w_full()
                .py_1()
                .children(list.into_iter().map(|mistake| {
                    let key = key.to_owned();
                    let CodeMistake {
                        id, at, message, ..
                    } = mistake;
                    button()
                        .test_id(&format!("press-{id}"))
                        .w_full()
                        .flex_row()
                        .items_start()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .hover(|s| s.bg(move || token(LOOK_TOKENS.tab_hover)))
                        .on_press(move || post(&key, Action::Press { id: id.clone() }))
                        .child(
                            text(at)
                                .flex_none()
                                .text_xs()
                                .tabular_nums()
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(
                            text(message)
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(move || ink(Tone::Bad)),
                        )
                })),
        )
        .into_element()
}

// The code's colours.

static STRATEGY_CODE: EditorLanguage = EditorLanguage::new(LANGUAGE).line_comment("#");

/// Makes the code's language known to this engine, once.
pub(super) fn register() {
    register_language(&STRATEGY_CODE);
    register_highlighter(LANGUAGE, || Box::<Colours>::default());
}

/// Colours the code a line at a time: no line depends on another.
#[derive(Default)]
struct Colours {
    /// Every line before it is coloured.
    done: usize,
}

impl EditorHighlighter for Colours {
    fn edited(&mut self, edit: &EditorTextEdit) {
        self.done = self.done.min(edit.first_line);
    }

    fn highlight(
        &mut self,
        text: &EditorText,
        last_line: usize,
        _: Duration,
        tokens: &mut EditorTokens,
    ) -> bool {
        // A strategy is short, so all of it fits in one turn.
        let mut offset = text
            .rope()
            .try_line_to_byte(self.done)
            .unwrap_or_else(|_| text.len());
        let mut line = String::new();
        while self.done <= last_line {
            let more = text.read_line(offset, &mut line);
            offset += line.len();
            tokens.line(self.done, colours(line.trim_end_matches('\n')));
            self.done += 1;
            if !more {
                self.done = usize::MAX;
            }
        }
        true
    }

    fn frontier(&self) -> usize {
        self.done
    }
}

/// The coloured parts of one line.
fn colours(line: &str) -> Vec<(Range<usize>, EditorToken)> {
    const KEYWORDS: [&str; 16] = [
        "and", "break", "def", "elif", "else", "False", "for", "if", "in", "is", "None", "not",
        "or", "pass", "range", "True",
    ];
    let mut found = Vec::new();
    let mut at = 0;
    let end_of = |from: usize, keep: fn(char) -> bool| {
        line[from..]
            .find(|c: char| !keep(c))
            .map_or(line.len(), |n| from + n)
    };
    while let Some(first) = line[at..].chars().next() {
        let next = match first {
            '#' => {
                found.push((at..line.len(), EditorToken::Comment));
                break;
            }
            '"' | '\'' => {
                let inside = at + 1;
                let mut escaped = false;
                let end = line[inside..]
                    .find(|c: char| {
                        let ends = c == first && !escaped;
                        escaped = c == '\\' && !escaped;
                        ends
                    })
                    .map_or(line.len(), |n| inside + n + 1);
                found.push((at..end, EditorToken::String));
                end
            }
            c if c.is_ascii_digit() => {
                let end = end_of(at, |c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
                found.push((at..end, EditorToken::Number));
                end
            }
            c if c.is_alphabetic() || c == '_' => {
                let end = end_of(at, |c| c.is_alphanumeric() || c == '_');
                let word = &line[at..end];
                let after = line[end..].trim_start();
                if KEYWORDS.contains(&word) {
                    found.push((at..end, EditorToken::Keyword));
                } else if after.starts_with('(') {
                    found.push((at..end, EditorToken::Title));
                } else if line[..at].contains('(')
                    && after.starts_with('=')
                    && !after.starts_with("==")
                {
                    found.push((at..end, EditorToken::Attr));
                }
                end
            }
            c => at + c.len_utf8(),
        };
        at = next;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Vec<(&str, EditorToken)> {
        colours(line)
            .into_iter()
            .map(|(range, token)| (&line[range], token))
            .collect()
    }

    #[test]
    fn a_quote_inside_a_string_does_not_end_it() {
        let text = r#""exit(\"L\")""#;
        assert_eq!(read(text), [(text, EditorToken::String)]);
    }

    #[test]
    fn a_line_is_coloured_by_what_its_words_are() {
        assert_eq!(
            read("    if ema(close, 9) > open and not new_day:  # é"),
            [
                ("if", EditorToken::Keyword),
                ("ema", EditorToken::Title),
                ("9", EditorToken::Number),
                ("and", EditorToken::Keyword),
                ("not", EditorToken::Keyword),
                ("# é", EditorToken::Comment),
            ]
        );
        assert_eq!(
            read("buy(lots=1, id=\"é #1\", stop=x == 2)"),
            [
                ("buy", EditorToken::Title),
                ("lots", EditorToken::Attr),
                ("1", EditorToken::Number),
                ("id", EditorToken::Attr),
                ("\"é #1\"", EditorToken::String),
                ("stop", EditorToken::Attr),
                ("2", EditorToken::Number),
            ]
        );
        assert_eq!(read("fast = \"open"), [("\"open", EditorToken::String)]);
    }
}
