//! The desk's notices: every event says itself in a toast and a sound, and
//! what you may need later is kept in the history behind the bell.
//!
//! An [`Event`] has a category (orders, safety, system or AI, the
//! categories of FlintTrade's notification centre), a toast style, a title,
//! its text and the widget it is about. [`announce`] shows its toast, plays
//! its sound and records it in the [`History`]: fills and refusals, safety
//! blocks and scan alerts. Scan alerts are kept quietly, with no toast or
//! sound, since they can come often; a symbol is named for a scan at most
//! once a session. Safety notices do not fade:
//! they stay until acknowledged, which marks them read, and play the safety
//! alert ([`Cue::Safety`]), which the sounds switch cannot silence while
//! Live is on ([`crate::sound::audible`]).
//!
//! The history is `flinttrade-store`'s notice database
//! ([`flinttrade_store::notices`]): `notices.db` in the FlintTrade
//! workspace when there is one, so it survives restarts and a workspace
//! rollback and can be searched from the Journal, else `desk-notices.db`
//! beside the layout. It keeps the newest
//! [`MAX_NOTICES`](flinttrade_store::notices::MAX_NOTICES). The desk keeps
//! a copy in memory to draw from and writes every change through. A
//! `--bench` run keeps its notices in memory only.
//!
//! Every notice records the mode in effect when it was made, or No mode.
//! A broker or feed going down, a reconciliation mismatch, the decision
//! model turning Degraded and a Studio job finishing have their categories
//! ready, but the desk reads none of them yet, and it makes none up.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use flinttrade_core::codes::Mode;
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::notices::{Category, MAX_NOTICES, NewNotice, Notice, NoticeDb};
use flinttrade_view::{
    en_in,
    spoken::spoken,
    words::{self, desk},
};
use gpui_kit::component::{
    Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    notification::Notification,
};
use gpui_kit::*;

use crate::{
    app::Desk, instrument::Instrument, logbook, order_gate::sticky, sound::Cue, voice::Aloud,
    widgets::WidgetKind,
};

/// The history's file beside the layout, when there is no workspace.
pub const FILE: &str = "desk-notices.db";
/// The most notices the history lists at once; the rest are kept for the
/// Journal's search.
pub const LISTED: usize = 200;
/// Closed candles before a scan alert may name the same symbol again: a
/// whole session.
pub const SCAN_COOLDOWN: u64 = crate::feed::SESSION_SECONDS / crate::feed::CANDLE_SECONDS;

/// The account a notice comes from: the mode in effect, or No mode.
#[must_use]
pub const fn account(mode: Option<Mode>) -> &'static str {
    match mode {
        Some(mode) => words::mode(mode),
        None => words::top_bar::NO_MODE,
    }
}

/// A category's name.
#[must_use]
pub const fn category_name(category: Category) -> &'static str {
    match category {
        Category::Orders => desk::NOTICES_ORDERS,
        Category::Safety => desk::NOTICES_SAFETY,
        Category::System => desk::NOTICES_SYSTEM,
        Category::Ai => desk::NOTICES_AI,
    }
}

/// How a toast looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Something to know.
    Info,
    /// Something to look at.
    Warning,
    /// Something that did not go through.
    Error,
}

/// One thing that happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// What it is about.
    pub category: Category,
    /// How its toast looks.
    pub tone: Tone,
    /// Its title.
    pub title: String,
    /// Its text.
    pub body: String,
    /// The widget it is about, if any.
    pub link: Option<WidgetKind>,
    /// Kept in the history only, with no toast or sound: for what comes
    /// often, such as scan alerts.
    pub quiet: bool,
    /// The desk order it is about. Its toast takes the place of the order's
    /// last one, so what became of an order never waits behind "sent".
    pub order: Option<u64>,
}

/// The kind of toast an order has one of.
struct OrderToast;

