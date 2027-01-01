//! The Learn window: the lessons, by what a person trades, with which ones
//! are read, and the trading words with a search box.
//!
//! The lessons and words are built into the app
//! ([`flinttrade_desk_core::learn_view`]), so they need no engine and no
//! internet. The only things that leave them are a press on a source, which
//! opens that page in the person's browser, and the lessons marked as read,
//! which are kept with the desk's settings. Your documents ([`documents`])
//! go through the engine on this computer.

mod documents;

use std::collections::BTreeSet;

use flinttrade_desk_core::learn_view::{
    Lesson, Para, TraderKind, kind_name, lessons, lessons_for, paras, sources, words,
};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{BarRow, Field, Look, MenuGroup, MenuItem, Page, Part},
    prose,
};
use flinttrade_view::evaluation::day_words;
use flinttrade_view::words::{helper as helper_words, learn as w};
use gpui_kit::*;

use self::documents::Documents;
use crate::{
    app::Desk,
    page::{Builder, button, column, note},
    screen_host::{self, Mount, ScreenPanel},
    shortcuts::{CloseLearn, LEARN_CONTEXT},
};

/// What the window's menu, table and buttons post.
mod press {
    pub const ALL: &str = "lessons";
    pub const WORDS: &str = "words";
    pub const DOCUMENTS: &str = "documents";
    pub const KIND: &str = "kind:";
    pub const LESSON: &str = "lesson:";
    pub const SOURCE: &str = "source:";
    pub const BACK: &str = "back";
    pub const READ: &str = "read";
    pub const NOT_READ: &str = "not-read";
    pub const FIND: &str = "find";
}

/// What the window shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Place {
    /// Whose lessons are listed; everyone's when `None`.
    kind: Option<TraderKind>,
    /// The trading words instead of lessons.
    words: bool,
    /// The person's documents instead.
    documents: bool,
    /// The lesson open, from that list.
    lesson: Option<&'static str>,
}

impl Place {
    /// Whether lessons are shown.
    const fn lessons(self) -> bool {
        !self.words && !self.documents
    }

    fn menu(self) -> Vec<MenuGroup> {
        let item = |id: String, label: &str, chosen: bool| MenuItem {
            id,
            label: label.to_owned(),
            chosen,
        };
        vec![
            MenuGroup {
                title: w::EVERYTHING.to_owned(),
                items: vec![
                    item(
                        press::ALL.to_owned(),
                        w::ALL_LESSONS,
                        self.lessons() && self.kind.is_none(),
                    ),
                    item(press::WORDS.to_owned(), w::WORDS, self.words),
                    item(
                        press::DOCUMENTS.to_owned(),
                        helper_words::DOCUMENTS,
                        self.documents,
                    ),
                ],
            },
            MenuGroup {
                title: w::BY_KIND.to_owned(),
                items: TraderKind::ALL
                    .into_iter()
                    .map(|kind| {
                        item(
                            format!("{}{}", press::KIND, kind.code()),
                            kind_name(kind),
                            self.lessons() && self.kind == Some(kind),
                        )
                    })
                    .collect(),
            },
        ]
    }

    /// The lesson open, and those before and after it in the list.
    fn open(self) -> Option<Open> {
        let list = lessons_for(self.kind);
        let at = list.iter().position(|l| Some(l.id) == self.lesson)?;
        Some(Open {
            lesson: list[at],
            before: at.checked_sub(1).map(|i| list[i].id),
            after: list.get(at + 1).map(|l| l.id),
        })
    }

    fn page(self, find: &str, read: &BTreeSet<String>) -> Page {
        let mut b = Builder::window();
        b.menu(self.menu());
        if self.words {
            word_page(&mut b, find);
        } else if let Some(open) = self.open() {
            open.page(&mut b, read.contains(open.lesson.id));
        } else {
            list_page(&mut b, self.kind, read);
        }
        b.finish()
    }
}

/// The lesson shown, with its neighbours' ids.
struct Open {
    lesson: &'static Lesson,
    before: Option<&'static str>,
    after: Option<&'static str>,
}

