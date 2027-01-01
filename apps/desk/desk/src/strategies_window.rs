//! The Strategies window: a strategy brought in from another platform, with
//! what became of every line of its script, the strategies saved, and the
//! editor one is changed or made in ([`crate::strategy_editor`]).
//!
//! A script is pasted or opened from a file, converted on this computer
//! ([`flinttrade_desk_core::import_view`]) and never run. That needs no
//! engine. For a platform without a reader, an AI can draft it once the
//! person sends it ([`crate::draft_ask`]). Saving one, and the list of saved ones, go through the engine
//! link with the session the System section signs in with.
//!
//! A saved strategy is started and stopped on its Running page
//! ([`crate::strategy_runner`]), on the Practice account only. Nothing here
//! sends an order itself. A save is sent once;
//! when its answer is lost the window says so and never sends it again by
//! itself.

use std::path::PathBuf;
use std::sync::Arc;

use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::import_view::{
    self, Answer, Ask, CANDLES, Found, Group, MOST_BYTES, Mark, Origin, Platform, Reading, Verdict,
};
use flinttrade_desk_core::strategy_test::Target;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Column, Table},
    page::{Field, Look, MenuGroup, MenuItem, NotedField, Page, Part},
    script::{Finding, Findings, Line, Script},
};
use flinttrade_strategy::{StrategyFile, file::CandleSize};
use flinttrade_view::en_in;
use flinttrade_view::engine::SavedStrategy;
use flinttrade_view::words::{
    option_test as opw, overnight as ow, ready as rdw, strategies as w, strategy_editor as ew,
    strategy_record as recw, strategy_run as rw, strategy_test as tw,
};
use gpui_kit::*;

use crate::{
    app::Desk,
    draft_ask::{self, DraftAsk},
    engine::{
        EngineLink, Reader,
        client::{Kept, LinkError, OpenedStrategy, StrategyChange},
    },
    option_tester::{self, OptionTester},
    overnight::{self, OvernightPage},
    page::{Builder, button, column, note, tab},
    ready_strategies::{self, ReadyPage},
    screen_host::{self, Mount, ScreenPanel},
    settings_panel::Section,
    shortcuts::{CloseStrategies, STRATEGIES_CONTEXT},
    strategy_editor::{self, Editor, Versions, Wants},
    strategy_record::{self, RecordPage},
    strategy_runner::{self, StrategyRunner},
    strategy_tester::{self, Tester},
};

/// How tall the script's box is, in lines.
const SCRIPT_LINES: u16 = 14;
/// How tall the script and its outcome are.
const REPORT_H: f32 = 520.0;
/// The most entries one group lists.
const MOST_LISTED: usize = 200;
/// The longest script put in the box: a longer one from a file is converted
/// whole without showing it there.
const MOST_IN_BOX: usize = 100_000;

/// Back to the script and what was asked.
pub const CHANGE: &str = press::CHANGE;

/// What the window's menu, boxes and buttons post.
mod press {
    pub const IMPORT: &str = "part:import";
    pub const SAVED: &str = "part:saved";
    pub const SCRIPT: &str = "script";
    pub const STEP: &str = "step";
    pub const NAME: &str = "name";
    pub const OPEN_FILE: &str = "open-file";
    pub const PASTE: &str = "paste-instead";
    pub const PLATFORM: &str = "platform:";
    pub const CANDLE: &str = "candle:";
    pub const CONVERT: &str = "convert";
    pub const CHANGE: &str = "change-script";
    pub const GROUP: &str = "group:";
    pub const LINE: &str = "line:";
    pub const SAVE: &str = "save";
    pub const OPEN_SYSTEM: &str = "open-system";
    pub const AGAIN: &str = "read-again";
    pub const REMOVE: &str = "remove:";
    pub const UNDO: &str = "undo";
    pub const EDITOR: &str = "part:editor";
    pub const NEW: &str = "new-strategy";
    pub const TESTER: &str = "part:test";
    pub const TEST_SAVED: &str = "try:";
    pub const START_SAVED: &str = "begin:";
    pub const RUNNING: &str = "part:running";
    pub const OVERNIGHT: &str = "part:overnight";
    pub const READY: &str = "part:ready";
    pub const OPTIONS: &str = "part:options";
    pub const RECORD: &str = "told:";
    pub const TEST_THIS: &str = "try-this";
    pub const TEST_SCRIPT: &str = "try-script";
    pub const CHANGE_SAVED: &str = "change:";
    pub const KEEP: &str = "keep-editing";
    pub const DISCARD: &str = "discard-changes";
}

/// The window's parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Saved,
    Ready,
    /// What a saved one has done.
    Record,
    Running,
    Import,
    Editor,
    Test,
    Options,
    Overnight,
}

/// What waits for the person to say what becomes of unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaving {
    /// Another strategy is to open; `None` is a new one.
    For(Option<i64>),
    /// The window is to close.
    Close,
}

impl Leaving {
    fn page(self, name: &str, b: &mut Builder) {
        b.place("leaving")
            .title("title", &ew::unsaved(name))
            .controls(
                "leave",
                vec![
                    button(press::KEEP, ew::KEEP_EDITING, Look::Primary, false),
                    button(
                        press::DISCARD,
                        match self {
                            Self::For(_) => ew::DISCARD,
                            Self::Close => ew::CLOSE_ANYWAY,
                        },
                        Look::Outline,
                        false,
                    ),
                ],
            );
    }
}

/// A box's text, and when the box should take it again.
#[derive(Debug, Default)]
struct Typed {
    text: String,
    reset: u64,
}

impl Typed {
    /// Puts `text` in the box.
    fn put(&mut self, text: String) {
        self.text = text;
        self.reset += 1;
    }
}

/// What is asked before a script is converted.
struct Form {
    script: Typed,
    /// The file the script came from, when it is too long for the box.
    file: Option<String>,
    /// What the file showed it is from.
    opened_as: Option<Origin>,
    /// What was left behind in the file.
    notes: Vec<String>,
    platform: Option<Origin>,
    candle: CandleSize,
    step: Typed,
    error: Option<&'static str>,
    /// The step is what is wrong.
    bad_step: bool,
    converting: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            script: Typed::default(),
            file: None,
            opened_as: None,
            notes: Vec::new(),
            platform: None,
            candle: CandleSize::Minutes(5),
            step: Typed::default(),
            error: None,
            bad_step: false,
            converting: false,
        }
    }
}

impl Form {
    fn ask(&self) -> Ask {
        Ask {
            source: self.script.text.clone(),
            platform: self.platform.or(self.opened_as),
            candle: self.candle,
            step: self.step.text.clone(),
        }
    }

    /// Takes a script from a file.
    fn opened(&mut self, name: &str, found: Found) {
        let text = found.text;
        self.error = None;
        self.opened_as = found.source.map(Origin::Drafted);
        self.notes = found.notes;
        self.file = (text.len() > MOST_IN_BOX).then(|| w::opened(name, text.lines().count()));
        self.script.put(text);
    }

    /// Takes what is in the box. Emptied, it is no longer the file's.
    fn typed(&mut self, text: String) {
        if text.is_empty() {
            self.forget_file();
        }
        self.script.text = text;
    }

    fn forget_file(&mut self) {
        self.file = None;
        self.opened_as = None;
        self.notes.clear();
    }

