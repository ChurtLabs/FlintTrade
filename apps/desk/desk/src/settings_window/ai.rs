//! Settings, Risk and safety: AI's Live permission. Who has it now with
//! Stop, then one AI, one account, a last day and the PIN to give it.
//!
//! The engine keeps it and holds every AI order to it; the desk only reads,
//! gives and ends it, while the section is shown. The PIN is masked and
//! never sent text, held in a wiped buffer ([`SecretEntry`]) until Allow,
//! and emptied then and whenever another section is shown. An engine on its
//! older order routes has no such permission, and then nothing is shown.

use flinttrade_core::ist::IstDateTime;
use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Table},
    page::Control,
    page::Field,
    page::Look,
};
use flinttrade_view::brokers::{AccountRow, Brokers, account_name};
use flinttrade_view::en_in;
use flinttrade_view::engine::{
    Ai, AiPermissionChange, AiPermissionEvent, AiPermissionPage, BrokerCatalogue, VaultAccounts,
};
use flinttrade_view::words::settings as w;
use gpui_kit::*;
use time::Date;
use zeroize::Zeroize as _;

use super::{SettingsView, press, section_heading};
use crate::engine::{
    POLL, Reader,
    client::{Change, LinkError, Part},
    entry::{Kind, SecretEntry},
};
use crate::page::{Builder, button, column, noted};
use crate::settings_panel::Section;

/// How many of its changes are listed.
const CHANGES: usize = 10;

/// The last days offered, in days from today.
const LENGTHS: [i64; 4] = [0, 7, 14, 30];

/// What was read for the part.
struct AiRead {
    /// `None` with an engine that has no such permission.
    page: Option<Part<AiPermissionPage>>,
    accounts: Part<VaultAccounts>,
    catalogue: Part<BrokerCatalogue>,
}

/// What was read, chosen and typed, and the change on its way.
pub struct AiForm {
    /// The last answer, with the link generation it was read with.
    read: Option<(u64, AiRead)>,
    ai: Option<Ai>,
    /// The account, as its broker and id.
    account: Option<(String, String)>,
    until: Option<Date>,
    pin: SecretEntry,
    /// Moves when the PIN's box should empty.
    pin_reset: u64,
    note: Option<String>,
    reading: Option<Task<()>>,
    poll: Option<Task<()>>,
    asking: Option<Task<()>>,
}

fn name(ai: Ai) -> &'static str {
    match ai {
        Ai::Codex => w::AI_CODEX,
        Ai::Studio => w::AI_STUDIO,
    }
}

/// An answer the desk can't read counts as not open, so the permission and
/// its Stop still show without the accounts or the brokers' names.
fn or_not_open<T>(read: Result<Part<T>, LinkError>) -> Result<Part<T>, LinkError> {
    match read {
        Err(LinkError::Unreadable(_)) => Ok(Part::NotOpen),
        read => read,
    }
}

/// An account in words: its name and its masked id.
fn account_words(row: &AccountRow) -> String {
    format!("{} {}", row.title, row.id)
}

/// The last days `page` allows, soonest first.
fn days(page: &AiPermissionPage) -> Vec<Date> {
    LENGTHS
        .iter()
        .filter_map(|&days| page.today.checked_add(time::Duration::days(days)))
        .filter(|day| *day <= page.latest)
        .collect()
}

impl AiForm {
    pub fn new() -> Self {
        Self {
            read: None,
            ai: None,
            account: None,
            until: None,
            pin: SecretEntry::new(Kind::Code),
            pin_reset: 0,
            note: None,
            reading: None,
            poll: None,
            asking: None,
        }
    }

    fn drop_pin(&mut self) {
        self.pin.clear();
        self.pin_reset += 1;
    }

    /// Forgets what was chosen and typed.
    fn clear(&mut self) {
        self.ai = None;
        self.account = None;
        self.until = None;
        self.drop_pin();
    }

    fn page(&self) -> Option<&AiPermissionPage> {
        self.read.as_ref()?.1.page.as_ref()?.read()
    }

    /// Takes what was read, and drops a choice it no longer offers.
    fn take(&mut self, generation: u64, read: AiRead) {
        self.read = Some((generation, read));
        let offered = self.page().map(days).unwrap_or_default();
        self.until = self.until.filter(|day| offered.contains(day));
        let accounts = self.read.as_ref().and_then(|(_, r)| r.accounts.read());
        let known = |(broker, id): &(String, String)| {
            accounts.is_some_and(|page| {
                page.accounts
                    .iter()
                    .any(|a| a.adapter_id == *broker && a.account_id == *id)
            })
        };
        if !self.account.as_ref().is_some_and(known) {
            self.account = None;
        }
    }

