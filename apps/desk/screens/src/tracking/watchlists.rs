//! The watchlists widget: the desk's watchlists as tabs with their menu,
//! the open list's Add symbol menu (or its scan's conditions) and its
//! rows, each with its last price, change and change %.
//!
//! The rows are NSH's `DataTable`, its cells drawn here. A price tick only
//! changes the rows' fields: the table stays the same table, so it keeps
//! where it was scrolled to, and only the cells of a row whose fields
//! changed are drawn again (the table compares each row's fields). Nothing
//! selects in the table: the row on the widget's link colour is the
//! host's, shown by a class, and a press asks the host to show that symbol
//! on the colour. The host words and formats every figure; a symbol
//! without a price shows the host's dash. Nothing here places an order.

use nsh_base::{
    DataTableAlign, DataTableCell, DataTableClasses, DataTableColumn, DataTablePress,
    DataTableRows, button, data_table, input, menu, menu_item, menu_separator, theme,
};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::{Action, Art, Tone, empty_state, empty_with, ink, numbers, post, underline_tab};
use crate::chrome::token;
use crate::icons::{Glyph, icon_in};
use crate::look::LOOK_TOKENS;

/// What the widget draws.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shows", rename_all = "snake_case")]
pub enum Watchlists {
    /// No prices at all: a heading and where prices come from, in place of
    /// the whole widget.
    NoData {
        /// The heading.
        heading: String,
        /// Where prices come from.
        detail: String,
    },
    /// The watchlists (boxed: the larger).
    Lists(Box<Lists>),
}

impl Default for Watchlists {
    fn default() -> Self {
        Self::Lists(Box::default())
    }
}

/// The watchlists, the open one's bar and its rows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lists {
    /// A tab per watchlist, in order.
    pub tabs: Vec<String>,
    /// The open tab's index.
    pub open: Option<usize>,
    /// The watchlist menu, after the tabs.
    pub menu: ListMenu,
    /// The open list's name, while it is being renamed: its tab is a field.
    pub renaming: Option<String>,
    /// The Add symbol menu, on a fixed list.
    pub add: Option<AddMenu>,
    /// The field that finds a share to add, on a fixed list with room.
    #[serde(default)]
    pub find: Option<Find>,
    /// The scan's conditions, on a scan view.
    pub scan: Option<String>,
    /// The rows, or what shows in their place.
    pub body: WatchBody,
}

/// One item of a menu.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// What a press names to the host.
    pub key: String,
    /// What the menu shows.
    pub label: String,
    /// It can be chosen.
    pub enabled: bool,
}

/// The watchlist menu.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ListMenu {
    /// What the menu's button is called.
    pub label: String,
    /// Add a watchlist.
    pub add_list: Item,
    /// The heading over the saved scans.
    pub scans_heading: String,
    /// A scan view per usable saved scan (the key is the scan's).
    pub scans: Vec<Item>,
    /// Rename the open list.
    pub rename: Item,
    /// Remove the open list.
    pub remove: Item,
}

/// The Add symbol button and its menu.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AddMenu {
    /// The button's words.
    pub label: String,
    /// What it says when it cannot be pressed (the list is full); empty
    /// when it can.
    pub full: String,
    /// The choices under their headings (the key is the symbol's).
    pub groups: Vec<Group>,
}

/// The field that finds a share, and what it found.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Find {
    /// What the empty field says, and what it is called.
    pub hint: String,
    /// What is said in place of the shares: looking, none, or why it could
    /// not look. Empty otherwise.
    pub note: String,
    /// The shares found, best first (the key is the symbol's).
    pub found: Vec<Item>,
}

/// A heading of a menu and its items.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Group {
    /// The heading.
    pub heading: String,
    /// The items under it.
    pub items: Vec<Item>,
}

/// The rows, or what shows in their place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "body", rename_all = "snake_case")]
pub enum WatchBody {
    /// The rows.
    Table(WatchTable),
    /// No rows: a heading and how to fill the list.
    Empty {
        /// The heading.
        heading: String,
        /// How to fill it.
        detail: String,
    },
}

impl Default for WatchBody {
    fn default() -> Self {
        Self::Table(WatchTable::default())
    }
}

