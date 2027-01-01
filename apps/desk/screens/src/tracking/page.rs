//! A page of blocks: what the desk's windows (Automation, Evaluation,
//! Journal, Settings and Studio) and its simplest widgets
//! (automation, video, and the placeholder for a widget this desk does not
//! know) show, built by the host from its view models.
//!
//! The host sends the whole page each time it changes. Each block is kept
//! by its id and drawn again only when its kind changes; within one kind,
//! it follows its own figures. So a field keeps its text, caret and focus
//! while the rest of the page changes around it, a table keeps its scroll,
//! and a plot records again only when its lines move.
//!
//! A press only asks the host ([`Action::Press`], [`Action::Check`],
//! [`Action::Field`]); nothing here reads the engine, places an order or
//! holds a secret. A field marked [`Field::masked`] is drawn with its
//! characters hidden, never copied out, and the host never sends its text
//! back: it posts what is typed, and the host empties it by moving
//! [`Field::reset`]. One marked [`Field::no_paste`] takes no paste.

use nsh_base::{button, input, theme};
use nsh_core::prelude::*;
use nsh_core::{KeyboardType, PasteBehavior, SubmitBehavior};
use serde::{Deserialize, Serialize};

use super::assistant::{self, Assistant};
use super::board::{Cell, Column, Table};
use super::plot::{self, Plot};
use super::prose::{self, Para};
use super::script::{self, Script};
use super::workbench::{self, Workbench};
use super::{Action, CODE_FEATURES, Tone, code, empty_state, ink, labelled_switch, numbers, post};
use crate::chrome::token;
use crate::icons::{Glyph, icon_in};
use crate::look::LOOK_TOKENS;
use crate::parts;

/// A table row's height.
const ROW_H: f32 = 30.0;
/// A table row's height with a second line.
const ROW_H_NOTE: f32 = 44.0;
/// A table's header height.
const HEADER_H: f32 = 26.0;

/// What a page shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Page {
    /// The blocks, top to bottom.
    pub blocks: Vec<Block>,
    /// A widget's page: closer together, with no margin round it.
    #[serde(default)]
    pub dense: bool,
    /// Which of a window's screens this is: the page goes back to its top
    /// when it changes.
    #[serde(default)]
    pub place: String,
    /// A window gone through in order: its steps stay at the top, its
    /// buttons at the bottom, and the page between them has more room.
    #[serde(default)]
    pub guide: Option<Guide>,
    /// A window of many parts: their names, in groups, stay down its left
    /// side while the part shown scrolls beside them.
    #[serde(default)]
    pub menu: Vec<MenuGroup>,
}

/// Parts of a window listed under one heading.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuGroup {
    /// The heading.
    pub title: String,
    /// The parts, top to bottom.
    pub items: Vec<MenuItem>,
}

/// One part's name; a press posts [`Action::Press`] with its id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuItem {
    /// What it posts.
    pub id: String,
    /// The name.
    pub label: String,
    /// Whether it is the part shown.
    pub chosen: bool,
}

/// What stays in place around a page gone through in order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    /// The steps' names, left to right.
    pub steps: Vec<String>,
    /// The one being done, from 0.
    pub at: usize,
    /// The buttons at the bottom's left: the way back.
    pub back: Vec<Control>,
    /// The buttons at the bottom's right, the main one last.
    pub go: Vec<Control>,
}

/// One block, kept by its id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Block {
    /// Who it is, unique on the page.
    pub id: String,
    /// What it shows.
    #[serde(flatten)]
    pub part: Part,
}

impl Block {
    /// Block `id` showing `part`.
    #[must_use]
    pub fn new(id: impl Into<String>, part: Part) -> Self {
        Self {
            id: id.into(),
            part,
        }
    }
}

/// What a block shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "part", rename_all = "snake_case")]
pub enum Part {
    /// The window's title.
    Title {
        /// The words.
        text: String,
    },
    /// A section's heading, with a quiet word beside it (a count).
    Heading {
        /// The words.
        text: String,
        /// Beside it.
        #[serde(default)]
        aside: Option<String>,
    },
    /// A line of words.
    Text {
        /// The words.
        text: String,
        /// Their colour.
        #[serde(default)]
        tone: Tone,
        /// Small (else the body size).
        #[serde(default)]
        small: bool,
        /// In the code typeface, as it is typed.
        #[serde(default)]
        mono: bool,
    },
    /// A heading and how to fill the page, centred.
    Empty {
        /// The heading.
        heading: String,
        /// How to fill it.
        detail: String,
    },
    /// Figures in tiles that wrap.
    Tiles {
        /// The tiles.
        tiles: Vec<Tile>,
    },
    /// Buttons, tabs, switches and notes in a row that wraps.
    Controls {
        /// Left to right.
        controls: Vec<Control>,
    },
    /// A table, as tall as its rows; a cell with
    /// [`super::board::Cell::press`] is a button.
    Table {
        /// The table.
        table: Table,
    },
    /// A box to type in.
    Field {
        /// The box.
        field: Field,
    },
    /// Boxes to type in, two beside each other, wrapping when narrow.
    Pair {
        /// Left to right.
        boxes: Vec<NotedField>,
    },
    /// Cards to choose from, each a tick box; each posts
    /// [`Action::Press`] with its id.
    Choices {
        /// Left to right, top to bottom.
        choices: Vec<Choice>,
    },
    /// One large figure with what it means beside it.
    Figure {
        /// The figure.
        value: String,
        /// What it means.
        text: String,
        /// Its colour.
        #[serde(default)]
        tone: Tone,
    },
    /// Log lines in the numbers typeface.
    Lines {
        /// The lines.
        lines: Vec<LogLine>,
    },
    /// What happened and why, newest first, each entry on as many lines as
    /// it needs.
    Story {
        /// Top to bottom.
        entries: Vec<StoryEntry>,
    },
    /// A plot, scaled and worded by the host.
    Plot {
        /// The plot.
        plot: Box<Plot>,
        /// Its height in points.
        height: f32,
    },
    /// The Assistant's chat ([`assistant`]): its presses come as the
    /// Assistant widget's do.
    Chat {
        /// The chat.
        chat: Box<Assistant>,
        /// Its height in points.
        height: f32,
    },
    /// Named figures, each with a bar as long as its share of the largest
    /// (the Journal's P&L by strategy, month and symbol; a run's progress).
    Bars {
        /// Top to bottom.
        rows: Vec<BarRow>,
    },
    /// Months of days side by side, each day shaded by how much it made
    /// or lost (the Journal's calendar).
    Calendar {
        /// Left to right.
        months: Vec<Month>,
        /// The words at the two ends of the shades' key, if it shows.
        #[serde(default)]
        legend: Option<(String, String)>,
    },
    /// Rows of shaded cells under times or names, each row labelled at its
    /// left (what traded at each price, the levels over time).
    Shades {
        /// The words over the cells, left to right.
        heads: Vec<ShadeHead>,
        /// Top to bottom.
        rows: Vec<ShadeRow>,
    },
    /// Text to read: paragraphs, lists, small tables ([`prose`]).
    Prose {
        /// Its parts, top to bottom.
        paras: Vec<Para>,
    },
    /// A script beside what became of its lines ([`script`]).
    Script {
        /// The script and the groups.
        script: Box<Script>,
        /// Its height in points.
        height: f32,
    },
    /// A strategy as blocks and as code ([`workbench`]).
    Workbench {
        /// The blocks and what stands beside them.
        bench: Box<Workbench>,
        /// Its height in points.
        height: f32,
    },
    /// A line across.
    Rule,
}

/// A box to type in with a quiet line under it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NotedField {
    /// Its id, as a field block's.
    pub id: String,
    /// The box.
    pub field: Field,
    /// What it takes; its error takes this line's place.
    #[serde(default)]
    pub note: Option<String>,
}

/// One card to choose.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// What it posts.
    pub id: String,
    /// Its name.
    pub title: String,
    /// What choosing it does.
    pub detail: String,
    /// It is chosen.
    #[serde(default)]
    pub chosen: bool,
}