impl Event {
    /// An event with no link.
    #[must_use]
    pub fn new(
        category: Category,
        tone: Tone,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            category,
            tone,
            title: title.into(),
            body: body.into(),
            link: None,
            quiet: false,
            order: None,
        }
    }

    /// The event, about the desk's order `id`.
    #[must_use]
    pub const fn of_order(mut self, id: u64) -> Self {
        self.order = Some(id);
        self
    }

    /// The event, kept in the history only.
    #[must_use]
    pub const fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// The event, linked to the widget it is about.
    #[must_use]
    pub const fn link(mut self, kind: WidgetKind) -> Self {
        self.link = Some(kind);
        self
    }

    /// Whether its toast stays until acknowledged: every safety notice.
    /// A safety notice is never quiet.
    #[must_use]
    pub fn sticky(&self) -> bool {
        self.category == Category::Safety
    }

    /// Whether it shows a toast and plays its sound.
    #[must_use]
    pub fn loud(&self) -> bool {
        !self.quiet || self.sticky()
    }

    /// Its sound: the safety alert for a safety notice, the failed-order
    /// sound for refusals, and a soft tap for the rest. The desk fills no
    /// order, so no notice sounds the filled-order cue yet.
    #[must_use]
    pub const fn cue(&self) -> Cue {
        match (self.category, self.tone) {
            (Category::Safety, _) => Cue::Safety,
            (Category::Orders, Tone::Error | Tone::Warning) => Cue::OrderFailed,
            (Category::Orders, Tone::Info) | (Category::System | Category::Ai, _) => Cue::Tab,
        }
    }

    /// What the voice reads of it, when `choice` has it read at all. While
    /// the desk is `locked`, only that there is one: whoever is in the room
    /// is not told what is traded.
    #[must_use]
    pub fn aloud(&self, choice: Aloud, locked: bool) -> Option<String> {
        match choice {
            Aloud::Off => return None,
            Aloud::Notices if !self.loud() => return None,
            Aloud::Notices | Aloud::Everything => {}
        }
        Some(if locked {
            words::voice::LOCKED.to_owned()
        } else {
            spoken(&format!(
                "{}. {}",
                self.title.trim_end_matches('.'),
                self.body
            ))
        })
    }

    /// The event as the history records it, shown at `at` with `mode` in
    /// effect.
    #[must_use]
    pub fn record(&self, mode: Option<Mode>, at: IstDateTime) -> NewNotice {
        NewNotice {
            at_ms: at.unix_millis(),
            category: self.category,
            account: account(mode).to_owned(),
            title: self.title.clone(),
            body: self.body.clone(),
            link: self.link.map(link_text),
        }
    }
}

/// A link as the history keeps it: `widget:open_interest`.
#[must_use]
pub fn link_text(kind: WidgetKind) -> String {
    let name = serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    format!("widget:{name}")
}

/// The widget a kept link names, if it names one this desk has.
#[must_use]
pub fn parse_link(text: &str) -> Option<WidgetKind> {
    let name = text.strip_prefix("widget:")?;
    serde_json::from_value(serde_json::Value::String(name.to_owned())).ok()
}

/// Where the history is kept: `notices.db` in the workspace `workspace`
/// when that is a directory, else [`FILE`] beside the layout file `layout`.
#[must_use]
pub fn place(workspace: Option<&Path>, layout: &Path) -> PathBuf {
    match workspace.filter(|dir| dir.is_dir()) {
        Some(dir) => dir.join(flinttrade_store::notices::DB_NAME),
        None => layout.parent().unwrap_or_else(|| Path::new(".")).join(FILE),
    }
}

/// The notice history: the store's database and a copy in memory, newest
/// first, that every change is written through.
pub struct History {
    db: Option<NoticeDb>,
    items: Vec<Notice>,
    saved: bool,
    next_id: i64,
}

impl History {
    /// The history in `db`, read back; `saved` says whether `db` is a file
    /// that outlives the run. Without a database the history is kept in
    /// memory for the run.
    #[must_use]
    pub fn new(db: Option<NoticeDb>, saved: bool) -> Self {
        let items = db
            .as_ref()
            .map(|db| match db.list(None, MAX_NOTICES) {
                Ok(items) => items,
                Err(e) => {
                    logbook::note(&format!("notices: cannot read the history ({e})"));
                    Vec::new()
                }
            })
            .unwrap_or_default();
        let next_id = items.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        Self {
            saved: saved && db.is_some(),
            db,
            items,
            next_id,
        }
    }

    /// The history at `path`, or one kept in memory when it cannot be
    /// opened (said in the log).
    #[must_use]
    pub fn open(path: &Path) -> Self {
        match NoticeDb::open(path) {
            Ok(db) => {
                logbook::note(&format!("notices: history in {}", path.display()));
                Self::new(Some(db), true)
            }
            Err(e) => {
                logbook::note(&format!(
                    "notices: cannot open {} ({e}); kept for this run only",
                    path.display()
                ));
                Self::in_memory()
            }
        }
    }

    /// A history kept in memory for this run only.
    #[must_use]
    pub fn in_memory() -> Self {
        Self::new(NoticeDb::open_in_memory().ok(), false)
    }

    /// Whether the history outlives this run.
    #[must_use]
    pub const fn saved(&self) -> bool {
        self.saved
    }

    fn failed(&self, what: &str, e: &impl std::fmt::Display) {
        logbook::note(&format!("notices: could not {what} ({e})"));
    }

    /// Records `notice`, unread; answers its id.
    pub fn record(&mut self, notice: &NewNotice) -> i64 {
        let stored = self.db.as_mut().and_then(|db| match db.add(notice) {
            Ok(stored) => Some(stored),
            Err(e) => {
                logbook::note(&format!("notices: could not record a notice ({e})"));
                None
            }
        });
        let stored = stored.unwrap_or_else(|| Notice {
            id: self.next_id,
            at_ms: notice.at_ms,
            category: notice.category,
            account: notice.account.clone(),
            title: notice.title.clone(),
            body: notice.body.clone(),
            link: notice.link.clone(),
            read: false,
        });
        self.next_id = self.next_id.max(stored.id + 1);
        let id = stored.id;
        self.items.insert(0, stored);
        self.items.truncate(MAX_NOTICES);
        id
    }