/// The open list's rows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WatchTable {
    /// The columns' headings: name, last price, change, change %.
    pub columns: Vec<String>,
    /// The rows, in the list's order.
    pub rows: Vec<WatchRow>,
    /// The rows can be moved and removed (a fixed list, not a scan view).
    pub editable: bool,
    /// The key of the row on the widget's link colour.
    pub chosen: Option<String>,
    /// The row buttons' names: move up, move down, remove.
    pub buttons: [String; 3],
}

/// One symbol's row, worded and formatted by the host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchRow {
    /// What a press names to the host.
    pub key: String,
    /// The short name.
    pub symbol: String,
    /// The longer name, under it.
    pub name: String,
    /// The last price, or a dash.
    pub last: String,
    /// The change, or a dash.
    pub change: String,
    /// The change %, or a dash.
    pub change_pct: String,
    /// The change's colour.
    #[serde(default)]
    pub tone: Tone,
    /// It has a price at all (else its last price is quiet).
    #[serde(default)]
    pub priced: bool,
}

/// The fields of a row the table compares, in the table's columns: the
/// four shown, then what the cells drawn here read past their text.
const FIELDS: [&str; 9] = [
    "c0", "c1", "c2", "c3", "name", "tone", "priced", "key", "place",
];

/// The edit column's index, after the four figures.
const EDIT: u32 = 2;

/// Which body is shown, without its figures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    NoData,
    Table,
    Empty,
}

/// The screen `lists` holds, for the widget `key`.
pub(super) fn draw(key: String, watch: Memo<Watchlists>) -> AnyElement {
    let shape = computed(move || {
        watch.with(|w| match w {
            Watchlists::NoData { .. } => Shape::NoData,
            Watchlists::Lists(l) => match l.body {
                WatchBody::Table(_) => Shape::Table,
                WatchBody::Empty { .. } => Shape::Empty,
            },
        })
    });
    let lists = computed(move || match watch.with(Clone::clone) {
        Watchlists::Lists(l) => *l,
        Watchlists::NoData { .. } => Lists::default(),
    });
    let has_lists = computed(move || shape.get() != Shape::NoData);
    dynamic(move || {
        let key = key.clone();
        if !has_lists.get() {
            let words = move || match watch.with(Clone::clone) {
                Watchlists::NoData { heading, detail } => (heading, detail),
                Watchlists::Lists(_) => (String::new(), String::new()),
            };
            return empty_state(move || words().0, move || words().1)
                .test_id("watch-no-data")
                .into_element();
        }
        let tabs = computed(move || {
            lists.with(|l| (l.tabs.clone(), l.open, l.renaming.clone(), l.menu.clone()))
        });
        let bar = computed(move || lists.with(|l| (l.add.clone(), l.scan.clone())));
        let table = computed(move || {
            lists.with(|l| match &l.body {
                WatchBody::Table(t) => t.clone(),
                WatchBody::Empty { .. } => WatchTable::default(),
            })
        });
        let find = computed(move || lists.with(|l| l.find.clone()));
        let (k1, k2, k3) = (key.clone(), key.clone(), key);
        let body = dynamic(move || match shape.get() {
            Shape::Table => rows(k3.clone(), table),
            _ => {
                let words = move || match lists.with(|l| l.body.clone()) {
                    WatchBody::Empty { heading, detail } => (heading, detail),
                    WatchBody::Table(_) => (String::new(), String::new()),
                };
                empty_with(Art::Watch, move || words().0, move || words().1).into_element()
            }
        });
        view()
            .size_full()
            .flex_col()
            .child(dynamic(move || {
                let (names, open, renaming, menu) = tabs.get();
                tab_bar(k1.clone(), names, open, renaming, menu)
            }))
            .child(symbol_bar(k2, bar, find))
            .child(view().flex_1().min_h_0().child(body))
            .into_element()
    })
}

/// The tabs, the open one a field while it is renamed, and the menu.
fn tab_bar(
    key: String,
    names: Vec<String>,
    open: Option<usize>,
    renaming: Option<String>,
    menu: ListMenu,
) -> AnyElement {
    let tabs = names.into_iter().enumerate().map(|(index, name)| {
        let key = key.clone();
        if Some(index) == open
            && let Some(current) = renaming.clone()
        {
            return rename_field(key, current);
        }
        underline_tab(name, Some(index) == open, move || {
            post(&key, Action::OpenList { index });
        })
    });
    view()
        .test_id("watch-tabs")
        .flex_none()
        .flex_row()
        .items_center()
        .gap_1()
        .px_2()
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            scroll()
                .horizontal()
                .flex_1()
                .min_w_0()
                .child(view().flex_row().items_center().gap_1().children(tabs)),
        )
        .child(list_menu(key, menu))
        .into_element()
}

