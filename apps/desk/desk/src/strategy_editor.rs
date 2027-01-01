//! One strategy in the Strategies window's editor: its blocks, the boxes of
//! the block chosen, its code, and where its save stands.
//!
//! What a change does is worked out in
//! [`flinttrade_desk_core::strategy_edit`]. The window saves and reads
//! versions. Nothing here starts a strategy or sends an order.

use std::collections::HashMap;

use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::strategy_edit::{Draft, Known, Line, New, Row, Slot, Takes, place};
use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Column, Table},
    page::{Control, Field, Look, Part},
    workbench::{
        BlockRow, BoxLine, CodeBox, CodeMistake, Inspector, Side, Slot as Shown, SlotKind, Word,
        Workbench,
    },
};
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::CandleSize;
use flinttrade_view::en_in;
use flinttrade_view::engine::StrategyVersion;
use flinttrade_view::words::{strategies, strategy_editor as w};

use crate::page::{Builder, button, column, note, tab};

/// What the editor's presses and boxes start with.
pub const PREFIX: &str = "edit:";

/// What the editor posts, after [`PREFIX`].
mod press {
    pub const CODE: &str = "code";
    pub const BOX: &str = "box|";
    pub const BLOCK: &str = "block:";
    pub const ADD: &str = "add:";
    pub const DROP: &str = "drop:";
    pub const WORD: &str = "word:";
    pub const CARET: &str = "caret:";
    pub const MISTAKE: &str = "mistake:";
    pub const CONDITION: &str = "condition";
    pub const REMOVE: &str = "remove";
    pub const UP: &str = "up";
    pub const DOWN: &str = "down";
    pub const UNDO: &str = "undo";
    pub const REDO: &str = "redo";
    pub const SIDE_BLOCK: &str = "side:block";
    pub const SIDE_CODE: &str = "side:code";
    pub const SAVE: &str = "save";
    pub const SAVE_MINE: &str = "save-mine";
    pub const VERSIONS: &str = "versions";
    pub const BACK: &str = "back";
    pub const OPEN: &str = "open:";
}

/// What the window does for the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wants {
    /// Nothing more.
    Nothing,
    /// Save it.
    Save,
    /// Read its versions.
    Versions,
    /// Read this version into the editor.
    Version(i64),
}

/// Where its save stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Save {
    /// Nothing on its way.
    #[default]
    Ready,
    /// On its way.
    Saving,
    /// Good news.
    Done(String),
    /// Not saved, and why.
    Refused(Vec<String>),
    /// Whether it was saved is not known.
    Unknown,
    /// Not saved: this newer version was.
    Newer(i64),
}

/// Its versions, as last read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Versions {
    /// Not on show.
    #[default]
    Closed,
    /// Being read.
    Reading,
    /// They could not be read.
    Unread,
    /// The newest first.
    Read(Vec<StrategyVersion>),
}

/// The right side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beside {
    Block,
    Code,
}

/// A box as it was typed, which may not be a value yet.
#[derive(Debug, Clone, Default)]
struct Typed {
    text: String,
    error: Option<String>,
    reset: u64,
}

/// The editor.
pub struct Editor {
    /// Its number once saved.
    pub id: Option<i64>,
    /// The version a save comes after.
    pub version: i64,
    draft: Draft,
    chosen: String,
    beside: Beside,
    /// Moves when every box takes its text again.
    reset: u64,
    /// The last value given to a box's reset, so none is used twice.
    tick: u64,
    typed: HashMap<(String, String), Typed>,
    /// The value box typed in last.
    last: Option<(String, String)>,
    /// The line the code shows.
    shown: Option<usize>,
    /// Why the last press did nothing.
    fault: Option<String>,
    /// Where its save stands.
    pub save: Save,
    /// Its versions.
    pub versions: Versions,
    /// What went wrong reading a version.
    pub trouble: Option<String>,
}

impl Editor {
    /// Opens a saved strategy.
    #[must_use]
    pub fn open(id: i64, version: i64, file: &StrategyFile) -> Self {
        Self::on(Some(id), version, file)
    }

    /// Starts one, with nothing in it.
    #[must_use]
    pub fn new() -> Self {
        Self::on(
            None,
            0,
            &StrategyFile::new(w::NEW_NAME, CandleSize::Minutes(5)),
        )
    }