    /// The notice with this id.
    #[must_use]
    pub fn get(&self, id: i64) -> Option<&Notice> {
        self.items.iter().find(|n| n.id == id)
    }

    /// The notices of `filter`, or every notice, newest first.
    pub fn shown(&self, filter: Option<Category>) -> impl Iterator<Item = &Notice> {
        self.items
            .iter()
            .filter(move |n| filter.is_none_or(|c| n.category == c))
    }

    /// How many notices of `filter`, or of every category, are unread.
    #[must_use]
    pub fn unread(&self, filter: Option<Category>) -> usize {
        self.shown(filter).filter(|n| !n.read).count()
    }

    /// Marks a notice read; answers whether it was unread.
    pub fn mark_read(&mut self, id: i64) -> bool {
        let Some(notice) = self.items.iter_mut().find(|n| n.id == id && !n.read) else {
            return false;
        };
        notice.read = true;
        if let Some(Err(e)) = self.db.as_ref().map(|db| db.mark_read(id)) {
            self.failed("mark a notice read", &e);
        }
        true
    }

    /// Marks every notice of `filter`, or every notice, read; answers how
    /// many were unread.
    pub fn mark_all_read(&mut self, filter: Option<Category>) -> usize {
        let mut changed = 0;
        for notice in &mut self.items {
            if !notice.read && filter.is_none_or(|c| notice.category == c) {
                notice.read = true;
                changed += 1;
            }
        }
        if let Some(Err(e)) = self.db.as_ref().map(|db| db.mark_all_read(filter)) {
            self.failed("mark notices read", &e);
        }
        changed
    }

    /// Deletes a notice; answers whether it was there.
    pub fn dismiss(&mut self, id: i64) -> bool {
        let before = self.items.len();
        self.items.retain(|n| n.id != id);
        if let Some(Err(e)) = self.db.as_ref().map(|db| db.dismiss(id)) {
            self.failed("dismiss a notice", &e);
        }
        self.items.len() != before
    }

    /// Deletes every notice of `filter`, or every notice; answers how many
    /// went.
    pub fn clear(&mut self, filter: Option<Category>) -> usize {
        let before = self.items.len();
        self.items
            .retain(|n| filter.is_some_and(|c| n.category != c));
        if let Some(Err(e)) = self.db.as_ref().map(|db| db.clear(filter)) {
            self.failed("clear notices", &e);
        }
        before - self.items.len()
    }

    /// The newest `limit` notices of `filter` whose title, text or account
    /// holds `query`, in either case, newest first: the store's search,
    /// which the Journal will use.
    #[must_use]
    pub fn search(&self, query: &str, filter: Option<Category>, limit: usize) -> Vec<Notice> {
        match self.db.as_ref().map(|db| db.search(query, filter, limit)) {
            Some(Ok(found)) => found,
            Some(Err(e)) => {
                self.failed("search the notices", &e);
                Vec::new()
            }
            None => {
                let query = query.trim().to_lowercase();
                self.shown(filter)
                    .filter(|n| {
                        [&n.title, &n.body, &n.account]
                            .iter()
                            .any(|t| t.to_lowercase().contains(&query))
                    })
                    .take(limit)
                    .cloned()
                    .collect()
            }
        }
    }
}

/// What the history shows: whether it is open, which category and which
/// notice is chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Board {
    /// Whether the history is showing.
    pub open: bool,
    /// The category shown, or every category.
    pub filter: Option<Category>,
    /// The chosen notice.
    pub selected: Option<i64>,
}

/// A key the history reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    /// The notice above.
    Up,
    /// The notice below.
    Down,
    /// The newest.
    First,
    /// The oldest listed.
    Last,
}

/// The notice chosen after `step` from `selected`, among `ids` (top to
/// bottom). Nothing chosen goes to the first; a choice no longer listed
/// starts again from the first; the ends hold.
#[must_use]
pub fn step(selected: Option<i64>, ids: &[i64], step: Move) -> Option<i64> {
    let last = ids.len().checked_sub(1)?;
    let at = selected.and_then(|id| ids.iter().position(|&i| i == id));
    let to = match (at, step) {
        (_, Move::First) | (None, _) => 0,
        (_, Move::Last) => last,
        (Some(i), Move::Up) => i.saturating_sub(1),
        (Some(i), Move::Down) => (i + 1).min(last),
    };
    ids.get(to).copied()
}

/// When a notice was shown, in IST: the time today, the date and time on
/// another day.
#[must_use]
pub fn when_text(at_ms: i64, now: IstDateTime) -> String {
    let Some(at) = IstDateTime::from_unix_millis(at_ms) else {
        return desk::NOT_AVAILABLE.to_owned();
    };
    if at.date() == now.date() {
        en_in::clock(at)
    } else {
        en_in::date_time(at)
    }
}