/// The open tab while it is renamed: Return or leaving it keeps the name.
fn rename_field(key: String, current: String) -> AnyElement {
    let typed = signal(current.clone());
    let (k1, k2) = (key.clone(), key);
    input()
        .test_id("watch-rename")
        .default_value(current)
        .auto_focus(true)
        .select_text_on_focus(true)
        .w(px(160.0))
        .h(px(24.0))
        .px_2()
        .rounded_md()
        .border_1()
        .border_color(move || theme().input)
        .text_xs()
        .text_color(move || theme().foreground)
        .on_change(move |text: &str| typed.set(text.to_owned()))
        .on_submit(move |text: &str| {
            post(
                &k1,
                Action::Rename {
                    name: text.to_owned(),
                },
            );
        })
        .on_blur(move || {
            post(
                &k2,
                Action::Rename {
                    name: typed.get_untracked(),
                },
            );
        })
        .into_element()
}

/// A menu's look: its popup and its items.
const POPUP: &str = "bg-popover border border-border rounded-md p-1 min-w-44 shadow-md";

/// One item of a menu that posts `action` when chosen.
fn item(key: &str, it: Item, action: Action) -> AnyElement {
    let key = key.to_owned();
    menu_item()
        .disabled(!it.enabled)
        .accessibility_label(it.label.clone())
        .rounded_sm()
        .px_2()
        .py_1()
        .hover(|s| s.bg(move || theme().accent))
        .on_select(move || post(&key, action.clone()))
        .child(text(it.label).text_xs().text_color(move || {
            if it.enabled {
                theme().foreground
            } else {
                theme().muted_foreground
            }
        }))
        .into_element()
}

/// A quiet heading inside a menu.
fn heading(words: String) -> AnyElement {
    text(words)
        .px_2()
        .pt_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(move || theme().muted_foreground)
        .into_element()
}

