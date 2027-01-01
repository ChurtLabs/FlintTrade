//! Settings, Risk and safety: the desk's own checks, then the engine's
//! order limits with a box for each, saved with the PIN, and the Practice
//! account's day against the loss steps.
//!
//! The limits are the ones [`crate::practice`] reads with the session. The
//! PIN's box is masked and never sent text; what is typed is held in a
//! wiped buffer ([`SecretEntry`]) until Save, and emptied then and whenever
//! another section is shown. An engine on its older order routes keeps no
//! such limits; the section then lists what is set in the engine.

use flinttrade_screens::tracking::{Tone, page::Field, page::Look};
use flinttrade_view::engine::{LimitValue, OrderLimitsPage};
use flinttrade_view::words::settings as w;
use gpui_kit::*;
use std::collections::BTreeMap;
use zeroize::Zeroize as _;

use super::{SettingsView, engine_part, press, rows, section_heading};
use crate::engine::{
    client::{LimitsChange, LinkError},
    entry::{Kind, SecretEntry},
};
use crate::page::{Builder, button};
use crate::risk_limits::{self, Form};
use crate::settings_panel::{self, Row, Section};
use flinttrade_desk_core::live_account::LiveAccount;

/// What was typed over the limits, and the change on its way.
pub struct RiskForm {
    form: Form,
    pin: SecretEntry,
    /// Moves when the limits' boxes should take the values in force.
    reset: u64,
    /// Moves when the PIN's box should empty.
    pin_reset: u64,
    /// The limits the boxes last took.
    shown: Option<BTreeMap<String, LimitValue>>,
    note: Option<(String, Tone)>,
    /// The PIN that lets a paused account's orders in again.
    resume_pin: SecretEntry,
    resume_reset: u64,
    /// What came of pausing an account, or of ending the pause.
    pause_note: Option<(String, Tone)>,
    saving: Option<Task<()>>,
}

impl RiskForm {
    pub fn new() -> Self {
        Self {
            form: Form::default(),
            pin: SecretEntry::new(Kind::Code),
            reset: 0,
            pin_reset: 0,
            shown: None,
            note: None,
            resume_pin: SecretEntry::new(Kind::Code),
            resume_reset: 0,
            pause_note: None,
            saving: None,
        }
    }

    fn drop_pin(&mut self) {
        self.pin.clear();
        self.pin_reset += 1;
    }

    fn drop_resume_pin(&mut self) {
        self.resume_pin.clear();
        self.resume_reset += 1;
    }

    /// Forgets what was typed, the PINs with it.
    fn clear(&mut self) {
        self.form.clear();
        self.reset += 1;
        self.drop_pin();
        self.drop_resume_pin();
        self.note = None;
        self.pause_note = None;
    }

    /// The boxes take `limits` when they changed and nothing was typed.
    fn follow(&mut self, limits: Option<&BTreeMap<String, LimitValue>>) {
        if self.form.untouched() && self.shown.as_ref() != limits {
            self.shown = limits.cloned();
            self.reset += 1;
        }
    }

    /// Whether Save can be pressed.
    fn ready(&self, page: &OrderLimitsPage) -> bool {
        self.saving.is_none()
            && !self.pin.is_empty()
            && self.form.changes(page).is_some_and(|c| !c.is_empty())
    }
}