impl Open {
    fn page(&self, b: &mut Builder, read: bool) {
        let lesson = self.lesson;
        let mut facts = vec![
            note(w::minutes(lesson.minutes.into()), Tone::Muted),
            note(who(lesson), Tone::Muted),
            note(w::checked(&day_words(lesson.checked)), Tone::Muted),
        ];
        if read {
            facts.push(note(w::DONE, Tone::Good));
        }
        b.place(lesson.id)
            .controls(
                "back",
                vec![button(press::BACK, w::BACK, Look::Ghost, false)],
            )
            .title("title", lesson.title)
            .controls("facts", facts)
            .prose("body", drawn(paras(lesson.body)))
            .heading("try", w::TRY_IT, None)
            .prose("task", drawn(paras(lesson.task)));
        let from = sources(lesson);
        if !from.is_empty() {
            b.table(
                "sources",
                Table {
                    columns: vec![column(w::SOURCES, 420.0, true)],
                    rows: from
                        .into_iter()
                        .enumerate()
                        .map(|(i, source)| {
                            vec![if source.page.is_some() {
                                Cell::press(source.name, format!("{}{i}", press::SOURCE))
                            } else {
                                Cell::toned(source.name, Tone::Muted)
                            }]
                        })
                        .collect(),
                },
            );
        }
        let mut go = Vec::new();
        if let Some(id) = self.before {
            go.push(button(
                &format!("{}{id}", press::LESSON),
                w::PREVIOUS,
                Look::Outline,
                false,
            ));
        }
        go.push(button(
            press::READ,
            if self.after.is_some() {
                w::READ_NEXT
            } else {
                w::READ
            },
            Look::Primary,
            false,
        ));
        if read {
            go.push(button(press::NOT_READ, w::NOT_READ, Look::Ghost, false));
        }
        b.controls("go", go);
    }
}

/// Who `lesson` is for, in words.
fn who(lesson: &Lesson) -> String {
    let kinds: Vec<&str> = lesson.kinds.iter().copied().map(kind_name).collect();
    w::who(&kinds)
}

/// A lesson's parts as the page draws them.
fn drawn(parts: Vec<Para>) -> Vec<prose::Para> {
    parts
        .into_iter()
        .map(|part| match part {
            Para::Text(text) => prose::Para::Text { text },
            Para::Item(mark, text) => prose::Para::Item { mark, text },
            Para::Grid(head, rows) => prose::Para::Grid { head, rows },
        })
        .collect()
}

fn list_page(b: &mut Builder, kind: Option<TraderKind>, read: &BTreeSet<String>) {
    let list = lessons_for(kind);
    let done = list.iter().filter(|l| read.contains(l.id)).count();
    let left: u32 = list
        .iter()
        .filter(|l| !read.contains(l.id))
        .map(|l| u32::from(l.minutes))
        .sum();
    // At most a few dozen lessons, so nothing is lost.
    #[expect(clippy::cast_precision_loss, reason = "a bar's length")]
    let share = done as f32 / list.len().max(1) as f32;
    b.place(kind.map_or(press::ALL, TraderKind::code))
        .title("title", kind.map_or(w::ALL_LESSONS, kind_name))
        .add(
            "progress",
            Part::Bars {
                rows: vec![BarRow {
                    label: String::new(),
                    share,
                    value: w::progress(done, list.len()),
                    tone: if done == 0 { Tone::Plain } else { Tone::Good },
                    note: (left > 0).then(|| w::left(left)),
                }],
            },
        )
        .table(
            "lessons",
            Table {
                columns: vec![
                    column(w::LESSON, 320.0, true),
                    column(w::FOR, 320.0, false),
                    column(w::TIME, 80.0, false),
                    column("", 70.0, false),
                ],
                rows: list
                    .into_iter()
                    .map(|lesson| {
                        vec![
                            Cell::press(lesson.title, format!("{}{}", press::LESSON, lesson.id)),
                            Cell::toned(who(lesson), Tone::Muted),
                            Cell::toned(w::minutes(lesson.minutes.into()), Tone::Muted),
                            Cell::toned(
                                if read.contains(lesson.id) {
                                    w::DONE
                                } else {
                                    ""
                                },
                                Tone::Good,
                            ),
                        ]
                    })
                    .collect(),
            },
        );
}

