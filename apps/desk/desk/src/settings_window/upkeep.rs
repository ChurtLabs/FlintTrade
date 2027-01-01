//! Settings, Backup, Updates, Problem reports and Delete everything: looking after FlintTrade
//! itself, through the engine on this computer.
//!
//! Each is one read (`/v1/backups`, `/v1/updates`, `/v1/reports`, `/v1/erase`), and every
//! act on it answers as that read does, so what is shown is always what the
//! engine last said. Nothing here sends, changes or cancels an order.
//!
//! - **Backup:** a passphrase and where backups go, a backup now, the list,
//!   and checking or restoring one. A restore goes in at the next start.
//!   Passphrases are masked, held in a wiped buffer ([`SecretEntry`]) and
//!   dropped when another section is shown or the desk locks.
//! - **Updates:** nothing is downloaded or installed until the user presses
//!   for it. When the engine says that now is not a good time, its words are
//!   shown and it takes a second press. The desk quits once an installation
//!   waits for that.
//! - **Problem reports:** each is shown exactly as it would be sent.
//! - **Delete everything:** what goes and what stays, then the account's PIN
//!   and a second press. The desk quits, and the engine's helper deletes.
//!
//! Settings, Brokers ends with one more read of the same kind
//! (`/v1/address`): this computer's internet address beside the ones the
//! user registered with each broker. It is looked up only when the user
//! presses for it, and holds nothing back.

use flinttrade_desk_core::upkeep::{
    Act, Part, SHORTEST_PASSPHRASE, Standing, Value, body, is_github, keep, sentence,
};
use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Table},
    page::{Control, Field, LogLine, Look},
};
use flinttrade_view::{
    en_in,
    upkeep::{
        AddressStanding, AddressState, BackupStanding, EraseStanding, ProblemReport, ReportChoice,
        ReportStanding, UpdateOutcome, UpdateStanding,
    },
    words::{desk, upkeep as w},
};
use gpui_kit::*;
use zeroize::Zeroize as _;

use super::{SettingsView, press, section_heading};
use crate::engine::{
    client::{LinkError, Local},
    entry::{Kind, SecretEntry},
};
use crate::page::{Builder, button, column, note};
use crate::settings_panel::Section;

/// How many daily backups are kept when nobody says otherwise.
const KEEP_DAILY: u16 = 14;
/// The code of an answer that asks for a second press.
const NEEDS_A_YES: &str = "update_needs_a_yes";

/// What the sections' boxes and buttons post, after [`press::UPKEEP`].
mod id {
    pub const REFRESH: &str = "refresh";
    pub const PASSPHRASE: &str = "passphrase";
    pub const AGAIN: &str = "again";
    pub const KEEP: &str = "keep";
    pub const CHANGE: &str = "change";
    pub const CANCEL: &str = "cancel";
    pub const PICK_FOLDER: &str = "pick-folder";
    pub const OWN_FOLDER: &str = "own-folder";
    pub const PRICES_IN: &str = "prices-in";
    pub const PRICES_OUT: &str = "prices-out";
    pub const SET_UP: &str = "set-up";
    pub const MAKE: &str = "make";
    pub const USE: &str = "use:";
    pub const OPEN_FILE: &str = "open-file";
    pub const ITS_PASSPHRASE: &str = "its-passphrase";
    pub const CHECK: &str = "check";
    pub const RESTORE: &str = "restore";
    pub const DONT_RESTORE: &str = "dont-restore";
    pub const QUIT: &str = "quit";
    pub const LOOK: &str = "look";
    pub const PAGE: &str = "page";
    pub const DOWNLOAD: &str = "download";
    pub const INSTALL: &str = "install";
    pub const GO_BACK: &str = "go-back";
    pub const ANYWAY: &str = "anyway";
    pub const DAILY_ON: &str = "daily-on";
    pub const DAILY_OFF: &str = "daily-off";
    pub const CHOICE: &str = "choice:";
    pub const WRITE: &str = "write";
    pub const SCREEN: &str = "screen:";
    pub const BROKER: &str = "broker:";
    pub const CODE: &str = "code";
    pub const NOTE: &str = "note";
    pub const SHOW: &str = "show";
    pub const SEND: &str = "send:";
    pub const GITHUB: &str = "github:";
    pub const ADD_NOTE: &str = "add-note:";
    pub const SAVE_NOTE: &str = "save-note";
    pub const DELETE: &str = "delete:";
    pub const REGISTERED: &str = "registered:";
    pub const FIRST: &str = "first";
    pub const SPARE: &str = "spare";
    pub const SAVE_ADDRESS: &str = "save-address";
    pub const PIN: &str = "pin";
    pub const ERASE: &str = "erase";
    /// The act of the last press.
    pub const ERASE_START: &str = "start";
}

fn of(id: &str) -> String {
    format!("{}{id}", press::UPKEEP)
}

/// What a section reads here.
const fn part_of(section: Section) -> Option<Part> {
    match section {
        Section::Backup => Some(Part::Backup),
        Section::Updates => Some(Part::Updates),
        Section::Reports => Some(Part::Reports),
        Section::Erase => Some(Part::Erase),
        Section::Brokers => Some(Part::Address),
        _ => None,
    }
}

/// What the engine last answered.
#[derive(Default)]
#[expect(clippy::large_enum_variant, reason = "there is only ever one")]
enum Answer {
    /// Nothing yet.
    #[default]
    None,
    /// Where this stands.
    Told(Standing),
    /// This engine has no such part.
    NotThere,
}

/// What was read, typed and chosen in the section shown.
pub struct UpkeepForm {
    part: Option<Part>,
    /// The link generation [`Self::answer`] was read with.
    generation: Option<u64>,
    answer: Answer,
    /// Moves with each ask; an answer to an older one is dropped.
    turn: u64,
    /// An ask is on its way, with what it does in words for an act.
    asking: Option<Option<&'static str>>,
    /// What the last act came to.
    note: Option<(String, Tone)>,
    picking: Option<Task<()>>,
    /// Moves when the boxes should take their text again.
    reset: u64,
    typed: Typed,
}

/// The boxes and choices, gone when another section is shown.
struct Typed {
    /// Changing the choices of backups that are on.
    changing: bool,
    passphrase: SecretEntry,
    again: SecretEntry,
    folder: Option<String>,
    keep: String,
    prices: bool,
    /// The backup to check or restore, and its passphrase.
    file: Option<String>,
    its_passphrase: SecretEntry,
    /// The act that takes a second press, and why.
    anyway: Option<(&'static str, String)>,
    /// Writing a report.
    writing: bool,
    screen: Option<usize>,
    broker: Option<usize>,
    code: String,
    note: String,
    /// The report a note is being added to.
    noting: Option<String>,
    /// The broker whose registered addresses are being typed, and they.
    registering: Option<String>,
    first: String,
    spare: String,
    /// The account's PIN, to delete everything.
    pin: SecretEntry,
}

impl Typed {
    fn new() -> Self {
        Self {
            changing: false,
            passphrase: SecretEntry::new(Kind::Password),
            again: SecretEntry::new(Kind::Password),
            folder: None,
            keep: KEEP_DAILY.to_string(),
            prices: false,
            file: None,
            its_passphrase: SecretEntry::new(Kind::Password),
            anyway: None,
            writing: false,
            screen: None,
            broker: None,
            code: String::new(),
            note: String::new(),
            noting: None,
            registering: None,
            first: String::new(),
            spare: String::new(),
            pin: SecretEntry::new(Kind::Code),
        }
    }

    /// Why the backup choices cannot be sent, or how many to keep.
    fn choices(&self) -> Result<u16, &'static str> {
        let passphrase = self.passphrase.copy();
        let letters = std::str::from_utf8(&passphrase).map_or(0, |text| text.chars().count());
        if letters < SHORTEST_PASSPHRASE {
            return Err(w::TOO_SHORT);
        }
        if passphrase != self.again.copy() {
            return Err(w::DIFFERENT);
        }
        keep(&self.keep).ok_or(w::KEEP_BAD)
    }
}