/// One named figure with its bar.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BarRow {
    /// What it is; without one, the bar takes the row.
    #[serde(default)]
    pub label: String,
    /// How long its bar is, from 0 to 1.
    pub share: f32,
    /// The figure, in words.
    #[serde(default)]
    pub value: String,
    /// The colour of the bar and the figure.
    #[serde(default)]
    pub tone: Tone,
    /// A quiet word after it (a count).
    #[serde(default)]
    pub note: Option<String>,
}

/// The words over some cells of a [`Part::Shades`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadeHead {
    /// The words.
    pub text: String,
    /// How many cells they stand over.
    pub over: u16,
}

/// One row of a [`Part::Shades`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadeRow {
    /// What it is.
    pub label: String,
    /// Its label stands out (the price now).
    #[serde(default)]
    pub marked: bool,
    /// A line above it parts it from the rows before.
    #[serde(default)]
    pub apart: bool,
    /// Left to right.
    pub cells: Vec<ShadeCell>,
}

/// One cell of a [`Part::Shades`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadeCell {
    /// Side by side, each as wide as the others.
    pub parts: Vec<Shade>,
    /// It is ringed (the most of its column).
    #[serde(default)]
    pub ringed: bool,
}

/// One shaded part of a cell.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shade {
    /// The figure on it, if any.
    #[serde(default)]
    pub text: String,
    /// [`Tone::Up`] or [`Tone::Down`]; else no colour.
    #[serde(default)]
    pub tone: Tone,
    /// How strong its shade is: 0 (none) to 3, or to 9 for
    /// [`Tone::Warn`], which shades how much there is of one thing.
    #[serde(default)]
    pub strength: u8,
}

/// One month of days, a week a row.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Month {
    /// Its name.
    pub title: String,
    /// Its total, in words.
    #[serde(default)]
    pub total: String,
    /// The total's colour.
    #[serde(default)]
    pub tone: Tone,
    /// The weekdays' names over the columns.
    pub heads: Vec<String>,
    /// The weeks; `None` is a day of another month.
    pub weeks: Vec<Vec<Option<Day>>>,
}

/// One day in a month.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Day {
    /// Its number.
    pub day: String,
    /// What it made or lost, in words.
    #[serde(default)]
    pub value: Option<String>,
    /// [`Tone::Up`] for a gain, [`Tone::Down`] for a loss; else no colour.
    #[serde(default)]
    pub tone: Tone,
    /// How strong its shade is: 0 (none) to 3.
    #[serde(default)]
    pub strength: u8,
    /// It is today: ringed.
    #[serde(default)]
    pub today: bool,
    /// It is still to come: faint.
    #[serde(default)]
    pub faint: bool,
    /// What the pointer resting on it shows.
    #[serde(default)]
    pub detail: String,
}

/// A figure in a tile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tile {
    /// What it is.
    pub label: String,
    /// The figure.
    pub value: String,
    /// Its colour.
    #[serde(default)]
    pub tone: Tone,
    /// A quiet line under the figure.
    #[serde(default)]
    pub detail: Option<String>,
}

/// How a button looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    /// The one main act.
    Primary,
    /// An act beside others.
    #[default]
    Outline,
    /// A quiet act.
    Ghost,
}

/// One thing in a row of controls.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "control", rename_all = "snake_case")]
pub enum Control {
    /// A button, posting [`Action::Press`] with its id.
    Button {
        /// Its id.
        id: String,
        /// Its words.
        label: String,
        /// How it looks.
        #[serde(default)]
        look: Look,
        /// It takes no presses.
        #[serde(default)]
        disabled: bool,
    },
    /// A tab, posting [`Action::Press`] with its id.
    Tab {
        /// Its id.
        id: String,
        /// Its words.
        label: String,
        /// It is the one shown.
        chosen: bool,
    },
    /// A switch, posting [`Action::Check`] with its id.
    Switch {
        /// Its id.
        id: String,
        /// Its words.
        label: String,
        /// On.
        on: bool,
    },
    /// Words between them.
    Note {
        /// The words.
        text: String,
        /// Their colour.
        #[serde(default)]
        tone: Tone,
    },
}

/// A box to type in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// Its label over it.
    #[serde(default)]
    pub label: Option<String>,
    /// The words in it while empty.
    #[serde(default)]
    pub hint: String,
    /// The text it takes when it first shows and each time
    /// [`Field::reset`] moves; never sent for a masked field.
    #[serde(default)]
    pub value: Option<String>,
    /// Its characters are hidden (an API key, a PIN, a password), and the
    /// host never sends its text back.
    #[serde(default)]
    pub masked: bool,
    /// A number: the keyboard for figures (the host reads the text).
    #[serde(default)]
    pub numeric: bool,
    /// What is wrong with what was typed, under it.
    #[serde(default)]
    pub error: Option<String>,
    /// It takes no typing.
    #[serde(default)]
    pub readonly: bool,
    /// What Return presses ([`Action::Press`]), if anything.
    #[serde(default)]
    pub submit: Option<String>,
    /// When it moves, the box takes [`Field::value`] (or empties).
    #[serde(default)]
    pub reset: u64,
    /// Its width in points; it takes the row otherwise.
    #[serde(default)]
    pub width: Option<f32>,
    /// Several lines, this many tall (Return adds a line and presses
    /// nothing); one line otherwise.
    #[serde(default)]
    pub lines: Option<u16>,
    /// A paste puts nothing in it (a password, so that no clipboard copy
    /// of it is needed); what is typed is taken as usual.
    #[serde(default)]
    pub no_paste: bool,
    /// It takes the keyboard when it first shows: the first box of a window
    /// that asks for it.
    #[serde(default)]
    pub first: bool,
    /// It holds code: small, in the code typeface.
    #[serde(default)]
    pub code: bool,
}

/// One line of a log.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    /// When.
    #[serde(default)]
    pub time: Option<String>,
    /// How serious.
    #[serde(default)]
    pub level: Option<String>,
    /// What it says.
    pub text: String,
    /// Its colour.
    #[serde(default)]
    pub tone: Tone,
}

/// One thing that happened.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryEntry {
    /// When.
    #[serde(default)]
    pub time: String,
    /// What.
    pub what: String,
    /// Why, or what it means.
    #[serde(default)]
    pub why: String,
    /// The colour of the mark beside it.
    #[serde(default)]
    pub tone: Tone,
    /// A quiet word after it (how many times).
    #[serde(default)]
    pub note: Option<String>,
    /// What a press on its words posts ([`Action::Press`]), if anything.
    #[serde(default)]
    pub press: Option<String>,
}

/// Which block, without its figures: a block is drawn again only when
/// this changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Title,
    Heading,
    Text,
    Empty,
    Tiles,
    Controls,
    Table,
    Field,
    Pair,
    Choices,
    Figure,
    Lines,
    Story,
    Plot,
    Chat,
    Bars,
    Calendar,
    Shades,
    Prose,
    Script,
    Workbench,
    Rule,
}

impl Part {
    const fn kind(&self) -> Kind {
        match self {
            Self::Title { .. } => Kind::Title,
            Self::Heading { .. } => Kind::Heading,
            Self::Text { .. } => Kind::Text,
            Self::Empty { .. } => Kind::Empty,
            Self::Tiles { .. } => Kind::Tiles,
            Self::Controls { .. } => Kind::Controls,
            Self::Table { .. } => Kind::Table,
            Self::Field { .. } => Kind::Field,
            Self::Pair { .. } => Kind::Pair,
            Self::Choices { .. } => Kind::Choices,
            Self::Figure { .. } => Kind::Figure,
            Self::Lines { .. } => Kind::Lines,
            Self::Story { .. } => Kind::Story,
            Self::Plot { .. } => Kind::Plot,
            Self::Chat { .. } => Kind::Chat,
            Self::Bars { .. } => Kind::Bars,
            Self::Calendar { .. } => Kind::Calendar,
            Self::Shades { .. } => Kind::Shades,
            Self::Prose { .. } => Kind::Prose,
            Self::Script { .. } => Kind::Script,
            Self::Workbench { .. } => Kind::Workbench,
            Self::Rule => Kind::Rule,
        }
    }
}

