//! The top bar, the menus and the layout picker, drawn by NSH itself.
//!
//! In the GPUI desk these are the host's own views, put into the shell through
//! its native slots. A phone, a browser or a terminal has no such views, so
//! the shell draws these instead when [`ShellState::drawn_here`] is set. They
//! say only what the host sends in [`Chrome`]: names, words and lists, never a
//! rule. Every choice goes back to the host as a [`Picked`] under
//! [`CHOICE_POST`], and the host decides what it does, as it does for its own
//! menus.
//!
//! [`ShellState::drawn_here`]: crate::shell::ShellState::drawn_here

use std::collections::BTreeMap;

use nsh_base::{PopoverEvent, button, popover, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use crate::icons::{Glyph, icon};
use crate::look::{LOOK_TOKENS, size};
use crate::parts;
use crate::tracking::{Tone, ink};

/// A menu row, a layout template or a widget menu row was chosen: a
/// [`Picked`].
pub const CHOICE_POST: &str = "flinttrade.shell.choice";

/// The menu name a [`Picked`] has when a layout template was chosen.
pub const TEMPLATE_MENU: &str = "template";

/// The menu name a [`Picked`] has when it came from a widget's own menu.
pub const PANEL_MENU_NAME: &str = "panel";

/// The look of a menu's sheet: 8 points of padding and corner, a hairline and
/// the look's own ground.
pub(crate) const MENU_CLASS: &str =
    "min-w-40 max-w-80 flex-col p-2 rounded-lg border border-look-menu-line bg-look-menu shadow-lg";

/// Everything the shell's own bars and menus say.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chrome {
    /// The app's name, at the start of the top bar.
    pub app: String,
    /// The words of the mode chip (Practice, Live); no chip when empty.
    pub mode: String,
    /// How the mode chip is coloured.
    pub mode_tone: Tone,
    /// The time, at the end of the top bar; nothing when empty.
    pub clock: String,
    /// The brokers of this desk, one or many.
    pub brokers: Brokers,
    /// The menus at the end of the top bar.
    pub menus: Vec<Menu>,
    /// The menus at the end of the layout bar.
    pub layout_menus: Vec<Menu>,
    /// What a widget's own menu offers.
    pub panel_rows: Vec<Row>,
    /// What a screen reader calls a widget's own menu.
    pub panel_label: String,
    /// The title of each widget, by its key.
    pub titles: BTreeMap<String, String>,
    /// What stands in a widget that has nothing to show yet.
    pub quiet: String,
    /// The layout picker.
    pub pick: Pick,
}

/// A menu: a button and the rows under it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Menu {
    /// What the host knows it by.
    pub id: String,
    /// The words on its button.
    pub label: String,
    /// A quiet line above its rows.
    pub heading: Option<String>,
    /// Its rows, in order.
    pub rows: Vec<Row>,
}

/// One row of a [`Menu`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    /// What the host knows it by.
    pub id: String,
    /// Its words.
    pub label: String,
    /// A second, quieter line.
    pub detail: Option<String>,
    /// It is the one in force: it carries a tick.
    pub chosen: bool,
    /// It can't be chosen now.
    pub off: bool,
    /// A hairline stands above it.
    pub line: bool,
}

/// The brokers of this desk, as the top bar shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brokers {
    /// What the list is called; no brokers part at all when empty.
    pub label: String,
    /// What it says when no broker is set up.
    pub none: String,
    /// One row a broker account, in the host's order.
    pub rows: Vec<Broker>,
}

/// One broker account.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Broker {
    /// The broker's name.
    pub name: String,
    /// The account, as the host shows it (masked).
    pub account: String,
    /// What state its connection is in.
    pub state: String,
    /// How good that state is.
    pub tone: Tone,
}

/// The layout picker: what an empty desk shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pick {
    /// Its heading.
    pub heading: String,
    /// A line under the heading.
    pub note: String,
    /// The templates it offers.
    pub cards: Vec<Card>,
}

/// One layout template.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Card {
    /// What the host knows it by.
    pub id: String,
    /// Its name.
    pub name: String,
    /// What it is for.
    pub detail: String,
    /// Where its panes stand, for the small drawing of it.
    pub tree: Thumb,
}

/// A template's panes for the small drawing: a leaf is a pane, and the first
/// split runs across, the next one down, and so on in turn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Thumb {
    /// Its share of the row or column it stands in.
    pub weight: f32,
    /// The parts it is split into; none for a pane.
    pub parts: Vec<Thumb>,
}