impl UpkeepForm {
    pub fn new() -> Self {
        Self {
            part: None,
            generation: None,
            answer: Answer::None,
            turn: 0,
            asking: None,
            note: None,
            picking: None,
            reset: 0,
            typed: Typed::new(),
        }
    }

    fn clear_typed(&mut self) {
        self.typed = Typed::new();
        self.picking = None;
        self.reset += 1;
    }

    /// Takes the answer to `act`, or to a read.
    fn take(&mut self, act: Option<(&'static str, Option<&'static str>)>, local: Local<Standing>) {
        match local {
            Local::Told(standing) => {
                self.answer = Answer::Told(standing);
                let Some((name, done)) = act else {
                    return;
                };
                self.note = done.map(|words| (words.to_owned(), Tone::Good));
                // What a check was given stays, so that a restore can follow.
                if name != "check" {
                    self.clear_typed();
                }
            }
            Local::Refused { code, why } => {
                let why = sentence(&why);
                if !self.typed.pin.is_empty() {
                    self.clear_typed();
                }
                match act {
                    Some((name, _)) if code.as_deref() == Some(NEEDS_A_YES) => {
                        self.typed.anyway = Some((name, why));
                    }
                    _ => self.note = Some((why, Tone::Bad)),
                }
            }
            Local::NotThere => self.answer = Answer::NotThere,
        }
    }
}

impl SettingsView {
    /// Reads the section shown, once it is one of the three, and forgets it
    /// all when another is.
    pub(super) fn sync_upkeep(&mut self, cx: &mut Context<'_, Self>) {
        let part = part_of(self.section(cx));
        if part != self.upkeep.part {
            let turn = self.upkeep.turn + 1;
            let reset = self.upkeep.reset + 1;
            self.upkeep = UpkeepForm {
                part,
                turn,
                reset,
                ..UpkeepForm::new()
            };
        }
        self.follow_upkeep(cx);
    }

    /// Follows the link: reads again when the session changed, and forgets
    /// what was read when there is none.
    pub(super) fn follow_upkeep(&mut self, cx: &mut Context<'_, Self>) {
        if self.upkeep.part.is_none() {
            return;
        }
        let current = self
            .engine_link(cx)
            .read(cx)
            .reader()
            .map(|reader| reader.generation);
        if current == self.upkeep.generation {
            return;
        }
        self.upkeep.generation = current;
        self.upkeep.answer = Answer::None;
        self.upkeep.note = None;
        self.upkeep.asking = None;
        self.upkeep.turn += 1;
        if current.is_some() {
            self.ask_upkeep(None, None, None, cx);
        }
    }

    /// Drops what was typed when the desk locks.
    pub(super) fn lock_upkeep(&mut self, cx: &Context<'_, Self>) {
        if self.upkeep.part.is_some() && self.desk.read(cx).desk_lock.read(cx).is_locked() {
            self.upkeep.clear_typed();
        }
    }