/// The page `page` holds, for the widget or window `key`.
pub(super) fn draw(key: String, page: Memo<Page>) -> AnyElement {
    let dense = computed(move || page.with(|p| p.dense));
    let ids =
        computed(move || page.with(|p| p.blocks.iter().map(|b| b.id.clone()).collect::<Vec<_>>()));
    let place = computed(move || page.with(|p| p.place.clone()));
    let list = element_ref();
    effect(move || {
        let _ = place.get();
        list.scroll_to(point(px(0.0), px(0.0)), false);
    });
    let guide = computed(move || page.with(|p| p.guide.clone()));
    let guided = computed(move || guide.with(Option::is_some));
    let menu = computed(move || page.with(|p| p.menu.clone()));
    let foot_key = key.clone();
    let menu_key = key.clone();
    let bar = |below: bool, child: View| {
        view()
            .flex_none()
            .w_full()
            .px_8()
            .py_4()
            .border_color(move || token(LOOK_TOKENS.pane_line))
            .when(below, |v| v.border_b_1())
            .when(!below, |v| v.border_t_1())
            .child(child)
    };
    view()
        .flex_1()
        .min_h_0()
        .child(dynamic(move || {
            guided.get().then(|| bar(true, steps(guide)).into_element())
        }))
        .child(
            view()
                .flex_row()
                .flex_1()
                .min_h_0()
                .child(dynamic(move || {
                    let key = menu_key.clone();
                    menu.with(|m| !m.is_empty())
                        .then(|| side_menu(key, menu).into_element())
                }))
                .child(
                    scroll()
                        .test_id("page")
                        .element_ref(&list)
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(dynamic(move || {
                            let dense = dense.get();
                            let guided = guided.get();
                            let key = key.clone();
                            view()
                                .w_full()
                                .when(dense, |v| v.gap_1().py_1())
                                .when(!dense && !guided, |v| v.gap_3().p_4())
                                .when(guided, |v| v.gap_4().px_8().py_6())
                                .child(each(
                                    move || ids.get(),
                                    String::clone,
                                    move |id, _| {
                                        block(key.clone(), page, id.get_untracked(), dense, guided)
                                    },
                                ))
                                .into_element()
                        })),
                ),
        )
        .child(dynamic(move || {
            let key = foot_key.clone();
            guided
                .get()
                .then(|| bar(false, foot(key, guide)).into_element())
        }))
        .into_element()
}

/// How wide the menu down a window's side is.
const MENU_W: f32 = 184.0;

/// The window's parts down its left side, in groups.
fn side_menu(key: String, menu: Memo<Vec<MenuGroup>>) -> Scroll {
    scroll()
        .test_id("page-menu")
        .flex_none()
        .w(px(MENU_W))
        .h_full()
        .border_r_1()
        .border_color(move || token(LOOK_TOKENS.pane_line))
        .child(dynamic(move || {
            view()
                .w_full()
                .px_2()
                .py_3()
                .gap_4()
                .children(menu.get().into_iter().map(|group| {
                    view()
                        .w_full()
                        .gap(px(2.0))
                        .child(
                            view().px_3().pb_1().child(
                                text(group.title)
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground),
                            ),
                        )
                        .children(group.items.into_iter().map(|item| menu_item(&key, item)))
                }))
                .into_element()
        }))
}