fn word_page(b: &mut Builder, find: &str) {
    b.place(press::WORDS).title("title", w::WORDS).field(
        press::FIND,
        Field {
            hint: w::FIND_WORD.to_owned(),
            value: Some(find.to_owned()),
            width: Some(420.0),
            ..Field::default()
        },
    );
    let found = words(find);
    if found.is_empty() {
        b.empty("none", w::NO_WORD, w::NO_WORD_DETAIL);
        return;
    }
    // Words asked for come best first, in one list; all of them by group.
    let groups: Vec<_> = if find.trim().is_empty() {
        found.chunk_by(|a, b| a.group == b.group).collect()
    } else {
        vec![&found[..]]
    };
    for (i, group) in groups.into_iter().enumerate() {
        if find.trim().is_empty() {
            b.heading(&format!("group-{i}"), group[0].group, None);
        }
        b.prose(
            &format!("words-{i}"),
            group
                .iter()
                .map(|word| prose::Para::Term {
                    word: word.word.to_owned(),
                    meaning: word.meaning.to_owned(),
                })
                .collect(),
        );
    }
}

/// The window's root view.
pub struct LearnView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    place: Place,
    find: String,
    documents: Entity<Documents>,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl LearnView {
    /// The window on the running desk.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let appearance = desk.read(cx).appearance.clone();
        let documents = cx.new(|cx| Documents::new(desk.clone(), cx));
        let subs = vec![
            cx.observe(&documents, |_, _, cx| cx.notify()),
            cx.observe(&desk, |_, _, cx| cx.notify()),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            desk,
            focus,
            place: Place::default(),
            find: String::new(),
            documents,
            mount: None,
            _subs: subs
                .into_iter()
                .chain(crate::practice_frame::follow(cx))
                .collect(),
        }
    }

    /// Marks the open lesson read, or not, in the desk's settings.
    fn mark(&self, read: bool, cx: &mut Context<'_, Self>) {
        let Some(id) = self.place.lesson else { return };
        self.desk.update(cx, |d, cx| {
            let mut prefs = d.prefs.clone();
            if read {
                prefs.lessons_read.insert(id.to_owned());
            } else {
                prefs.lessons_read.remove(id);
            }
            d.set_prefs(prefs, cx);
        });
    }

    fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if self.documents.update(cx, |d, cx| d.press(id, cx)) {
            return;
        }
        match id {
            press::ALL => self.place = Place::default(),
            press::WORDS => {
                self.place = Place {
                    words: true,
                    ..Place::default()
                };
            }
            press::DOCUMENTS => {
                self.place = Place {
                    documents: true,
                    ..Place::default()
                };
                self.documents.update(cx, Documents::show);
            }
            press::BACK => self.place.lesson = None,
            press::READ => {
                self.mark(true, cx);
                self.place.lesson = self.place.open().and_then(|open| open.after);
            }
            press::NOT_READ => self.mark(false, cx),
            id => {
                if let Some(code) = id.strip_prefix(press::KIND) {
                    self.place = Place {
                        kind: TraderKind::ALL.into_iter().find(|k| k.code() == code),
                        ..Place::default()
                    };
                } else if let Some(id) = id.strip_prefix(press::LESSON) {
                    self.place.lesson = lessons().iter().find(|l| l.id == id).map(|l| l.id);
                } else if let Some(at) = id.strip_prefix(press::SOURCE) {
                    let page = self
                        .place
                        .open()
                        .zip(at.parse::<usize>().ok())
                        .and_then(|(open, at)| sources(open.lesson).into_iter().nth(at)?.page);
                    if let Some(page) = page {
                        cx.open_url(&page);
                    }
                }
            }
        }
        cx.notify();
    }
}