    /// Reads the section, or does `act`: `doing` is said while it is done
    /// and `done` after it.
    fn ask_upkeep(
        &mut self,
        act: Option<Act>,
        doing: Option<&'static str>,
        done: Option<&'static str>,
        cx: &mut Context<'_, Self>,
    ) {
        let (Some(part), None) = (self.upkeep.part, self.upkeep.asking) else {
            return;
        };
        if self.desk.read(cx).desk_lock.read(cx).is_locked() {
            return;
        }
        let link = self.engine_link(cx);
        let Some(reader) = link.read(cx).reader() else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        self.upkeep.turn += 1;
        self.upkeep.asking = Some(doing);
        self.upkeep.note = None;
        self.upkeep.typed.anyway = None;
        let turn = self.upkeep.turn;
        let generation = reader.generation;
        let name = act.as_ref().map(|act| act.name);
        let desk = self.desk.clone();
        let job = cx
            .background_executor()
            .spawn(async move { part.ask(&reader.client, &reader.session, act.as_ref()) });
        // Not kept: an installation, or deleting it all, closes the desk even when this window
        // shows something else by then.
        cx.spawn(async move |this, cx| {
            let result = job.await;
            if matches!(name, Some(id::INSTALL | id::GO_BACK | id::ERASE_START)) && closes(&result)
            {
                cx.update(|cx| desk.update(cx, |d, cx| d.quit_now(cx)));
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if this.upkeep.turn != turn {
                    return;
                }
                this.upkeep.asking = None;
                match result {
                    Ok(local) => this.upkeep.take(name.map(|name| (name, done)), local),
                    Err(error) => {
                        this.upkeep.note = Some((w::UNKNOWN.to_owned(), Tone::Bad));
                        let link = this.engine_link(cx);
                        link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn upkeep_act(
        &mut self,
        name: &'static str,
        fields: &[(&str, Value<'_>)],
        said: (Option<&'static str>, Option<&'static str>),
        cx: &mut Context<'_, Self>,
    ) {
        let act = Act {
            name,
            body: body(fields),
        };
        self.ask_upkeep(Some(act), said.0, said.1, cx);
    }

    /// Asks for a folder, or for a file.
    fn pick_upkeep(&mut self, folder: bool, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(if folder { w::PICK_FOLDER } else { w::OPEN_FILE }.into()),
        });
        self.upkeep.picking = Some(cx.spawn(async move |this, cx| {
            let picked = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next().map(|p| p.display().to_string()),
                // Closed without picking one.
                Ok(Ok(None)) => return,
                Ok(Err(_)) | Err(_) => None,
            };
            let _ = this.update(cx, |this, cx| {
                match picked {
                    Some(path) if folder => this.upkeep.typed.folder = Some(path),
                    Some(path) => this.upkeep.typed.file = Some(path),
                    None => this.upkeep.note = Some((w::NO_PICKER.to_owned(), Tone::Bad)),
                }
                cx.notify();
            });
        }));
    }

    /// A box changed; a posted passphrase is wiped.
    pub(super) fn upkeep_typed(
        &mut self,
        box_id: &str,
        mut text: String,
        cx: &mut Context<'_, Self>,
    ) {
        let typed = &mut self.upkeep.typed;
        match box_id {
            id::PASSPHRASE | id::AGAIN | id::ITS_PASSPHRASE | id::PIN => {
                let entry = match box_id {
                    id::PASSPHRASE => &mut typed.passphrase,
                    id::AGAIN => &mut typed.again,
                    id::PIN => &mut typed.pin,
                    _ => &mut typed.its_passphrase,
                };
                entry.fill(&text);
                text.zeroize();
            }
            id::KEEP => typed.keep = text,
            id::CODE => typed.code = text,
            id::NOTE => typed.note = text,
            id::FIRST => typed.first = text,
            id::SPARE => typed.spare = text,
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn press_upkeep(&mut self, pressed: &str, cx: &mut Context<'_, Self>) {
        if self.desk.read(cx).desk_lock.read(cx).is_locked() {
            return;
        }
        match self.upkeep.part {
            _ if pressed == id::REFRESH => self.ask_upkeep(None, None, None, cx),
            _ if pressed == id::QUIT => self.desk.update(cx, |d, cx| d.ask_quit(cx)),
            _ if pressed == id::CANCEL => {
                self.upkeep.clear_typed();
                self.upkeep.note = None;
            }
            Some(Part::Backup) => self.press_backup(pressed, cx),
            Some(Part::Updates) => self.press_updates(pressed, cx),
            Some(Part::Reports) => self.press_reports(pressed, cx),
            Some(Part::Address) => self.press_address(pressed, cx),
            Some(Part::Erase) => self.press_erase(pressed, cx),
            None => {}
        }
        cx.notify();
    }

    fn press_backup(&mut self, pressed: &str, cx: &mut Context<'_, Self>) {
        match pressed {
            id::CHANGE => {
                self.upkeep.clear_typed();
                self.upkeep.note = None;
                if let Answer::Told(Standing::Backup(BackupStanding {
                    set_up: Some(now), ..
                })) = &self.upkeep.answer
                {
                    let typed = &mut self.upkeep.typed;
                    typed.changing = true;
                    typed.folder.clone_from(&now.folder);
                    typed.keep = now.keep_daily.to_string();
                    typed.prices = now.include_prices;
                }
            }
            id::PICK_FOLDER => self.pick_upkeep(true, cx),
            id::OPEN_FILE => self.pick_upkeep(false, cx),
            id::OWN_FOLDER => self.upkeep.typed.folder = None,
            id::PRICES_IN => self.upkeep.typed.prices = true,
            id::PRICES_OUT => self.upkeep.typed.prices = false,
            id::SET_UP => {
                let typed = &self.upkeep.typed;
                let keep = match typed.choices() {
                    Ok(keep) => keep,
                    Err(why) => {
                        self.upkeep.note = Some((why.to_owned(), Tone::Bad));
                        return;
                    }
                };
                let passphrase = typed.passphrase.copy();
                let folder = typed.folder.clone();
                let mut fields = vec![
                    ("passphrase", Value::Secret(&passphrase)),
                    ("keep_daily", Value::Number(keep)),
                    ("include_prices", Value::Flag(typed.prices)),
                ];
                if let Some(folder) = &folder {
                    fields.push(("folder", Value::Text(folder)));
                }
                self.upkeep_act("setup", &fields, (None, Some(w::SAVED)), cx);
            }
            id::MAKE => self.upkeep_act("make", &[], (Some(w::MAKING), Some(w::MADE)), cx),
            id::CHECK | id::RESTORE => {
                let typed = &self.upkeep.typed;
                let (Some(file), false) = (typed.file.clone(), typed.its_passphrase.is_empty())
                else {
                    return;
                };
                let passphrase = typed.its_passphrase.copy();
                let fields = [
                    ("path", Value::Text(&file)),
                    ("passphrase", Value::Secret(&passphrase)),
                ];
                let (name, done) = if pressed == id::CHECK {
                    ("check", Some(w::CHECKED))
                } else {
                    // What waits then is said by itself.
                    ("restore", None)
                };
                self.upkeep_act(name, &fields, (Some(w::OPENING), done), cx);
            }
            id::DONT_RESTORE => {
                self.upkeep_act("cancel-restore", &[], (None, Some(w::NOT_RESTORED)), cx);
            }
            other => {
                let at = other.strip_prefix(id::USE).and_then(|i| i.parse().ok());
                if let (Some(at), Answer::Told(Standing::Backup(standing))) =
                    (at, &self.upkeep.answer)
                    && let Some(backup) = standing.backups.get::<usize>(at)
                {
                    let path = backup.path.clone();
                    self.upkeep.clear_typed();
                    self.upkeep.note = None;
                    self.upkeep.typed.file = Some(path);
                }
            }
        }
    }

    fn press_updates(&mut self, pressed: &str, cx: &mut Context<'_, Self>) {
        match pressed {
            id::LOOK => self.upkeep_act("look", &[], (Some(w::LOOKING), Some(w::LOOKED)), cx),
            id::DOWNLOAD => self.upkeep_act("prepare", &[], (Some(w::DOWNLOADING), None), cx),
            id::INSTALL => self.upkeep_act(id::INSTALL, &[], (None, None), cx),
            id::GO_BACK => self.upkeep_act(id::GO_BACK, &[], (None, None), cx),
            id::ANYWAY => {
                if let Some((name, _)) = self.upkeep.typed.anyway.take() {
                    self.upkeep_act(name, &[("anyway", Value::Flag(true))], (None, None), cx);
                }
            }
            id::DAILY_ON | id::DAILY_OFF => {
                let look = [("look", Value::Flag(pressed == id::DAILY_ON))];
                self.upkeep_act("settings", &look, (None, None), cx);
            }
            id::PAGE => {
                if let Answer::Told(Standing::Updates(UpdateStanding {
                    found: Some(found), ..
                })) = &self.upkeep.answer
                    && is_github(&found.page)
                {
                    cx.open_url(&found.page);
                }
            }
            _ => {}
        }
    }

    fn press_reports(&mut self, pressed: &str, cx: &mut Context<'_, Self>) {
        let index = |rest: &str| rest.parse::<usize>().ok();
        if let Some(i) = pressed.strip_prefix(id::CHOICE).and_then(index) {
            if let Some(choice) = ReportChoice::ALL.get(i) {
                let choice = [("choice", Value::Text(choice.key()))];
                self.upkeep_act("settings", &choice, (None, None), cx);
            }
        } else if let Some(i) = pressed.strip_prefix(id::SCREEN).and_then(index) {
            let screen = &mut self.upkeep.typed.screen;
            *screen = (*screen != Some(i)).then_some(i);
        } else if let Some(i) = pressed.strip_prefix(id::BROKER).and_then(index) {
            let broker = &mut self.upkeep.typed.broker;
            *broker = (*broker != Some(i)).then_some(i);
        } else if let Some(number) = pressed.strip_prefix(id::SEND) {
            let number = [("number", Value::Text(number))];
            self.upkeep_act("send", &number, (None, Some(w::SENT_NOW)), cx);
        } else if let Some(number) = pressed.strip_prefix(id::DELETE) {
            let number = [("number", Value::Text(number))];
            self.upkeep_act("delete", &number, (None, None), cx);
        } else if let Some(number) = pressed.strip_prefix(id::GITHUB) {
            if let Answer::Told(Standing::Reports(standing)) = &self.upkeep.answer
                && let Some(report) = standing.waiting.iter().find(|r| r.number == number)
                && is_github(&report.github_issue)
            {
                cx.open_url(&report.github_issue);
            }
        } else if let Some(number) = pressed.strip_prefix(id::ADD_NOTE) {
            self.upkeep.clear_typed();
            self.upkeep.typed.noting = Some(number.to_owned());
        } else {
            match pressed {
                id::WRITE => {
                    self.upkeep.clear_typed();
                    self.upkeep.note = None;
                    self.upkeep.typed.writing = true;
                }
                id::SHOW => self.write_report(cx),
                id::SAVE_NOTE => {
                    let typed = &self.upkeep.typed;
                    if let Some(number) = typed.noting.clone() {
                        let words = typed.note.clone();
                        let fields = [
                            ("number", Value::Text(&number)),
                            ("note", Value::Text(&words)),
                        ];
                        self.upkeep_act("note", &fields, (None, None), cx);
                    }
                }
                _ => {}
            }
        }
    }

    fn press_address(&mut self, pressed: &str, cx: &mut Context<'_, Self>) {
        match pressed {
            id::LOOK => self.upkeep_act("look", &[], (Some(w::ADDRESS_LOOKING), None), cx),
            id::SAVE_ADDRESS => {
                let typed = &self.upkeep.typed;
                let Some(broker) = typed.registering.clone() else {
                    return;
                };
                let (first, spare) = (typed.first.clone(), typed.spare.clone());
                let addresses: Vec<&str> = [first.trim(), spare.trim()]
                    .into_iter()
                    .filter(|address| !address.is_empty())
                    .collect();
                let fields = [
                    ("broker", Value::Text(&broker)),
                    ("addresses", Value::List(&addresses)),
                ];
                self.upkeep_act("registered", &fields, (None, None), cx);
            }
            other => {
                if let (Some(code), Answer::Told(Standing::Address(standing))) =
                    (other.strip_prefix(id::REGISTERED), &self.upkeep.answer)
                    && let Some(row) = standing.brokers.iter().find(|row| row.broker == code)
                {
                    let mut now = row.registered.iter().cloned();
                    let (first, spare) = (now.next(), now.next());
                    self.upkeep.clear_typed();
                    self.upkeep.note = None;
                    let typed = &mut self.upkeep.typed;
                    typed.registering = Some(code.to_owned());
                    typed.first = first.unwrap_or_default();
                    typed.spare = spare.unwrap_or_default();
                }
            }
        }
    }

    fn press_erase(&mut self, pressed: &str, cx: &mut Context<'_, Self>) {
        let typed = &mut self.upkeep.typed;
        if typed.pin.is_empty() {
            return;
        }
        match pressed {
            id::ERASE => {
                self.upkeep.note = None;
                typed.anyway = Some((id::ERASE_START, w::ERASE_SURE.to_owned()));
            }
            id::ANYWAY if typed.anyway.is_some() => {
                let pin = typed.pin.copy();
                let fields = [("pin", Value::Secret(&pin)), ("sure", Value::Flag(true))];
                self.upkeep_act(id::ERASE_START, &fields, (None, None), cx);
            }
            _ => {}
        }
    }

    fn write_report(&mut self, cx: &mut Context<'_, Self>) {
        let mode = self.desk.read(cx).practice.read(cx).mode();
        let typed = &self.upkeep.typed;
        let (words, code) = (typed.note.clone(), typed.code.trim().to_owned());
        let named = |list: &[(&'static str, &str)], at: Option<usize>| {
            at.and_then(|i| list.get(i)).map(|(key, _)| *key)
        };
        let mut fields = vec![("note", Value::Text(&words))];
        for (name, key) in [
            ("screen", named(&w::SCREENS, typed.screen)),
            ("broker", named(&w::BROKERS, typed.broker)),
            ("mode", mode.map(mode_key)),
            ("code", (!code.is_empty()).then_some(code.as_str())),
        ] {
            if let Some(key) = key {
                fields.push((name, Value::Text(key)));
            }
        }
        self.upkeep_act("write", &fields, (None, Some(w::WRITTEN)), cx);
    }

    /// One of the three sections.
    pub(super) fn upkeep_page(&self, b: &mut Builder, cx: &App) {
        if self.engine_link(cx).read(cx).reader().is_none() {
            b.empty("upkeep-signed-out", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL)
                .controls(
                    "upkeep-open-system",
                    vec![button(
                        press::OPEN_SYSTEM,
                        flinttrade_view::words::data::OPEN_SYSTEM,
                        Look::Primary,
                        false,
                    )],
                );
            return;
        }
        blocks(b, &self.upkeep);
    }
}

/// Whether `result` says that the desk is to close now.
fn closes(result: &Result<Local<Standing>, LinkError>) -> bool {
    matches!(
        result,
        Ok(Local::Told(
            Standing::Updates(UpdateStanding {
                waiting_for_close: true,
                ..
            }) | Standing::Erase(EraseStanding {
                waiting_for_close: true,
                ..
            })
        ))
    )
}

const fn mode_key(mode: flinttrade_core::codes::Mode) -> &'static str {
    match mode {
        flinttrade_core::codes::Mode::Practice => "practice",
        flinttrade_core::codes::Mode::Live => "live",
    }
}

fn act(name: &str, label: &str, look: Look, form: &UpkeepForm) -> Control {
    button(&of(name), label, look, form.asking.is_some())
}

/// A choice among others, the one chosen filled in.
fn option(name: &str, label: &str, chosen: bool, form: &UpkeepForm) -> Control {
    act(
        name,
        label,
        if chosen { Look::Primary } else { Look::Outline },
        form,
    )
}

fn blocks(b: &mut Builder, form: &UpkeepForm) {
    let standing = match &form.answer {
        Answer::Told(standing) => standing,
        Answer::NotThere => {
            b.quiet("upkeep-not-there", w::NOT_THERE);
            return;
        }
        Answer::None => {
            if form.asking.is_some() {
                b.quiet("upkeep-reading", w::READING);
            } else {
                said(b, form);
                b.controls(
                    "upkeep-again",
                    vec![act(id::REFRESH, w::REFRESH, Look::Outline, form)],
                );
            }
            return;
        }
    };
    match standing {
        Standing::Backup(standing) => backup(b, form, standing),
        Standing::Updates(standing) => updates(b, form, standing),
        Standing::Reports(standing) => reports(b, form, standing),
        Standing::Address(standing) => address(b, form, standing),
        Standing::Erase(standing) => erase(b, form, standing),
    }
}

/// What is being done, or what the last act came to.
fn said(b: &mut Builder, form: &UpkeepForm) {
    if let Some(Some(doing)) = form.asking {
        b.small("upkeep-doing", doing, Tone::Plain);
    } else if let Some((words, tone)) = &form.note {
        b.small("upkeep-note", words.clone(), *tone);
    }
}

fn passphrase(label: &str, submit: &str, reset: u64) -> Field {
    Field {
        label: Some(label.to_owned()),
        masked: true,
        submit: Some(of(submit)),
        reset,
        width: Some(380.0),
        ..Field::default()
    }
}

fn backup(b: &mut Builder, form: &UpkeepForm, standing: &BackupStanding) {
    b.quiet("backup-detail", w::BACKUP_DETAIL);
    if let Some(error) = &standing.error {
        b.warning("backup-error", sentence(error));
    }
    if let Some(waiting) = &standing.waiting_restore {
        b.warning(
            "restore-waits",
            w::restore_waits(&en_in::date_time(waiting.created_utc)),
        )
        .controls(
            "restore-waits-acts",
            vec![
                act(id::QUIT, w::QUIT, Look::Primary, form),
                act(id::DONT_RESTORE, w::DONT_RESTORE, Look::Outline, form),
            ],
        );
    }
    if let Some(last) = &standing.last_restore {
        let at = en_in::date_time(last.at_utc);
        match &last.error {
            Some(why) => {
                b.warning("last-restore", w::restore_failed(&at, &sentence(why)));
            }
            None => {
                b.quiet(
                    "last-restore",
                    w::restored(&at, last.restored, last.accounts),
                );
            }
        }
        if let Some(dir) = &last.replaced_dir {
            b.quiet("last-restore-replaced", w::replaced(dir));
        }
    }
    if let Some(file) = &form.typed.file {
        restore(b, form, file);
        return;
    }
    let Some(choices) = standing.set_up.as_ref().filter(|_| !form.typed.changing) else {
        set_up(b, form, standing.set_up.is_some());
        if standing.set_up.is_none() {
            b.rule("backup-rule").controls(
                "backup-open",
                vec![act(id::OPEN_FILE, w::OPEN_FILE, Look::Outline, form)],
            );
        }
        return;
    };
    b.small(
        "backup-choices",
        w::choices(
            choices.folder.as_deref(),
            choices.keep_daily,
            choices.include_prices,
        ),
        Tone::Plain,
    );
    if choices.folder.is_none() {
        b.quiet("backup-own-folder", w::OWN_FOLDER_DETAIL);
    }
    if let Some(last) = &standing.last_try {
        if let Some(why) = &last.error {
            b.warning(
                "backup-last",
                w::last_failed(&en_in::date_time(last.at_utc), &sentence(why)),
            );
        } else if !last.missing.is_empty() {
            b.warning("backup-missing", w::missing(last.missing.len()));
            for (i, gone) in last.missing.iter().take(5).enumerate() {
                b.quiet(
                    &format!("backup-missing-{i}"),
                    format!("{}: {}", gone.path, gone.why),
                );
            }
        }
    }
    b.controls(
        "backup-acts",
        vec![
            act(id::MAKE, w::MAKE, Look::Primary, form),
            act(id::CHANGE, w::CHANGE_THEM, Look::Outline, form),
            act(id::OPEN_FILE, w::OPEN_FILE, Look::Outline, form),
        ],
    );
    said(b, form);
    section_heading(b, "backups", w::BACKUPS);
    if standing.backups.is_empty() {
        b.quiet("backups-none", w::NONE_YET);
        return;
    }
    b.table(
        "backup-list",
        Table {
            columns: vec![
                column(w::WHEN, 190.0, false),
                column(w::WHY, 130.0, true),
                column(w::SIZE, 100.0, false),
                column("", 140.0, false),
            ],
            rows: standing
                .backups
                .iter()
                .enumerate()
                .map(|(i, backup)| {
                    vec![
                        Cell::plain(en_in::date_time(backup.created_utc)),
                        Cell::toned(w::reason(backup.reason), Tone::Muted),
                        Cell::plain(w::size(backup.size)),
                        Cell::press(w::USE, of(&format!("{}{i}", id::USE))),
                    ]
                })
                .collect(),
        },
    );
}

/// Choosing a passphrase, where backups go and what goes in.
fn set_up(b: &mut Builder, form: &UpkeepForm, again: bool) {
    let typed = &form.typed;
    section_heading(
        b,
        "backup-choose",
        if again { w::CHANGE } else { w::CHOOSE },
    );
    b.warning("backup-lost", w::LOST);
    if again {
        b.quiet("backup-old", w::OLD_KEEP_THEIRS);
    }
    for (name, label) in [
        (id::PASSPHRASE, w::PASSPHRASE),
        (id::AGAIN, w::PASSPHRASE_AGAIN),
    ] {
        b.field(&of_box(name), passphrase(label, id::SET_UP, form.reset));
    }
    section_heading(b, "backup-folder", w::FOLDER);
    b.small(
        "backup-folder-now",
        typed.folder.as_deref().unwrap_or(w::OWN_FOLDER),
        Tone::Plain,
    );
    let mut folder = vec![act(id::PICK_FOLDER, w::PICK_FOLDER, Look::Outline, form)];
    if typed.folder.is_some() {
        folder.push(act(id::OWN_FOLDER, w::USE_OWN_FOLDER, Look::Outline, form));
    } else {
        b.quiet("backup-folder-detail", w::OWN_FOLDER_DETAIL);
    }
    b.controls("backup-folder-acts", folder);
    b.field(
        &of_box(id::KEEP),
        Field {
            label: Some(w::KEEP.to_owned()),
            value: Some(typed.keep.clone()),
            numeric: true,
            reset: form.reset,
            width: Some(160.0),
            ..Field::default()
        },
    )
    .quiet("backup-keep-detail", w::KEEP_DETAIL);
    section_heading(b, "backup-prices", w::PRICES);
    b.controls(
        "backup-prices-acts",
        vec![
            option(id::PRICES_OUT, w::PRICES_OUT, !typed.prices, form),
            option(id::PRICES_IN, w::PRICES_IN, typed.prices, form),
        ],
    )
    .quiet("backup-prices-detail", w::PRICES_DETAIL);
    let mut acts = vec![act(
        id::SET_UP,
        if again { w::SAVE } else { w::TURN_ON },
        Look::Primary,
        form,
    )];
    if again {
        acts.push(act(id::CANCEL, w::CANCEL, Look::Ghost, form));
    }
    b.controls("backup-set-up", acts);
    said(b, form);
}

fn restore(b: &mut Builder, form: &UpkeepForm, file: &str) {
    let none = form.typed.its_passphrase.is_empty() || form.asking.is_some();
    section_heading(b, "restore", w::RESTORE);
    b.small("restore-file", file, Tone::Plain)
        .field(
            &of_box(id::ITS_PASSPHRASE),
            passphrase(w::ITS_PASSPHRASE, id::CHECK, form.reset),
        )
        .quiet("restore-detail", w::RESTORE_DETAIL)
        .controls(
            "restore-acts",
            vec![
                button(&of(id::CHECK), w::CHECK, Look::Outline, none),
                button(&of(id::RESTORE), w::RESTORE_IT, Look::Primary, none),
                act(id::CANCEL, w::CANCEL, Look::Ghost, form),
            ],
        );
    said(b, form);
}

fn updates(b: &mut Builder, form: &UpkeepForm, standing: &UpdateStanding) {
    b.heading("update-version", &w::version(&standing.version), None);
    for notice in &standing.safety_notices {
        b.warning(
            &format!("update-safety-{}", notice.id),
            notice.text.as_str(),
        );
    }
    if standing.waiting_for_close {
        b.warning("update-waits", w::WAITS_FOR_CLOSE).controls(
            "update-waits-acts",
            vec![act(id::QUIT, w::QUIT, Look::Primary, form)],
        );
    }
    if let Some(last) = &standing.last {
        let words = w::ended(last.outcome, &last.wanted, &last.from);
        if last.outcome == UpdateOutcome::Done {
            b.quiet("update-last", words);
        } else {
            b.warning("update-last", words);
        }
        // A version that did not start in time is said by the line above.
        let why = last.why.as_ref().filter(|why| {
            let again = format!("version {} did not start in time", last.wanted);
            last.outcome != UpdateOutcome::PutBack || !why.eq_ignore_ascii_case(&again)
        });
        for (at, more) in [("update-why", why), ("update-more", last.note.as_ref())] {
            if let Some(more) = more {
                b.quiet(at, sentence(more));
            }
        }
    }
    if !standing.can_update {
        b.quiet("update-from-source", w::FROM_SOURCE);
        rules(b, standing);
        return;
    }
    let anyway = |name: &str| {
        form.typed
            .anyway
            .as_ref()
            .filter(|(asked, _)| *asked == name)
            .map(|(_, why)| why.as_str())
    };
    if let Some(ready) = &standing.ready {
        section_heading(b, "update-ready", &w::ready(ready));
        b.quiet("update-install-detail", w::INSTALL_DETAIL);
        let mut acts = vec![act(id::INSTALL, &w::install(ready), Look::Primary, form)];
        if standing.found.is_some() {
            acts.push(act(id::PAGE, w::WHAT_CHANGED, Look::Outline, form));
        }
        match anyway(id::INSTALL) {
            Some(why) => second_press(b, form, why, w::INSTALL_ANYWAY),
            None => {
                b.controls("update-install", acts);
            }
        }
    } else if let Some(found) = &standing.found {
        section_heading(b, "update-found", &w::found(&found.version));
        b.controls(
            "update-found-acts",
            vec![
                act(id::DOWNLOAD, &w::download(found.size), Look::Primary, form),
                act(id::PAGE, w::WHAT_CHANGED, Look::Outline, form),
            ],
        );
    } else {
        b.quiet("update-newest", w::NEWEST).controls(
            "update-look",
            vec![act(id::LOOK, w::LOOK, Look::Outline, form)],
        );
    }
    said(b, form);
    section_heading(b, "update-daily", w::BY_ITSELF);
    b.controls(
        "update-daily-acts",
        vec![
            option(id::DAILY_ON, desk::ON, standing.looks_by_itself, form),
            option(id::DAILY_OFF, desk::OFF, !standing.looks_by_itself, form),
        ],
    )
    .quiet("update-daily-detail", w::BY_ITSELF_DETAIL);
    if let Some(before) = &standing.before {
        let (over, label, all_the_same) = if standing.before_is_newer() {
            (w::RETURN, w::return_to(before), w::RETURN_ANYWAY)
        } else {
            (w::GO_BACK, w::back_to(before), w::GO_BACK_ANYWAY)
        };
        section_heading(b, "update-back", over);
        b.quiet("update-back-detail", w::BACK_DETAIL);
        if standing.going_back_needs_older_files {
            b.warning("update-back-files", w::BACK_OLDER_FILES);
        }
        match anyway(id::GO_BACK) {
            Some(why) => second_press(b, form, why, all_the_same),
            None => {
                b.controls(
                    "update-back-acts",
                    vec![act(id::GO_BACK, &label, Look::Outline, form)],
                );
            }
        }
    }
    rules(b, standing);
}

/// The engine's reasons to wait, and the press that goes on all the same.
fn second_press(b: &mut Builder, form: &UpkeepForm, why: &str, label: &str) {
    b.warning("update-anyway-why", why).controls(
        "update-anyway",
        vec![
            act(id::ANYWAY, label, Look::Primary, form),
            act(id::CANCEL, w::CANCEL, Look::Ghost, form),
        ],
    );
}

fn erase(b: &mut Builder, form: &UpkeepForm, standing: &EraseStanding) {
    b.small("erase-detail", w::ERASE_DETAIL, Tone::Plain);
    if let Some(why) = &standing.error {
        b.warning("erase-cannot", sentence(why));
        return;
    }
    if standing.waiting_for_close {
        b.warning("erase-waits", w::ERASE_WAITS).controls(
            "erase-waits-acts",
            vec![act(id::QUIT, w::QUIT, Look::Primary, form)],
        );
        return;
    }
    b.warning("erase-brokers", w::ERASE_BROKERS);
    if standing.backups_go {
        b.warning("erase-backups", w::ERASE_BACKUPS);
    }
    section_heading(b, "erase-goes", w::ERASE_GOES);
    b.table(
        "erase-list",
        Table {
            columns: vec![
                column(w::ERASE_HOLDS, 190.0, false),
                column(w::SIZE, 110.0, false),
                column(w::ERASE_FOLDER, 320.0, true),
            ],
            rows: standing
                .goes
                .iter()
                .map(|folder| {
                    vec![
                        Cell::plain(w::erased(folder.what)),
                        Cell::plain(w::size(folder.size)),
                        Cell::toned(folder.path.clone(), Tone::Muted),
                    ]
                })
                .collect(),
        },
    );
    section_heading(b, "erase-stays", w::ERASE_STAYS);
    for (i, folder) in standing.stays.iter().enumerate() {
        b.small(&format!("erase-stays-{i}"), folder.as_str(), Tone::Plain);
    }
    if !standing.stays.is_empty() {
        b.quiet("erase-stays-detail", w::ERASE_STAYS_DETAIL);
    }
    b.quiet("erase-app", w::ERASE_APP).rule("erase-rule");
    if let Some((_, why)) = &form.typed.anyway {
        b.warning("erase-sure", why.as_str()).controls(
            "erase-sure-acts",
            vec![
                act(id::CANCEL, w::CANCEL, Look::Primary, form),
                act(id::ANYWAY, w::ERASE_NOW, Look::Outline, form),
            ],
        );
    } else {
        b.field(
            &of_box(id::PIN),
            Field {
                numeric: true,
                width: Some(200.0),
                ..passphrase(w::ERASE_PIN, id::ERASE, form.reset)
            },
        )
        .controls(
            "erase-acts",
            vec![button(
                &of(id::ERASE),
                w::ERASE,
                Look::Outline,
                form.typed.pin.is_empty() || form.asking.is_some(),
            )],
        );
    }
    said(b, form);
}

fn rules(b: &mut Builder, standing: &UpdateStanding) {
    if let Some(rules) = &standing.rules {
        section_heading(b, "update-rules", w::RULES);
        b.quiet(
            "update-rules-set",
            w::rules(rules.in_use, rules.from_next_start),
        );
        if rules.needs_newer_version {
            b.warning("update-rules-newer", w::RULES_NEED_UPDATE);
        }
    }
}

fn reports(b: &mut Builder, form: &UpkeepForm, standing: &ReportStanding) {
    b.quiet("report-detail", w::REPORT_DETAIL);
    if !standing.can_send {
        b.quiet("report-cant-send", w::CANT_SEND);
    }
    section_heading(b, "report-when", w::WHEN_SENT);
    b.controls(
        "report-choice",
        ReportChoice::ALL
            .iter()
            .enumerate()
            .map(|(i, &choice)| {
                option(
                    &format!("{}{i}", id::CHOICE),
                    w::choice(choice),
                    choice == standing.choice,
                    form,
                )
            })
            .collect(),
    )
    .quiet("report-choice-detail", w::choice_detail(standing.choice));
    if standing.choice == ReportChoice::Never {
        // No report can be written either.
        said(b, form);
        sent(b, &standing.sent);
        return;
    }
    if !standing.waiting.is_empty() {
        b.quiet("report-never", w::NEVER_DELETES);
    }
    if form.typed.writing {
        write(b, form);
        return;
    }
    b.controls(
        "report-write",
        vec![act(id::WRITE, w::WRITE, Look::Primary, form)],
    );
    said(b, form);
    section_heading(b, "report-waiting", w::WAITING);
    if standing.waiting.is_empty() {
        b.quiet("report-none", w::NONE_WAITING);
    } else {
        b.quiet("report-github", w::GITHUB_DETAIL);
    }
    for report in &standing.waiting {
        waiting(b, form, report, standing.can_send);
    }
    sent(b, &standing.sent);
}

/// A report exactly as it goes, line for line.
fn shown(b: &mut Builder, report: &ProblemReport) {
    b.lines(
        &format!("report-{}", report.number),
        report
            .text
            .trim_end()
            .lines()
            .map(|line| LogLine {
                text: line.to_owned(),
                ..LogLine::default()
            })
            .collect(),
    );
}

fn waiting(b: &mut Builder, form: &UpkeepForm, report: &ProblemReport, can_send: bool) {
    let number = &report.number;
    let named = |name: &str| format!("{name}{number}");
    shown(b, report);
    if form.typed.noting.as_ref() == Some(number) {
        note_box(b, form);
        b.controls(
            &format!("report-{number}-note"),
            vec![
                act(id::SAVE_NOTE, w::SAVE_NOTE, Look::Primary, form),
                act(id::CANCEL, w::CANCEL, Look::Ghost, form),
            ],
        );
        return;
    }
    let mut acts = Vec::new();
    if can_send {
        acts.push(act(&named(id::SEND), w::SEND, Look::Primary, form));
    }
    for (name, label) in [
        (id::GITHUB, w::GITHUB),
        (id::ADD_NOTE, w::ADD_NOTE),
        (id::DELETE, w::DELETE),
    ] {
        acts.push(act(&named(name), label, Look::Outline, form));
    }
    b.controls(&format!("report-{number}-acts"), acts);
}

fn note_box(b: &mut Builder, form: &UpkeepForm) {
    b.field(
        &of_box(id::NOTE),
        Field {
            label: Some(w::NOTE.to_owned()),
            value: Some(form.typed.note.clone()),
            lines: Some(5),
            reset: form.reset,
            ..Field::default()
        },
    )
    .quiet("report-note-detail", w::NOTE_DETAIL);
}

fn write(b: &mut Builder, form: &UpkeepForm) {
    let typed = &form.typed;
    let list = |prefix: &str, items: &[(&str, &str)], chosen: Option<usize>| {
        items
            .iter()
            .enumerate()
            .map(|(i, (_, label))| option(&format!("{prefix}{i}"), label, chosen == Some(i), form))
            .collect::<Vec<_>>()
    };
    section_heading(b, "report-new", w::WRITE);
    note_box(b, form);
    b.small("report-where", w::WHERE, Tone::Muted)
        .controls(
            "report-screens",
            list(id::SCREEN, &w::SCREENS, typed.screen),
        )
        .small("report-broker", w::WHICH_BROKER, Tone::Muted)
        .controls(
            "report-brokers",
            list(id::BROKER, &w::BROKERS, typed.broker),
        )
        .field(
            &of_box(id::CODE),
            Field {
                label: Some(w::CODE.to_owned()),
                value: Some(typed.code.clone()),
                reset: form.reset,
                width: Some(380.0),
                ..Field::default()
            },
        )
        .controls(
            "report-write-acts",
            vec![
                act(id::SHOW, w::SHOW_REPORT, Look::Primary, form),
                act(id::CANCEL, w::CANCEL, Look::Ghost, form),
            ],
        );
    said(b, form);
}

fn sent(b: &mut Builder, reports: &[ProblemReport]) {
    if reports.is_empty() {
        return;
    }
    b.heading("report-sent", w::SENT, Some(reports.len().to_string()));
    for report in reports {
        shown(b, report);
    }
}

/// Under Brokers: nothing until the engine answers, or when it has no such
/// part.
pub(super) fn address_part(b: &mut Builder, form: &UpkeepForm) {
    if let Answer::Told(Standing::Address(standing)) = &form.answer {
        address(b, form, standing);
    }
}

fn address(b: &mut Builder, form: &UpkeepForm, standing: &AddressStanding) {
    section_heading(b, "address", w::ADDRESS);
    b.quiet("address-detail", w::ADDRESS_DETAIL);
    if standing
        .brokers
        .iter()
        .any(|row| row.state == AddressState::Different)
    {
        b.warning("address-different", w::ADDRESS_WARNING);
    }
    if let Some(now) = &standing.current {
        b.small("address-now", w::address_now(now), Tone::Plain);
    }
    let named = |code: &String| standing.brokers.iter().find(|row| row.broker == *code);
    if let Some(row) = form.typed.registering.as_ref().and_then(named) {
        b.small("address-broker", row.name.clone(), Tone::Plain);
        for (name, label, value) in [
            (id::FIRST, w::ADDRESS_FIRST, &form.typed.first),
            (id::SPARE, w::ADDRESS_SPARE, &form.typed.spare),
        ] {
            b.field(
                &of_box(name),
                Field {
                    label: Some(label.to_owned()),
                    value: Some(value.clone()),
                    submit: Some(of(id::SAVE_ADDRESS)),
                    reset: form.reset,
                    width: Some(260.0),
                    ..Field::default()
                },
            );
        }
        b.quiet("address-empty", w::ADDRESS_EMPTY).controls(
            "address-save",
            vec![
                act(id::SAVE_ADDRESS, w::ADDRESS_SAVE, Look::Primary, form),
                act(id::CANCEL, w::CANCEL, Look::Ghost, form),
            ],
        );
        said(b, form);
        return;
    }
    b.controls(
        "address-look",
        vec![
            act(id::LOOK, w::ADDRESS_LOOK, Look::Outline, form),
            note(w::ADDRESS_ASKS, Tone::Muted),
        ],
    );
    said(b, form);
    b.table(
        "address-brokers",
        Table {
            columns: vec![
                column(w::BROKER, 150.0, false),
                column(w::ADDRESS_REGISTERED, 240.0, true),
                column(w::ADDRESS_RESULT, 120.0, false),
                column("", 100.0, false),
            ],
            rows: standing
                .brokers
                .iter()
                .map(|row| {
                    let tone = match row.state {
                        AddressState::Same => Tone::Good,
                        AddressState::Different => Tone::Bad,
                        AddressState::NotChecked | AddressState::NotTold => Tone::Muted,
                    };
                    vec![
                        Cell::plain(row.name.clone()),
                        Cell::toned(w::addresses(&row.registered), Tone::Muted),
                        Cell::toned(w::address_state(row.state), tone),
                        Cell::press(
                            w::ADDRESS_CHANGE,
                            of(&format!("{}{}", id::REGISTERED, row.broker)),
                        ),
                    ]
                })
                .collect(),
        },
    );
}

fn of_box(name: &str) -> String {
    format!("{}{name}", press::UPKEEP_FIELD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::{Page, Part as Block};

    const NEW: &str = r#"{"set_up":null,"error":null,"backups":[],"last_try":null,"waiting_restore":null,"last_restore":null}"#;
    const USED: &str = r#"{"set_up":{"folder":null,"keep_daily":14,"include_prices":false},"error":null,
        "backups":[{"path":"/b/one","created_utc":"2026-12-29T04:30:00Z","reason":"daily","size":37200000}],
        "last_try":{"at_utc":"2026-12-29T04:30:00Z","reason":"daily","path":null,"error":"the backup folder /x is not there","missing":[]},
        "waiting_restore":{"path":"/b/one","version":"0.1.0","created_utc":"2026-12-29T04:30:00Z","files":3},"last_restore":null}"#;
    const UPDATE: &str = r#"{"version":"0.1.0","can_update":true,"looks_by_itself":true,
        "found":{"version":"0.2.0","page":"https://github.com/x","size":38000000},"ready":"0.2.0","before":"0.0.9",
        "going_back_needs_older_files":true,"last":null,"waiting_for_close":false}"#;
    const REPORT: &str = r#"{"choice":"ask","can_send":false,"waiting":[{"number":"AB","text":"What: a problem\nMode: Practice\n","github_issue":"https://github.com/x"}],"sent":[]}"#;

    fn told(part: Part, text: &str) -> UpkeepForm {
        let standing = match part {
            Part::Backup => Standing::Backup(serde_json::from_str(text).expect("backup")),
            Part::Updates => Standing::Updates(serde_json::from_str(text).expect("update")),
            Part::Reports => Standing::Reports(serde_json::from_str(text).expect("report")),
            Part::Address => Standing::Address(serde_json::from_str(text).expect("address")),
            Part::Erase => Standing::Erase(serde_json::from_str(text).expect("erase")),
        };
        UpkeepForm {
            answer: Answer::Told(standing),
            ..UpkeepForm::new()
        }
    }

    fn page(form: &UpkeepForm) -> Page {
        let mut b = Builder::window();
        blocks(&mut b, form);
        b.finish()
    }

    fn has(page: &Page, id: &str) -> bool {
        page.blocks.iter().any(|b| b.id == id)
    }

    /// The ids of every button that takes a press.
    fn buttons(page: &Page) -> Vec<String> {
        page.blocks
            .iter()
            .filter_map(|b| match &b.part {
                Block::Controls { controls } => Some(controls),
                _ => None,
            })
            .flatten()
            .filter_map(|c| match c {
                Control::Button {
                    id,
                    disabled: false,
                    ..
                } => id.strip_prefix(press::UPKEEP).map(str::to_owned),
                _ => None,
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn backups_start_with_a_passphrase_that_is_typed_twice() {
        let mut form = told(Part::Backup, NEW);
        let shown = page(&form);
        assert!(has(&shown, "backup-lost") && !has(&shown, "backups"));
        assert_eq!(form.typed.choices(), Err(w::TOO_SHORT));
        form.typed.passphrase.fill("a long passphrase");
        assert_eq!(form.typed.choices(), Err(w::DIFFERENT));
        form.typed.again.fill("a long passphrase");
        assert_eq!(form.typed.choices(), Ok(KEEP_DAILY));
        form.typed.keep = "0".to_owned();
        assert_eq!(form.typed.choices(), Err(w::KEEP_BAD));
        // No typed passphrase is ever put on the page.
        let json = serde_json::to_string(&page(&form)).expect("json");
        assert!(!json.contains("a long passphrase"));
    }

    #[::core::prelude::v1::test]
    fn a_failed_backup_and_a_restore_that_waits_are_said_first() {
        let form = told(Part::Backup, USED);
        let shown = page(&form);
        assert!(has(&shown, "restore-waits") && has(&shown, "backup-last"));
        assert!(has(&shown, "backup-list") && !has(&shown, "backup-lost"));
        assert!(buttons(&shown).contains(&id::DONT_RESTORE.to_owned()));
    }

    #[::core::prelude::v1::test]
    fn a_restore_needs_the_passphrase_and_a_check_keeps_it() {
        let mut form = told(Part::Backup, USED);
        form.typed.file = Some("/b/one".to_owned());
        assert!(!buttons(&page(&form)).contains(&id::RESTORE.to_owned()));
        form.typed.its_passphrase.fill("its own passphrase");
        assert!(buttons(&page(&form)).contains(&id::RESTORE.to_owned()));
        let answer = || Local::Told(Standing::Backup(serde_json::from_str(USED).expect("read")));
        form.take(Some(("check", Some(w::CHECKED))), answer());
        assert!(!form.typed.its_passphrase.is_empty());
        form.take(Some(("restore", None)), answer());
        assert!(form.typed.its_passphrase.is_empty() && form.typed.file.is_none());
    }

    #[::core::prelude::v1::test]
    fn an_update_takes_a_second_press_when_the_engine_asks_for_one() {
        let mut form = told(Part::Updates, UPDATE);
        let first = buttons(&page(&form));
        assert!(first.contains(&id::INSTALL.to_owned()));
        assert!(!first.contains(&id::ANYWAY.to_owned()));
        form.take(
            Some((id::INSTALL, None)),
            Local::Refused {
                code: Some(NEEDS_A_YES.to_owned()),
                why: "A market is open now.".to_owned(),
            },
        );
        let shown = page(&form);
        assert!(has(&shown, "update-anyway-why"));
        let second = buttons(&shown);
        assert!(second.contains(&id::ANYWAY.to_owned()));
        assert!(!second.contains(&id::INSTALL.to_owned()));
        // Going back was not asked about, and still says what it does.
        assert!(second.contains(&id::GO_BACK.to_owned()));
        assert!(has(&shown, "update-back-files"));
    }

    #[::core::prelude::v1::test]
    fn after_going_back_the_newer_version_is_returned_to() {
        let shown = |version: &str, before: &str| {
            let mut standing: UpdateStanding = serde_json::from_str(UPDATE).expect("read");
            standing.version = version.to_owned();
            standing.before = Some(before.to_owned());
            let mut form = told(Part::Updates, UPDATE);
            form.answer = Answer::Told(Standing::Updates(standing));
            serde_json::to_string(&page(&form)).expect("json")
        };
        assert!(shown("0.0.10", "0.0.9").contains("Go back to 0.0.9"));
        let newer = shown("0.0.9", "0.0.10");
        assert!(newer.contains("Return to 0.0.10") && !newer.contains("Go back"));
        assert!(shown("0.1.0-beta", "0.1.0").contains("Return to 0.1.0"));
    }

    #[::core::prelude::v1::test]
    fn a_safety_notice_is_above_everything_else() {
        let text = UPDATE.replacen(
            '{',
            r#"{"safety_notices":[{"id":"lots","text":"This version counts lots wrongly."}],"#,
            1,
        );
        let shown = page(&told(Part::Updates, &text));
        let at = |id: &str| shown.blocks.iter().position(|block| block.id == id);
        assert!(at("update-safety-lots").expect("shown") < at("update-ready").expect("shown"));
    }

    #[::core::prelude::v1::test]
    fn why_an_update_was_undone_is_said_once() {
        let shown = |why: &str| {
            let mut standing: UpdateStanding = serde_json::from_str(UPDATE).expect("read");
            standing.last = Some(flinttrade_view::upkeep::LastUpdate {
                wanted: "0.0.3".to_owned(),
                from: "0.0.1".to_owned(),
                outcome: UpdateOutcome::PutBack,
                why: Some(why.to_owned()),
                note: None,
            });
            let mut form = told(Part::Updates, UPDATE);
            form.answer = Answer::Told(Standing::Updates(standing));
            page(&form)
        };
        let late = shown("version 0.0.3 did not start in time");
        assert!(has(&late, "update-last") && !has(&late, "update-why"));
        assert!(has(&shown("the disk is full"), "update-why"));
    }

    #[::core::prelude::v1::test]
    fn the_desk_closes_only_when_the_engine_waits_for_it() {
        let answer = |waits: bool| {
            let mut standing: UpdateStanding = serde_json::from_str(UPDATE).expect("read");
            standing.waiting_for_close = waits;
            Ok(Local::Told(Standing::Updates(standing)))
        };
        assert!(closes(&answer(true)));
        assert!(!closes(&answer(false)));
        assert!(!closes(&Err(LinkError::NotRunning)));
        assert!(!closes(&Ok(Local::NotThere)));
    }

    #[::core::prelude::v1::test]
    fn everything_is_deleted_only_after_the_pin_and_a_second_press() {
        const ERASE: &str = r#"{"goes":[{"what":"workspace","path":"/w","size":5}],
            "stays":["/copies"],"backups_go":true,"error":null,"waiting_for_close":false}"#;
        let mut form = told(Part::Erase, ERASE);
        let shown = page(&form);
        assert!(has(&shown, "erase-brokers") && has(&shown, "erase-backups"));
        assert!(has(&shown, "erase-stays-0"));
        assert!(buttons(&shown).is_empty());
        form.typed.pin.fill("482100");
        assert_eq!(buttons(&page(&form)), [id::ERASE]);
        form.typed.anyway = Some((id::ERASE_START, w::ERASE_SURE.to_owned()));
        let sure = page(&form);
        assert_eq!(buttons(&sure), [id::CANCEL, id::ANYWAY]);
        assert!(
            !serde_json::to_string(&sure)
                .expect("json")
                .contains("482100")
        );
        // A wrong PIN starts again from nothing typed.
        form.take(
            Some((id::ERASE_START, None)),
            Local::Refused {
                code: Some("pin_wrong".to_owned()),
                why: "Not changed. Wrong PIN.".to_owned(),
            },
        );
        assert!(form.typed.pin.is_empty() && form.typed.anyway.is_none());
        assert!(has(&page(&form), "upkeep-note"));
        let waits = ERASE.replace("close\":false", "close\":true");
        let standing = serde_json::from_str(&waits).expect("read");
        assert!(closes(&Ok(Local::Told(Standing::Erase(standing)))));
        let cannot = ERASE.replace("\"error\":null", "\"error\":\"no\"");
        form.typed.pin.fill("482100");
        form.answer = told(Part::Erase, &cannot).answer;
        assert!(buttons(&page(&form)).is_empty());
    }

    #[::core::prelude::v1::test]
    fn a_report_is_shown_line_for_line_and_sent_only_when_it_can_be() {
        let mut form = told(Part::Reports, REPORT);
        let shown = page(&form);
        let Some(Block::Lines { lines }) = shown
            .blocks
            .iter()
            .find(|b| b.id == "report-AB")
            .map(|b| &b.part)
        else {
            panic!("no report");
        };
        let text: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(text, ["What: a problem", "Mode: Practice"]);
        assert!(!buttons(&shown).contains(&"send:AB".to_owned()));
        assert!(buttons(&shown).contains(&"github:AB".to_owned()));
        if let Answer::Told(Standing::Reports(standing)) = &mut form.answer {
            standing.can_send = true;
        }
        assert!(buttons(&page(&form)).contains(&"send:AB".to_owned()));
    }

    #[::core::prelude::v1::test]
    fn an_address_a_broker_does_not_expect_is_said_first() {
        let same = r#"{"current":"203.0.113.4","brokers":[
            {"broker":"one","name":"One","registered":["203.0.113.4"],"state":"same"},
            {"broker":"two","name":"Two","registered":[],"state":"not_told"}]}"#;
        let mut form = told(Part::Address, same);
        assert!(!has(&page(&form), "address-different"));
        assert_eq!(buttons(&page(&form)), [id::LOOK]);
        form = told(Part::Address, &same.replace("\"same\"", "\"different\""));
        assert!(has(&page(&form), "address-different"));
        form.typed.registering = Some("one".to_owned());
        assert_eq!(buttons(&page(&form)), [id::SAVE_ADDRESS, id::CANCEL]);
        // An engine without it adds nothing to Brokers.
        form.answer = Answer::NotThere;
        let mut b = Builder::window();
        address_part(&mut b, &form);
        assert!(b.finish().blocks.is_empty());
    }

    #[::core::prelude::v1::test]
    fn nothing_can_be_pressed_twice_while_an_act_is_on_its_way() {
        for (part, text) in [
            (Part::Backup, USED),
            (Part::Updates, UPDATE),
            (Part::Reports, REPORT),
        ] {
            let mut form = told(part, text);
            form.asking = Some(Some(w::MAKING));
            assert!(buttons(&page(&form)).is_empty(), "{part:?}");
        }
    }
}