/// The bell's count: nothing when all is read, `99+` past 99.
#[must_use]
pub fn badge(unread: usize) -> Option<String> {
    match unread {
        0 => None,
        1..=99 => Some(en_in::quantity(i64::try_from(unread).unwrap_or(0))),
        _ => Some("99+".to_owned()),
    }
}

/// The bell's name for a screen reader: `Notices, 3 unread`.
#[must_use]
pub fn bell_label(unread: usize) -> String {
    if unread == 0 {
        desk::NOTICES.to_owned()
    } else {
        format!(
            "{}, {} {}",
            desk::NOTICES,
            en_in::quantity(i64::try_from(unread).unwrap_or(i64::MAX)),
            desk::UNREAD
        )
    }
}

/// One row of the history, in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The notice's id.
    pub id: i64,
    /// Its category.
    pub category: Category,
    /// Its category's name.
    pub category_name: &'static str,
    /// When, in IST.
    pub when: String,
    /// The account it came from.
    pub account: String,
    /// Its title.
    pub title: String,
    /// Its text.
    pub body: String,
    /// The widget it is about, with the widget's name.
    pub link: Option<(WidgetKind, &'static str)>,
    /// Whether it has been read.
    pub read: bool,
    /// The row for a screen reader: `Unread. Safety, 10:20:30 IST,
    /// Practice. Safety: Kill switch on.`
    pub label: String,
}

/// The rows the history lists at `now` for `notices` (newest first): at
/// most [`LISTED`].
#[must_use]
pub fn rows<'a>(notices: impl IntoIterator<Item = &'a Notice>, now: IstDateTime) -> Vec<Row> {
    notices
        .into_iter()
        .take(LISTED)
        .map(|n| {
            let link = n
                .link
                .as_deref()
                .and_then(parse_link)
                .map(|kind| (kind, kind.name()));
            let when = when_text(n.at_ms, now);
            let category_name = category_name(n.category);
            let label = format!(
                "{}{category_name}, {when}, {}. {}: {}",
                if n.read {
                    String::new()
                } else {
                    format!("{}. ", desk::NOTICE_UNREAD)
                },
                n.account,
                n.title,
                n.body
            );
            Row {
                id: n.id,
                category: n.category,
                category_name,
                when,
                account: n.account.clone(),
                title: n.title.clone(),
                body: n.body.clone(),
                link,
                read: n.read,
                label,
            }
        })
        .collect()
}

/// What the history lists: the notices of `filter` whose text holds
/// `query` (the store's search) when there is a query, else every notice
/// of `filter`; newest first, at most [`LISTED`]. Also answers how many
/// there are in all, past what is listed when there is no query.
#[must_use]
pub fn listed(history: &History, filter: Option<Category>, query: &str) -> (Vec<Notice>, usize) {
    if query.trim().is_empty() {
        let total = history.shown(filter).count();
        (history.shown(filter).take(LISTED).cloned().collect(), total)
    } else {
        let found = history.search(query, filter, LISTED);
        let total = found.len();
        (found, total)
    }
}

/// The history's foot when it lists fewer than it holds: `Showing the
/// newest 200 of 1,234.`
#[must_use]
pub fn more_text(listed: usize, total: usize) -> Option<String> {
    (total > listed).then(|| {
        let count = |n: usize| en_in::quantity(i64::try_from(n).unwrap_or(i64::MAX));
        format!(
            "{} {} {} {}.",
            desk::SHOWING_NEWEST,
            count(listed),
            desk::OF,
            count(total)
        )
    })
}

/// The saved scans' alerts: which symbols match each scan now, and when
/// each last alerted, so a symbol alerts when it starts to match and not
/// again within [`SCAN_COOLDOWN`] candles.
#[derive(Clone, Debug, Default)]
pub struct ScanWatch {
    mark: Option<u64>,
    matching: BTreeMap<u32, BTreeSet<Instrument>>,
    alerted: BTreeMap<(u32, Instrument), u64>,
}

impl ScanWatch {
    /// Whether the closed candle `mark` is new to the watch, so the scans
    /// need working out again.
    #[must_use]
    pub fn due(&self, mark: u64) -> bool {
        self.mark != Some(mark)
    }