fn menu_item(key: &str, item: MenuItem) -> AnyElement {
    let key = key.to_owned();
    let MenuItem { id, label, chosen } = item;
    button()
        .test_id(&format!("press-{id}"))
        .selected(chosen)
        .w_full()
        .flex_row()
        .items_center()
        .rounded_md()
        .px_3()
        .py_1()
        .when(chosen, |b| b.bg(move || token(LOOK_TOKENS.pill)))
        .when(!chosen, |b| {
            b.hover(|s| s.bg(move || token(LOOK_TOKENS.tab_hover)))
        })
        .active(|s| s.bg(move || theme().accent))
        .on_press(move || post(&key, Action::Press { id: id.clone() }))
        .child(
            text(label)
                .text_sm()
                .when(chosen, |t| t.font_weight(FontWeight::MEDIUM))
                .text_color(move || {
                    if chosen {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .into_element()
}

/// Block `id`, drawn again only when its kind changes.
fn block(key: String, page: Memo<Page>, id: String, dense: bool, guided: bool) -> AnyElement {
    let name = id.clone();
    let part = computed(move || {
        page.with(|p| p.blocks.iter().find(|b| b.id == id).map(|b| b.part.clone()))
    });
    let kind = computed(move || part.with(|p| p.as_ref().map(Part::kind)));
    dynamic(move || {
        let key = key.clone();
        let Some(kind) = kind.get() else {
            return view().into_element();
        };
        // Inside a widget the blocks keep the widget's own margin, and stand
        // close together, but a new subject, a box or a button gets room
        // above it.
        let above = match kind {
            Kind::Title | Kind::Heading => 8.0,
            Kind::Field | Kind::Pair => 6.0,
            Kind::Controls | Kind::Tiles => 4.0,
            _ => 0.0,
        };
        let pad = move |v: View| {
            if dense { v.px_2().pt(px(above)) } else { v }
        };
        match kind {
            Kind::Title => pad(view().child(
                text(move || match part.get() {
                    Some(Part::Title { text }) => text,
                    _ => String::new(),
                })
                .when(guided, |t| t.text_2xl())
                .when(!guided, |t| t.text_lg())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
            ))
            .into_element(),
            Kind::Heading => pad(heading(part)).into_element(),
            Kind::Text => pad(view().child(words(part))).into_element(),
            Kind::Empty => {
                let found = move || match part.get() {
                    Some(Part::Empty { heading, detail }) => (heading, detail),
                    _ => (String::new(), String::new()),
                };
                empty_state(move || found().0, move || found().1).into_element()
            }
            Kind::Tiles => pad(tiles(part, dense)).into_element(),
            Kind::Controls => pad(controls(key, part)).into_element(),
            Kind::Table => table(
                key,
                name.clone(),
                computed(move || match part.get() {
                    Some(Part::Table { table }) => table,
                    _ => Table::default(),
                }),
            ),
            Kind::Field => pad(field(key, name.clone(), part)).into_element(),
            Kind::Pair => pad(pair(key, part, dense)).into_element(),
            Kind::Choices => pad(choices(key, part)).into_element(),
            Kind::Figure => pad(view().w_full().child(figure(part, dense))).into_element(),
            Kind::Lines => pad(lines(part)).into_element(),
            Kind::Story => pad(story(key, part)).into_element(),
            Kind::Plot => {
                let shown = computed(move || match part.get() {
                    Some(Part::Plot { plot, .. }) => *plot,
                    _ => Plot::default(),
                });
                let height = move || match part.get() {
                    Some(Part::Plot { height, .. }) => height,
                    _ => 160.0,
                };
                view()
                    .w_full()
                    .h(move || px(height()))
                    .child(plot::draw("page-plot", shown))
                    .into_element()
            }
            Kind::Chat => {
                let chat = computed(move || match part.get() {
                    Some(Part::Chat { chat, .. }) => *chat,
                    _ => Assistant::default(),
                });
                let height = move || match part.get() {
                    Some(Part::Chat { height, .. }) => height,
                    _ => 360.0,
                };
                view()
                    .w_full()
                    .h(move || px(height()))
                    .rounded_lg()
                    .border_1()
                    .border_color(move || token(LOOK_TOKENS.pane_line))
                    .child(assistant::draw(key, chat))
                    .into_element()
            }
            Kind::Bars => pad(bars(part)).into_element(),
            Kind::Calendar => pad(calendar(part)).into_element(),
            Kind::Shades => pad(shades(part)).into_element(),
            Kind::Prose => pad(prose::draw(move || match part.get() {
                Some(Part::Prose { paras }) => paras,
                _ => Vec::new(),
            }))
            .into_element(),
            Kind::Script => {
                let shown = computed(move || match part.get() {
                    Some(Part::Script { script, .. }) => *script,
                    _ => Script::default(),
                });
                script::draw(key, shown, move || match part.get() {
                    Some(Part::Script { height, .. }) => height,
                    _ => 400.0,
                })
            }
            Kind::Workbench => {
                let shown = computed(move || match part.get() {
                    Some(Part::Workbench { bench, .. }) => *bench,
                    _ => Workbench::default(),
                });
                workbench::draw(key, shown, move || match part.get() {
                    Some(Part::Workbench { height, .. }) => height,
                    _ => 520.0,
                })
            }
            Kind::Rule => view()
                .w_full()
                .h(px(1.0))
                .bg(move || token(LOOK_TOKENS.pane_line))
                .into_element(),
        }
    })
}

fn heading(part: Memo<Option<Part>>) -> View {
    let found = computed(move || match part.get() {
        Some(Part::Heading { text, aside }) => (text, aside),
        _ => (String::new(), None),
    });
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            text(move || found.get().0)
                .flex_1()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(dynamic(move || {
            found
                .get()
                .1
                .filter(|aside| !aside.is_empty())
                .map(|aside| parts::chip(aside, Tone::Muted))
        }))
}

fn words(part: Memo<Option<Part>>) -> Text {
    let found = computed(move || match part.get() {
        Some(Part::Text {
            text,
            tone,
            small,
            mono,
        }) => (text, tone, small, mono),
        _ => (String::new(), Tone::Plain, false, false),
    });
    let small = found.with_untracked(|f| f.2);
    let mono = found.with_untracked(|f| f.3);
    text(move || found.get().0)
        .selectable(true)
        .when(small, |t| t.text_xs())
        .when(!small, |t| t.text_sm())
        .when(mono, |t| {
            t.font_family(code).font_feature_settings(CODE_FEATURES)
        })
        .text_color(move || ink(found.get().1))
}

/// The figures side by side: in a widget (`dense`) they share its width.
fn tiles(part: Memo<Option<Part>>, dense: bool) -> View {
    let list = computed(move || match part.get() {
        Some(Part::Tiles { tiles }) => tiles,
        _ => Vec::new(),
    });
    view().flex_row().flex_wrap().gap_2().child(each(
        move || list.get().into_iter().enumerate().collect::<Vec<_>>(),
        |(i, t): &(usize, Tile)| (*i, t.label.clone()),
        move |t, _| {
            let t = computed(move || t.with(|(_, t)| t.clone()));
            view()
                .when(dense, |v| v.flex_1().min_w(px(92.0)).px_2().py_1())
                .when(!dense, |v| v.w(px(170.0)).p_3().gap_1())
                .rounded_lg()
                .border_1()
                .border_color(move || token(LOOK_TOKENS.card_line))
                .bg(move || token(LOOK_TOKENS.card))
                .child(dynamic(move || {
                    let label = t.with(|t| t.label.clone());
                    super::explained(
                        &label.clone(),
                        text(label)
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                    )
                }))
                .child(
                    text(move || t.with(|t| t.value.clone()))
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || ink(t.with(|t| t.tone))),
                )
                .child(dynamic(move || {
                    t.with(|t| t.detail.clone()).map(|words| {
                        text(words)
                            .text_xs()
                            .text_color(move || theme().muted_foreground)
                            .into_element()
                    })
                }))
                .into_element()
        },
    ))
}

fn controls(key: String, part: Memo<Option<Part>>) -> View {
    let list = computed(move || match part.get() {
        Some(Part::Controls { controls }) => controls,
        _ => Vec::new(),
    });
    view().w_full().child(dynamic(move || {
        let key = key.clone();
        view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(list.get().into_iter().map(|c| control(&key, c, false)))
            .into_element()
    }))
}

/// One control, posting its own act; `large` for the buttons at the bottom
/// of a window.
pub(super) fn control(key: &str, c: Control, large: bool) -> AnyElement {
    let key = key.to_owned();
    match c {
        Control::Button {
            id,
            label,
            look,
            disabled,
        } => {
            let primary = look == Look::Primary && !disabled;
            button()
                .test_id(&format!("press-{id}"))
                .disabled(disabled)
                .rounded_full()
                .when(large, |b| b.px_5().py_2())
                .when(!large, |b| b.px_3().py_1())
                .when(look == Look::Outline, |b| {
                    b.bg(move || token(LOOK_TOKENS.pill))
                })
                .when(look != Look::Primary && !disabled, |b| {
                    b.hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
                })
                .when(primary, |b| {
                    b.bg(move || theme().foreground).hover(|s| s.opacity(0.9))
                })
                .when(!primary && disabled && look == Look::Primary, |b| {
                    b.bg(move || theme().muted)
                })
                .active(|s| s.bg(move || theme().accent))
                .on_press(move || post(&key, Action::Press { id: id.clone() }))
                .child(
                    text(label)
                        .when(large, |t| t.text_sm().font_weight(FontWeight::MEDIUM))
                        .when(!large, |t| t.text_xs())
                        .text_color(move || {
                            if primary {
                                theme().background
                            } else if disabled {
                                theme().muted_foreground
                            } else {
                                theme().foreground
                            }
                        }),
                )
                .into_element()
        }
        Control::Tab { id, label, chosen } => button()
            .test_id(&format!("press-{id}"))
            .selected(chosen)
            .rounded_full()
            .px_3()
            .py_1()
            .when(chosen, |b| b.bg(move || token(LOOK_TOKENS.pill)))
            .when(!chosen, |b| {
                b.hover(|s| s.bg(move || token(LOOK_TOKENS.tab_hover)))
            })
            .active(|s| s.bg(move || theme().accent))
            .on_press(move || post(&key, Action::Press { id: id.clone() }))
            .child(text(label).text_xs().text_color(move || {
                if chosen {
                    theme().foreground
                } else {
                    theme().muted_foreground
                }
            }))
            .into_element(),
        Control::Switch { id, label, on } => view()
            .test_id(&format!("check-{id}"))
            .child(labelled_switch(
                label,
                move || on,
                move |on| post(&key, Action::Check { id: id.clone(), on }),
            ))
            .into_element(),
        Control::Note { text: words, tone } => text(words)
            .text_xs()
            .text_color(move || ink(tone))
            .into_element(),
    }
}

/// A box to type in. It keeps what is typed: the host's text replaces it
/// only when it first shows and when [`Field::reset`] moves, so an answer
/// that lags behind the typing never takes characters away.
pub(super) fn field(key: String, id: String, part: Memo<Option<Part>>) -> View {
    let f = computed(move || match part.get() {
        Some(Part::Field { field }) => field,
        _ => Field::default(),
    });
    let (masked, numeric, width, rows, no_paste, is_code) =
        f.with_untracked(|f| (f.masked, f.numeric, f.width, f.lines, f.no_paste, f.code));
    let takes_keyboard = f.with_untracked(|f| f.first);
    let multiline = rows.is_some() && !masked;
    let first = f.with_untracked(|f| if f.masked { None } else { f.value.clone() });
    let draft = signal(first.unwrap_or_default());
    let reset = computed(move || f.with(|f| f.reset));
    let seen = signal(reset.get_untracked());
    effect(move || {
        let now = reset.get();
        if now != seen.get_untracked() {
            seen.set(now);
            let value = f.with_untracked(|f| if f.masked { None } else { f.value.clone() });
            draft.set(value.unwrap_or_default());
        }
    });
    let label = computed(move || f.with(|f| f.label.clone()));
    let error = computed(move || f.with(|f| f.error.clone()));
    let (k_change, k_submit) = (key.clone(), key);
    let name = id.clone();
    view()
        .gap_1()
        .when_some(width, |v, w| v.w(px(w)))
        .child(dynamic(move || {
            label.get().map(|words| {
                text(words)
                    .text_xs()
                    .text_color(move || theme().muted_foreground)
                    .into_element()
            })
        }))
        .child(
            input()
                .test_id(&format!("field-{name}"))
                .auto_focus(takes_keyboard)
                .value(move || draft.get())
                .placeholder(move || f.with(|f| f.hint.clone()))
                .masked(masked)
                .auto_correct(!masked && !numeric && !is_code)
                .when(numeric, |i| i.keyboard_type(KeyboardType::Decimal))
                .readonly(move || f.with(|f| f.readonly))
                .multiline(multiline)
                .when(no_paste, |i| i.paste_behavior(PasteBehavior::Report))
                .submit_behavior(if multiline {
                    SubmitBehavior::Newline
                } else {
                    SubmitBehavior::Submit
                })
                .w_full()
                .h(px(match rows {
                    Some(n) if multiline => 20.0 * f32::from(n) + 8.0,
                    _ => 28.0,
                }))
                .px_2()
                .when(multiline, |i| i.py_1())
                .rounded_lg()
                .bg(move || token(LOOK_TOKENS.pill))
                .border_1()
                .border_color(move || {
                    if error.with(Option::is_some) {
                        theme().destructive
                    } else {
                        theme().input
                    }
                })
                .when(!is_code, |i| i.text_sm())
                .when(is_code, |i| {
                    i.text_xs()
                        .font_family(code)
                        .font_feature_settings(CODE_FEATURES)
                })
                .when(numeric, |i| i.font_family(numbers))
                .text_color(move || theme().foreground)
                .on_change(move |typed: &str| {
                    draft.set(typed.to_owned());
                    post(
                        &k_change,
                        Action::Field {
                            id: id.clone(),
                            text: typed.to_owned(),
                        },
                    );
                })
                .on_submit(move |_: &str| {
                    if let Some(id) = f.with_untracked(|f| f.submit.clone()) {
                        post(&k_submit, Action::Press { id });
                    }
                }),
        )
        .child(dynamic(move || {
            error.get().map(|words| {
                text(words)
                    .text_xs()
                    .text_color(move || ink(Tone::Bad))
                    .into_element()
            })
        }))
}

/// The boxes of a pair, each kept by its id. In a widget (`dense`) they
/// share the row's width; on a page each keeps a readable one.
fn pair(key: String, part: Memo<Option<Part>>, dense: bool) -> View {
    let list = computed(move || match part.get() {
        Some(Part::Pair { boxes }) => boxes,
        _ => Vec::new(),
    });
    let ids = computed(move || list.with(|l| l.iter().map(|b| b.id.clone()).collect::<Vec<_>>()));
    view().flex_row().flex_wrap().gap_3().child(each(
        move || ids.get(),
        String::clone,
        move |id, _| {
            let id = id.get_untracked();
            let name = id.clone();
            let own = computed(move || list.with(|l| l.iter().find(|b| b.id == id).cloned()));
            let boxed = computed(move || own.get().map(|b| Part::Field { field: b.field }));
            // A box with a width of its own takes no more than that.
            let wide = own
                .get_untracked()
                .and_then(|b| b.field.width)
                .unwrap_or(PAIR_W);
            let note = computed(move || own.get().filter(|b| b.field.error.is_none())?.note);
            view()
                .when(dense, |v| v.flex_1().min_w(px(PAIR_MIN_W)))
                .when(!dense, |v| v.w(px(wide)))
                .gap_1()
                .child(field(key.clone(), name, boxed))
                .child(dynamic(move || {
                    note.get().map(|words| {
                        text(words)
                            .text_xs()
                            .text_color(move || theme().muted_foreground)
                            .into_element()
                    })
                }))
                .into_element()
        },
    ))
}

/// How wide a box of a pair, and a card to choose, is.
const PAIR_W: f32 = 380.0;
/// The least width of a box of a pair in a widget.
const PAIR_MIN_W: f32 = 130.0;

fn choices(key: String, part: Memo<Option<Part>>) -> View {
    let list = computed(move || match part.get() {
        Some(Part::Choices { choices }) => choices,
        _ => Vec::new(),
    });
    view().flex_row().flex_wrap().gap_2().child(each(
        move || list.get(),
        |c: &Choice| c.id.clone(),
        move |c, _| {
            let c = computed(move || c.get());
            let key = key.clone();
            let id = c.with_untracked(|c| c.id.clone());
            let on = move || c.with(|c| c.chosen);
            button()
                .test_id(&format!("choice-{id}"))
                .selected(on)
                .w(px(PAIR_W))
                .flex_row()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(move || {
                    if on() {
                        theme().foreground
                    } else {
                        token(LOOK_TOKENS.card_line)
                    }
                })
                .bg(move || {
                    token(if on() {
                        LOOK_TOKENS.tab_active
                    } else {
                        LOOK_TOKENS.card
                    })
                })
                .hover(|s| s.bg(move || token(LOOK_TOKENS.tab_hover)))
                .on_press(move || post(&key, Action::Press { id: id.clone() }))
                .child(dynamic(move || {
                    let chosen = on();
                    view()
                        .flex_none()
                        .w(px(18.0))
                        .h(px(18.0))
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .border_1()
                        .border_color(move || {
                            if chosen {
                                theme().foreground
                            } else {
                                theme().muted_foreground
                            }
                        })
                        .when(chosen, |v| {
                            v.bg(move || theme().foreground).child(icon_in(
                                Glyph::Tick,
                                14.0,
                                move || theme().background,
                            ))
                        })
                        .into_element()
                }))
                .child(
                    view()
                        .flex_1()
                        .min_w_0()
                        .child(
                            text(move || c.with(|c| c.title.clone()))
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().foreground),
                        )
                        .child(dynamic(move || {
                            let detail = c.with(|c| c.detail.clone());
                            (!detail.is_empty()).then(|| {
                                text(detail)
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground)
                                    .into_element()
                            })
                        })),
                )
                .into_element()
        },
    ))
}

/// The steps in a row: a tick on those done, the one being done filled.
fn steps(guide: Memo<Option<Guide>>) -> View {
    view().w_full().child(dynamic(move || {
        let Guide {
            steps: names, at, ..
        } = guide.get().unwrap_or_default();
        let last = names.len().saturating_sub(1);
        view()
            .w_full()
            .flex_row()
            .items_center()
            .gap_2()
            .children(names.into_iter().enumerate().flat_map(|(i, name)| {
                let (done, now) = (i < at, i == at);
                let mark = view()
                    .flex_none()
                    .w(px(20.0))
                    .h(px(20.0))
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(move || {
                        if now {
                            theme().foreground
                        } else if done {
                            token(LOOK_TOKENS.good_soft)
                        } else {
                            theme().muted_foreground.opacity(0.18)
                        }
                    })
                    .child(if done {
                        icon_in(Glyph::Tick, 14.0, move || ink(Tone::Good)).into_element()
                    } else {
                        text((i + 1).to_string())
                            .text_xs()
                            .font_family(numbers)
                            .text_color(move || {
                                if now {
                                    theme().background
                                } else {
                                    theme().muted_foreground
                                }
                            })
                            .into_element()
                    });
                let step = view()
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .child(mark)
                    .child(
                        text(name)
                            .text_xs()
                            .when(now, |t| t.font_weight(FontWeight::SEMIBOLD))
                            .text_color(move || {
                                if now {
                                    theme().foreground
                                } else {
                                    theme().muted_foreground
                                }
                            }),
                    )
                    .into_element();
                let line = (i != last).then(|| {
                    view()
                        .flex_1()
                        .h(px(1.0))
                        .bg(move || theme().muted_foreground.opacity(0.3))
                        .into_element()
                });
                std::iter::once(step).chain(line)
            }))
            .into_element()
    }))
}

/// The buttons under a page gone through in order.
fn foot(key: String, guide: Memo<Option<Guide>>) -> View {
    view().w_full().child(dynamic(move || {
        let Guide { back, go, .. } = guide.get().unwrap_or_default();
        let row = |controls: Vec<Control>| {
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .children(controls.into_iter().map(|c| control(&key, c, true)))
        };
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(row(back))
            .child(row(go))
            .into_element()
    }))
}

/// One large figure and what it means.
fn figure(part: Memo<Option<Part>>, dense: bool) -> View {
    let found = computed(move || match part.get() {
        Some(Part::Figure { value, text, tone }) => (value, text, tone),
        _ => (String::new(), String::new(), Tone::Plain),
    });
    view()
        .flex_row()
        .items_center()
        .when(dense, |v| v.gap_3().px_3().py_2())
        .when(!dense, |v| v.gap_5().p_4())
        .rounded_lg()
        .bg(move || token(LOOK_TOKENS.card))
        .border_1()
        .border_color(move || token(LOOK_TOKENS.card_line))
        .child(
            text(move || found.get().0)
                .flex_none()
                .text_size(px(if dense { 20.0 } else { 44.0 }))
                .font_weight(FontWeight::SEMIBOLD)
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || ink(found.get().2)),
        )
        .child(
            text(move || found.get().1)
                .flex_1()
                .min_w_0()
                .selectable(true)
                .when(dense, |t| t.text_xs())
                .when(!dense, |t| t.text_sm())
                .text_color(move || theme().foreground),
        )
}