impl Thumb {
    /// A pane with this share.
    #[must_use]
    pub fn pane(weight: f32) -> Self {
        Self {
            weight,
            parts: Vec::new(),
        }
    }

    /// A split with this share.
    #[must_use]
    pub fn split(weight: f32, parts: Vec<Self>) -> Self {
        Self { weight, parts }
    }

    /// How many panes it has.
    #[must_use]
    pub fn panes(&self) -> usize {
        if self.parts.is_empty() {
            1
        } else {
            self.parts.iter().map(Self::panes).sum()
        }
    }

    /// Its share, or an equal one when the host gave none that makes sense.
    fn share(&self) -> f32 {
        if self.weight.is_finite() && self.weight > 0.0 {
            self.weight
        } else {
            1.0
        }
    }
}

/// What the person chose.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picked {
    /// The menu it was in: a [`Menu::id`], [`TEMPLATE_MENU`] or
    /// [`PANEL_MENU_NAME`].
    pub menu: String,
    /// The [`Row::id`] or [`Card::id`].
    pub row: String,
    /// The widget whose menu it was, by its key.
    pub panel: Option<String>,
}

/// Tells the host what was chosen.
fn post(picked: &Picked) {
    if let Ok(data) = serde_json::to_value(picked) {
        crate::link::tell(CHOICE_POST, data);
    }
}

/// One of the look's colours, or nothing at all where the host gave no theme.
pub(crate) fn token(name: &'static str) -> AdaptiveColor {
    theme().color(name).unwrap_or(AdaptiveColor::TRANSPARENT)
}

/// The top bar: the app and its mode at the start; the time, the brokers and
/// the menus at the end. On a phone the time steps aside.
pub fn top_bar(said: Memo<Chrome>) -> impl IntoElement {
    let narrow = signal(false);
    let start = dynamic(move || {
        said.with(|c| {
            let mut parts_of = Vec::new();
            if !c.app.is_empty() {
                parts_of.push(
                    text(c.app.clone())
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground)
                        .into_element(),
                );
            }
            if !c.mode.is_empty() {
                parts_of.push(parts::chip(c.mode.clone(), c.mode_tone));
            }
            parts_of
        })
    });
    let clock = dynamic(move || {
        let time = said.with(|c| c.clock.clone());
        (!narrow.get() && !time.is_empty()).then(|| {
            text(time)
                .text_xs()
                .tabular_nums()
                .text_color(move || theme().muted_foreground)
                .into_element()
        })
    });
    // The clock comes each second: a button built again under a press would
    // never hear it, and an open menu would close.
    let all = computed(move || said.with(|c| c.brokers.clone()));
    let brokers = dynamic(move || {
        let all = all.get();
        (!all.label.is_empty()).then(|| brokers_button(all, narrow.get()))
    });
    let menus = computed(move || said.with(|c| c.menus.clone()));
    let menus = dynamic(move || {
        menus
            .get()
            .into_iter()
            .map(|menu| {
                let face = pill_face(menu.label.clone(), format!("menu-button-{}", menu.id));
                drop_down(menu, None, face)
            })
            .collect::<Vec<_>>()
    });
    view()
        .test_id("top-bar")
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(size::TOP_BAR))
        .px_3()
        .gap_2()
        .on_layout(move |frame: &Bounds<Points>| {
            let now = frame.size.width < px(size::PHONE);
            if narrow.get_untracked() != now {
                narrow.set(now);
            }
        })
        .child(start)
        .child(view().flex_1())
        .child(clock)
        .child(brokers)
        .child(menus)
}

/// The layout bar's own menus.
pub fn layout_menus(said: Memo<Chrome>) -> impl IntoElement {
    let menus = computed(move || said.with(|c| c.layout_menus.clone()));
    let menus = dynamic(move || {
        menus
            .get()
            .into_iter()
            .map(|menu| {
                let face = quiet_face(menu.label.clone(), format!("menu-button-{}", menu.id));
                drop_down(menu, None, face)
            })
            .collect::<Vec<_>>()
    });
    view()
        .test_id("layout-menus")
        .flex_none()
        .flex_row()
        .items_center()
        .gap_1()
        .child(menus)
}