impl ScreenPanel for LearnView {
    fn screen(&self, cx: &App) -> Screen {
        if self.place.documents {
            let mut b = Builder::window();
            b.menu(self.place.menu());
            self.documents.read(cx).page(&mut b, cx);
            return Screen::Page(Box::new(b.finish()));
        }
        let read = &self.desk.read(cx).prefs.lessons_read;
        Screen::Page(Box::new(self.place.page(&self.find, read)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, text } if id == press::FIND => {
                self.find = text;
                cx.notify();
            }
            Action::Field { id, text } => {
                self.documents.update(cx, |d, _| d.typed(&id, text));
            }
            Action::Press { id } => self.press(&id, cx),
            _ => {}
        }
    }
}

impl Focusable for LearnView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for LearnView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        self.mount = mount;
        let content = div()
            .id("learn")
            .key_context(LEARN_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseLearn, window, _| window.remove_window()))
            .size_full()
            .child(shown)
            .into_any_element();
        crate::practice_frame::frame(content, look)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::Control;

    fn part<'a>(page: &'a Page, id: &str) -> Option<&'a Part> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    fn buttons(page: &Page) -> Vec<String> {
        let Some(Part::Controls { controls }) = part(page, "go") else {
            return Vec::new();
        };
        controls
            .iter()
            .filter_map(|c| match c {
                Control::Button { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn the_list_says_what_is_read_and_what_is_left() {
        let mut read = BTreeSet::new();
        read.insert(lessons()[0].id.to_owned());
        // A lesson a later version dropped counts for nothing.
        read.insert("99-gone".to_owned());
        let page = Place::default().page("", &read);
        let Some(Part::Bars { rows }) = part(&page, "progress") else {
            panic!("no progress");
        };
        assert_eq!(rows[0].value, w::progress(1, lessons().len()));
        let Some(Part::Table { table }) = part(&page, "lessons") else {
            panic!("no lessons");
        };
        assert_eq!(table.rows.len(), lessons().len());
        assert_eq!(table.rows[0][3].text, w::DONE);
        assert_eq!(table.rows[1][3].text, "");
    }

    #[::core::prelude::v1::test]
    fn a_lesson_leads_to_its_neighbours_in_the_list_it_came_from() {
        let kind = TraderKind::OptionBuyer;
        let list = lessons_for(Some(kind));
        for (i, lesson) in list.iter().enumerate() {
            let place = Place {
                kind: Some(kind),
                lesson: Some(lesson.id),
                ..Place::default()
            };
            let page = place.page("", &BTreeSet::new());
            assert_eq!(page.place, lesson.id);
            assert_eq!(
                place.open().expect("open").after,
                list.get(i + 1).map(|l| l.id)
            );
            assert!(part(&page, "body").is_some() && part(&page, "task").is_some());
            let before = i
                .checked_sub(1)
                .map(|i| format!("{}{}", press::LESSON, list[i].id));
            let expected: Vec<String> =
                before.into_iter().chain([press::READ.to_owned()]).collect();
            assert_eq!(buttons(&page), expected);
        }
    }

    #[::core::prelude::v1::test]
    fn words_come_by_group_until_one_is_asked_for() {
        let place = Place {
            words: true,
            ..Place::default()
        };
        let all = place.page("", &BTreeSet::new());
        assert!(part(&all, "group-0").is_some() && part(&all, "words-1").is_some());
        let found = place.page("margin", &BTreeSet::new());
        assert!(part(&found, "words-0").is_some() && part(&found, "words-1").is_none());
        let none = place.page("no such word", &BTreeSet::new());
        assert!(part(&none, "none").is_some());
    }

    #[::core::prelude::v1::test]
    fn the_menu_marks_one_part() {
        for place in [
            Place::default(),
            Place {
                words: true,
                ..Place::default()
            },
            Place {
                documents: true,
                ..Place::default()
            },
            Place {
                kind: Some(TraderKind::Mtf),
                ..Place::default()
            },
        ] {
            let chosen = place
                .menu()
                .iter()
                .flat_map(|g| &g.items)
                .filter(|i| i.chosen)
                .count();
            assert_eq!(chosen, 1);
        }
    }
}