/// The colour of a shade of `tone`, `strength` 0 (none) to 3.
fn shade(tone: Tone, strength: u8) -> AdaptiveColor {
    let base = match tone {
        Tone::Up | Tone::Good => ink(Tone::Up),
        Tone::Down | Tone::Bad => ink(Tone::Down),
        // A ramp of its own, for how much there is of one thing.
        Tone::Warn if strength > 0 => {
            return ink(Tone::Warn).opacity(f32::from(strength.min(9)) * 0.08);
        }
        _ => theme().muted,
    };
    match strength {
        0 => theme().muted.opacity(0.4),
        1 => base.opacity(0.25),
        2 => base.opacity(0.5),
        _ => base.opacity(0.8),
    }
}

fn bars(part: Memo<Option<Part>>) -> View {
    let list = computed(move || match part.get() {
        Some(Part::Bars { rows }) => rows,
        _ => Vec::new(),
    });
    view().child(dynamic(move || {
        view()
            .w_full()
            .children(list.get().into_iter().map(|row| {
                let tone = row.tone;
                let whole = row.label.is_empty();
                let fill = view()
                    .h_full()
                    .w(relative(row.share.clamp(0.0, 1.0)))
                    .rounded_full()
                    .bg(move || ink(tone).opacity(0.6));
                view()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .py_0p5()
                    .border_b_1()
                    .border_color(move || token(LOOK_TOKENS.pane_line))
                    .when(!whole, |v| {
                        v.child(
                            text(row.label)
                                // Narrower in a side panel, where a set
                                // width would push the value out of sight.
                                .w(relative(0.34))
                                .max_w(px(200.0))
                                .number_of_lines(1)
                                .text_sm()
                                .text_color(move || theme().foreground),
                        )
                    })
                    .child(
                        view()
                            .h(px(6.0))
                            .rounded_full()
                            .bg(move || token(LOOK_TOKENS.pill))
                            .flex_1()
                            .when(!whole, |v| v.max_w(px(160.0)))
                            .child(fill),
                    )
                    .child(
                        text(row.value)
                            .when(!whole, |t| t.w(relative(0.3)).max_w(px(130.0)))
                            .text_sm()
                            .font_family(numbers)
                            .tabular_nums()
                            .text_color(move || ink(tone)),
                    )
                    .children(row.note.map(|note| {
                        text(note)
                            .text_xs()
                            .text_color(move || theme().muted_foreground)
                    }))
            }))
            .into_element()
    }))
}