/// The title of the widget `key`, on its tab.
pub fn tab_title(said: Memo<Chrome>, key: String, active: bool) -> AnyElement {
    text(move || {
        SharedString::from(
            said.with(|c| c.titles.get(&key).cloned().unwrap_or_else(|| key.clone())),
        )
    })
    .text_xs()
    .font_weight(FontWeight::MEDIUM)
    .text_color(move || {
        if active {
            theme().foreground
        } else {
            theme().muted_foreground
        }
    })
    .into_element()
}

/// The menu of the widget `key`: the three dots at the end of its tab strip.
pub fn panel_menu(said: Memo<Chrome>, key: String) -> AnyElement {
    let name = format!("menu-{key}");
    let offered = computed(move || said.with(|c| (c.panel_rows.clone(), c.panel_label.clone())));
    dynamic(move || {
        let (rows, label) = offered.get();
        let key = key.clone();
        (!rows.is_empty()).then(|| {
            let menu = Menu {
                id: PANEL_MENU_NAME.to_owned(),
                label: label.clone(),
                heading: None,
                rows,
            };
            let spoken = SharedString::from(label);
            let face = view()
                .test_id(&name)
                .focusable(true)
                .role(AccessibilityRole::Button)
                .label(spoken)
                .flex_row()
                .items_center()
                .justify_center()
                .h(px(24.0))
                .min_w(px(28.0))
                .rounded_sm()
                .hover(|s| s.bg(move || token(LOOK_TOKENS.add_hover)))
                .child(icon(Glyph::More, 16.0))
                .into_element();
            drop_down(menu, Some(key), face)
        })
    })
}