    fn page(&self, b: &mut Builder) {
        b.place("import")
            .title("title", w::IMPORT_TITLE)
            .quiet("detail", w::IMPORT_DETAIL);
        if let Some(file) = &self.file {
            b.heading("file", file, None)
                .quiet("file-detail", w::NOT_SHOWN);
        } else {
            b.field(
                press::SCRIPT,
                Field {
                    label: Some(w::SCRIPT.to_owned()),
                    hint: w::SCRIPT_HINT.to_owned(),
                    value: Some(self.script.text.clone()),
                    reset: self.script.reset,
                    lines: Some(SCRIPT_LINES),
                    readonly: self.converting,
                    code: true,
                    ..Field::default()
                },
            );
        }
        let mut from = vec![button(
            press::OPEN_FILE,
            w::OPEN_FILE,
            Look::Outline,
            self.converting,
        )];
        if self.file.is_some() {
            from.push(button(press::PASTE, w::PASTE_INSTEAD, Look::Ghost, false));
        }
        for (i, note) in self.notes.iter().enumerate() {
            b.quiet(&format!("file-note-{i}"), note);
        }
        b.controls("from", from)
            .heading("platform-title", w::FROM, None);
        let platform = |origin: Origin| {
            tab(
                &format!("{}{}", press::PLATFORM, origin.code()),
                origin.words(),
                self.platform == Some(origin),
            )
        };
        let (read, drafted): (Vec<_>, Vec<_>) =
            Origin::all().partition(|origin| matches!(origin, Origin::Read(_)));
        let any = tab(
            &format!("{}any", press::PLATFORM),
            w::WORK_IT_OUT,
            self.platform.is_none(),
        );
        b.controls(
            "platforms",
            std::iter::once(any)
                .chain(read.into_iter().map(platform))
                .collect(),
        )
        .controls(
            "drafted",
            std::iter::once(note(w::WITH_AI, Tone::Muted))
                .chain(drafted.into_iter().map(platform))
                .collect(),
        )
        .heading("candle-title", w::CANDLE, None)
        .controls(
            "candles",
            CANDLES
                .iter()
                .map(|candle| {
                    tab(
                        &format!("{}{candle}", press::CANDLE),
                        &candle_words(*candle),
                        self.candle == *candle,
                    )
                })
                .chain([note(w::CANDLE_DETAIL, Tone::Muted)])
                .collect(),
        )
        .pair(
            "options",
            vec![NotedField {
                id: press::STEP.to_owned(),
                field: Field {
                    label: Some(w::STEP.to_owned()),
                    hint: "0.05".to_owned(),
                    value: Some(self.step.text.clone()),
                    reset: self.step.reset,
                    numeric: true,
                    submit: Some(press::CONVERT.to_owned()),
                    error: self.error.filter(|_| self.bad_step).map(str::to_owned),
                    ..Field::default()
                },
                note: Some(w::STEP_DETAIL.to_owned()),
            }],
        );
        if let Some(error) = self.error.filter(|_| !self.bad_step) {
            b.small("error", error, Tone::Bad);
        }
        b.controls(
            "go",
            vec![button(
                press::CONVERT,
                if self.converting {
                    w::CONVERTING
                } else {
                    w::CONVERT
                },
                Look::Primary,
                self.converting,
            )],
        );
    }
}

/// Where a save stands.
#[derive(Debug, Default, PartialEq, Eq)]
enum Save {
    #[default]
    Ready,
    Saving,
    /// Not saved, and why.
    Refused(Vec<String>),
    /// Whether it was saved is not known.
    Unknown,
}

/// A converted script, as it is shown.
struct Outcome {
    reading: Arc<Reading>,
    groups: Vec<Group>,
    open: Vec<bool>,
    shown: Option<u32>,
    name: Typed,
    save: Save,
}

impl Outcome {
    /// What a test of the converted strategy runs, by its name.
    fn target(&self) -> Option<(String, Target)> {
        let strategy = self.reading.strategy.clone()?;
        Some((strategy.name.clone(), Target::Unsaved(Box::new(strategy))))
    }

    fn new(reading: Reading) -> Self {
        let groups = reading.groups();
        // What needs reading is open; what does not is folded.
        let open = groups
            .iter()
            .map(|group| matches!(group.mark, Mark::NotConverted | Mark::Changed))
            .collect();
        let name = Typed {
            text: reading
                .strategy
                .as_ref()
                .map(|strategy| strategy.name.clone())
                .unwrap_or_default(),
            reset: 0,
        };
        Self {
            shown: groups
                .first()
                .filter(|group| group.mark != Mark::Converted)
                .and_then(|group| group.entries.first())
                .and_then(|entry| u32::try_from(entry.first).ok()),
            reading: Arc::new(reading),
            groups,
            open,
            name,
            save: Save::default(),
        }
    }

    fn script(&self) -> Script {
        Script {
            lines: self
                .reading
                .report
                .lines
                .iter()
                .map(|line| Line {
                    text: line.source.replace('\t', "    "),
                    tone: mark_tone(line.mark),
                })
                .collect(),
            shown: self.shown,
            groups: self
                .groups
                .iter()
                .zip(&self.open)
                .enumerate()
                .map(|(i, (group, open))| Findings {
                    id: format!("{}{i}", press::GROUP),
                    title: mark_words(group.mark).to_owned(),
                    count: w::lines(group.count),
                    tone: mark_tone(group.mark),
                    open: *open,
                    items: if *open {
                        self.listed(group)
                    } else {
                        Vec::new()
                    },
                    more: (*open && group.entries.len() > MOST_LISTED)
                        .then(|| w::more(group.entries.len() - MOST_LISTED)),
                })
                .collect(),
        }
    }

    fn listed(&self, group: &Group) -> Vec<Finding> {
        group
            .entries
            .iter()
            .take(MOST_LISTED)
            .map(|entry| Finding {
                id: format!("{}{}", press::LINE, entry.first),
                at: w::at_lines(entry.first, entry.last),
                text: entry.source.clone(),
                why: entry.reasons.clone(),
                chosen: self.shown.is_some_and(|line| line as usize == entry.first),
            })
            .collect()
    }

    fn page(&self, b: &mut Builder, signed_in: bool) {
        let is_draft = self.reading.report.is_draft;
        let (headline, detail, tone) = match self.reading.verdict() {
            Verdict::None if is_draft => {
                (w::DRAFT_NONE.to_owned(), w::DRAFT_NONE_DETAIL, Tone::Bad)
            }
            Verdict::Changed(n) if is_draft => (w::draft_changed(n), w::CHANGED_DETAIL, Tone::Warn),
            Verdict::Same if is_draft => (w::DRAFT_SAME.to_owned(), w::DRAFT_UNPROVEN, Tone::Warn),
            Verdict::None => (w::NONE.to_owned(), w::NONE_DETAIL, Tone::Bad),
            Verdict::AsItIs => (w::AS_IT_IS.to_owned(), w::AS_IT_IS_DETAIL, Tone::Good),
            Verdict::Blocked(n) => (w::blocked(n), w::BLOCKED_DETAIL, Tone::Bad),
            Verdict::Changed(n) => (w::changed(n), w::CHANGED_DETAIL, Tone::Warn),
            Verdict::Same => (w::SAME.to_owned(), w::SAME_DETAIL, Tone::Good),
        };
        b.place("outcome").title("title", &headline).small(
            "detail",
            detail,
            if tone == Tone::Good {
                Tone::Muted
            } else {
                tone
            },
        );
        let from = import_view::platform_name(self.reading.platform.code());
        let mut about = vec![button(
            press::CHANGE,
            w::CHANGE_SCRIPT,
            Look::Outline,
            false,
        )];
        if signed_in && self.reading.strategy.is_some() {
            about.push(button(press::TEST_THIS, tw::TEST, Look::Outline, false));
        }
        if signed_in
            && self.reading.platform == Origin::Read(Platform::Python)
            && !matches!(self.reading.verdict(), Verdict::Same | Verdict::Changed(_))
        {
            about.push(button(
                press::TEST_SCRIPT,
                tw::TEST_SCRIPT,
                if self.reading.verdict() == Verdict::AsItIs {
                    Look::Primary
                } else {
                    Look::Outline
                },
                false,
            ));
        }
        about.push(if is_draft {
            note(from, Tone::Warn)
        } else {
            note(w::read_as(&from), Tone::Muted)
        });
        b.controls("about", about);
        for (i, words) in self.reading.report.notes.iter().enumerate() {
            b.text(&format!("note-{i}"), words, Tone::Plain);
        }
        b.add(
            "script",
            Part::Script {
                script: Box::new(self.script()),
                height: REPORT_H,
            },
        );
        if self.reading.strategy.is_none() {
            if !signed_in && self.reading.verdict() == Verdict::AsItIs {
                needs_engine(b);
            }
            return;
        }
        if !signed_in {
            needs_engine(b);
            return;
        }
        let saving = self.save == Save::Saving;
        b.field(
            press::NAME,
            Field {
                label: Some(w::NAME.to_owned()),
                value: Some(self.name.text.clone()),
                reset: self.name.reset,
                submit: Some(press::SAVE.to_owned()),
                readonly: saving,
                width: Some(360.0),
                ..Field::default()
            },
        );
        match &self.save {
            Save::Refused(why) => {
                b.small("not-saved", w::NOT_SAVED, Tone::Bad);
                for (i, words) in why.iter().enumerate() {
                    b.small(&format!("not-saved-{i}"), words, Tone::Bad);
                }
            }
            Save::Unknown => {
                b.warning("save-unknown", w::SAVE_UNKNOWN);
            }
            Save::Ready | Save::Saving => {}
        }
        b.controls(
            "save-row",
            vec![
                button(
                    press::SAVE,
                    if saving { w::SAVING } else { w::SAVE },
                    Look::Primary,
                    saving,
                ),
                note(w::SAVE_DETAIL, Tone::Muted),
            ],
        );
    }
}