/// A small button that opens a menu.
fn trigger(test_id: &str, label: String) -> AnyElement {
    view()
        .test_id(test_id)
        .label(label.clone())
        .flex_row()
        .items_center()
        .rounded_md()
        .px_2()
        .py_0p5()
        .child(
            text(label)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

/// The round button that opens the symbols to add.
fn add_trigger(label: String) -> AnyElement {
    view()
        .test_id("watch-add")
        .label(SharedString::from(label))
        .size(px(36.0))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(move || token(LOOK_TOKENS.pill))
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .child(icon_in(Glyph::Sliders, 16.0, move || theme().foreground))
        .into_element()
}

/// The watchlist menu: add a list or a scan view, rename or remove the open
/// one.
fn list_menu(key: String, m: ListMenu) -> AnyElement {
    let mut children = vec![
        item(&key, m.add_list, Action::AddList),
        menu_separator().into_element(),
        heading(m.scans_heading),
    ];
    children.extend(m.scans.into_iter().map(|s| {
        let scan = s.key.clone();
        item(&key, s, Action::AddScanView { key: scan })
    }));
    children.push(menu_separator().into_element());
    children.push(item(&key, m.rename, Action::StartRename));
    children.push(item(&key, m.remove, Action::RemoveList));
    menu()
        .popup_class(POPUP)
        .trigger(trigger("watch-menu", format!("+ {}", m.label)))
        .children(children)
        .into_element()
}

/// The bar over the rows: Add symbol and the field that finds a share on a
/// fixed list, the scan's conditions on a scan view. The field is drawn
/// apart from the menu, whose strikes move with the market, so a tick never
/// takes what was typed.
fn symbol_bar(
    key: String,
    bar: Memo<(Option<AddMenu>, Option<String>)>,
    find: Memo<Option<Find>>,
) -> AnyElement {
    let finds = computed(move || find.with(Option::is_some));
    let typed = signal(String::new());
    let (k1, k2, k3) = (key.clone(), key.clone(), key);
    view()
        .flex_none()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .pt_3()
                .pb_2()
                .child(dynamic(move || {
                    if finds.get() {
                        find_field(k2.clone(), find, typed)
                    } else {
                        view().into_element()
                    }
                }))
                .child(dynamic(move || {
                    let (add, scan) = bar.get();
                    add_or_scan(k1.clone(), add, scan)
                })),
        )
        .child(dynamic(move || {
            find.get().map_or_else(
                || view().into_element(),
                |f| found_shares(k3.clone(), f, typed),
            )
        }))
        .into_element()
}

/// The field that finds a share.
fn find_field(key: String, find: Memo<Option<Find>>, typed: Signal<String>) -> AnyElement {
    let hint = move || find.with(|f| f.as_ref().map(|f| f.hint.clone()).unwrap_or_default());
    let field = input()
        .test_id("watch-find")
        .label(hint())
        .value(move || typed.get())
        .placeholder(hint)
        .auto_correct(false)
        .flex_1()
        .min_w_0()
        .h_full()
        .text_sm()
        .text_color(move || theme().foreground)
        .on_change(move |text: &str| {
            typed.set(text.to_owned());
            post(
                &key,
                Action::FindShare {
                    text: text.to_owned(),
                },
            );
        });
    view()
        .flex_1()
        .min_w_0()
        .h(px(36.0))
        .flex_row()
        .items_center()
        .gap_2()
        .px_3()
        .rounded_full()
        .bg(move || token(LOOK_TOKENS.pill))
        .child(icon_in(Glyph::Search, 16.0, move || {
            theme().muted_foreground
        }))
        .child(field)
        .into_element()
}

/// The shares found, each a button that adds it, or what is said in their
/// place.
fn found_shares(key: String, find: Find, typed: Signal<String>) -> AnyElement {
    if find.found.is_empty() && find.note.is_empty() {
        return view().into_element();
    }
    let rows = find.found.into_iter().enumerate().map(|(i, it)| {
        let key = key.clone();
        let (symbol, enabled) = (it.key, it.enabled);
        button()
            .test_id(&format!("watch-found-{i}"))
            .accessibility_label(it.label.clone())
            .disabled(!enabled)
            .items_start()
            .rounded_sm()
            .px_2()
            .py_1()
            .hover(|s| s.bg(move || theme().accent))
            .on_press(move || {
                post(
                    &key,
                    Action::AddSymbol {
                        key: symbol.clone(),
                    },
                );
                typed.set(String::new());
                post(
                    &key,
                    Action::FindShare {
                        text: String::new(),
                    },
                );
            })
            .child(
                text(it.label)
                    .text_xs()
                    .number_of_lines(1)
                    .text_color(move || {
                        if enabled {
                            theme().foreground
                        } else {
                            theme().muted_foreground
                        }
                    }),
            )
            .into_element()
    });
    scroll()
        .test_id("watch-found")
        .max_h(px(200.0))
        .px_2()
        .pb_1()
        .children(rows)
        .children((!find.note.is_empty()).then(|| {
            text(find.note)
                .px_2()
                .py_1()
                .text_xs()
                .text_color(move || theme().muted_foreground)
        }))
        .into_element()
}

/// Add symbol on a fixed list, or the scan's conditions on a scan view.
fn add_or_scan(key: String, add: Option<AddMenu>, scan: Option<String>) -> AnyElement {
    let add = add.map(|a| {
        if a.full.is_empty() {
            let mut children = Vec::new();
            for (i, group) in a.groups.into_iter().enumerate() {
                if i > 0 {
                    children.push(menu_separator().into_element());
                }
                children.push(heading(group.heading));
                children.extend(group.items.into_iter().map(|it| {
                    let symbol = it.key.clone();
                    item(&key, it, Action::AddSymbol { key: symbol })
                }));
            }
            menu()
                .popup_class(format!("{POPUP} max-h-[420px]"))
                .trigger(add_trigger(a.label))
                .children(children)
                .into_element()
        } else {
            // A full list: the button says why it cannot be pressed.
            view()
                .test_id("watch-add-full")
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    text(format!("+ {}", a.label))
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(a.full)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .into_element()
        }
    });
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .children(add)
        .children(scan.map(|words| {
            text(words)
                .test_id("watch-scan")
                .text_xs()
                .text_color(move || theme().muted_foreground)
        }))
        .into_element()
}

/// Where a row stands in the list, which its move buttons read.
fn place(row: usize, len: usize) -> &'static str {
    match (row == 0, row + 1 == len) {
        (true, true) => "only",
        (true, false) => "first",
        (false, true) => "last",
        (false, false) => "",
    }
}