impl SettingsView {
    fn limits_page<'a>(&self, cx: &'a App) -> Option<&'a OrderLimitsPage> {
        self.desk.read(cx).practice.read(cx).limits()
    }

    /// Follows the limits while the section is shown, and forgets what was
    /// typed when another is.
    pub(super) fn sync_risk(&mut self, cx: &Context<'_, Self>) {
        self.sync_kill(cx);
        if self.section(cx) == Section::Risk {
            let limits = self.limits_page(cx).map(|page| page.limits.clone());
            self.risk.follow(limits.as_ref());
        } else if !self.risk.form.untouched()
            || !self.risk.pin.is_empty()
            || !self.risk.resume_pin.is_empty()
        {
            self.risk.clear();
        } else {
            self.risk.note = None;
            self.risk.pause_note = None;
        }
    }

    /// A limit's box changed.
    pub(super) fn limit_typed(&mut self, name: &str, text: &str, cx: &mut Context<'_, Self>) {
        self.risk.form.set(name, text);
        self.risk.note = None;
        cx.notify();
    }

    /// The PIN's box changed: the buffer takes what it holds now, and the
    /// posted copy is wiped.
    pub(super) fn limits_pin_typed(&mut self, mut text: String, cx: &mut Context<'_, Self>) {
        self.risk.pin.fill(&text);
        text.zeroize();
        cx.notify();
    }

    /// The box for the PIN that ends a pause changed, as above.
    pub(super) fn resume_pin_typed(&mut self, mut text: String, cx: &mut Context<'_, Self>) {
        self.risk.resume_pin.fill(&text);
        text.zeroize();
        cx.notify();
    }

    /// Sends the changed limits with the PIN.
    pub(super) fn save_limits(&mut self, cx: &mut Context<'_, Self>) {
        if self.desk.read(cx).desk_lock.read(cx).is_locked() {
            return;
        }
        let Some(page) = self.limits_page(cx).filter(|page| self.risk.ready(page)) else {
            return;
        };
        let changes = self.risk.form.changes(page).unwrap_or_default();
        let link = self.engine_link(cx);
        let Some(reader) = link.read(cx).reader() else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        let pin = self.risk.pin.take();
        self.risk.drop_pin();
        self.risk.note = None;
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            reader
                .client
                .change_order_limits(&reader.session, &pin, &changes)
        });
        self.risk.saving = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.risk.saving = None;
                if matches!(result, Ok(LimitsChange::Saved(_))) {
                    this.risk.form.clear();
                }
                let words = (w::LIMITS_SAVED, w::LIMITS_NOT_KNOWN);
                this.risk.note = this.limits_answer(generation, result, words, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Pauses new Live orders on `account`, or with the PIN typed lets them
    /// in again.
    pub(super) fn pause_account(
        &mut self,
        account: String,
        pause: bool,
        cx: &mut Context<'_, Self>,
    ) {
        if self.desk.read(cx).desk_lock.read(cx).is_locked()
            || self.risk.saving.is_some()
            || (!pause && self.risk.resume_pin.is_empty())
        {
            return;
        }
        let link = self.engine_link(cx);
        let Some(reader) = link.read(cx).reader() else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        let pin = (!pause).then(|| self.risk.resume_pin.take());
        if pin.is_some() {
            self.risk.drop_resume_pin();
        }
        self.risk.pause_note = None;
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            let pin = pin.as_ref().map(|pin| pin.as_ref());
            (reader.client).pause_account(&reader.session, &account, pin)
        });
        self.risk.saving = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.risk.saving = None;
                let saved = if pause {
                    w::ACCOUNT_PAUSED
                } else {
                    w::ACCOUNT_RESUMED
                };
                this.risk.pause_note =
                    this.limits_answer(generation, result, (saved, w::PAUSE_NOT_KNOWN), cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn limits_answer(
        &mut self,
        generation: u64,
        result: Result<LimitsChange, LinkError>,
        (saved, not_known): (&str, &str),
        cx: &mut Context<'_, Self>,
    ) -> Option<(String, Tone)> {
        match result {
            Ok(LimitsChange::Saved(page)) => {
                self.risk.follow(Some(&page.limits));
                let practice = self.desk.read(cx).practice.clone();
                practice.update(cx, |practice, cx| {
                    practice.set_limits(Some(page));
                    cx.notify();
                });
                Some((saved.to_owned(), Tone::Up))
            }
            Ok(LimitsChange::Refused(why)) => {
                let why = why.unwrap_or_else(|| w::LIMITS_REFUSED.to_owned());
                Some((why, Tone::Bad))
            }
            Err(error) => {
                let link = self.engine_link(cx);
                link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                Some((not_known.to_owned(), Tone::Bad))
            }
        }
    }

    /// The section.
    pub(super) fn risk_page(&self, b: &mut Builder, cx: &App) {
        self.kill_part(b, cx);
        match self.limits_page(cx) {
            Some(page) => {
                let accounts = self.desk.read(cx).practice.read(cx).accounts();
                limits_part(b, page, &self.risk);
                pauses_part(b, &pausable(accounts, &page.paused_accounts), &self.risk);
            }
            None if self.desk.read(cx).practice.read(cx).limits_lost() => {
                section_heading(b, "order-limits", w::ORDER_LIMITS);
                b.warning("order-limits-lost", w::LIMITS_LOST_DETAIL.to_owned());
            }
            None => engine_part(b, Section::Risk),
        }
        self.ai_part(b, cx);
        section_heading(b, "desk-limits", w::DESK_LIMITS);
        rows(
            b,
            "desk-limits-rows",
            &settings_panel::desk_limits(self.limits_page(cx).is_some()),
        );
        b.quiet("desk-limits-detail", w::DESK_LIMITS_DETAIL);
    }
}