/// The saved strategies, as last read.
#[derive(Debug, Default, PartialEq, Eq)]
enum List {
    /// No session.
    #[default]
    Idle,
    Reading,
    Read(Vec<SavedStrategy>),
    NotKept,
    Unread(Option<String>),
}

/// The saved part of the window.
#[derive(Debug, Default)]
struct Shelf {
    list: List,
    /// Good news over the list.
    done: Option<String>,
    /// The one just removed.
    removed: Option<(i64, String)>,
    /// What went wrong with a change.
    fault: Option<String>,
    /// One is being opened.
    opening: bool,
}

impl Shelf {
    /// The number and the name of the saved strategy with this id.
    fn find(&self, id: &str) -> Option<(i64, String)> {
        let (List::Read(list), Ok(id)) = (&self.list, id.parse::<i64>()) else {
            return None;
        };
        list.iter()
            .find(|saved| saved.id == id)
            .map(|saved| (saved.id, saved.name.clone()))
    }

    fn page(&self, b: &mut Builder) {
        b.place("saved").title("title", w::SAVED);
        if let Some(done) = &self.done {
            b.small("done", done, Tone::Good);
        }
        if let Some((_, name)) = &self.removed {
            b.controls(
                "removed",
                vec![
                    note(w::removed(name), Tone::Muted),
                    button(press::UNDO, w::UNDO, Look::Outline, false),
                ],
            );
        }
        if let Some(fault) = &self.fault {
            b.warning("fault", fault);
        }
        if self.opening {
            b.quiet("opening", w::OPENING);
        }
        match &self.list {
            List::Idle => needs_engine(b),
            List::Reading => {
                b.quiet("reading", w::READING);
            }
            List::NotKept => {
                b.heading("not-kept", w::NOT_KEPT, None)
                    .quiet("not-kept-detail", w::NOT_KEPT_DETAIL);
            }
            List::Unread(why) => {
                b.heading("unread", w::UNREAD, None);
                if let Some(why) = why {
                    b.quiet("unread-why", why);
                }
                b.controls(
                    "again",
                    vec![button(press::AGAIN, w::TRY_AGAIN, Look::Outline, false)],
                );
            }
            List::Read(list) if list.is_empty() => {
                b.empty("none", w::NO_SAVED, w::NO_SAVED_DETAIL).controls(
                    "go-import",
                    vec![
                        button(press::NEW, w::NEW, Look::Primary, false),
                        button(press::IMPORT, w::IMPORT_TITLE, Look::Outline, false),
                    ],
                );
            }
            List::Read(list) => {
                b.controls(
                    "make",
                    vec![button(press::NEW, w::NEW, Look::Outline, false)],
                )
                .table("list", saved_table(list))
                .quiet("list-detail", w::SAVED_DETAIL);
            }
        }
    }
}

/// Without a session: what still works, and the way to one.
fn needs_engine(b: &mut Builder) {
    b.heading("needs-engine", w::NEEDS_ENGINE, None)
        .quiet("needs-engine-detail", w::NEEDS_ENGINE_DETAIL)
        .controls(
            "system",
            vec![button(
                press::OPEN_SYSTEM,
                w::OPEN_SYSTEM,
                Look::Outline,
                false,
            )],
        );
}

fn saved_table(list: &[SavedStrategy]) -> Table {
    let figures = |title: &str, width: f32| Column {
        numbers: true,
        ..column(title, width, false)
    };
    Table {
        columns: vec![
            column(w::COL_NAME, 150.0, true),
            column(w::COL_FROM, 165.0, false),
            figures(w::COL_VERSION, 65.0),
            figures(w::COL_SAVED, 180.0),
            Column {
                end: true,
                ..column("", 72.0, false)
            },
            Column {
                end: true,
                ..column("", 60.0, false)
            },
            Column {
                end: true,
                ..column("", 60.0, false)
            },
            Column {
                end: true,
                ..column("", 60.0, false)
            },
            Column {
                end: true,
                ..column("", 82.0, false)
            },
        ],
        rows: list
            .iter()
            .map(|saved| {
                let from = saved
                    .platform
                    .as_deref()
                    .map_or_else(|| w::MADE_HERE.to_owned(), import_view::platform_name);
                vec![
                    Cell::plain(saved.name.clone()),
                    Cell::toned(from, Tone::Muted),
                    Cell::plain(saved.latest.to_string()),
                    Cell::toned(
                        IstDateTime::from_unix_millis(saved.updated_ms)
                            .map(en_in::date_time)
                            .unwrap_or_default(),
                        Tone::Muted,
                    ),
                    Cell {
                        text: rw::START.to_owned(),
                        press: Some(format!("{}{}", press::START_SAVED, saved.id)),
                        ..Cell::default()
                    },
                    Cell {
                        text: recw::RECORD.to_owned(),
                        press: Some(format!("{}{}", press::RECORD, saved.id)),
                        ..Cell::default()
                    },
                    Cell {
                        text: w::EDIT.to_owned(),
                        press: Some(format!("{}{}", press::CHANGE_SAVED, saved.id)),
                        ..Cell::default()
                    },
                    Cell {
                        text: tw::TEST.to_owned(),
                        press: Some(format!("{}{}", press::TEST_SAVED, saved.id)),
                        ..Cell::default()
                    },
                    Cell {
                        text: w::REMOVE.to_owned(),
                        press: Some(format!("{}{}", press::REMOVE, saved.id)),
                        ..Cell::default()
                    },
                ]
            })
            .collect(),
    }
}

/// The colour of a mark: none for an empty line, quiet for one with no
/// effect on orders.
const fn mark_tone(mark: Mark) -> Tone {
    match mark {
        Mark::Blank => Tone::Plain,
        Mark::LeftOut => Tone::Muted,
        Mark::Converted => Tone::Good,
        Mark::Changed => Tone::Warn,
        Mark::NotConverted => Tone::Bad,
    }
}

const fn mark_words(mark: Mark) -> &'static str {
    match mark {
        Mark::NotConverted => w::MARK_BLOCKED,
        Mark::Changed => w::MARK_CHANGED,
        Mark::Blank | Mark::LeftOut => w::MARK_LEFT_OUT,
        Mark::Converted => w::MARK_SAME,
    }
}

/// A candle's length in words.
pub fn candle_words(candle: CandleSize) -> String {
    w::candle(match candle {
        CandleSize::Minutes(minutes) => Some(minutes),
        CandleSize::Day | CandleSize::Week | CandleSize::Months(_) => None,
    })
}