    fn on(id: Option<i64>, version: i64, file: &StrategyFile) -> Self {
        Self {
            id,
            version,
            draft: Draft::open(file),
            chosen: if file.rules.is_empty() {
                place::ABOUT.to_owned()
            } else {
                "/rules/0".to_owned()
            },
            beside: Beside::Block,
            reset: 0,
            tick: 0,
            typed: HashMap::new(),
            last: None,
            shown: None,
            fault: None,
            save: Save::Ready,
            versions: Versions::Closed,
            trouble: None,
        }
    }

    /// Its name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.draft.file().name
    }

    /// Whether leaving it would lose something.
    #[must_use]
    pub fn unsaved(&self) -> bool {
        self.draft.changed()
    }

    /// What a save sends; `None` while there is nothing to save, a mistake,
    /// or a save on its way. A box with a mistake holds a save back too: the
    /// draft still has what the box last held, which is not what it shows.
    #[must_use]
    pub fn to_save(&self) -> Option<&StrategyFile> {
        let anything = self.id.is_none() || self.draft.changed();
        let mistaken = self.typed.values().any(|typed| typed.error.is_some());
        if !anything || mistaken || self.save == Save::Saving {
            return None;
        }
        self.draft.to_save()
    }

    /// `file` was saved as version `version` of strategy `id`.
    pub fn saved(&mut self, id: i64, version: i64, file: &StrategyFile) {
        self.id = Some(id);
        self.version = version;
        self.draft.was_saved(file);
        self.save = Save::Done(w::saved_version(version));
    }

    /// Puts an older version in the editor, over what is there. Undo takes
    /// it back.
    pub fn put_version(&mut self, number: i64, file: &StrategyFile) {
        self.versions = Versions::Closed;
        self.draft.put(file);
        self.save = if self.draft.changed() {
            Save::Done(w::opened_version(number))
        } else {
            Save::Ready
        };
        self.redraw();
    }

    /// Every box takes its text again, and the block chosen is one there is.
    fn redraw(&mut self) {
        self.tick += 1;
        self.reset = self.tick;
        self.typed.clear();
        self.last = None;
        self.shown = None;
        while !self.draft.has(&self.chosen) {
            self.chosen = around(&self.chosen);
        }
    }

    fn done(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.fault = None;
                self.redraw();
                if self.beside == Beside::Code {
                    self.shown = self.draft.line_of(&self.chosen);
                }
            }
            Err(why) => self.fault = Some(why).filter(|why| !why.is_empty()),
        }
        self.settle();
    }

    /// A change that made or moved a block, which is then the one chosen.
    fn moved(&mut self, result: Result<String, String>) {
        let result = result.map(|place| self.chosen = place);
        self.done(result);
    }

    /// News of the last save goes once something else is done.
    fn settle(&mut self) {
        self.trouble = None;
        if self.save != Save::Saving {
            self.save = Save::Ready;
        }
    }

    /// Takes what was typed in box `id`, without [`PREFIX`].
    pub fn field(&mut self, id: &str, text: String) {
        if id == press::CODE {
            self.draft.type_code(text);
            self.fault = None;
            self.settle();
            return;
        }
        let Some((place, slot)) = id
            .strip_prefix(press::BOX)
            .and_then(|rest| rest.split_once('|'))
        else {
            return;
        };
        let (place, slot) = (place.to_owned(), slot.to_owned());
        let takes = self
            .draft
            .boxes(&place)
            .into_iter()
            .flat_map(|line| line.slots)
            .find(|known| known.id == slot)
            .map(|slot| slot.takes);
        match takes {
            Some(Takes::Choice(_)) => {
                let result = self.draft.set(&place, &slot, &text);
                self.done(result);
            }
            Some(takes) => {
                let reset = self
                    .typed
                    .get(&(place.clone(), slot.clone()))
                    .map_or(self.reset, |typed| typed.reset);
                self.type_box(place, slot, text, reset, takes == Takes::Value);
            }
            None => {}
        }
    }

    fn type_box(&mut self, place: String, slot: String, text: String, reset: u64, value: bool) {
        let error = self.draft.set(&place, &slot, &text).err();
        let at = (place, slot);
        if value {
            self.last = Some(at.clone());
        }
        self.typed.insert(at, Typed { text, error, reset });
        self.fault = None;
        self.settle();
    }

    /// Does what `id`, without [`PREFIX`], asks for.
    pub fn press(&mut self, id: &str) -> Wants {
        self.trouble = None;
        if let Some(place) = id.strip_prefix(press::BLOCK) {
            self.choose(place);
        } else if let Some(line) = id.strip_prefix(press::CARET) {
            self.shown = None;
            if let Some(place) = line
                .parse()
                .ok()
                .and_then(|line| self.draft.place_at(line))
                .map(str::to_owned)
                && self.draft.has(&place)
            {
                self.chosen = place;
            }
        } else if let Some(at) = id.strip_prefix(press::MISTAKE) {
            self.shown = at
                .parse::<usize>()
                .ok()
                .and_then(|at| self.draft.mistakes().get(at)?.line);
        } else if let Some(at) = id.strip_prefix(press::ADD) {
            if let Some(new) = at
                .parse()
                .ok()
                .and_then(|at: usize| self.can_add().get(at).copied())
            {
                let result = self.draft.add(new, Some(&self.chosen));
                self.moved(result);
            }
        } else if let Some(at) = id.strip_prefix(press::DROP) {
            if let Ok(at) = at.parse() {
                let result = self.draft.drop_condition(&self.chosen, at);
                self.done(result);
            }
        } else if let Some(name) = id.strip_prefix(press::WORD) {
            self.use_word(name);
        } else if let Some(number) = id.strip_prefix(press::OPEN) {
            return number
                .parse()
                .map_or(Wants::Nothing, |number| self.want(number));
        } else {
            return self.press_named(id);
        }
        Wants::Nothing
    }

    /// Asks for version `number`. One saved after this draft was opened takes
    /// its place, so with changes here the person says which to keep first.
    fn want(&mut self, number: i64) -> Wants {
        let told = matches!(self.save, Save::Newer(_));
        if number > self.version && self.draft.changed() && !told {
            self.save = Save::Newer(number);
            self.versions = Versions::Closed;
            return Wants::Nothing;
        }
        Wants::Version(number)
    }

    fn press_named(&mut self, id: &str) -> Wants {
        match id {
            press::CONDITION => {
                let result = self.draft.add_condition(&self.chosen);
                self.done(result);
            }
            press::REMOVE => {
                let result = self.draft.remove(&self.chosen);
                self.done(result);
            }
            press::UP | press::DOWN => {
                let result = self.draft.shift(&self.chosen, id == press::UP);
                self.moved(result);
            }
            press::UNDO => {
                self.draft.undo();
                self.done(Ok(()));
            }
            press::REDO => {
                self.draft.redo();
                self.done(Ok(()));
            }
            press::SIDE_BLOCK => {
                self.beside = Beside::Block;
                self.redraw();
            }
            press::SIDE_CODE => {
                self.beside = Beside::Code;
                self.redraw();
                self.shown = self.draft.line_of(&self.chosen);
            }
            press::SAVE => return Wants::Save,
            press::SAVE_MINE => {
                if let Save::Newer(latest) = self.save {
                    self.version = latest;
                    self.save = Save::Ready;
                    return Wants::Save;
                }
            }
            press::VERSIONS => {
                self.versions = Versions::Reading;
                return Wants::Versions;
            }
            press::BACK => self.versions = Versions::Closed,
            _ => {}
        }
        Wants::Nothing
    }

    fn choose(&mut self, place: &str) {
        if !self.draft.has(place) {
            return;
        }
        place.clone_into(&mut self.chosen);
        self.fault = None;
        self.redraw();
        if self.beside == Beside::Code {
            self.shown = self.draft.line_of(place);
        }
    }

    /// The value box a word goes in: the one typed in last, or the first.
    fn word_box(&self) -> Option<(String, String, String)> {
        let slots: Vec<Slot> = self
            .draft
            .boxes(&self.chosen)
            .into_iter()
            .flat_map(|line| line.slots)
            .filter(|slot| slot.takes == Takes::Value)
            .collect();
        let slot = slots
            .iter()
            .find(|slot| {
                self.last
                    .as_ref()
                    .is_some_and(|(place, last)| *place == self.chosen && *last == slot.id)
            })
            .or_else(|| slots.first())?;
        let text = self
            .typed
            .get(&(self.chosen.clone(), slot.id.clone()))
            .map_or_else(|| slot.value.clone(), |typed| typed.text.clone());
        Some((self.chosen.clone(), slot.id.clone(), text))
    }

    /// Puts a word in place of the one being typed.
    fn use_word(&mut self, name: &str) {
        let (Some((place, slot, text)), Some(known)) = (
            self.word_box(),
            self.draft
                .known()
                .into_iter()
                .find(|known| known.name == name),
        ) else {
            return;
        };
        let kept = &text[..text.len() - being_typed(&text).len()];
        let text = format!("{kept}{}", known.insert);
        self.tick += 1;
        self.type_box(place, slot, text, self.tick, true);
    }

    /// The words for the box being typed in: those that go on from what is
    /// there, or all of them.
    fn words(&self) -> Vec<Word> {
        let Some((_, _, text)) = self.word_box() else {
            return Vec::new();
        };
        let known = self.draft.known();
        let typed = being_typed(&text);
        let word = |known: &Known| Word {
            id: format!("{PREFIX}{}{}", press::WORD, known.name),
            name: known.name.clone(),
            insert: known.insert.clone(),
            help: known.help.clone(),
        };
        let whole = typed.is_empty() || known.iter().any(|known| known.name == typed);
        let going_on: Vec<Word> = known
            .iter()
            .filter(|known| !whole && known.name.starts_with(typed))
            .map(word)
            .collect();
        if going_on.is_empty() {
            known.iter().map(word).collect()
        } else {
            going_on
        }
    }

    fn can_add(&self) -> Vec<New> {
        let mut can = self.draft.also(&self.chosen);
        can.extend(New::ALWAYS);
        can
    }

    /// Draws it, `height` points tall in all.
    pub fn page(&self, b: &mut Builder, signed_in: bool, height: f32) {
        b.place("editor").heading(
            "title",
            self.name(),
            Some(if self.id.is_none() {
                w::NEVER_SAVED.to_owned()
            } else {
                w::version(self.version)
            }),
        );
        if let Some(trouble) = &self.trouble {
            b.warning("trouble", trouble);
        }
        if self.versions != Versions::Closed {
            self.versions_page(b);
            return;
        }
        let saving = self.save == Save::Saving;
        let id = |id: &str| format!("{PREFIX}{id}");
        let mut row = vec![
            button(
                &id(press::SAVE),
                if saving {
                    strategies::SAVING
                } else {
                    strategies::SAVE
                },
                Look::Primary,
                !signed_in || self.to_save().is_none(),
            ),
            button(
                &id(press::UNDO),
                w::UNDO,
                Look::Outline,
                !self.draft.can_undo(),
            ),
            button(
                &id(press::REDO),
                w::REDO,
                Look::Outline,
                !self.draft.can_redo(),
            ),
        ];
        if self.id.is_some() && signed_in {
            row.push(button(
                &id(press::VERSIONS),
                w::VERSIONS,
                Look::Outline,
                saving,
            ));
        }
        row.push(self.news(signed_in));
        b.controls("editor-row", row);
        let mut left = height - 108.0;
        match &self.save {
            Save::Refused(why) => {
                b.small("not-saved", strategies::NOT_SAVED, Tone::Bad);
                for (i, words) in why.iter().take(4).enumerate() {
                    b.small(&format!("not-saved-{i}"), words, Tone::Bad);
                    left -= 24.0;
                }
                left -= 24.0;
            }
            Save::Newer(latest) => {
                b.warning("newer", w::newer(*latest)).controls(
                    "newer-row",
                    vec![
                        button(&id(press::SAVE_MINE), w::SAVE_MINE, Look::Outline, false),
                        button(
                            &format!("{PREFIX}{}{latest}", press::OPEN),
                            &w::open_newer(*latest),
                            Look::Outline,
                            false,
                        ),
                    ],
                );
                left -= 80.0;
            }
            Save::Unknown => {
                b.warning(
                    "save-unknown",
                    if self.id.is_some() {
                        w::SAVE_LOST
                    } else {
                        w::NEW_LOST
                    },
                );
                left -= 44.0;
            }
            Save::Ready | Save::Saving | Save::Done(_) => {}
        }
        b.add(
            "workbench",
            Part::Workbench {
                bench: Box::new(self.bench()),
                height: left.max(360.0),
            },
        );
    }

    /// The words beside the buttons.
    fn news(&self, signed_in: bool) -> Control {
        if let Save::Done(words) = &self.save {
            note(words, Tone::Good)
        } else if !signed_in {
            note(w::SIGNED_OUT, Tone::Warn)
        } else if self.draft.changed() {
            note(w::CHANGED, Tone::Warn)
        } else {
            note(strategies::SAVE_DETAIL, Tone::Muted)
        }
    }

    fn versions_page(&self, b: &mut Builder) {
        b.controls(
            "versions-back",
            vec![button(
                &format!("{PREFIX}{}", press::BACK),
                w::BACK,
                Look::Outline,
                false,
            )],
        );
        match &self.versions {
            Versions::Closed => {}
            Versions::Reading => {
                b.quiet("versions-reading", w::READING_VERSIONS);
            }
            Versions::Unread => {
                b.warning("versions-unread", w::VERSIONS_UNREAD);
            }
            Versions::Read(list) => {
                b.table("versions", versions_table(list))
                    .quiet("versions-detail", w::VERSIONS_DETAIL);
            }
        }
    }

    fn bench(&self) -> Workbench {
        let fine = self.draft.mistakes().is_empty();
        let id = |id: &str| format!("{PREFIX}{id}");
        let blocks = self
            .draft
            .rows()
            .into_iter()
            .map(|row| self.block(row))
            .collect();
        let also = self.draft.also(&self.chosen).len();
        let mut add = vec![note(w::ADD, Tone::Muted)];
        // What goes on from the question chosen stands with its boxes.
        add.extend(
            self.can_add()
                .iter()
                .enumerate()
                .skip(also)
                .map(|(i, new)| {
                    button(
                        &format!("{PREFIX}{}{i}", press::ADD),
                        new.words(),
                        Look::Outline,
                        !fine,
                    )
                }),
        );
        Workbench {
            blocks,
            add,
            tabs: vec![
                tab(
                    &id(press::SIDE_BLOCK),
                    w::BLOCK_TAB,
                    self.beside == Beside::Block,
                ),
                tab(
                    &id(press::SIDE_CODE),
                    w::CODE_TAB,
                    self.beside == Beside::Code,
                ),
            ],
            side: match self.beside {
                Beside::Block => Side::Block(self.inspector(fine)),
                Beside::Code => Side::Code(self.code()),
            },
        }
    }

    fn block(&self, row: Row) -> BlockRow {
        BlockRow {
            tone: if row.blocks {
                Tone::Bad
            } else if row.lead == w::BUY {
                Tone::Up
            } else if row.lead == w::SELL {
                Tone::Down
            } else if row.lead == w::NOTE {
                Tone::Muted
            } else {
                Tone::Plain
            },
            chosen: !row.place.is_empty() && row.place == self.chosen,
            id: (!row.place.is_empty()).then(|| format!("{PREFIX}{}{}", press::BLOCK, row.place)),
            depth: row.depth,
            lead: row.lead,
            detail: row.detail,
            comment: row.comment,
            heading: row.heading,
        }
    }

    fn inspector(&self, fine: bool) -> Inspector {
        let row = self
            .draft
            .rows()
            .into_iter()
            .find(|row| row.place == self.chosen);
        let blocked = row.as_ref().is_some_and(|row| row.blocks);
        let title = if self.chosen == place::ABOUT {
            w::ABOUT.to_owned()
        } else if self.chosen.starts_with("/settings/") {
            w::ADD_SETTING.to_owned()
        } else if self.chosen.starts_with("/calculations/") {
            w::VALUES.to_owned()
        } else if self.chosen.starts_with("/remembered/") {
            w::ADD_KEPT.to_owned()
        } else if self.chosen.starts_with("/lists/") {
            w::ADD_LIST.to_owned()
        } else {
            row.map(|row| row.lead).unwrap_or_default()
        };
        let lines = self
            .draft
            .boxes(&self.chosen)
            .into_iter()
            .enumerate()
            .map(|(at, line)| self.line(at, line, fine))
            .collect();
        Inspector {
            title,
            detail: if fine {
                self.fault
                    .clone()
                    .or_else(|| blocked.then(|| w::NOT_CONVERTED_DETAIL.to_owned()))
            } else {
                Some(w::FIX_CODE.to_owned())
            },
            lines,
            tools: if fine { self.tools() } else { Vec::new() },
            words_title: w::WORDS.to_owned(),
            words: if fine { self.words() } else { Vec::new() },
        }
    }

    fn line(&self, at: usize, line: Line, fine: bool) -> BoxLine {
        BoxLine {
            id: format!("{}|{at}", self.chosen),
            slots: line
                .slots
                .into_iter()
                .map(|slot| self.slot(slot, fine))
                .collect(),
            remove: line.condition.filter(|_| fine).map(|at| {
                (
                    format!("{PREFIX}{}{at}", press::DROP),
                    w::DROP_CONDITION.to_owned(),
                )
            }),
        }
    }

    fn slot(&self, slot: Slot, fine: bool) -> Shown {
        let typed = self.typed.get(&(self.chosen.clone(), slot.id.clone()));
        let kind = match slot.takes {
            Takes::Text | Takes::Value => SlotKind::Box {
                field: Field {
                    label: (!slot.label.is_empty()).then(|| slot.label.to_owned()),
                    value: Some(typed.map_or(slot.value, |typed| typed.text.clone())),
                    reset: typed.map_or(self.reset, |typed| typed.reset),
                    error: typed
                        .and_then(|typed| typed.error.as_deref())
                        .map(strategies::sentence),
                    code: slot.takes == Takes::Value,
                    readonly: !fine,
                    ..Field::default()
                },
            },
            Takes::Choice(options) => SlotKind::Pick {
                label: match (slot.label, slot.id.as_str()) {
                    ("", "join") => w::JOIN,
                    ("", "side") => w::SIDE,
                    ("", "size_in") => w::SIZE_IN,
                    ("", _) => w::COMPARE,
                    (label, _) => label,
                }
                .to_owned(),
                labelled: !slot.label.is_empty(),
                options: options
                    .into_iter()
                    .map(|(code, words)| (code.to_owned(), words.to_owned()))
                    .collect(),
                value: slot.value,
                disabled: !fine,
            },
            Takes::Nothing => SlotKind::Shown {
                label: slot.label.to_owned(),
                code: slot.id == "source",
                text: slot.value,
            },
        };
        Shown {
            id: format!("{PREFIX}{}{}|{}", press::BOX, self.chosen, slot.id),
            note: slot.note.map(str::to_owned),
            share: 1.0,
            kind,
        }
    }

    /// What can be done with the block chosen.
    fn tools(&self) -> Vec<Control> {
        let act =
            |id: &str, words: &str| button(&format!("{PREFIX}{id}"), words, Look::Outline, false);
        let mut tools = Vec::new();
        let also = self.draft.also(&self.chosen);
        if self
            .draft
            .boxes(&self.chosen)
            .iter()
            .any(|line| line.slots.iter().any(|slot| slot.id == "op:0"))
        {
            tools.push(act(press::CONDITION, w::ADD_CONDITION));
        }
        tools.extend(
            also.iter()
                .enumerate()
                .map(|(i, new)| act(&format!("{}{i}", press::ADD), new.words())),
        );
        for (id, words, up) in [
            (press::UP, w::MOVE_UP, true),
            (press::DOWN, w::MOVE_DOWN, false),
        ] {
            if self.draft.beside(&self.chosen, up).is_some() {
                tools.push(act(id, words));
            }
        }
        if self.draft.can_remove(&self.chosen) {
            tools.push(act(press::REMOVE, w::REMOVE));
        }
        tools
    }

    fn code(&self) -> CodeBox {
        CodeBox {
            id: format!("{PREFIX}{}", press::CODE),
            text: self.draft.code().to_owned(),
            reset: self.reset,
            shown: self.shown.and_then(|line| u32::try_from(line).ok()),
            caret: format!("{PREFIX}{}", press::CARET),
            mistakes: self
                .draft
                .mistakes()
                .iter()
                .enumerate()
                .map(|(i, mistake)| CodeMistake {
                    id: format!("{PREFIX}{}{i}", press::MISTAKE),
                    line: mistake.line.and_then(|line| u32::try_from(line).ok()),
                    at: mistake.line.map(w::at_line).unwrap_or_default(),
                    message: strategies::sentence(&mistake.message),
                })
                .collect(),
            words: self
                .draft
                .known_in_code()
                .into_iter()
                .map(|known| Word {
                    id: String::new(),
                    name: known.name,
                    insert: known.insert,
                    help: known.help,
                })
                .collect(),
        }
    }
}