/// A Live account that can be paused: its selector, its name, and whether it
/// is.
type Pausable = (String, String, bool);

/// The Live accounts signed in now, then those paused that are not.
fn pausable(accounts: &[LiveAccount], paused: &[String]) -> Vec<Pausable> {
    let mut rows: Vec<Pausable> = accounts
        .iter()
        .map(|account| {
            let selector = format!("{}:{}", account.id.adapter, account.id.account);
            let is = paused.contains(&selector);
            (selector, account.name.clone(), is)
        })
        .collect();
    for selector in paused {
        if !rows.iter().any(|(known, ..)| known == selector) {
            let broker = selector.split(':').next().unwrap_or_default();
            rows.push((selector.clone(), broker.to_owned(), true));
        }
    }
    rows
}

/// Each Live account with what pauses it, or ends its pause.
fn pauses_part(b: &mut Builder, accounts: &[Pausable], risk: &RiskForm) {
    if accounts.is_empty() {
        return;
    }
    section_heading(b, "pause-accounts", w::PAUSE_ACCOUNTS);
    b.quiet("pause-accounts-detail", w::PAUSE_ACCOUNTS_DETAIL);
    if accounts.iter().any(|(_, _, paused)| *paused) {
        b.field(
            press::RESUME_PIN,
            Field {
                label: Some(w::RESUME_PIN.to_owned()),
                masked: true,
                numeric: true,
                no_paste: true,
                reset: risk.resume_reset,
                width: Some(260.0),
                ..Field::default()
            },
        );
    }
    for (selector, name, paused) in accounts {
        let state = if *paused {
            w::ACCOUNT_IS_PAUSED
        } else {
            w::ACCOUNT_TAKES_ORDERS
        };
        let (press, words, off) = if *paused {
            (press::RESUME, w::RESUME_ACCOUNT, risk.resume_pin.is_empty())
        } else {
            (press::PAUSE, w::PAUSE_ACCOUNT, false)
        };
        b.quiet(&format!("paused:{selector}"), format!("{name}: {state}"))
            .controls(
                &format!("pausing:{selector}"),
                vec![button(
                    &format!("{press}{selector}"),
                    words,
                    Look::Outline,
                    off || risk.saving.is_some(),
                )],
            );
    }
    if let Some((text, tone)) = &risk.pause_note {
        b.small("pause-note", text.clone(), *tone);
    }
}