fn menu(place: Place, editing: Option<&str>, testing: bool) -> Vec<MenuGroup> {
    let item = |id: &str, label: &str, at| MenuItem {
        id: id.to_owned(),
        label: label.to_owned(),
        // A record is of a saved one.
        chosen: at
            == if place == Place::Record {
                Place::Saved
            } else {
                place
            },
    };
    let mut items = vec![
        item(press::IMPORT, w::IMPORT, Place::Import),
        item(press::SAVED, w::SAVED, Place::Saved),
        item(press::READY, rdw::READY, Place::Ready),
        item(press::RUNNING, rw::RUNNING, Place::Running),
    ];
    items.extend(editing.map(|name| item(press::EDITOR, name, Place::Editor)));
    items.extend(testing.then(|| item(press::TESTER, tw::TEST, Place::Test)));
    items.push(item(press::OPTIONS, opw::MENU, Place::Options));
    items.push(item(press::OVERNIGHT, ow::OVERNIGHT, Place::Overnight));
    vec![MenuGroup {
        title: w::MENU.to_owned(),
        items,
    }]
}

/// The text of the file at `path`, and its name.
///
/// # Errors
///
/// What to say when it is too long or is not text.
pub fn read_file(path: &PathBuf) -> Result<(String, Found), &'static str> {
    let long = |size: u64| size > MOST_BYTES as u64;
    if std::fs::metadata(path).is_ok_and(|file| long(file.len())) {
        return Err(w::TOO_LONG);
    }
    let bytes = std::fs::read(path).map_err(|_| w::NOT_TEXT)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let found = import_view::files::read(&name, &bytes).map_err(import_view::file_words)?;
    Ok((name, found))
}

/// What saves `strategy` as a new one, made here.
pub fn new_body(strategy: &StrategyFile) -> Vec<u8> {
    serde_json::json!({ "strategy": strategy })
        .to_string()
        .into_bytes()
}

/// Puts what the engine said to a save of `file` in the editor.
fn answer_save(
    editor: &mut Editor,
    file: &StrategyFile,
    result: Result<Kept<StrategyChange>, LinkError>,
) {
    use strategy_editor::Save;
    editor.save = match result {
        Ok(Kept::Done(StrategyChange::Saved(saved))) => {
            editor.saved(saved.id, saved.version, file);
            return;
        }
        Ok(Kept::Done(StrategyChange::Newer(latest))) => Save::Newer(latest),
        Ok(Kept::Refused(why)) => Save::Refused(why.into_iter().collect()),
        Ok(Kept::NotKept) => {
            Save::Refused(vec![w::NOT_KEPT.to_owned(), w::NOT_KEPT_DETAIL.to_owned()])
        }
        Ok(Kept::Unknown) => Save::Unknown,
        Err(_) => Save::Refused(Vec::new()),
    };
}