    /// Takes the matches at the closed candle `mark`: `(scan id, scan name,
    /// symbols)`. Answers one event per scan with symbols that started to
    /// match and have not alerted within the cooldown. The first look only
    /// learns what matches, so opening the desk alerts nothing.
    pub fn look(&mut self, mark: u64, now: &[(u32, String, Vec<Instrument>)]) -> Vec<Event> {
        let first = self.mark.is_none();
        self.mark = Some(mark);
        let mut events = Vec::new();
        let mut matching = BTreeMap::new();
        for (id, name, symbols) in now {
            let before = self.matching.get(id);
            let fresh: Vec<Instrument> = symbols
                .iter()
                .copied()
                .filter(|s| !before.is_some_and(|b| b.contains(s)))
                .filter(|s| {
                    self.alerted
                        .get(&(*id, *s))
                        .is_none_or(|&at| mark.saturating_sub(at) >= SCAN_COOLDOWN)
                })
                .collect();
            if !first && !fresh.is_empty() {
                for s in &fresh {
                    self.alerted.insert((*id, *s), mark);
                }
                let names: Vec<String> = fresh.iter().map(|s| s.short()).collect();
                events.push(
                    Event::new(
                        Category::System,
                        Tone::Info,
                        desk::SCAN_ALERT,
                        format!("{name} {}: {}", desk::NOW_MATCHES, names.join(", ")),
                    )
                    .link(WidgetKind::Automation)
                    .quiet(),
                );
            }
            matching.insert(*id, symbols.iter().copied().collect());
        }
        self.matching = matching;
        // Old alert times no longer quiet anything.
        self.alerted
            .retain(|_, at| mark.saturating_sub(*at) < SCAN_COOLDOWN);
        events
    }
}

/// The history and what it shows, shared by the bell and the history
/// panel.
pub struct NoticeLog {
    /// The history.
    pub history: History,
    /// What the panel shows.
    pub board: Board,
}

impl NoticeLog {
    /// Opens the history with `id` chosen, on every category.
    pub fn show(&mut self, id: i64) {
        self.board = Board {
            open: true,
            filter: None,
            selected: Some(id),
        };
    }
}

/// The toast for `event`, recorded in `log` as `id`. A safety toast stays
/// until acknowledged, which marks it read; clicking any other opens the
/// history at it.
fn toast(event: &Event, id: i64, log: &Entity<NoticeLog>) -> Notification {
    let notice = match event.tone {
        Tone::Info => Notification::info(event.body.clone()),
        Tone::Warning => Notification::warning(event.body.clone()),
        Tone::Error => Notification::error(event.body.clone()),
    }
    .title(event.title.clone());
    let notice = match event.order {
        Some(order) => notice.id1::<OrderToast>(order),
        None => notice,
    };
    let log = log.clone();
    if event.sticky() {
        sticky(notice)
            .on_close({
                let log = log.clone();
                move |_, cx| {
                    log.update(cx, |l, cx| {
                        if l.history.mark_read(id) {
                            cx.notify();
                        }
                    });
                }
            })
            .action(|_, _, cx| {
                let toast = cx.entity();
                Button::new("acknowledge")
                    .label(desk::ACKNOWLEDGE)
                    .xsmall()
                    .primary()
                    .on_click(move |_, window, cx| {
                        toast.update(cx, |n, cx| n.dismiss(window, cx));
                    })
            })
    } else {
        notice.on_click(move |_, _, cx| {
            log.update(cx, |l, cx| {
                l.show(id);
                cx.notify();
            });
        })
    }
}