/// The table's rows as the table compares them: a change to any field
/// draws that row's cells again, and no other row's.
fn table_rows(t: &WatchTable) -> DataTableRows {
    let len = t.rows.len();
    let tone = |r: &WatchRow| format!("{:?}", r.tone);
    let priced = |r: &WatchRow| if r.priced { "1" } else { "0" };
    DataTableRows::new(len)
        .texts(FIELDS[0], t.rows.iter().map(|r| r.symbol.as_str()))
        .texts(FIELDS[1], t.rows.iter().map(|r| r.last.as_str()))
        .texts(FIELDS[2], t.rows.iter().map(|r| r.change.as_str()))
        .texts(FIELDS[3], t.rows.iter().map(|r| r.change_pct.as_str()))
        .texts(FIELDS[4], t.rows.iter().map(|r| r.name.as_str()))
        .texts(FIELDS[5], t.rows.iter().map(tone))
        .texts(FIELDS[6], t.rows.iter().map(priced))
        .texts(FIELDS[7], t.rows.iter().map(|r| r.key.as_str()))
        .texts(FIELDS[8], (0..len).map(|i| place(i, len)))
}

/// The rows: NSH's `DataTable`, kept as the figures change.
fn rows(key: String, table: Memo<WatchTable>) -> AnyElement {
    let columns = computed(move || {
        table.with(|t| {
            let mut out: Vec<DataTableColumn> = t
                .columns
                .iter()
                .enumerate()
                .map(|(i, title)| {
                    let mut c = DataTableColumn::default();
                    c.key = FIELDS[i.min(3)].into();
                    c.title = Some(title.clone().into());
                    // Wide enough for a change of +1,300.00 (+1.00%).
                    let width = [96.0, 136.0][i.min(1)];
                    c.width = Some(px(width));
                    c.min_width = Some(px(width));
                    c.grow = (i == 0).then_some(1.0);
                    c.align = if i == 0 {
                        DataTableAlign::Start
                    } else {
                        DataTableAlign::End
                    };
                    c.selectable = Some(false);
                    c
                })
                .collect();
            if t.editable {
                let mut c = DataTableColumn::default();
                c.key = "edit".into();
                c.title = Some(SharedString::default());
                c.width = Some(px(84.0));
                c.min_width = Some(px(84.0));
                c.align = DataTableAlign::End;
                c.selectable = Some(false);
                out.push(c);
            }
            out
        })
    });
    let data = computed(move || table.with(table_rows));
    let chosen_classes = computed(move || {
        table.with(|t| {
            t.rows
                .iter()
                .map(|r| {
                    if t.chosen.as_deref() == Some(r.key.as_str()) {
                        SharedString::from("bg-accent")
                    } else {
                        SharedString::default()
                    }
                })
                .collect::<Vec<_>>()
        })
    });
    let mut classes = DataTableClasses::default();
    classes.header = Some("border-b border-border".into());
    classes.header_cell = Some("px-3 text-xs text-muted-foreground".into());
    classes.cell = Some("px-3".into());
    classes.row = Some("hover:bg-muted".into());
    let (press_key, cell_key) = (key.clone(), key);
    data_table()
        .test_id("watch-table")
        .flex_1()
        .min_h_0()
        .columns(move || columns.get())
        .data(move || data.get())
        .row_classes(move || chosen_classes.get())
        .row_height(px(46.0))
        .header_height(Some(px(26.0)))
        .row_selectable(false)
        .column_selectable(false)
        .resizable_columns(false)
        .movable_columns(false)
        .classes(classes)
        .on_row_press(move |p: &DataTablePress| {
            // The edit column's buttons say what they do themselves.
            if p.column == Some(EDIT) {
                return;
            }
            let row = p.row as usize;
            let found = table.with_untracked(|t| t.rows.get(row).map(|r| r.key.clone()));
            if let Some(symbol) = found {
                post(&press_key, Action::Follow { key: symbol });
            }
        })
        .render_cell(move |at: &DataTableCell| cell(&cell_key, table, at))
        .into_element()
}