/// The name at the end of `text` that is still being typed.
fn being_typed(text: &str) -> &str {
    let start = text
        .rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .map_or(0, |at| {
            at + text[at..].chars().next().map_or(1, char::len_utf8)
        });
    let word = &text[start..];
    // A number is not the start of a name.
    if word.starts_with(|c: char| c.is_ascii_digit()) {
        ""
    } else {
        word
    }
}

/// The block before `place` in its list, the one it stands in, or the
/// strategy itself.
fn around(place: &str) -> String {
    let Some((list, index)) = place.rsplit_once('/') else {
        return place::ABOUT.to_owned();
    };
    match index.parse::<usize>() {
        Ok(0) | Err(_) => match list.rfind("/action") {
            Some(at) if index.parse::<usize>().is_err() => list[..at].to_owned(),
            _ if list.contains('/') && list.len() > 1 && list != "/rules" => list.to_owned(),
            _ => place::ABOUT.to_owned(),
        },
        Ok(n) => format!("{list}/{}", n - 1),
    }
}

fn versions_table(list: &[StrategyVersion]) -> Table {
    Table {
        columns: vec![
            column(strategies::COL_VERSION, 160.0, false),
            column(strategies::COL_SAVED, 240.0, true),
            Column {
                end: true,
                ..column("", 90.0, false)
            },
        ],
        rows: list
            .iter()
            .map(|version| {
                vec![
                    Cell::plain(w::version(version.number)),
                    Cell::toned(
                        IstDateTime::from_unix_millis(version.saved_ms)
                            .map(en_in::date_time)
                            .unwrap_or_default(),
                        Tone::Muted,
                    ),
                    Cell {
                        text: w::OPEN.to_owned(),
                        press: Some(format!("{PREFIX}{}{}", press::OPEN, version.number)),
                        ..Cell::default()
                    },
                ]
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_strategy::code;

    const CROSS: &str = r#"strategy("Cross", candle="5m", holding="intraday")

quick = ema(close, 9)

def on_candle():
    if close > quick and new_day:
        buy(lots=1, stop=40)
    else:
        close_position()
"#;

    fn editor() -> Editor {
        Editor::open(7, 3, &code::read(CROSS).expect("a strategy"))
    }

    fn inspector(editor: &Editor) -> Inspector {
        match editor.bench().side {
            Side::Block(block) => block,
            Side::Code(_) => panic!("the boxes"),
        }
    }

    fn boxed(editor: &Editor, slot: &str) -> Field {
        inspector(editor)
            .lines
            .into_iter()
            .flat_map(|line| line.slots)
            .find(|shown| shown.id.ends_with(&format!("|{slot}")))
            .and_then(|shown| match shown.kind {
                SlotKind::Box { field } => Some(field),
                _ => None,
            })
            .expect("the box")
    }

    fn type_in(editor: &mut Editor, slot: &str, text: &str) {
        let id = format!("{}{}|{slot}", press::BOX, editor.chosen);
        editor.field(&id, text.to_owned());
    }

    #[::core::prelude::v1::test]
    fn a_box_keeps_what_is_typed_and_says_what_is_wrong() {
        let mut editor = editor();
        type_in(&mut editor, "right:0", "ema(close, ");
        let half = boxed(&editor, "right:0");
        assert_eq!(half.value.as_deref(), Some("ema(close, "));
        assert!(half.error.is_some());
        assert!(!editor.unsaved());
        // What is shown is never saved as something else.
        type_in(&mut editor, "right:0", "open");
        assert!(editor.to_save().is_some());
        type_in(&mut editor, "right:0", "open[");
        assert!(editor.to_save().is_none());
        type_in(&mut editor, "right:0", "ema(close,21)");
        let whole = boxed(&editor, "right:0");
        // It is not rewritten under the person's hands.
        assert_eq!(whole.value.as_deref(), Some("ema(close,21)"));
        assert_eq!((whole.error, whole.reset), (None, half.reset));
        assert!(editor.unsaved());
        // Another act writes every box as it is saved.
        editor.press(press::CONDITION);
        let after = boxed(&editor, "right:0");
        assert_eq!(after.value.as_deref(), Some("ema(close, 21)"));
        assert_ne!(after.reset, half.reset);
    }

    #[::core::prelude::v1::test]
    fn a_word_takes_the_place_of_the_one_being_typed() {
        let mut editor = editor();
        assert!(inspector(&editor).words.len() > 40);
        type_in(&mut editor, "right:0", "qui");
        let words = inspector(&editor).words;
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].name, "quick");
        type_in(&mut editor, "right:0", "2 * em");
        editor.press("word:ema");
        let field = boxed(&editor, "right:0");
        assert_eq!(field.value.as_deref(), Some("2 * ema("));
        assert_ne!(field.reset, editor.reset);
        assert_eq!(being_typed("close + 2"), "");
    }

    #[::core::prelude::v1::test]
    fn adding_removing_and_moving_keep_a_block_chosen() {
        let mut editor = editor();
        editor.press("block:/rules/0/action/if/do/0");
        let add = |editor: &Editor, new: New| {
            let at = editor.can_add().iter().position(|n| *n == new).expect("it");
            format!("add:{at}")
        };
        editor.press(&add(&editor, New::Cancel));
        assert_eq!(editor.chosen, "/rules/0/action/if/do/1");
        editor.press(press::UP);
        assert_eq!(editor.chosen, "/rules/0/action/if/do/0");
        editor.press(press::REMOVE);
        editor.press(press::REMOVE);
        assert_eq!(editor.chosen, "/rules/0");
        editor.press(press::REMOVE);
        assert_eq!(editor.chosen, place::ABOUT);
        for _ in 0..5 {
            editor.press(press::UNDO);
            assert!(editor.draft.has(&editor.chosen));
        }
        assert!(!editor.unsaved());
        // A value still used says why it stays.
        editor.press("block:/calculations/0");
        editor.press(press::REMOVE);
        assert!(inspector(&editor).detail.is_some());
    }

    #[::core::prelude::v1::test]
    fn the_code_and_the_blocks_follow_each_other() {
        let mut editor = editor();
        editor.press("block:/rules/0/action/if/do/0");
        editor.press(press::SIDE_CODE);
        assert_eq!(editor.code().shown, Some(7));
        editor.press("caret:3");
        assert_eq!(editor.chosen, "/calculations/0");
        assert_eq!(editor.code().shown, None);
        editor.field(press::CODE, CROSS.replace("ema(", "emma("));
        let code = editor.code();
        assert_eq!(code.mistakes[0].line, Some(3));
        assert!(editor.to_save().is_none());
        // Typing never puts text back in the box.
        assert_eq!(code.reset, editor.reset);
        assert!(editor.bench().add.iter().all(|control| match control {
            Control::Button { disabled, .. } => *disabled,
            _ => true,
        }));
    }

    #[::core::prelude::v1::test]
    fn a_newer_version_is_never_saved_over_unasked() {
        let mut editor = editor();
        assert!(editor.to_save().is_none());
        type_in(&mut editor, "right:0", "open");
        assert_eq!(editor.press(press::SAVE), Wants::Save);
        editor.save = Save::Newer(5);
        assert_eq!(editor.version, 3);
        assert_eq!(editor.press("open:5"), Wants::Version(5));
        // From the list, the person is asked first.
        editor.save = Save::Ready;
        assert_eq!(editor.press("open:5"), Wants::Nothing);
        assert_eq!(editor.save, Save::Newer(5));
        assert_eq!(editor.press(press::SAVE_MINE), Wants::Save);
        assert_eq!(editor.version, 5);
        let file = editor.to_save().expect("a change").clone();
        editor.saved(7, 6, &file);
        assert!(!editor.unsaved() && editor.version == 6);
    }

    #[::core::prelude::v1::test]
    fn an_older_version_opens_as_a_change_that_can_be_undone() {
        let mut editor = editor();
        let old = code::read(&CROSS.replace("40", "30")).expect("a strategy");
        editor.put_version(1, &old);
        assert!(editor.unsaved());
        assert_eq!(editor.save, Save::Done(w::opened_version(1)));
        editor.press(press::UNDO);
        assert!(!editor.unsaved());
    }

    #[::core::prelude::v1::test]
    fn a_new_strategy_can_be_saved_and_nothing_offers_to_start_it() {
        let mut editor = Editor::new();
        assert!(editor.to_save().is_some() && !editor.unsaved());
        editor.press(press::SIDE_CODE);
        for signed_in in [true, false] {
            let mut b = Builder::window();
            editor.page(&mut b, signed_in, 780.0);
            let page = serde_json::to_string(&b.finish()).expect("a page");
            assert!(!page.to_lowercase().contains("\"start"));
        }
    }
}