/// The Strategies window's root view.
pub struct StrategiesView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    place: Place,
    form: Form,
    outcome: Option<Outcome>,
    /// A script an AI may draft, until its answer is in.
    draft: Option<(Entity<DraftAsk>, [Subscription; 2])>,
    shelf: Shelf,
    /// The strategy open in the editor.
    editor: Option<Editor>,
    /// The test page.
    tester: Entity<Tester>,
    /// The page of those at work.
    runner: Entity<StrategyRunner>,
    /// The page of the overnight run.
    overnight: Entity<OvernightPage>,
    /// The page of the ready ones.
    ready: Entity<ReadyPage>,
    /// What a saved one has done on Practice.
    record: Entity<RecordPage>,
    /// The test page of option strategies.
    options: Entity<OptionTester>,
    /// Counts the strategies opened, so an answer for one never lands in
    /// another.
    opened: u64,
    leaving: Option<Leaving>,
    /// A saved strategy or its versions being read.
    fetch: Option<Task<()>>,
    /// The window's height at the last draw, in points.
    height: f32,
    /// A script being opened or converted.
    work: Option<Task<()>>,
    /// The list being read.
    reading: Option<Task<()>>,
    /// A save, a removal or an undo on its way: never dropped for another.
    change: Option<Task<()>>,
    /// The link's generation the list was last read with.
    read_with: Option<u64>,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl StrategiesView {
    /// The window on the running desk.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let engine = desk.read(cx).engine.clone();
        let appearance = desk.read(cx).appearance.clone();
        let tester = cx.new(|_| Tester::new(desk.clone()));
        let runner = cx.new(|_| StrategyRunner::new(desk.clone()));
        let overnight = cx.new(|_| OvernightPage::new(desk.clone()));
        let ready = cx.new(|_| ReadyPage::new(desk.clone()));
        let record = cx.new(|_| RecordPage::new(desk.clone()));
        let options = cx.new(|_| OptionTester::new(desk.clone()));
        let subs = vec![
            cx.observe(&engine, |this, _, cx| this.follow_link(cx)),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            cx.observe(&tester, |_, _, cx| cx.notify()),
            cx.observe(&runner, |_, _, cx| cx.notify()),
            cx.observe(&overnight, |_, _, cx| cx.notify()),
            cx.observe(&ready, |_, _, cx| cx.notify()),
            cx.observe(&record, |_, _, cx| cx.notify()),
            cx.observe(&options, |_, _, cx| cx.notify()),
            cx.subscribe(&ready, |this, _, wants: &ready_strategies::Wants, cx| {
                this.serve_ready(wants, cx);
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            this.update(cx, |this, cx| this.may_close(cx))
                .unwrap_or(true)
        });
        let mut this = Self {
            desk,
            focus,
            place: Place::Import,
            form: Form::default(),
            outcome: None,
            draft: None,
            shelf: Shelf::default(),
            editor: None,
            tester,
            runner,
            overnight,
            ready,
            record,
            options,
            opened: 0,
            leaving: None,
            fetch: None,
            height: 0.0,
            work: None,
            reading: None,
            change: None,
            read_with: None,
            mount: None,
            _subs: subs
                .into_iter()
                .chain(crate::practice_frame::follow(cx))
                .collect(),
        };
        this.follow_link(cx);
        this
    }

    fn link(&self, cx: &App) -> Entity<EngineLink> {
        self.desk.read(cx).engine.clone()
    }

    /// Reads the list again when the session changed, and forgets it when
    /// there is none. The script and its outcome need no session and stay.
    fn follow_link(&mut self, cx: &mut Context<'_, Self>) {
        match self.link(cx).read(cx).reader() {
            Some(reader) if self.read_with != Some(reader.generation) => {
                self.read_with = Some(reader.generation);
                self.read_list(cx);
                self.runner.update(cx, StrategyRunner::session_changed);
                self.overnight.update(cx, OvernightPage::session_changed);
                self.ready.update(cx, |page, _| page.session_changed());
                self.record.update(cx, RecordPage::read);
            }
            Some(_) => {}
            None => {
                if self.read_with.take().is_some() {
                    self.reading = None;
                    self.fetch = None;
                    self.shelf = Shelf::default();
                    self.runner.update(cx, StrategyRunner::session_changed);
                    self.overnight.update(cx, OvernightPage::session_changed);
                    self.ready.update(cx, |page, _| page.session_changed());
                    self.record.update(cx, RecordPage::read);
                    if let Some(editor) = &mut self.editor {
                        editor.versions = Versions::Closed;
                    }
                }
            }
        }
        cx.notify();
    }

    /// Does what the page of the ready ones asked for.
    fn serve_ready(&mut self, wants: &ready_strategies::Wants, cx: &mut Context<'_, Self>) {
        match wants {
            ready_strategies::Wants::Test(file) => {
                self.test(file.name.clone(), Target::Unsaved(file.clone()), cx);
            }
            ready_strategies::Wants::Saved(name) => {
                self.place = Place::Saved;
                self.shelf.done = Some(rdw::saved(name));
                self.shelf.removed = None;
                self.shelf.fault = None;
                self.read_list(cx);
            }
        }
        cx.notify();
    }

    fn reader(&self, cx: &mut Context<'_, Self>) -> Option<Reader> {
        let link = self.link(cx);
        let reader = link.read(cx).reader();
        if reader.is_none() {
            link.update(cx, |link, cx| link.refresh(cx));
        }
        reader
    }

    fn failed(&self, generation: u64, error: &LinkError, cx: &mut Context<'_, Self>) {
        let link = self.link(cx);
        link.update(cx, |link, cx| link.read_failed(generation, error, cx));
    }

    fn read_list(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        if !matches!(self.shelf.list, List::Read(_)) {
            self.shelf.list = List::Reading;
        }
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.strategy_files(&reader.session) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.shelf.list = match result {
                    Ok(Kept::Done(files)) => List::Read(files.strategies),
                    Ok(Kept::NotKept) => List::NotKept,
                    Ok(Kept::Refused(why)) => List::Unread(why),
                    Ok(Kept::Unknown) => List::Unread(None),
                    Err(error) => {
                        this.failed(generation, &error, cx);
                        List::Unread(None)
                    }
                };
                if let List::Read(list) = &this.shelf.list {
                    let saved = list.iter().map(|s| (s.id, s.name.clone())).collect();
                    this.overnight.update(cx, |page, _| page.saved = saved);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Asks which file to open, and reads it.
    fn open_file(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(w::OPEN_FILE.into()),
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let read = match picked.await {
                Ok(Ok(Some(paths))) => {
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    cx.background_executor()
                        .spawn(async move { read_file(&path) })
                        .await
                }
                // Closed without picking one.
                Ok(Ok(None)) => return,
                Ok(Err(_)) | Err(_) => Err(w::NO_PICKER),
            };
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok((name, found)) => this.form.opened(&name, found),
                    Err(why) => {
                        this.form.error = Some(why);
                        this.form.bad_step = false;
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Converts the script off the window's thread.
    fn convert(&mut self, cx: &mut Context<'_, Self>) {
        if self.form.converting {
            return;
        }
        self.form.converting = true;
        self.form.error = None;
        let ask = self.form.ask();
        let job = cx
            .background_executor()
            .spawn(async move { import_view::read(&ask) });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.form.converting = false;
                match result {
                    Ok(Answer::Read(reading)) => this.outcome = Some(Outcome::new(*reading)),
                    Ok(Answer::AskAi(draft)) => {
                        let ask = cx.new(|cx| DraftAsk::new(&this.desk, *draft, cx));
                        let subs = [
                            cx.observe(&ask, |_, _, cx| cx.notify()),
                            cx.subscribe(&ask, |this, _, reading: &Reading, cx| {
                                this.outcome = Some(Outcome::new(reading.clone()));
                                this.draft = None;
                                cx.notify();
                            }),
                        ];
                        this.draft = Some((ask, subs));
                    }
                    Err(error) => {
                        this.form.bad_step = error == import_view::AskError::Step;
                        this.form.error = Some(error.words());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Saves the import, once.
    fn save(&mut self, cx: &mut Context<'_, Self>) {
        if self.change.is_some() {
            return;
        }
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let Some(outcome) = &mut self.outcome else {
            return;
        };
        let name = outcome.name.text.trim().to_owned();
        let body = match outcome.reading.save_as(&name) {
            Ok(Some(body)) => body,
            Ok(None) => return,
            Err(problems) => {
                outcome.save = Save::Refused(
                    problems
                        .into_iter()
                        .map(|problem| problem.message)
                        .collect(),
                );
                cx.notify();
                return;
            }
        };
        outcome.save = Save::Saving;
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.save_strategy(&reader.session, &body) });
        self.change = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.change = None;
                let save = match result {
                    Ok(Kept::Done(_)) => {
                        this.outcome = None;
                        this.form = Form::default();
                        this.form.script.reset = 1;
                        this.place = Place::Saved;
                        this.shelf.done = Some(w::saved(&name));
                        this.shelf.removed = None;
                        this.shelf.fault = None;
                        this.read_list(cx);
                        return;
                    }
                    Ok(Kept::Refused(why)) => Save::Refused(why.into_iter().collect()),
                    Ok(Kept::NotKept) => {
                        Save::Refused(vec![w::NOT_KEPT.to_owned(), w::NOT_KEPT_DETAIL.to_owned()])
                    }
                    Ok(Kept::Unknown) => Save::Unknown,
                    Err(error) => {
                        this.failed(generation, &error, cx);
                        Save::Refused(Vec::new())
                    }
                };
                if let Some(outcome) = &mut this.outcome {
                    outcome.save = save;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Takes strategy `id` off the list, or brings it back.
    fn keep(&mut self, id: i64, name: String, back: bool, cx: &mut Context<'_, Self>) {
        if self.change.is_some() {
            return;
        }
        let Some(reader) = self.reader(cx) else {
            return;
        };
        self.shelf.done = None;
        self.shelf.fault = None;
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            if back {
                reader.client.restore_strategy(&reader.session, id)
            } else {
                reader.client.remove_strategy(&reader.session, id)
            }
        });
        self.change = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.change = None;
                match result {
                    Ok(Kept::Done(())) => this.shelf.removed = (!back).then_some((id, name)),
                    Ok(Kept::Refused(Some(why))) => this.shelf.fault = Some(why),
                    Ok(_) => this.shelf.fault = Some(w::NOT_CHANGED.to_owned()),
                    Err(error) => {
                        this.shelf.fault = Some(w::NOT_CHANGED.to_owned());
                        this.failed(generation, &error, cx);
                    }
                }
                this.read_list(cx);
            });
        }));
        cx.notify();
    }

    /// Whether the window may close now. With unsaved changes the person is
    /// asked first.
    fn may_close(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let unsaved = self.editor.as_ref().is_some_and(Editor::unsaved);
        if unsaved {
            self.leaving = Some(Leaving::Close);
            cx.notify();
        }
        !unsaved
    }

    fn edit(&mut self, editor: Editor) {
        self.opened += 1;
        self.editor = Some(editor);
        self.place = Place::Editor;
        self.shelf.done = None;
        self.shelf.removed = None;
        self.shelf.fault = None;
    }

    /// Opens strategy `id` in the editor, or a new one. With unsaved changes
    /// there the person is asked first.
    fn open(&mut self, id: Option<i64>, cx: &mut Context<'_, Self>) {
        if let Some(editor) = &self.editor {
            if id.is_some() && editor.id == id {
                self.place = Place::Editor;
                return;
            }
            if editor.unsaved() {
                self.leaving = Some(Leaving::For(id));
                return;
            }
        }
        self.open_now(id, cx);
    }

    fn open_now(&mut self, id: Option<i64>, cx: &mut Context<'_, Self>) {
        let Some(id) = id else {
            self.fetch = None;
            self.shelf.opening = false;
            self.edit(Editor::new());
            return;
        };
        let Some(reader) = self.reader(cx) else {
            return;
        };
        self.place = Place::Saved;
        self.shelf.opening = true;
        self.shelf.fault = None;
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.strategy_file(&reader.session, id, None) });
        self.fetch = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.shelf.opening = false;
                match this.opened_file(generation, result, cx) {
                    Ok(file) => {
                        // Changes made while it was on its way are not lost.
                        if this.editor.as_ref().is_some_and(Editor::unsaved) {
                            this.leaving = Some(Leaving::For(Some(id)));
                        } else {
                            this.edit(Editor::open(file.id, file.version, &file.strategy));
                        }
                    }
                    Err(why) => this.shelf.fault = Some(why),
                }
                cx.notify();
            });
        }));
    }

    /// The strategy the engine answered with, or what to say.
    fn opened_file(
        &self,
        generation: u64,
        result: Result<Kept<OpenedStrategy>, LinkError>,
        cx: &mut Context<'_, Self>,
    ) -> Result<OpenedStrategy, String> {
        match result {
            Ok(Kept::Done(file)) => Ok(file),
            Ok(Kept::Refused(Some(why))) => Err(why),
            Ok(_) => Err(w::NOT_OPENED.to_owned()),
            Err(error) => {
                self.failed(generation, &error, cx);
                Err(w::NOT_OPENED.to_owned())
            }
        }
    }

    /// Does what the editor asked for.
    fn serve(&mut self, wants: Wants, cx: &mut Context<'_, Self>) {
        match wants {
            Wants::Nothing => {}
            Wants::Save => self.save_edited(cx),
            Wants::Versions => self.read_versions(cx),
            Wants::Version(number) => self.read_version(number, cx),
        }
    }

    fn read_versions(&mut self, cx: &mut Context<'_, Self>) {
        let reader = self.reader(cx);
        let Some(editor) = &mut self.editor else {
            return;
        };
        let (Some(reader), Some(id)) = (reader, editor.id) else {
            editor.versions = Versions::Closed;
            return;
        };
        let (generation, opened) = (reader.generation, self.opened);
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.strategy_versions(&reader.session, id) });
        self.fetch = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let versions = match result {
                    Ok(Kept::Done(list)) => Versions::Read(list.versions),
                    Ok(_) => Versions::Unread,
                    Err(error) => {
                        this.failed(generation, &error, cx);
                        Versions::Unread
                    }
                };
                if let Some(editor) = this.editor.as_mut().filter(|_| this.opened == opened)
                    && editor.versions == Versions::Reading
                {
                    editor.versions = versions;
                }
                cx.notify();
            });
        }));
    }

    /// Reads version `number` into the editor: one newer than the draft
    /// takes its place, an older one is a change to it.
    fn read_version(&mut self, number: i64, cx: &mut Context<'_, Self>) {
        let (Some(reader), Some(id)) = (
            self.reader(cx),
            self.editor.as_ref().and_then(|editor| editor.id),
        ) else {
            return;
        };
        let (generation, opened) = (reader.generation, self.opened);
        let job = cx.background_executor().spawn(async move {
            reader
                .client
                .strategy_file(&reader.session, id, Some(number))
        });
        self.fetch = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let read = this.opened_file(generation, result, cx);
                if let Some(editor) = this.editor.as_mut().filter(|_| this.opened == opened) {
                    match read {
                        Ok(file) if file.version > editor.version => {
                            *editor = Editor::open(file.id, file.version, &file.strategy);
                        }
                        Ok(file) => editor.put_version(file.version, &file.strategy),
                        Err(why) => editor.trouble = Some(why),
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Saves the strategy in the editor, once.
    fn save_edited(&mut self, cx: &mut Context<'_, Self>) {
        if self.change.is_some() {
            return;
        }
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let opened = self.opened;
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some(file) = editor.to_save().cloned() else {
            return;
        };
        editor.save = strategy_editor::Save::Saving;
        let (id, after) = (editor.id, editor.version);
        let generation = reader.generation;
        let sent = file.clone();
        let job = cx.background_executor().spawn(async move {
            match id {
                Some(id) => reader
                    .client
                    .change_strategy(&reader.session, id, after, &sent),
                None => reader
                    .client
                    .save_strategy(&reader.session, &new_body(&sent))
                    .map(|kept| match kept {
                        Kept::Done(saved) => Kept::Done(StrategyChange::Saved(saved)),
                        Kept::Refused(why) => Kept::Refused(why),
                        Kept::NotKept => Kept::NotKept,
                        Kept::Unknown => Kept::Unknown,
                    }),
            }
        });
        self.change = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.change = None;
                if let Err(error) = &result {
                    this.failed(generation, error, cx);
                }
                if let Some(editor) = this.editor.as_mut().filter(|_| this.opened == opened) {
                    answer_save(editor, &file, result);
                }
                this.read_list(cx);
            });
        }));
    }

    fn page(&self, cx: &App) -> Page {
        let signed_in = self.link(cx).read(cx).reader().is_some();
        let mut b = Builder::window();
        let tester = self.tester.read(cx);
        b.menu(menu(
            self.place,
            self.editor.as_ref().map(Editor::name),
            tester.is_open(),
        ));
        match (self.leaving, &self.editor, self.place, &self.outcome) {
            (Some(leaving), Some(editor), ..) => leaving.page(editor.name(), &mut b),
            (_, Some(editor), Place::Editor, _) => editor.page(&mut b, signed_in, self.height),
            (_, _, Place::Test, _) if signed_in => tester.page(&mut b),
            (_, _, Place::Test, _) => {
                b.place("test");
                needs_engine(&mut b);
            }
            (_, _, Place::Running, _) if signed_in => self.runner.read(cx).page(&mut b),
            (_, _, Place::Running, _) => {
                b.place("running");
                needs_engine(&mut b);
            }
            (_, _, Place::Ready, _) if signed_in => self.ready.read(cx).page(&mut b),
            (_, _, Place::Record, _) if signed_in => self.record.read(cx).page(&mut b),
            (_, _, Place::Options, _) if signed_in => self.options.read(cx).page(&mut b),
            (_, _, Place::Ready | Place::Record | Place::Options, _) => {
                b.place("needs-engine");
                needs_engine(&mut b);
            }
            (_, _, Place::Overnight, _) if signed_in => self.overnight.read(cx).page(&mut b),
            (_, _, Place::Overnight, _) => {
                b.place("overnight");
                needs_engine(&mut b);
            }
            (_, _, Place::Import, Some(outcome)) => outcome.page(&mut b, signed_in),
            (_, _, Place::Import, None) => match &self.draft {
                Some((ask, _)) => ask.read(cx).page(&mut b, cx),
                None => self.form.page(&mut b),
            },
            (_, _, Place::Saved | Place::Editor, _) => self.shelf.page(&mut b),
        }
        b.finish()
    }

    /// Shows the test page for `target`.
    fn test(&mut self, name: String, target: Target, cx: &mut Context<'_, Self>) {
        self.place = Place::Test;
        self.tester
            .update(cx, |tester, cx| tester.open(name, target, cx));
    }

    /// The script as it was given.
    fn script_text(&self) -> String {
        self.outcome.as_ref().map_or_else(
            || self.form.script.text.clone(),
            |outcome| outcome.reading.source.clone(),
        )
    }

    /// Goes on with what waited for the unsaved changes, without them.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        match self.leaving.take() {
            Some(Leaving::For(id)) => {
                self.editor = None;
                self.open_now(id, cx);
            }
            Some(Leaving::Close) => window.remove_window(),
            None => {}
        }
    }

    fn press(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        // Going anywhere else is going on with the draft.
        if id != press::DISCARD {
            self.leaving = None;
        }
        if let Some(id) = id.strip_prefix(strategy_editor::PREFIX) {
            let wants = self
                .editor
                .as_mut()
                .map_or(Wants::Nothing, |editor| editor.press(id));
            self.serve(wants, cx);
        } else if id.starts_with(draft_ask::PREFIX) {
            let ask = self.draft.as_ref().map(|(ask, _)| ask.clone());
            let wants = ask.map(|ask| ask.update(cx, |ask, cx| ask.press(id, cx)));
            if wants == Some(draft_ask::Wants::Studio) {
                self.desk.update(cx, |desk, cx| desk.open_studio(cx));
            }
        } else if let Some(id) = id.strip_prefix(strategy_tester::PREFIX) {
            let action = Action::Press { id: id.to_owned() };
            self.tester.update(cx, |tester, cx| tester.act(action, cx));
        } else if let Some(id) = id.strip_prefix(strategy_runner::PREFIX) {
            let action = Action::Press { id: id.to_owned() };
            self.runner.update(cx, |runner, cx| runner.act(action, cx));
        } else if let Some(id) = id.strip_prefix(press::START_SAVED) {
            if let Some((id, name)) = self.shelf.find(id) {
                self.place = Place::Running;
                self.runner
                    .update(cx, |runner, cx| runner.open(id, name, cx));
            }
        } else if let Some(id) = id.strip_prefix(ready_strategies::PREFIX) {
            let action = Action::Press { id: id.to_owned() };
            self.ready.update(cx, |page, cx| page.act(action, cx));
        } else if let Some(id) = id.strip_prefix(strategy_record::PREFIX) {
            let action = Action::Press { id: id.to_owned() };
            self.record.update(cx, |page, cx| page.act(&action, cx));
        } else if let Some(id) = id.strip_prefix(option_tester::PREFIX) {
            let action = Action::Press { id: id.to_owned() };
            self.options.update(cx, |page, cx| page.act(action, cx));
        } else if let Some(id) = id.strip_prefix(press::RECORD) {
            if let Some((id, name)) = self.shelf.find(id) {
                self.place = Place::Record;
                self.record.update(cx, |page, cx| page.open(id, name, cx));
            }
        } else if let Some(id) = id.strip_prefix(overnight::PREFIX) {
            let action = Action::Press { id: id.to_owned() };
            self.overnight.update(cx, |page, cx| page.act(action, cx));
        } else if let Some(id) = id.strip_prefix(press::TEST_SAVED) {
            if let Some((id, name)) = self.shelf.find(id) {
                self.test(name, Target::Saved(id), cx);
            }
        } else if let Some(id) = id.strip_prefix(press::CHANGE_SAVED) {
            if let Ok(id) = id.parse() {
                self.open(Some(id), cx);
            }
        } else if let Some(code) = id.strip_prefix(press::PLATFORM) {
            self.form.platform = Origin::from_code(code);
        } else if let Some(code) = id.strip_prefix(press::CANDLE) {
            if let Some(candle) = CandleSize::from_code(code) {
                self.form.candle = candle;
            }
        } else if let Some(i) = id.strip_prefix(press::GROUP) {
            if let Some(open) = self
                .outcome
                .as_mut()
                .zip(i.parse::<usize>().ok())
                .and_then(|(outcome, i)| outcome.open.get_mut(i))
            {
                *open = !*open;
            }
        } else if let Some(line) = id.strip_prefix(press::LINE) {
            if let Some(outcome) = &mut self.outcome {
                outcome.shown = line.parse().ok();
            }
        } else if let Some(id) = id.strip_prefix(press::REMOVE) {
            if let Some((id, name)) = self.shelf.find(id) {
                self.keep(id, name, false, cx);
            }
        } else {
            match id {
                press::IMPORT => self.place = Place::Import,
                press::SAVED => {
                    self.place = Place::Saved;
                    self.read_list(cx);
                }
                press::EDITOR | press::KEEP => self.place = Place::Editor,
                press::NEW => self.open(None, cx),
                press::TESTER => self.place = Place::Test,
                press::OPTIONS => self.place = Place::Options,
                press::READY => {
                    self.place = Place::Ready;
                    self.ready.update(cx, ReadyPage::show);
                }
                press::RUNNING => {
                    self.place = Place::Running;
                    self.runner.update(cx, |runner, _| runner.home());
                }
                press::OVERNIGHT => {
                    self.place = Place::Overnight;
                    self.read_list(cx);
                }
                press::TEST_THIS => {
                    let found = self.outcome.as_ref().and_then(|outcome| {
                        let missing = match outcome.reading.verdict() {
                            Verdict::Blocked(n) => n,
                            _ => 0,
                        };
                        Some((outcome.target()?, missing))
                    });
                    if let Some(((name, target), missing)) = found {
                        self.test(name, target, cx);
                        self.tester.update(cx, |tester, _| tester.missing = missing);
                    }
                }
                press::TEST_SCRIPT => {
                    let target = Target::Script(self.script_text(), self.form.candle);
                    self.test(tw::YOUR_SCRIPT.to_owned(), target, cx);
                }
                press::DISCARD => self.leave(window, cx),
                press::OPEN_FILE => self.open_file(cx),
                press::PASTE => {
                    self.form.forget_file();
                    self.form.script.put(String::new());
                }
                press::CONVERT => self.convert(cx),
                press::CHANGE if self.change.is_none() => {
                    self.outcome = None;
                    self.draft = None;
                }
                press::SAVE => self.save(cx),
                press::OPEN_SYSTEM => self
                    .desk
                    .update(cx, |desk, cx| desk.open_settings_at(Section::System, cx)),
                press::AGAIN => self.read_list(cx),
                press::UNDO => {
                    if let Some((id, name)) = self.shelf.removed.clone() {
                        self.keep(id, name, true, cx);
                    }
                }
                _ => {}
            }
        }
        // The page of those at work reads the engine only while it shows.
        let showing = self.place == Place::Running;
        self.runner
            .update(cx, |runner, cx| runner.show(showing, cx));
        // Its page reads the engine only while it shows.
        let showing = self.place == Place::Overnight;
        self.overnight.update(cx, |page, cx| page.show(showing, cx));
        cx.notify();
    }
}