/// A day's box in the calendar.
const DAY_W: f32 = 64.0;
/// A day's height in the calendar.
const DAY_H: f32 = 44.0;

fn calendar(part: Memo<Option<Part>>) -> View {
    let found = computed(move || match part.get() {
        Some(Part::Calendar { months, legend }) => (months, legend),
        _ => (Vec::new(), None),
    });
    view().gap_3().child(dynamic(move || {
        let (months, legend) = found.get();
        view()
            .gap_3()
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_start()
                    .gap_4()
                    .children(months.into_iter().map(month)),
            )
            .children(legend.map(|(low, high)| key(low, high)))
            .into_element()
    }))
}

fn month(m: Month) -> View {
    let tone = m.tone;
    view()
        .gap_1()
        .child(
            view()
                .flex_row()
                .items_center()
                .w(px(DAY_W * 7.0))
                .child(
                    text(m.title)
                        .flex_1()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(m.total)
                        .text_sm()
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || ink(tone)),
                ),
        )
        .child(view().flex_row().children(m.heads.into_iter().map(|h| {
            text(h)
                .w(px(DAY_W))
                .text_xs()
                .text_color(move || theme().muted_foreground)
        })))
        .children(m.weeks.into_iter().map(|week| {
            view()
                .flex_row()
                .children(week.into_iter().map(|cell| match cell {
                    None => view().w(px(DAY_W)).h(px(DAY_H)).into_element(),
                    Some(d) => day(d),
                }))
        }))
}

fn day(d: Day) -> AnyElement {
    let (tone, strength, faint) = (d.tone, d.strength, d.faint);
    let fill = move || {
        let c = shade(tone, strength);
        if faint { c.opacity(0.4) } else { c }
    };
    view()
        .w(px(DAY_W))
        .h(px(DAY_H))
        .p(px(2.0))
        .tooltip(text(d.detail))
        .child(
            view()
                .size_full()
                .px_1()
                .rounded_md()
                .bg(fill)
                .when(d.today, |v| v.border_2().border_color(move || theme().ring))
                .child(text(d.day).text_xs().text_color(move || theme().foreground))
                .children(d.value.map(|value| {
                    text(value)
                        .number_of_lines(1)
                        .text_size(px(9.5))
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || theme().foreground)
                })),
        )
        .into_element()
}

/// The room a [`Part::Shades`] row's label takes, and a row's height.
const SHADE_LABEL: f32 = 60.0;
/// About how wide a letter of it is.
const SHADE_LETTER: f32 = 7.3;
const SHADE_H: f32 = 18.0;

fn shades(part: Memo<Option<Part>>) -> View {
    let found = computed(move || match part.get() {
        Some(Part::Shades { heads, rows }) => (heads, rows),
        _ => (Vec::new(), Vec::new()),
    });
    view().child(dynamic(move || {
        let (heads, rows) = found.get();
        let across: u16 = heads.iter().map(|head| head.over).sum();
        let label = label_width(&rows);
        view()
            .w_full()
            .child(
                view()
                    .flex_row()
                    .w_full()
                    .child(view().flex_none().w(px(label)))
                    .child(
                        view()
                            .flex_row()
                            .flex_1()
                            .min_w_0()
                            .children(heads.into_iter().map(move |head| {
                                text(head.text)
                                    .w(relative(f32::from(head.over) / f32::from(across.max(1))))
                                    .number_of_lines(1)
                                    .px(px(2.0))
                                    .text_xs()
                                    .tabular_nums()
                                    .text_color(move || theme().muted_foreground)
                            })),
                    ),
            )
            .children(rows.into_iter().map(move |row| shade_row(row, label)))
            .into_element()
    }))
}

/// Wide enough for the longest label, so that two that start alike can be told
/// apart.
fn label_width(rows: &[ShadeRow]) -> f32 {
    let longest = rows.iter().map(|row| row.label.chars().count()).max();
    let longest = u16::try_from(longest.unwrap_or(0)).unwrap_or(u16::MAX);
    (f32::from(longest) * SHADE_LETTER + 4.0).clamp(SHADE_LABEL, SHADE_LABEL * 2.0)
}