/// What stands in a widget that has nothing to show: the host's own words,
/// in the middle and quiet.
pub fn nothing(said: Memo<Chrome>) -> AnyElement {
    view()
        .size_full()
        .flex_col()
        .items_center()
        .justify_center()
        .p_4()
        .child(
            text(move || SharedString::from(said.with(|c| c.quiet.clone())))
                .text_xs()
                .text_center()
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

/// The layout picker: a heading and a card a template, each with a small
/// drawing of its panes.
pub fn picker(said: Memo<Chrome>, thumb: Memo<String>) -> impl IntoElement {
    let words = dynamic(move || {
        let (heading, note) = said.with(|c| (c.pick.heading.clone(), c.pick.note.clone()));
        let mut lines = Vec::new();
        if !heading.is_empty() {
            lines.push(
                text(heading)
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_center()
                    .text_color(move || theme().foreground)
                    .into_element(),
            );
        }
        if !note.is_empty() {
            lines.push(
                text(note)
                    .text_xs()
                    .text_center()
                    .text_color(move || theme().muted_foreground)
                    .into_element(),
            );
        }
        lines
    });
    let cards = computed(move || said.with(|c| c.pick.cards.clone()));
    let cards = dynamic(move || {
        cards
            .get()
            .into_iter()
            .map(|card| template_card(card, thumb))
            .collect::<Vec<_>>()
    });
    scroll().test_id("picker").size_full().child(
        view()
            .w_full()
            .flex_col()
            .items_center()
            .gap_4()
            .p_6()
            .child(view().flex_col().items_center().gap_1().child(words))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .justify_center()
                    .gap_4()
                    .child(cards),
            ),
    )
}

/// One template: its drawing, its name and what it is for.
fn template_card(card: Card, thumb: Memo<String>) -> AnyElement {
    let Card {
        id,
        name,
        detail,
        tree,
    } = card;
    let spoken = SharedString::from(format!("{name}. {detail}"));
    let picked = Picked {
        menu: TEMPLATE_MENU.to_owned(),
        row: id.clone(),
        panel: None,
    };
    button()
        .test_id(&format!("template-{id}"))
        .accessibility_label(Some(spoken))
        .w(px(size::CARD_WIDTH))
        .flex_col()
        .gap_2()
        .rounded_lg()
        .on_press(move || post(&picked))
        .child(
            view()
                .w_full()
                .h(px(size::CARD_THUMB))
                .p_2()
                .rounded_lg()
                .border_1()
                .border_color(move || token(LOOK_TOKENS.card_line))
                .app_class(move || {
                    let ground = thumb.get();
                    (!ground.is_empty()).then(|| SharedString::from(ground))
                })
                .child(thumb_part(&tree, true)),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap_0p5()
                .child(
                    text(name)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(detail)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .into_element()
}

/// A part of a template's drawing; `across` says which way it is split.
fn thumb_part(part: &Thumb, across: bool) -> AnyElement {
    let frame = view()
        .flex_1()
        .flex_grow(part.share())
        .min_w(px(0.0))
        .min_h(px(0.0))
        .size_full();
    if part.parts.is_empty() {
        return frame
            .rounded_sm()
            .border_1()
            .border_color(move || token(LOOK_TOKENS.card_line))
            .bg(move || token(LOOK_TOKENS.pill))
            .into_element();
    }
    let inner = part
        .parts
        .iter()
        .map(|inside| thumb_part(inside, !across))
        .collect::<Vec<_>>();
    let frame = if across {
        frame.flex_row()
    } else {
        frame.flex_col()
    };
    frame.gap_1().children(inner).into_element()
}

/// The face of a button in the top bar: a round pill.
fn pill_face(label: String, id: String) -> AnyElement {
    view()
        .test_id(&id)
        .focusable(true)
        .role(AccessibilityRole::Button)
        .label(SharedString::from(label.clone()))
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(28.0))
        .px_3()
        .rounded_full()
        .bg(move || token(LOOK_TOKENS.pill))
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
        .into_element()
}

/// The face of a button in the layout bar: words alone until the pointer is
/// over it.
fn quiet_face(label: String, id: String) -> AnyElement {
    view()
        .test_id(&id)
        .focusable(true)
        .role(AccessibilityRole::Button)
        .label(SharedString::from(label.clone()))
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(24.0))
        .px_2()
        .rounded_sm()
        .hover(|s| s.bg(move || token(LOOK_TOKENS.add_hover)))
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

/// A menu under its button. Choosing a row closes it and tells the host.
fn drop_down(menu: Menu, panel: Option<String>, face: AnyElement) -> AnyElement {
    let open = signal(false);
    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |event: &PopoverEvent| {
            if let PopoverEvent::OpenChange(next, _) = event {
                open.set(*next);
            }
        })
        .placement(Placement::Bottom)
        .align(Align::End)
        .offset(px(4.0))
        .margin(px(8.0))
        .popup_class(MENU_CLASS)
        .trigger(face)
        .child(menu_rows(menu, panel, open))
        .into_element()
}

/// The rows of `menu`, under its heading.
fn menu_rows(menu: Menu, panel: Option<String>, open: Signal<bool>) -> AnyElement {
    let Menu {
        id, heading, rows, ..
    } = menu;
    let rows = rows
        .into_iter()
        .map(|row| menu_row(&id, panel.clone(), row, open))
        .collect::<Vec<_>>();
    view()
        .test_id(&format!("menu-rows-{id}"))
        .flex_col()
        .children(heading.map(menu_heading))
        .children(rows)
        .into_element()
}

/// The quiet line above a menu's rows.
fn menu_heading(words: String) -> AnyElement {
    view()
        .px_3()
        .pb_1()
        .child(
            text(words)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

/// One row: 32 points high, with a tick when it is the one in force.
fn menu_row(menu: &str, panel: Option<String>, row: Row, open: Signal<bool>) -> AnyElement {
    let Row {
        id,
        label,
        detail,
        chosen,
        off,
        line,
    } = row;
    let picked = Picked {
        menu: menu.to_owned(),
        row: id.clone(),
        panel,
    };
    let words = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if off {
                        theme().muted_foreground
                    } else {
                        theme().foreground
                    }
                }),
        )
        .children(detail.map(|words| {
            text(words)
                .text_xs()
                .text_color(move || theme().muted_foreground)
                .into_element()
        }));
    view()
        .flex_col()
        .children(line.then(|| {
            view()
                .mx_2()
                .my_1()
                .h(px(1.0))
                .bg(move || token(LOOK_TOKENS.menu_line))
                .into_element()
        }))
        .child(
            button()
                .test_id(&format!("row-{id}"))
                .disabled(off)
                .selected(chosen)
                .flex_row()
                .items_center()
                .min_h(px(size::MENU_ROW))
                .px_3()
                .py_1()
                .gap_2()
                .rounded_lg()
                .hover(|s| s.bg(move || token(LOOK_TOKENS.menu_hover)))
                .active(|s| s.bg(move || token(LOOK_TOKENS.menu_hover)))
                .on_press(move || {
                    open.set(false);
                    post(&picked);
                })
                .child(words)
                .children(chosen.then(|| {
                    text("✓")
                        .text_xs()
                        .text_color(move || theme().foreground)
                        .into_element()
                })),
        )
        .into_element()
}