/// One cell, read from the rows the host sent last. It is drawn again only
/// when its row's fields change, so it reads them untracked.
fn cell(key: &str, table: Memo<WatchTable>, at: &DataTableCell) -> AnyElement {
    let (row, column) = (at.row as usize, at.column);
    let (found, len, buttons) = table.with_untracked(|t| {
        (
            t.rows.get(row).cloned().unwrap_or_default(),
            t.rows.len(),
            t.buttons.clone(),
        )
    });
    match column {
        0 => view()
            .size_full()
            .justify_center()
            .child(
                text(found.symbol)
                    .text_sm()
                    .number_of_lines(1)
                    .text_color(move || theme().foreground),
            )
            .child(
                text(found.name)
                    .text_xs()
                    .number_of_lines(1)
                    .text_color(move || theme().muted_foreground),
            )
            .into_element(),
        1 => {
            let last = if found.priced {
                Tone::Plain
            } else {
                Tone::Muted
            };
            let (change, tone) = (
                format!("{} ({})", found.change, found.change_pct),
                found.tone,
            );
            view()
                .size_full()
                .justify_center()
                .items_end()
                .child(
                    text(found.last)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || ink(last)),
                )
                .children(found.priced.then(|| {
                    text(change)
                        .text_xs()
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || ink(tone))
                }))
                .into_element()
        }
        _ => edit_buttons(key, &found.key, row, len, buttons),
    }
}

/// A row's move up, move down and remove buttons.
fn edit_buttons(key: &str, symbol: &str, row: usize, len: usize, names: [String; 3]) -> AnyElement {
    let small =
        |test_id: String, glyph: &'static str, name: String, enabled: bool, action: Action| {
            let key = key.to_owned();
            button()
                .test_id(&test_id)
                .accessibility_label(name)
                .disabled(!enabled)
                .size(px(22.0))
                .items_center()
                .justify_center()
                .rounded_sm()
                .hover(|s| s.bg(move || theme().accent))
                .on_press(move || post(&key, action.clone()))
                .child(text(glyph).text_size(px(9.0)).text_color(move || {
                    if enabled {
                        theme().muted_foreground
                    } else {
                        token(LOOK_TOKENS.faint).opacity(0.5)
                    }
                }))
                .into_element()
        };
    let [up, down, remove] = names;
    let s = symbol.to_owned();
    view()
        .size_full()
        .flex_row()
        .items_center()
        .justify_end()
        .gap_0p5()
        .child(small(
            format!("watch-up-{row}"),
            "\u{25b2}",
            up,
            row > 0,
            Action::MoveSymbol {
                key: s.clone(),
                up: true,
            },
        ))
        .child(small(
            format!("watch-down-{row}"),
            "\u{25bc}",
            down,
            row + 1 < len,
            Action::MoveSymbol {
                key: s.clone(),
                up: false,
            },
        ))
        .child(small(
            format!("watch-remove-{row}"),
            "\u{2715}",
            remove,
            true,
            Action::RemoveSymbol { key: s },
        ))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(n: usize) -> WatchTable {
        WatchTable {
            columns: vec!["Name".into(), "LTP".into()],
            rows: (0..n)
                .map(|i| WatchRow {
                    key: format!("k{i}"),
                    symbol: format!("S{i}"),
                    last: "100.00".into(),
                    ..WatchRow::default()
                })
                .collect(),
            editable: true,
            chosen: None,
            buttons: Default::default(),
        }
    }

    #[test]
    fn a_screen_round_trips_through_json() {
        let screen = Watchlists::Lists(Box::new(Lists {
            tabs: vec!["Main".into()],
            open: Some(0),
            body: WatchBody::Table(table(2)),
            ..Lists::default()
        }));
        let json = serde_json::to_value(&screen).unwrap();
        assert_eq!(json["shows"], "lists");
        assert_eq!(serde_json::from_value::<Watchlists>(json).unwrap(), screen);
    }

    #[test]
    fn a_tick_changes_only_its_rows_fields() {
        let before = table(3);
        let mut after = before.clone();
        after.rows[1].last = "101.50".into();
        let (a, b) = (table_rows(&before), table_rows(&after));
        assert_eq!(a.len(), b.len());
        assert_ne!(a, b);
        // The same rows give the same fields, so the table keeps them.
        assert_eq!(table_rows(&before), a);
    }

    #[test]
    fn a_rows_place_names_its_ends() {
        assert_eq!(place(0, 1), "only");
        assert_eq!(place(0, 3), "first");
        assert_eq!(place(1, 3), "");
        assert_eq!(place(2, 3), "last");
    }
}