fn shade_row(row: ShadeRow, label: f32) -> View {
    let marked = row.marked;
    view()
        .flex_row()
        .items_center()
        .w_full()
        .h(px(SHADE_H))
        .when(row.apart, |v| {
            v.border_t_1()
                .border_color(move || token(LOOK_TOKENS.pane_line))
        })
        .child(
            text(row.label)
                .flex_none()
                .w(px(label))
                .number_of_lines(1)
                .text_xs()
                .font_family(numbers)
                .tabular_nums()
                .when(marked, |t| t.font_weight(FontWeight::SEMIBOLD))
                .text_color(move || {
                    if marked {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .children(row.cells.into_iter().map(shade_cell))
}

fn shade_cell(cell: ShadeCell) -> View {
    view()
        .flex_row()
        .flex_1()
        .min_w_0()
        .h_full()
        .p(px(0.5))
        .when(cell.ringed, |v| {
            v.border_1().border_color(move || theme().foreground)
        })
        .children(cell.parts.into_iter().map(|part| {
            let (tone, strength) = (part.tone, part.strength);
            view()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .justify_center()
                .when(strength > 0, |v| v.bg(move || shade(tone, strength)))
                .when(!part.text.is_empty(), |v| {
                    v.child(
                        text(part.text)
                            .number_of_lines(1)
                            .text_size(px(10.0))
                            .font_family(numbers)
                            .tabular_nums()
                            .text_color(move || {
                                if strength > 0 {
                                    theme().foreground
                                } else {
                                    ink(tone)
                                }
                            }),
                    )
                })
        }))
}

/// The shades' key: a loss at one end, a gain at the other.
fn key(low: String, high: String) -> View {
    let swatch = |tone: Tone, strength: u8| {
        view()
            .w(px(12.0))
            .h(px(12.0))
            .rounded_md()
            .bg(move || shade(tone, strength))
    };
    let quiet = |words: String| {
        text(words)
            .text_xs()
            .text_color(move || theme().muted_foreground)
    };
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .child(quiet(low))
        .children([3, 2, 1].map(|s| swatch(Tone::Down, s)))
        .child(swatch(Tone::Plain, 0))
        .children([1, 2, 3].map(|s| swatch(Tone::Up, s)))
        .child(quiet(high))
}

/// What happened: a mark in the entry's colour, what, why under it, and
/// when at the right.
fn story(key: String, part: Memo<Option<Part>>) -> View {
    let list = computed(move || match part.get() {
        Some(Part::Story { entries }) => entries,
        _ => Vec::new(),
    });
    view().w_full().child(dynamic(move || {
        view()
            .w_full()
            .children(list.get().into_iter().enumerate().map(|(i, entry)| {
                let tone = entry.tone;
                let what = match entry.press {
                    None => text(entry.what)
                        .selectable(true)
                        .text_sm()
                        .text_color(move || theme().foreground)
                        .into_element(),
                    Some(id) => {
                        let key = key.clone();
                        button()
                            .test_id(&format!("press-{id}"))
                            .w_full()
                            .justify_start()
                            .rounded_md()
                            .hover(|s| s.bg(move || token(LOOK_TOKENS.tab_hover)))
                            .on_press(move || post(&key, Action::Press { id: id.clone() }))
                            .child(
                                view().flex_1().min_w_0().child(
                                    text(entry.what)
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().foreground),
                                ),
                            )
                            .into_element()
                    }
                };
                view()
                    .flex_row()
                    .items_start()
                    .gap_2()
                    .py_2()
                    .when(i > 0, |v| {
                        v.border_t_1()
                            .border_color(move || token(LOOK_TOKENS.pane_line))
                    })
                    .child(
                        view()
                            .flex_none()
                            .mt(px(6.0))
                            .w(px(8.0))
                            .h(px(8.0))
                            .rounded_full()
                            .bg(move || match tone {
                                Tone::Plain => theme().muted_foreground.opacity(0.5),
                                tone => ink(tone),
                            }),
                    )
                    .child(view().flex_1().min_w_0().gap_0p5().child(what).children(
                        (!entry.why.is_empty()).then(|| {
                            text(entry.why)
                                .selectable(true)
                                .text_xs()
                                .text_color(move || theme().muted_foreground)
                        }),
                    ))
                    .child(
                        view()
                            .flex_none()
                            .items_end()
                            .gap_0p5()
                            .child(
                                text(entry.time)
                                    .text_xs()
                                    .font_family(numbers)
                                    .tabular_nums()
                                    .text_color(move || theme().muted_foreground),
                            )
                            .children(entry.note.map(|n| {
                                text(n)
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground)
                            })),
                    )
            }))
            .into_element()
    }))
}

fn lines(part: Memo<Option<Part>>) -> View {
    let list = computed(move || match part.get() {
        Some(Part::Lines { lines }) => lines,
        _ => Vec::new(),
    });
    view()
        .p_2()
        .gap_0p5()
        .rounded_lg()
        .bg(move || theme().muted)
        .child(dynamic(move || {
            view()
                .gap_0p5()
                .children(list.get().into_iter().map(|line| {
                    let tone = line.tone;
                    view()
                        .flex_row()
                        .items_start()
                        .gap_2()
                        .children(line.time.map(|t| {
                            text(t)
                                .flex_none()
                                .text_xs()
                                .font_family(numbers)
                                .text_color(move || theme().muted_foreground)
                        }))
                        .children(line.level.map(|l| {
                            text(l)
                                .w(px(64.0))
                                .flex_none()
                                .text_xs()
                                .font_family(numbers)
                                .text_color(move || ink(tone))
                        }))
                        .child(
                            text(line.text)
                                .selectable(true)
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_family(numbers)
                                .text_color(move || ink(tone)),
                        )
                }))
                .into_element()
        }))
}

/// A table's height: as tall as its rows, so the page scrolls it.
fn height(table: &Table) -> f32 {
    let row = row_height(table);
    #[allow(clippy::cast_precision_loss)]
    let rows = table.rows.len() as f32;
    header_height(table) + row * rows + 2.0
}

/// No header when no column has a name.
fn header_height(table: &Table) -> f32 {
    if table.columns.iter().all(|c| c.title.is_empty()) {
        0.0
    } else {
        HEADER_H
    }
}

fn row_height(table: &Table) -> f32 {
    if table.rows.iter().flatten().any(|c| c.note.is_some()) {
        ROW_H_NOTE
    } else {
        ROW_H
    }
}

/// The Brokers page's list of accounts, whose rows name their broker in the
/// second line of the first cell.
const ACCOUNT_ROWS: &str = "accounts-rows";

/// The broker a row is about, when the table says so: one of the accounts,
/// or a table whose first column is headed "Broker". Nothing is guessed:
/// any other table has none.
fn broker_of(block: &str, heading: &str, cell: &Cell) -> Option<String> {
    let said = if block == ACCOUNT_ROWS {
        cell.note.as_deref()?
    } else if heading == flinttrade_view::words::system::BROKER {
        cell.text.as_str()
    } else {
        return None;
    };
    let name = said.split(" · ").next().unwrap_or_default().trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// The table, as wide as the page and as tall as its rows, with a table's
/// roles for screen readers. Its rows are plain views: `DataTable` keeps the
/// wheel for itself, which would stop the page scrolling under the pointer.
/// A row is drawn again only when it changed. A table wider than the page
/// scrolls sideways.
fn table(key: String, block: String, table: Memo<Table>) -> AnyElement {
    let columns = computed(move || table.with(|t| t.columns.clone()));
    let named = computed(move || table.with(|t| header_height(t) > 0.0));
    let count = computed(move || table.with(|t| t.rows.len()));
    let each = computed(move || table.with(row_height));
    scroll()
        .horizontal()
        .scrollbar(false)
        .test_id("page-table")
        .w_full()
        .h(move || px(table.with(height)))
        .child(
            view()
                .role(AccessibilityRole::Table)
                .min_w(relative(1.0))
                .w(move || px(columns.with(|c| c.iter().map(|c| c.width).sum())))
                .child(dynamic(move || {
                    if named.get() {
                        header(&columns.get()).into_element()
                    } else {
                        view().into_element()
                    }
                }))
                .child(dynamic(move || {
                    let (key, block) = (key.clone(), block.clone());
                    view()
                        .children((0..count.get()).map(move |at| {
                            let row = computed(move || {
                                table.with(|t| t.rows.get(at).cloned().unwrap_or_default())
                            });
                            let (key, block) = (key.clone(), block.clone());
                            view()
                                .role(AccessibilityRole::Row)
                                .h(move || px(each.get()))
                                .child(dynamic(move || {
                                    view()
                                        .size_full()
                                        .flex_row()
                                        .children(columns.get().into_iter().enumerate().map(
                                            |(i, look)| {
                                                // Each cell follows its own: a
                                                // button replaced under a press
                                                // would never hear it.
                                                let cell = computed(move || {
                                                    row.with(|r| {
                                                        r.get(i).cloned().unwrap_or_default()
                                                    })
                                                });
                                                let first = (i == 0).then(|| block.clone());
                                                let key = key.clone();
                                                wide(&look).child(dynamic(move || {
                                                    drawn(&key, first.as_deref(), &look, cell.get())
                                                }))
                                            },
                                        ))
                                        .into_element()
                                }))
                        }))
                        .into_element()
                })),
        )
        .into_element()
}

/// A cell's box, as wide as its column.
fn wide(column: &Column) -> View {
    let cell = view().role(AccessibilityRole::Cell).h_full().px_2();
    if column.grow {
        cell.flex_1().min_w(px(column.width))
    } else {
        cell.flex_none().w(px(column.width))
    }
}

/// The columns' names over a rule.
fn header(columns: &[Column]) -> View {
    view()
        .role(AccessibilityRole::Row)
        .h(px(HEADER_H))
        .flex_row()
        .border_b_1()
        .border_color(move || theme().border)
        .children(columns.iter().map(|column| {
            wide(column)
                .role(AccessibilityRole::ColumnHeader)
                .justify_center()
                .when(column.end, View::items_end)
                .child(super::explained(
                    &column.title,
                    text(column.title.clone())
                        .number_of_lines(1)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                ))
        }))
}

/// A small button in a row, posting `id` from the widget `key`.
pub(super) fn pill(key: &str, id: String, label: String) -> AnyElement {
    let key = key.to_owned();
    button()
        .test_id(&format!("press-{id}"))
        .rounded_full()
        .items_center()
        .px_2()
        .py_0p5()
        .bg(move || token(LOOK_TOKENS.pill))
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .active(|s| s.bg(move || theme().accent))
        .on_press(move || post(&key, Action::Press { id: id.clone() }))
        .child(text(label).text_xs().text_color(move || theme().foreground))
        .into_element()
}

/// A cell: one that presses is a button, and a row about a broker starts
/// with that broker's badge (`first` names the block of a first cell).
fn drawn(key: &str, first: Option<&str>, look: &Column, cell: Cell) -> AnyElement {
    let tone = cell.tone;
    if let Some(id) = cell.press {
        let key = key.to_owned();
        if look.grow {
            // The row's name, as wide as its column: words to press.
            return button()
                .test_id(&format!("press-{id}"))
                .w_full()
                .h_full()
                .flex_row()
                .items_center()
                .justify_start()
                .rounded_md()
                .hover(|s| s.bg(move || token(LOOK_TOKENS.tab_hover)))
                .on_press(move || post(&key, Action::Press { id: id.clone() }))
                .child(
                    view()
                        .flex_1()
                        .min_w_0()
                        .child(
                            text(cell.text)
                                .number_of_lines(1)
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().foreground),
                        )
                        .children(cell.note.map(|note| {
                            text(note)
                                .number_of_lines(1)
                                .text_xs()
                                .text_color(move || theme().muted_foreground)
                        })),
                )
                .into_element();
        }
        return view()
            .size_full()
            .justify_center()
            .when(look.end, |v| v.items_end())
            .child(pill(&key, id, cell.text))
            .into_element();
    }
    let broker = first.and_then(|block| broker_of(block, &look.title, &cell));
    let figure = text(cell.text)
        .number_of_lines(1)
        .when(look.small, |t| t.text_xs())
        .when(!look.small, |t| t.text_sm())
        .when(look.numbers, |t| t.font_family(numbers).tabular_nums())
        .when(look.end, |t| t.text_right())
        .text_color(move || ink(tone));
    let note = cell.note.map(|note| {
        text(note)
            .number_of_lines(1)
            .text_xs()
            .text_color(move || theme().muted_foreground)
    });
    if let Some(broker) = broker {
        return view()
            .size_full()
            .flex_row()
            .items_center()
            .gap_2()
            .child(parts::broker_badge(&broker))
            .child(view().flex_1().min_w_0().child(figure).children(note))
            .into_element();
    }
    view()
        .size_full()
        .justify_center()
        .when(look.end, |v| v.items_end())
        .child(figure)
        .children(note)
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_page_round_trips_through_json_by_its_parts() {
        let page = Page {
            blocks: vec![
                Block::new(
                    "h",
                    Part::Heading {
                        text: "Scan alerts".into(),
                        aside: Some("2".into()),
                    },
                ),
                Block::new(
                    "k",
                    Part::Field {
                        field: Field {
                            hint: "API key".into(),
                            masked: true,
                            reset: 3,
                            ..Field::default()
                        },
                    },
                ),
                Block::new("r", Part::Rule),
            ],
            dense: true,
            place: String::new(),
            guide: None,
            menu: Vec::new(),
        };
        let value = serde_json::to_value(&page).unwrap();
        assert_eq!(value["blocks"][0]["part"], "heading");
        assert_eq!(value["blocks"][1]["id"], "k");
        assert_eq!(value["blocks"][1]["field"]["value"], json!(null));
        assert_eq!(serde_json::from_value::<Page>(value).unwrap(), page);
    }

    #[test]
    fn a_table_is_as_tall_as_its_rows() {
        let mut t = Table {
            columns: vec![super::super::board::Column::default()],
            rows: vec![vec![super::super::board::Cell::plain("a")]; 3],
        };
        let three = height(&t);
        t.rows.push(vec![super::super::board::Cell::plain("b")]);
        assert!((height(&t) - three - ROW_H).abs() < f32::EPSILON);
    }

    #[test]
    fn a_row_has_a_broker_only_when_its_table_says_so() {
        let mut account = Cell::plain("Family account");
        account.note = Some("Dhan · ••••4821".into());
        assert_eq!(
            broker_of(ACCOUNT_ROWS, "", &account).as_deref(),
            Some("Dhan")
        );

        let heading = flinttrade_view::words::system::BROKER;
        let listed = Cell::plain("Kotak Neo · primary");
        assert_eq!(
            broker_of("catalogue-rows", heading, &listed).as_deref(),
            Some("Kotak Neo")
        );

        // Any other table's first cell is just its text.
        assert_eq!(broker_of("journal-rows", "Symbol", &listed), None);
        // And a row that names nobody gets no badge.
        assert_eq!(broker_of("limits-rows", heading, &Cell::plain("")), None);
        assert_eq!(broker_of(ACCOUNT_ROWS, "", &Cell::plain("Spare")), None);
    }

    #[test]
    fn presses_name_themselves_in_words() {
        assert_eq!(
            serde_json::to_value(Action::Press { id: "more".into() }).unwrap(),
            json!({ "action": "press", "id": "more" })
        );
        assert_eq!(
            serde_json::to_value(Action::Check {
                id: "system".into(),
                on: true
            })
            .unwrap(),
            json!({ "action": "check", "id": "system", "on": true })
        );
    }
}