/// Says `event`: its toast in `window` (none when no window is open), its
/// sound, and a line in the history; a quiet event only the line. Answers
/// the notice's id.
pub fn announce(event: &Event, window: Option<&mut Window>, cx: &mut App) -> i64 {
    let desk = Desk::global(cx);
    let log = desk.read(cx).notices.clone();
    let mode = desk.read(cx).practice.read(cx).mode();
    let id = log.update(cx, |l, cx| {
        let id = l.history.record(&event.record(mode, crate::top_bar::now()));
        cx.notify();
        id
    });
    desk.read(cx).read_out(event, cx);
    if !event.loud() {
        return id;
    }
    desk.read(cx).play(event.cue());
    if let Some(window) = window {
        window.push_notification(toast(event, id, &log), cx);
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month, Time};

    #[::core::prelude::v1::test]
    fn what_became_of_an_order_and_every_warning_is_shown() {
        // `announce` with no window writes the history and shows nothing.
        for (name, source, silent) in [
            ("order_gate", include_str!("order_gate.rs"), 0),
            ("live_orders", include_str!("live_orders_window.rs"), 0),
            // Only the step into a mode, which the top bar shows.
            ("practice", include_str!("practice.rs"), 1),
        ] {
            let found = source.matches("announce(&event, None, cx").count();
            assert_eq!(found, silent, "{name}");
        }
        let gate = include_str!("order_gate.rs");
        assert_eq!(gate.matches("say_in_main(").count(), 6);
    }

    fn at(day: u8, h: u8, m: u8, s: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, day).expect("date"),
            Time::from_hms(h, m, s).expect("time"),
        )
    }

    fn event(category: Category, title: &str) -> Event {
        Event::new(category, Tone::Info, title, format!("{title} text"))
    }

    fn history() -> History {
        History::in_memory()
    }

    #[::core::prelude::v1::test]
    fn events_pick_their_sound_and_stay_when_they_are_safety() {
        let refused = Event::new(Category::Orders, Tone::Error, "r", "b");
        let halt = Event::new(Category::Safety, Tone::Error, "s", "b");
        let alert = Event::new(Category::System, Tone::Info, "a", "b");
        assert_eq!(refused.cue(), Cue::OrderFailed);
        assert_eq!(halt.cue(), Cue::Safety);
        // A safety notice sounds the alarm whatever its toast says.
        for tone in [Tone::Info, Tone::Warning] {
            assert_eq!(
                Event::new(Category::Safety, tone, "s", "b").cue(),
                Cue::Safety
            );
        }
        assert_eq!(alert.cue(), Cue::Tab);
        assert_eq!(
            Event::new(Category::Ai, Tone::Warning, "", "").cue(),
            Cue::Tab
        );
        assert!(halt.sticky());
        assert!(!refused.sticky() && !alert.sticky());
        // Quiet events are kept without a toast, except safety, which is
        // always said aloud.
        assert!(refused.loud() && alert.loud() && halt.loud());
        assert!(!alert.clone().quiet().loud());
        assert!(halt.clone().quiet().loud());
    }

    #[::core::prelude::v1::test]
    fn the_voice_reads_what_was_asked_for_and_nothing_of_it_when_locked() {
        let order = Event::new(
            Category::Orders,
            Tone::Info,
            "Order filled",
            "SELL 65 NIFTY05JAN27FUT at ₹24,305.40.",
        );
        let scan = event(Category::System, "Scan").quiet();
        let halt = event(Category::Safety, "Safety").quiet();
        for one in [&order, &scan, &halt] {
            assert_eq!(one.aloud(Aloud::Off, false), None);
            assert!(one.aloud(Aloud::Everything, false).is_some());
        }
        assert_eq!(scan.aloud(Aloud::Notices, false), None);
        assert!(halt.aloud(Aloud::Notices, false).is_some());
        assert_eq!(
            order.aloud(Aloud::Notices, false).as_deref(),
            Some("Order filled. Sell 65 NIFTY future 05 JAN at 24305.40 rupees.")
        );
        assert_eq!(
            order.aloud(Aloud::Notices, true).as_deref(),
            Some(words::voice::LOCKED)
        );
    }

    #[::core::prelude::v1::test]
    fn events_record_the_mode_and_their_link() {
        let moment = at(15, 10, 20, 30);
        let e = Event::new(Category::Safety, Tone::Warning, "Safety", "Kill switch on.")
            .link(WidgetKind::Safety);
        let n = e.record(None, moment);
        assert_eq!(n.at_ms, moment.unix_millis());
        assert_eq!(n.account, words::top_bar::NO_MODE);
        assert_eq!(e.record(Some(Mode::Practice), moment).account, "Practice");
        assert_eq!(n.category, Category::Safety);
        assert_eq!(n.link.as_deref(), Some("widget:safety"));
        assert_eq!(
            (n.title.as_str(), n.body.as_str()),
            ("Safety", "Kill switch on.")
        );
        assert_eq!(event(Category::Orders, "x").record(None, moment).link, None);
        // Every widget's link reads back; anything else names none.
        for &(_, kinds) in &crate::widgets::WidgetGroup::ALL {
            for &kind in kinds {
                assert_eq!(parse_link(&link_text(kind)), Some(kind));
            }
        }
        assert_eq!(link_text(WidgetKind::OpenInterest), "widget:open_interest");
        for odd in ["", "widget:", "widget:teapot", "screen:safety", "safety"] {
            assert_eq!(parse_link(odd), None, "{odd}");
        }
    }

    #[::core::prelude::v1::test]
    fn the_history_lives_in_the_workspace_when_there_is_one() {
        let dir =
            std::env::temp_dir().join(format!("flinttrade-desk-notices-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let layout = dir.join("desk-layout.json");
        assert_eq!(
            place(Some(&dir), &layout),
            dir.join(flinttrade_store::notices::DB_NAME)
        );
        let missing = dir.join("no-such-workspace");
        assert_eq!(place(Some(&missing), &layout), dir.join(FILE));
        assert_eq!(place(None, &layout), dir.join(FILE));
        assert_eq!(
            place(None, Path::new("layout.json")),
            Path::new("").join(FILE)
        );

        // A file history outlives the run and keeps every change.
        let path = dir.join(FILE);
        let _ = std::fs::remove_file(&path);
        let mut saved = History::open(&path);
        assert!(saved.saved());
        let id = saved.record(&event(Category::Safety, "kept").record(None, at(15, 10, 0, 0)));
        saved.record(&event(Category::Orders, "gone").record(None, at(15, 10, 1, 0)));
        assert!(saved.mark_read(id));
        let gone = saved.shown(None).next().expect("newest").id;
        assert!(saved.dismiss(gone));
        drop(saved);
        let again = History::open(&path);
        let kept: Vec<&Notice> = again.shown(None).collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].title, "kept");
        assert!(kept[0].read);
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!History::in_memory().saved());
        assert!(!History::new(None, true).saved());
    }

    #[::core::prelude::v1::test]
    fn the_history_marks_dismisses_and_clears_through_the_store() {
        let mut h = history();
        let a = h.record(&event(Category::Orders, "a").record(None, at(15, 10, 0, 0)));
        let b = h.record(&event(Category::Safety, "b").record(None, at(15, 10, 0, 1)));
        let c = h.record(&event(Category::System, "c").record(None, at(15, 10, 0, 2)));
        let titles = |h: &History, f| h.shown(f).map(|n| n.title.clone()).collect::<Vec<_>>();
        assert_eq!(titles(&h, None), ["c", "b", "a"]);
        assert_eq!(titles(&h, Some(Category::Safety)), ["b"]);
        assert_eq!((h.unread(None), h.unread(Some(Category::Orders))), (3, 1));
        assert!(h.mark_read(a));
        assert!(!h.mark_read(a));
        assert!(!h.mark_read(99));
        assert_eq!(h.unread(None), 2);
        assert_eq!(h.mark_all_read(Some(Category::Safety)), 1);
        assert_eq!(h.unread(None), 1);
        assert!(h.get(b).expect("b").read);
        assert!(h.dismiss(c));
        assert!(!h.dismiss(c));
        assert_eq!(h.clear(Some(Category::Ai)), 0);
        assert_eq!(h.clear(Some(Category::Orders)), 1);
        assert_eq!(titles(&h, None), ["b"]);
        // The store saw every change: the search reads it.
        assert_eq!(h.search("", None, 10).len(), 1);
        assert_eq!(h.clear(None), 1);
        assert!(h.shown(None).next().is_none() && h.search("", None, 10).is_empty());
        // A history with no database still works for the run.
        let mut bare = History::new(None, false);
        let x = bare.record(&event(Category::Ai, "x").record(None, at(15, 9, 30, 0)));
        let y = bare.record(&event(Category::Ai, "y").record(None, at(15, 9, 31, 0)));
        assert!(y > x);
        assert_eq!(bare.search("X TEXT", None, 10).len(), 1);
        assert_eq!(bare.search("x", Some(Category::Orders), 10).len(), 0);
    }

    #[::core::prelude::v1::test]
    fn search_finds_notices_for_the_journal() {
        let mut h = history();
        for (category, title, body) in [
            (
                Category::Orders,
                "Order not placed",
                "BUY 2 lots NIFTY 24,000 CE",
            ),
            (Category::Safety, "Safety", "MTM breaker tripped"),
            (
                Category::System,
                "Scan alert",
                "RSI strong now matches: AMBER",
            ),
        ] {
            h.record(
                &Event::new(category, Tone::Info, title, body)
                    .record(Some(Mode::Practice), at(15, 11, 0, 0)),
            );
        }
        let titles = |found: Vec<Notice>| found.into_iter().map(|n| n.title).collect::<Vec<_>>();
        assert_eq!(titles(h.search("breaker", None, 10)), ["Safety"]);
        assert_eq!(titles(h.search("amber", None, 10)), ["Scan alert"]);
        assert_eq!(h.search("practice", None, 10).len(), 3);
        assert_eq!(h.search("practice", None, 2).len(), 2);
        assert!(h.search("breaker", Some(Category::Orders), 10).is_empty());
    }

    #[::core::prelude::v1::test]
    fn the_keyboard_moves_through_the_list() {
        let ids = [30, 20, 10];
        assert_eq!(step(None, &ids, Move::Down), Some(30));
        assert_eq!(step(None, &ids, Move::Up), Some(30));
        assert_eq!(step(Some(30), &ids, Move::Down), Some(20));
        assert_eq!(step(Some(10), &ids, Move::Down), Some(10));
        assert_eq!(step(Some(30), &ids, Move::Up), Some(30));
        assert_eq!(step(Some(10), &ids, Move::Up), Some(20));
        assert_eq!(step(Some(20), &ids, Move::Last), Some(10));
        assert_eq!(step(Some(20), &ids, Move::First), Some(30));
        // A dismissed choice starts again from the top; an empty list has
        // nothing to choose.
        assert_eq!(step(Some(99), &ids, Move::Down), Some(30));
        assert_eq!(step(Some(30), &[], Move::Down), None);
    }

    #[::core::prelude::v1::test]
    fn rows_read_in_ist_with_the_account_and_link() {
        let mut h = history();
        let today = at(15, 14, 0, 0);
        h.record(
            &Event::new(Category::Safety, Tone::Warning, "Safety", "Kill switch on.")
                .link(WidgetKind::Safety)
                .record(Some(Mode::Practice), at(15, 10, 20, 30)),
        );
        h.record(&event(Category::Orders, "Yesterday").record(None, at(14, 15, 5, 0)));
        let (listed, total) = listed(&h, None, "");
        assert_eq!(total, 2);
        let rows = rows(&listed, today);
        // Newest first: the one recorded last, though it is older.
        assert_eq!(rows[0].title, "Yesterday");
        assert_eq!(rows[0].when, "14 Dec 2026, 15:05 IST");
        assert_eq!(rows[0].link, None);
        assert_eq!(rows[1].when, "10:20:30 IST");
        assert_eq!(rows[1].account, "Practice");
        assert_eq!(rows[1].category_name, "Safety");
        assert_eq!(
            rows[1].link,
            Some((WidgetKind::Safety, desk::WIDGET_SAFETY))
        );
        assert_eq!(
            rows[1].label,
            "Unread. Safety, 10:20:30 IST, Practice. Safety: Kill switch on."
        );
        let id = rows[1].id;
        h.mark_read(id);
        let (safety, _) = super::listed(&h, Some(Category::Safety), " ");
        let rows = super::rows(&safety, today);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].read);
        assert!(rows[0].label.starts_with("Safety, 10:20:30 IST"));
        // Times from before the epoch's range read as not available.
        assert_eq!(when_text(i64::MAX, today), desk::NOT_AVAILABLE);
    }

    #[::core::prelude::v1::test]
    fn the_list_and_the_bell_count_in_indian_grouping() {
        let mut h = history();
        for i in 0..(LISTED + 5) {
            let s = u8::try_from(i % 60).expect("small");
            h.record(&event(Category::Orders, "n").record(None, at(15, 11, 0, s)));
        }
        let (shown, total) = listed(&h, None, "");
        let rows = rows(&shown, at(15, 12, 0, 0));
        assert_eq!((rows.len(), total), (LISTED, LISTED + 5));
        // A search lists what it found, no more than the list holds.
        let (found, all) = listed(&h, None, "N TEXT");
        assert_eq!((found.len(), all), (LISTED, LISTED));
        assert_eq!(listed(&h, Some(Category::Ai), "n").1, 0);
        assert_eq!(
            more_text(rows.len(), total).as_deref(),
            Some("Showing the newest 200 of 205.")
        );
        assert_eq!(more_text(3, 3), None);
        assert_eq!(
            more_text(200, 4_800).as_deref(),
            Some("Showing the newest 200 of 4,800.")
        );
        assert_eq!(badge(0), None);
        assert_eq!(badge(7).as_deref(), Some("7"));
        assert_eq!(badge(99).as_deref(), Some("99"));
        assert_eq!(badge(100).as_deref(), Some("99+"));
        assert_eq!(bell_label(0), "Notices");
        assert_eq!(bell_label(1_500), "Notices, 1,500 unread");
        // The categories' names are the history's filters.
        let names: Vec<&str> = Category::ALL.iter().map(|&c| category_name(c)).collect();
        assert_eq!(names, ["Orders", "Safety", "System", "AI"]);
    }

    #[::core::prelude::v1::test]
    fn scan_alerts_name_symbols_as_they_start_to_match() {
        let amber = Instrument::test_share(0);
        let fut = Instrument::NIFTY_FUT;
        let scan = |symbols: Vec<Instrument>| vec![(4_u32, "RSI strong".to_owned(), symbols)];
        let mut watch = ScanWatch::default();
        assert!(watch.due(1));
        // The first look learns what matches and says nothing.
        assert!(watch.look(1, &scan(vec![amber])).is_empty());
        assert!(!watch.due(1) && watch.due(2));
        // A symbol that starts to match alerts once, with its scan's name.
        let events = watch.look(2, &scan(vec![amber, fut]));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].category, Category::System);
        assert_eq!(events[0].title, desk::SCAN_ALERT);
        assert_eq!(events[0].body, "RSI strong now matches: FUT");
        assert_eq!(events[0].link, Some(WidgetKind::Automation));
        // Scan alerts can come often: kept, not toasted.
        assert!(!events[0].loud());
        assert_eq!(SCAN_COOLDOWN, 375);
        assert!(watch.look(3, &scan(vec![amber, fut])).is_empty());
        // Gone and back within the cooldown: quiet.
        assert!(watch.look(4, &scan(vec![amber])).is_empty());
        assert!(watch.look(5, &scan(vec![amber, fut])).is_empty());
        // Gone and back after it: alerts again.
        assert!(watch.look(6, &scan(vec![amber])).is_empty());
        let later = 2 + SCAN_COOLDOWN;
        let events = watch.look(later, &scan(vec![amber, fut]));
        assert_eq!(events.len(), 1);
        // Several new symbols make one notice; a scan that stops being
        // looked at is forgotten.
        let other = vec![(9_u32, "Gap up".to_owned(), vec![])];
        assert!(watch.look(later + 1, &other).is_empty());
        let events = watch.look(
            later + 2,
            &[(9, "Gap up".to_owned(), vec![fut, Instrument::test_share(1)])],
        );
        assert_eq!(events.len(), 1);
        assert!(events[0].body.starts_with("Gap up now matches: FUT, "));
    }
}