impl ScreenPanel for StrategiesView {
    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(self.page(cx)))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, text } => match id.as_str() {
                press::SCRIPT => self.form.typed(text),
                press::STEP => self.form.step.text = text,
                press::NAME => {
                    if let Some(outcome) = &mut self.outcome {
                        outcome.name.text = text;
                    }
                }
                id if id.starts_with(strategy_tester::PREFIX) => {
                    let id = id[strategy_tester::PREFIX.len()..].to_owned();
                    let action = Action::Field { id, text };
                    self.tester.update(cx, |tester, cx| tester.act(action, cx));
                }
                id if id.starts_with(strategy_runner::PREFIX) => {
                    let id = id[strategy_runner::PREFIX.len()..].to_owned();
                    let action = Action::Field { id, text };
                    self.runner.update(cx, |runner, cx| runner.act(action, cx));
                }
                id if id.starts_with(option_tester::PREFIX) => {
                    let id = id[option_tester::PREFIX.len()..].to_owned();
                    let action = Action::Field { id, text };
                    self.options.update(cx, |page, cx| page.act(action, cx));
                }
                id if id.starts_with(overnight::PREFIX) => {
                    let id = id[overnight::PREFIX.len()..].to_owned();
                    let action = Action::Field { id, text };
                    self.overnight.update(cx, |page, cx| page.act(action, cx));
                }
                id => {
                    if let Some((id, editor)) = id
                        .strip_prefix(strategy_editor::PREFIX)
                        .zip(self.editor.as_mut())
                    {
                        editor.field(id, text);
                        cx.notify();
                    }
                }
            },
            Action::Press { id } => self.press(&id, window, cx),
            Action::Check { id, on } => {
                if let Some(id) = id.strip_prefix(overnight::PREFIX) {
                    let action = Action::Check {
                        id: id.to_owned(),
                        on,
                    };
                    self.overnight.update(cx, |page, cx| page.act(action, cx));
                } else if let Some(id) = id.strip_prefix(ready_strategies::PREFIX) {
                    let action = Action::Check {
                        id: id.to_owned(),
                        on,
                    };
                    self.ready.update(cx, |page, cx| page.act(action, cx));
                }
            }
            _ => {}
        }
    }
}