/// The brokers in the top bar: a pill with a badge a broker, and under it a
/// row an account. A desk with one broker shows its name; one with several
/// shows how many.
fn brokers_button(all: Brokers, narrow: bool) -> AnyElement {
    let Brokers { label, none, rows } = all;
    let mut names: Vec<String> = Vec::new();
    for row in &rows {
        if !names.contains(&row.name) {
            names.push(row.name.clone());
        }
    }
    let words = match names.as_slice() {
        [] => none.clone(),
        [only] => only.clone(),
        many => format!("{} {label}", many.len()),
    };
    // The worst state of all of them, so one broken broker can't hide.
    let worst = rows
        .iter()
        .map(|row| row.tone)
        .max_by_key(|tone| concern(*tone));
    let spoken = SharedString::from(words.clone());
    let badges = names
        .iter()
        .take(3)
        .map(|name| parts::broker_badge(name))
        .collect::<Vec<_>>();
    let face = view()
        .test_id("brokers")
        .focusable(true)
        .role(AccessibilityRole::Button)
        .label(spoken)
        .flex_none()
        .flex_row()
        .items_center()
        .gap_1p5()
        .h(px(28.0))
        .px_2()
        .rounded_full()
        .bg(move || token(LOOK_TOKENS.pill))
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .children(badges)
        .children((!narrow || names.is_empty()).then(|| {
            text(words)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground)
                .into_element()
        }))
        .children(worst.map(parts::dot))
        .into_element();
    let list = if rows.is_empty() {
        vec![menu_heading(none)]
    } else {
        let mut list = vec![menu_heading(label)];
        list.extend(rows.into_iter().map(broker_row));
        list
    };
    popover()
        .placement(Placement::Bottom)
        .align(Align::End)
        .offset(px(4.0))
        .margin(px(8.0))
        .popup_class(MENU_CLASS)
        .trigger(face)
        .child(view().test_id("broker-rows").flex_col().children(list))
        .into_element()
}

/// How much a state asks for attention, most last.
fn concern(tone: Tone) -> u8 {
    match tone {
        Tone::Bad | Tone::Down => 3,
        Tone::Warn => 2,
        Tone::Plain | Tone::Muted => 1,
        Tone::Good | Tone::Up => 0,
    }
}

/// One broker account in the list: its badge, its name and account, and its
/// state in words beside the coloured dot.
fn broker_row(row: Broker) -> AnyElement {
    let Broker {
        name,
        account,
        state,
        tone,
    } = row;
    view()
        .flex_row()
        .items_center()
        .min_h(px(size::MENU_ROW))
        .px_3()
        .py_1()
        .gap_2()
        .child(parts::broker_badge(&name))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .child(
                    text(name)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground),
                )
                .children((!account.is_empty()).then(|| {
                    text(account)
                        .text_xs()
                        .text_color(move || theme().muted_foreground)
                        .into_element()
                })),
        )
        .children((!state.is_empty()).then(|| {
            text(state)
                .text_xs()
                .text_color(move || ink(tone))
                .into_element()
        }))
        .child(parts::dot(tone))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawing_counts_its_panes_and_mends_a_missing_share() {
        let tree = Thumb::split(
            100.0,
            vec![
                Thumb::pane(48.6),
                Thumb::split(51.4, vec![Thumb::pane(52.2), Thumb::pane(47.8)]),
            ],
        );
        assert_eq!(tree.panes(), 3);
        assert!((Thumb::default().share() - 1.0).abs() < f32::EPSILON);
        assert!((Thumb::pane(f32::NAN).share() - 1.0).abs() < f32::EPSILON);
        assert!((Thumb::pane(25.0).share() - 25.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_broken_broker_is_what_the_dot_shows() {
        let worst = [Tone::Good, Tone::Bad, Tone::Warn]
            .into_iter()
            .max_by_key(|tone| concern(*tone));
        assert_eq!(worst, Some(Tone::Bad));
    }

    #[test]
    fn an_older_host_may_leave_words_out() {
        let read: Result<Chrome, _> = serde_json::from_str(r#"{"app":"FlintTrade"}"#);
        assert!(read.is_ok());
        let read = read.unwrap_or_default();
        assert_eq!(read.app, "FlintTrade");
        assert!(read.menus.is_empty());
        assert_eq!(read.brokers, Brokers::default());
    }
}