/// The limits' boxes with Save, then the Practice account's day.
fn limits_part(b: &mut Builder, page: &OrderLimitsPage, risk: &RiskForm) {
    section_heading(b, "order-limits", w::ORDER_LIMITS);
    b.quiet("order-limits-detail", w::ORDER_LIMITS_DETAIL);
    for limit in risk.form.boxes(page) {
        let id = format!("{}{}", press::LIMIT, limit.name);
        b.field(
            &id,
            Field {
                label: Some(limit.label),
                value: Some(limit.value),
                numeric: true,
                error: limit.refused.then(|| limit.range.clone()),
                submit: Some(press::SAVE_LIMITS.to_owned()),
                reset: risk.reset,
                width: Some(260.0),
                ..Field::default()
            },
        );
        if !limit.refused {
            b.quiet(&format!("{id}-range"), limit.range);
        }
    }
    b.field(
        press::LIMITS_PIN,
        Field {
            label: Some(w::LIMITS_PIN.to_owned()),
            masked: true,
            numeric: true,
            no_paste: true,
            submit: Some(press::SAVE_LIMITS.to_owned()),
            reset: risk.pin_reset,
            width: Some(260.0),
            ..Field::default()
        },
    )
    .controls(
        "limits-save",
        vec![button(
            press::SAVE_LIMITS,
            if risk.saving.is_some() {
                w::SAVING_LIMITS
            } else {
                w::SAVE_LIMITS
            },
            Look::Primary,
            !risk.ready(page),
        )],
    );
    if let Some((text, tone)) = &risk.note {
        b.small("limits-note", text.clone(), *tone);
    }
    let day = &page.practice_day;
    section_heading(b, "practice-day", w::PRACTICE_DAY);
    if let Some(words) = risk_limits::day_words(day) {
        b.warning("practice-day-stopped", words);
    }
    let day = risk_limits::day_rows(day).map(|(label, value)| Row { label, value });
    rows(b, "practice-day-rows", &day);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::client::AccountId;

    fn page() -> OrderLimitsPage {
        serde_json::from_value(serde_json::json!({
            "limits": {"lots_per_order": 5},
            "ranges": {"lots_per_order":
                {"label": "Lots per order", "least": "1", "most": "500", "whole": true}},
            "practice_day": {"opening": "1000000", "pnl": "-31000", "pauses_at_loss": "30000",
                "closes_at_loss": "50000", "paused": true, "closed": false},
        }))
        .expect("limits")
    }

    #[::core::prelude::v1::test]
    fn save_waits_for_a_change_and_the_pin() {
        let page = page();
        let mut risk = RiskForm::new();
        assert!(!risk.ready(&page));
        risk.form.set(risk_limits::LOTS, "3");
        assert!(!risk.ready(&page), "no PIN yet");
        risk.pin.fill("482100");
        assert!(risk.ready(&page));
        risk.form.set(risk_limits::LOTS, "900");
        assert!(!risk.ready(&page), "outside its range");
        risk.clear();
        assert!(risk.pin.is_empty() && risk.form.untouched());
    }

    #[::core::prelude::v1::test]
    fn the_section_shows_each_limit_and_never_the_pin() {
        let mut risk = RiskForm::new();
        risk.pin.fill("482100");
        let mut b = Builder::window();
        limits_part(&mut b, &page(), &risk);
        let page = b.finish();
        let has = |id: &str| page.blocks.iter().any(|b| b.id == id);
        assert!(has("limit:lots_per_order") && has(press::LIMITS_PIN));
        assert!(has("practice-day-stopped"));
        let sent = serde_json::to_string(&page).expect("json");
        assert!(!sent.contains("482100"));
    }

    #[::core::prelude::v1::test]
    fn an_account_is_paused_at_once_and_let_in_again_with_the_pin() {
        let account = LiveAccount {
            id: AccountId {
                adapter: "upstox".to_owned(),
                account: "AB12".to_owned(),
            },
            name: "Upstox \u{2022}\u{2022}12".to_owned(),
            whole: false,
            tried: false,
        };
        let paused = ["dhan:9".to_owned()];
        let rows = pausable(std::slice::from_ref(&account), &paused);
        let taken = ("upstox:AB12".to_owned(), account.name, false);
        let away = ("dhan:9".to_owned(), "dhan".to_owned(), true);
        assert_eq!(rows, [taken, away]);

        let mut risk = RiskForm::new();
        let off = |risk: &RiskForm, press: &str| {
            let mut b = Builder::window();
            pauses_part(&mut b, &rows, risk);
            let page = serde_json::to_value(b.finish()).expect("json").to_string();
            let at = page.find(press).expect("the button");
            let button = &page[page[..at].rfind('{').expect("open")..];
            button[..button.find('}').expect("end")].contains("\"disabled\":true")
        };
        assert!(!off(&risk, "pause-account:upstox:AB12"));
        assert!(off(&risk, "resume-account:dhan:9"), "no PIN yet");
        risk.pin.fill("482100");
        assert!(
            off(&risk, "resume-account:dhan:9"),
            "that one is for the limits"
        );
        risk.resume_pin.fill("482100");
        assert!(!off(&risk, "resume-account:dhan:9"));
        risk.pause_note = Some((w::ACCOUNT_PAUSED.to_owned(), Tone::Up));
        let mut b = Builder::window();
        pauses_part(&mut b, &rows, &risk);
        let page = serde_json::to_string(&b.finish()).expect("json");
        assert!(page.contains(press::RESUME_PIN) && page.contains(w::ACCOUNT_PAUSED));
        assert!(!page.contains("482100"));
        let mut b = Builder::window();
        pauses_part(&mut b, &rows[..1], &risk);
        let page = serde_json::to_string(&b.finish()).expect("json");
        assert!(!page.contains(press::RESUME_PIN), "nothing to let in");
    }

    #[::core::prelude::v1::test]
    fn typing_is_not_overwritten_when_the_limits_are_read_again() {
        let mut risk = RiskForm::new();
        let first = page().limits;
        risk.follow(Some(&first));
        let reset = risk.reset;
        risk.follow(Some(&first));
        assert_eq!(risk.reset, reset);
        risk.form.set(risk_limits::LOTS, "3");
        risk.follow(None);
        assert_eq!(risk.reset, reset);
    }
}