impl Focusable for StrategiesView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for StrategiesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.height = f32::from(window.viewport_size().height);
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        self.mount = mount;
        let content = div()
            .id("strategies")
            .key_context(STRATEGIES_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &CloseStrategies, window, cx| {
                if this.may_close(cx) {
                    window.remove_window();
                }
            }))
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

    const CROSS: &str =
        include_str!("../../../../crates/strategy-import/tests/pine/ema_cross.pine");

    fn outcome(more: &str) -> Outcome {
        let mut form = Form::default();
        form.script.text = format!("{CROSS}{more}");
        Outcome::new(reading(&form))
    }

    fn reading(form: &Form) -> Reading {
        match import_view::read(&form.ask()) {
            Ok(Answer::Read(reading)) => *reading,
            other => panic!("not read: {other:?}"),
        }
    }

    fn text(text: &str) -> Found {
        Found {
            text: text.to_owned(),
            source: None,
            notes: Vec::new(),
        }
    }

    fn page(draw: impl FnOnce(&mut Builder)) -> Page {
        let mut b = Builder::window();
        draw(&mut b);
        b.finish()
    }

    fn find<'a>(page: &'a Page, id: &str) -> Option<&'a Part> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    fn buttons(page: &Page) -> Vec<String> {
        page.blocks
            .iter()
            .filter_map(|b| match &b.part {
                Part::Controls { controls } => Some(controls),
                _ => None,
            })
            .flatten()
            .filter_map(|c| match c {
                Control::Button { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn what_blocks_starting_is_open_and_shown_and_the_rest_is_folded() {
        let outcome = outcome("strategy.risk.max_position_size(3)\n");
        let script = outcome.script();
        assert_eq!(script.groups[0].title, w::MARK_BLOCKED);
        assert!(script.groups[0].open && !script.groups[0].items.is_empty());
        let last = script.groups.last().expect("groups");
        assert_eq!(last.title, w::MARK_SAME);
        assert!(!last.open && last.items.is_empty());
        assert_eq!(script.shown, Some(11));
        assert_eq!(script.lines[10].tone, Tone::Bad);
        let shown = page(|b| outcome.page(b, true));
        assert!(matches!(
            find(&shown, "title"),
            Some(Part::Title { text }) if *text == w::blocked(1)
        ));
    }

    #[::core::prelude::v1::test]
    fn a_blocked_import_can_be_saved_and_nothing_offers_to_start_one() {
        for more in ["", "strategy.risk.max_position_size(3)\n"] {
            let shown = page(|b| outcome(more).page(b, true));
            assert_eq!(
                buttons(&shown),
                [press::CHANGE, press::TEST_THIS, press::SAVE]
            );
        }
        // Signed out, the outcome still shows, with the way to sign in.
        let shown = page(|b| outcome("").page(b, false));
        assert!(find(&shown, "script").is_some());
        assert_eq!(buttons(&shown), [press::CHANGE, press::OPEN_SYSTEM]);
    }

    #[::core::prelude::v1::test]
    fn a_draft_never_reads_as_flinttrade_s_own_work() {
        for more in ["", "strategy.risk.max_position_size(3)\n"] {
            let mut drafted = outcome(more);
            let mut reading = Reading::clone(&drafted.reading);
            reading.report.is_draft = true;
            reading.platform = Origin::from_code("excel").expect("known");
            drafted.reading = Arc::new(reading);
            let shown = serde_json::to_string(&page(|b| drafted.page(b, true))).expect("json");
            assert!(shown.contains(&w::drafted_from(w::EXCEL)));
            assert!(!shown.contains(w::SAME));
            assert_eq!(shown.contains(w::DRAFT_UNPROVEN), more.is_empty());
        }
    }

    #[::core::prelude::v1::test]
    fn a_workbook_stays_one_until_the_box_is_emptied() {
        let mut form = Form::default();
        form.opened(
            "a.xlsx",
            Found {
                source: Some(import_view::Source::Excel),
                ..text("A1 = 1")
            },
        );
        assert_eq!(form.ask().platform, Origin::from_code("excel"));
        form.typed("A1 = 2".to_owned());
        assert_eq!(form.ask().platform, Origin::from_code("excel"));
        form.typed(String::new());
        assert_eq!(form.ask().platform, None);
    }

    #[::core::prelude::v1::test]
    fn a_long_file_is_kept_whole_and_not_put_in_the_box() {
        let mut form = Form::default();
        form.opened("short.pine", text(CROSS));
        assert!(find(&page(|b| form.page(b)), press::SCRIPT).is_some());
        let long = "a\n".repeat(MOST_IN_BOX);
        form.opened("long.pine", text(&long));
        let shown = page(|b| form.page(b));
        assert!(find(&shown, press::SCRIPT).is_none());
        assert!(matches!(
            find(&shown, "file"),
            Some(Part::Heading { text, .. }) if text == "long.pine, 1,00,000 lines"
        ));
        assert_eq!(form.ask().source, long);
    }

    #[::core::prelude::v1::test]
    fn a_file_that_is_not_text_or_too_long_is_refused_in_words() {
        let folder = std::env::temp_dir().join(format!("desk-import-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        let write = |name: &str, bytes: &[u8]| {
            let path = folder.join(name);
            std::fs::write(&path, bytes).expect("write");
            path
        };
        assert_eq!(
            read_file(&write("a.pine", b"plot(close)")),
            Ok(("a.pine".to_owned(), text("plot(close)")))
        );
        assert_eq!(
            read_file(&write("b", &[0xff, 0xfe, 0x00])),
            Err(w::NOT_TEXT)
        );
        assert_eq!(read_file(&write("d.ex5", b"EX5")), Err(w::COMPILED));
        assert_eq!(
            read_file(&write("c", &vec![b'a'; MOST_BYTES + 1])),
            Err(w::TOO_LONG)
        );
        std::fs::remove_dir_all(&folder).expect("tidy");
    }

    #[::core::prelude::v1::test]
    fn the_saved_list_says_where_each_came_from_and_offers_practice_only() {
        let saved = |id, platform: Option<&str>| SavedStrategy {
            id,
            name: format!("Strategy {id}"),
            latest: 2,
            platform: platform.map(str::to_owned),
            created_ms: 0,
            updated_ms: 1_798_000_000_000,
        };
        let shelf = Shelf {
            list: List::Read(vec![
                saved(7, Some("pine")),
                saved(3, None),
                saved(2, Some("excel")),
            ]),
            ..Shelf::default()
        };
        let shown = page(|b| shelf.page(b));
        let Some(Part::Table { table }) = find(&shown, "list") else {
            panic!("the list");
        };
        assert_eq!(table.rows[0][1].text, w::PINE);
        assert_eq!(table.rows[1][1].text, w::MADE_HERE);
        assert_eq!(table.rows[2][1].text, w::drafted_from(w::EXCEL));
        assert_eq!(table.rows[0][4].press.as_deref(), Some("begin:7"));
        assert_eq!(table.rows[0][5].press.as_deref(), Some("told:7"));
        assert_eq!(table.rows[0][6].press.as_deref(), Some("change:7"));
        assert_eq!(table.rows[0][7].press.as_deref(), Some("try:7"));
        assert_eq!(table.rows[0][8].press.as_deref(), Some("remove:7"));
        assert_eq!(table.rows[0].len(), 9);
        assert!(w::SAVED_DETAIL.contains("Practice"));
        assert_eq!(buttons(&shown), [press::NEW]);
    }

    #[::core::prelude::v1::test]
    fn an_engine_that_keeps_none_is_told_apart_from_an_empty_list() {
        let at = |list| {
            let shelf = Shelf {
                list,
                ..Shelf::default()
            };
            page(|b| shelf.page(b))
        };
        assert!(find(&at(List::NotKept), "not-kept").is_some());
        assert_eq!(
            buttons(&at(List::Read(Vec::new()))),
            [press::NEW, press::IMPORT]
        );
        assert_eq!(buttons(&at(List::Idle)), [press::OPEN_SYSTEM]);
    }

    #[::core::prelude::v1::test]
    fn every_answer_to_a_save_is_told_apart_in_the_editor() {
        use flinttrade_view::engine::StrategySaved;
        use strategy_editor::Save;
        let answered = |result| {
            let mut editor = Editor::new();
            editor.save = Save::Saving;
            let file = StrategyFile::new("New strategy", CandleSize::Minutes(5));
            answer_save(&mut editor, &file, result);
            (editor.id, editor.save)
        };
        let saved = StrategyChange::Saved(StrategySaved { id: 4, version: 1 });
        assert_eq!(
            answered(Ok(Kept::Done(saved))),
            (Some(4), Save::Done(ew::saved_version(1)))
        );
        let newer = StrategyChange::Newer(3);
        assert_eq!(answered(Ok(Kept::Done(newer))).1, Save::Newer(3));
        assert_eq!(answered(Ok(Kept::Unknown)), (None, Save::Unknown));
        for result in [Ok(Kept::NotKept), Err(LinkError::NotRunning)] {
            assert!(matches!(answered(result), (None, Save::Refused(_))));
        }
    }

    #[::core::prelude::v1::test]
    fn leaving_unsaved_changes_is_the_persons_choice() {
        for (leaving, words) in [
            (Leaving::For(None), ew::DISCARD),
            (Leaving::Close, ew::CLOSE_ANYWAY),
        ] {
            let shown = page(|b| leaving.page("Cross", b));
            assert_eq!(buttons(&shown), [press::KEEP, press::DISCARD]);
            assert!(serde_json::to_string(&shown).expect("json").contains(words));
        }
    }
}