    /// Takes a press of one of the choices: `ai:0`, `account:1`, `day:2`.
    fn choose(&mut self, choice: &str) {
        let Some((kind, index)) = choice
            .split_once(':')
            .and_then(|(kind, i)| Some((kind, i.parse::<usize>().ok()?)))
        else {
            return;
        };
        match kind {
            "ai" => self.ai = Ai::ALL.get(index).copied().or(self.ai),
            "account" => {
                let picked = self
                    .read
                    .as_ref()
                    .and_then(|(_, r)| r.accounts.read()?.accounts.get(index))
                    .map(|a| (a.adapter_id.clone(), a.account_id.clone()));
                self.account = picked.or_else(|| self.account.take());
            }
            "day" => {
                let picked = self.page().and_then(|page| days(page).get(index).copied());
                self.until = picked.or(self.until);
            }
            _ => {}
        }
        self.note = None;
    }

    /// Whether Allow can be pressed.
    fn ready(&self) -> bool {
        self.asking.is_none()
            && !self.pin.is_empty()
            && self.ai.is_some()
            && self.account.is_some()
            && self.until.is_some()
    }
}

impl SettingsView {
    /// Reads the permission and the accounts every [`POLL`] while the
    /// section is shown, and forgets everything when another is.
    pub(super) fn sync_ai(&mut self, cx: &mut Context<'_, Self>) {
        if self.section(cx) != Section::Risk {
            if self.ai.poll.take().is_some() {
                self.ai.reading = None;
                self.ai.read = None;
                self.ai.note = None;
                self.ai.clear();
            }
            return;
        }
        if self.ai.poll.is_some() {
            return;
        }
        self.ai.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |this, cx| this.read_ai(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }

    /// Follows the link: reads again when the session changed, and forgets
    /// what was read when there is none.
    pub(super) fn follow_ai(&mut self, cx: &mut Context<'_, Self>) {
        if self.section(cx) != Section::Risk {
            return;
        }
        match self.engine_link(cx).read(cx).reader() {
            Some(reader) => {
                let current = self.ai.read.as_ref().map(|(g, _)| *g);
                if current != Some(reader.generation) && self.ai.reading.is_none() {
                    self.read_ai(cx);
                }
            }
            None => {
                self.ai.read = None;
                self.ai.reading = None;
                self.ai.clear();
            }
        }
    }

    pub(super) fn read_ai(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.engine_link(cx).read(cx).reader() else {
            return;
        };
        let Reader {
            client,
            session,
            generation,
        } = reader;
        let job = cx.background_executor().spawn(async move {
            Ok::<_, LinkError>(AiRead {
                page: client.ai_permission(&session)?,
                accounts: or_not_open(client.broker_accounts(&session))?,
                catalogue: or_not_open(client.broker_catalogue(&session))?,
            })
        });
        self.ai.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.ai.reading = None;
                let link = this.engine_link(cx);
                if link.read(cx).reader().map(|r| r.generation) != Some(generation) {
                    return;
                }
                match result {
                    Ok(read) => this.ai.take(generation, read),
                    Err(error) => {
                        this.ai.read = None;
                        link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn choose_ai(&mut self, choice: &str, cx: &mut Context<'_, Self>) {
        self.ai.choose(choice);
        cx.notify();
    }

    /// The PIN's box changed: the buffer takes what it holds now, and the
    /// posted copy is wiped.
    pub(super) fn ai_pin_typed(&mut self, mut text: String, cx: &mut Context<'_, Self>) {
        self.ai.pin.fill(&text);
        text.zeroize();
        cx.notify();
    }

    /// Gives the permission chosen, with the PIN.
    pub(super) fn give_ai(&mut self, cx: &mut Context<'_, Self>) {
        if !self.ai.ready() {
            return;
        }
        let (Some(ai), Some((broker, account)), Some(until)) =
            (self.ai.ai, self.ai.account.clone(), self.ai.until)
        else {
            return;
        };
        let Some(reader) = self.ai_reader(cx) else {
            return;
        };
        let pin = self.ai.pin.take();
        self.ai.drop_pin();
        self.ask_ai(reader, cx, move |reader| {
            reader
                .client
                .give_ai_permission(&reader.session, &pin, ai, (&broker, &account), until)
        });
    }

    /// Ends the permission at once.
    pub(super) fn stop_ai(&mut self, cx: &mut Context<'_, Self>) {
        if self.ai.asking.is_some() {
            return;
        }
        if let Some(reader) = self.ai_reader(cx) {
            self.ask_ai(reader, cx, |reader| {
                reader.client.end_ai_permission(&reader.session)
            });
        }
    }

    /// The reader for a change, or `None` on a locked desk or with the link
    /// asked to look again.
    fn ai_reader(&self, cx: &mut Context<'_, Self>) -> Option<Reader> {
        if self.desk.read(cx).desk_lock.read(cx).is_locked() {
            return None;
        }
        let link = self.engine_link(cx);
        let reader = link.read(cx).reader();
        if reader.is_none() {
            link.update(cx, |link, cx| link.refresh(cx));
        }
        reader
    }

    fn ask_ai(
        &mut self,
        reader: Reader,
        cx: &mut Context<'_, Self>,
        ask: impl FnOnce(&Reader) -> Result<Change<AiPermissionPage>, LinkError> + Send + 'static,
    ) {
        self.ai.note = None;
        // A read that began before the change would show what was.
        self.ai.reading = None;
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move { ask(&reader) });
        self.ai.asking = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.ai.asking = None;
                match result {
                    Ok(Change::Saved(page)) => {
                        this.ai.clear();
                        if let Some((_, read)) = &mut this.ai.read {
                            read.page = Some(Part::Read(page));
                        }
                    }
                    Ok(Change::Refused(why)) => {
                        this.ai.note = Some(why.unwrap_or_else(|| w::AI_LIVE_REFUSED.to_owned()));
                    }
                    Err(error) => {
                        this.ai.note = Some(w::AI_LIVE_NOT_KNOWN.to_owned());
                        let link = this.engine_link(cx);
                        link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                this.read_ai(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The permission's part of the section.
    pub(super) fn ai_part(&self, b: &mut Builder, _: &App) {
        ai_blocks(b, &self.ai);
    }
}

fn choice(kind: &str, index: usize, label: &str, chosen: bool) -> Control {
    button(
        &format!("{}{kind}:{index}", press::AI),
        label,
        if chosen { Look::Primary } else { Look::Outline },
        false,
    )
}

fn ai_blocks(b: &mut Builder, form: &AiForm) {
    let Some((_, read)) = &form.read else {
        return;
    };
    let Some(part) = &read.page else {
        return;
    };
    section_heading(b, "ai-live", w::AI_LIVE);
    b.quiet("ai-live-detail", w::AI_LIVE_DETAIL);
    let Part::Read(page) = part else {
        b.warning("ai-live-lost", w::AI_LIVE_LOST);
        return;
    };
    let rows = Brokers {
        catalogue: read.catalogue.read(),
        accounts: read.accounts.read(),
        ..Brokers::default()
    }
    .account_rows();
    let accounts = read.accounts.read().map(|page| &page.accounts);
    if let Some(given) = &page.permission {
        let at = accounts.and_then(|all| {
            all.iter()
                .position(|a| a.adapter_id == given.broker && a.account_id == given.account_id)
        });
        let account = at.and_then(|at| rows.get(at)).map_or_else(
            || {
                let id = flinttrade_view::brokers::masked_id(&given.account_id);
                format!("{} {id}", given.broker)
            },
            account_words,
        );
        let until = en_in::date(given.until);
        let (words, tone) = if given.in_force {
            (
                w::ai_live_until(name(given.ai), &account, &until),
                Tone::Warn,
            )
        } else {
            (
                w::ai_live_over(name(given.ai), &account, &until),
                Tone::Plain,
            )
        };
        b.small("ai-live-given", words, tone).controls(
            "ai-live-stop-row",
            vec![button(
                press::AI_STOP,
                w::AI_LIVE_STOP,
                Look::Outline,
                form.asking.is_some(),
            )],
        );
    } else {
        b.small("ai-live-none", w::AI_LIVE_NONE, Tone::Plain);
    }
    match accounts {
        None => {
            b.quiet("ai-live-no-accounts", w::AI_LIVE_ACCOUNTS_LOST);
        }
        Some(all) if all.is_empty() => {
            b.quiet("ai-live-no-accounts", w::AI_LIVE_NO_ACCOUNT);
        }
        Some(all) => give_blocks(b, form, page, all.iter().zip(&rows)),
    }
    history(b, page);
    if let Some(note) = &form.note {
        b.small("ai-live-note", note.clone(), Tone::Bad);
    }
}

/// Who was allowed and when it ended, the newest [`CHANGES`].
fn history(b: &mut Builder, page: &AiPermissionPage) {
    let changes = page.history.as_deref().unwrap_or_default();
    if changes.is_empty() {
        return;
    }
    let row = |change: &AiPermissionChange| {
        let at = change.at_ms.and_then(IstDateTime::from_unix_millis);
        let account = account_name(&change.broker, &change.account_id);
        let ai = name(change.ai);
        let words = match change.event {
            AiPermissionEvent::Given => w::ai_live_given(ai, &account, &en_in::date(change.until)),
            AiPermissionEvent::Stopped => w::ai_live_stopped(ai, &account),
            AiPermissionEvent::KillSwitch => w::ai_live_killed(ai, &account),
        };
        vec![
            noted(
                at.map_or_else(|| w::AI_LIVE_NO_TIME.to_owned(), en_in::date_time),
                None,
                Tone::Muted,
            ),
            Cell::plain(words),
        ]
    };
    b.quiet("ai-live-history", w::AI_LIVE_HISTORY).table(
        "ai-live-changes",
        Table {
            columns: vec![column("", 190.0, false), column("", 480.0, true)],
            rows: changes.iter().take(CHANGES).map(row).collect(),
        },
    );
}

fn give_blocks<'a>(
    b: &mut Builder,
    form: &AiForm,
    page: &AiPermissionPage,
    accounts: impl Iterator<Item = (&'a flinttrade_view::engine::VaultAccount, &'a AccountRow)>,
) {
    let which = Ai::ALL
        .iter()
        .enumerate()
        .map(|(i, &ai)| choice("ai", i, name(ai), form.ai == Some(ai)))
        .collect();
    let accounts = accounts
        .enumerate()
        .map(|(i, (account, row))| {
            let chosen = form
                .account
                .as_ref()
                .is_some_and(|(b, id)| *b == account.adapter_id && *id == account.account_id);
            choice("account", i, &account_words(row), chosen)
        })
        .collect();
    let until = days(page)
        .into_iter()
        .enumerate()
        .map(|(i, day)| choice("day", i, &en_in::date(day), form.until == Some(day)))
        .collect();
    b.quiet("ai-live-which", w::AI_LIVE_WHICH)
        .controls("ai-live-ais", which)
        .quiet("ai-live-account", w::AI_LIVE_ACCOUNT)
        .controls("ai-live-accounts", accounts)
        .quiet("ai-live-day", w::AI_LIVE_LAST_DAY)
        .controls("ai-live-days", until)
        .field(
            press::AI_PIN,
            Field {
                label: Some(w::LIMITS_PIN.to_owned()),
                masked: true,
                numeric: true,
                no_paste: true,
                submit: Some(press::AI_GIVE.to_owned()),
                reset: form.pin_reset,
                width: Some(260.0),
                ..Field::default()
            },
        )
        .controls(
            "ai-live-give-row",
            vec![button(
                press::AI_GIVE,
                if form.asking.is_some() {
                    w::AI_LIVE_ASKING
                } else if page.permission.is_some() {
                    w::AI_LIVE_REPLACE
                } else {
                    w::AI_LIVE_GIVE
                },
                Look::Primary,
                !form.ready(),
            )],
        );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(permission: serde_json::Value, account: Option<&str>) -> AiRead {
        let accounts: Vec<_> = account
            .iter()
            .map(|id| serde_json::json!({"adapter_id": "upstox", "account_id": id}))
            .collect();
        AiRead {
            page: Some(Part::Read(
                serde_json::from_value(serde_json::json!({
                    "permission": permission, "today": "2026-12-28", "latest": "2027-01-27",
                }))
                .expect("page"),
            )),
            accounts: Part::Read(
                serde_json::from_value(serde_json::json!({"accounts": accounts}))
                    .expect("accounts"),
            ),
            catalogue: Part::NotOpen,
        }
    }

    fn shown(form: &AiForm) -> (Vec<String>, String) {
        let mut b = Builder::window();
        ai_blocks(&mut b, form);
        let page = b.finish();
        let sent = serde_json::to_string(&page).expect("json");
        (page.blocks.into_iter().map(|b| b.id).collect(), sent)
    }

    fn has(ids: &[String], id: &str) -> bool {
        ids.iter().any(|b| b == id)
    }

    #[::core::prelude::v1::test]
    fn it_is_given_only_with_every_choice_made_and_the_pin() {
        let mut form = AiForm::new();
        form.take(1, read(serde_json::Value::Null, Some("AB12345678")));
        form.pin.fill("482100");
        for choice in ["ai:0", "account:0", "day:1"] {
            assert!(!form.ready());
            form.choose(choice);
        }
        assert!(form.ready());
        assert_eq!(form.until, Some(time::macros::date!(2027 - 01 - 04)));
        let (ids, sent) = shown(&form);
        assert!(has(&ids, press::AI_PIN) && has(&ids, "ai-live-none"));
        assert!(!has(&ids, "ai-live-stop-row"), "nothing to stop");
        assert!(!sent.contains("482100") && !sent.contains("AB12345678"));
        // A choice that is not there changes nothing.
        for choice in ["ai:9", "account:9", "day:9", "x"] {
            form.choose(choice);
        }
        assert!(form.ready());
        // The account went away.
        form.take(1, read(serde_json::Value::Null, None));
        assert!(!form.ready());
        assert!(has(&shown(&form).0, "ai-live-no-accounts"));
    }

    #[::core::prelude::v1::test]
    fn the_one_given_can_be_stopped_without_the_account_being_listed() {
        let given = |in_force| {
            serde_json::json!({"ai": "studio", "broker": "upstox", "account_id": "AB12345678",
                "until": "2026-12-27", "given_ms": 1, "in_force": in_force})
        };
        let mut form = AiForm::new();
        for (in_force, words) in [(true, "may trade Live"), (false, "ended on 27 Dec 2026")] {
            form.take(1, read(given(in_force), None));
            let (ids, sent) = shown(&form);
            assert!(has(&ids, "ai-live-stop-row"));
            assert!(sent.contains(words), "{sent}");
            assert!(!sent.contains("AB12345678"));
        }
    }

    #[::core::prelude::v1::test]
    fn it_shows_without_the_accounts_or_the_names() {
        let unreadable = Err(LinkError::Unreadable("x".to_owned()));
        assert_eq!(or_not_open::<()>(unreadable), Ok(Part::NotOpen));
        let ended = Err(LinkError::SessionEnded);
        assert_eq!(or_not_open::<()>(ended), Err(LinkError::SessionEnded));
        let mut form = AiForm::new();
        let mut without = read(serde_json::Value::Null, None);
        without.accounts = Part::NotOpen;
        form.take(1, without);
        let ids = shown(&form).0;
        assert!(has(&ids, "ai-live-none") && has(&ids, "ai-live-no-accounts"));
    }

    #[::core::prelude::v1::test]
    fn its_changes_are_listed_without_the_whole_account_id() {
        let mut form = AiForm::new();
        let mut now = read(serde_json::Value::Null, None);
        let Some(Part::Read(page)) = &mut now.page else {
            panic!("a page");
        };
        let change = |event, at_ms: Option<i64>| {
            serde_json::json!({"event": event, "ai": "codex", "broker": "upstox",
                "account_id": "AB12345678", "until": "2026-12-31", "at_ms": at_ms, "by": ""})
        };
        page.history = serde_json::from_value(serde_json::json!([
            change("kill_switch", None),
            change("given", Some(1_798_600_000_000)),
        ]))
        .expect("history");
        form.take(1, now);
        let sent = shown(&form).1;
        assert!(sent.contains("on Upstox ••••5678 by the kill switch"));
        assert!(sent.contains(w::AI_LIVE_NO_TIME) && sent.contains("until 31 Dec 2026"));
        assert!(!sent.contains("AB12345678"));
    }

    #[::core::prelude::v1::test]
    fn an_engine_without_it_shows_nothing() {
        let mut form = AiForm::new();
        assert!(shown(&form).0.is_empty());
        let mut old = read(serde_json::Value::Null, None);
        old.page = None;
        form.take(1, old);
        assert!(shown(&form).0.is_empty());
        let mut lost = read(serde_json::Value::Null, None);
        lost.page = Some(Part::NotOpen);
        form.take(1, lost);
        assert!(has(&shown(&form).0, "ai-live-lost"));
    }
}
