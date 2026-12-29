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
            saving: None,
        }
    }

    fn drop_pin(&mut self) {
        self.pin.clear();
        self.pin_reset += 1;
    }

    /// Forgets what was typed, the PIN with it.
    fn clear(&mut self) {
        self.form.clear();
        self.reset += 1;
        self.drop_pin();
        self.note = None;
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
        } else if !self.risk.form.untouched() || !self.risk.pin.is_empty() {
            self.risk.clear();
        } else {
            self.risk.note = None;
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
                this.limits_answer(generation, result, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn limits_answer(
        &mut self,
        generation: u64,
        result: Result<LimitsChange, LinkError>,
        cx: &mut Context<'_, Self>,
    ) {
        match result {
            Ok(LimitsChange::Saved(page)) => {
                self.risk.form.clear();
                self.risk.note = Some((w::LIMITS_SAVED.to_owned(), Tone::Up));
                self.risk.follow(Some(&page.limits));
                let practice = self.desk.read(cx).practice.clone();
                practice.update(cx, |practice, cx| {
                    practice.set_limits(Some(page));
                    cx.notify();
                });
            }
            Ok(LimitsChange::Refused(why)) => {
                let why = why.unwrap_or_else(|| w::LIMITS_REFUSED.to_owned());
                self.risk.note = Some((why, Tone::Bad));
            }
            Err(error) => {
                self.risk.note = Some((w::LIMITS_NOT_KNOWN.to_owned(), Tone::Bad));
                let link = self.engine_link(cx);
                link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
            }
        }
    }

    /// The section.
    pub(super) fn risk_page(&self, b: &mut Builder, cx: &App) {
        self.kill_part(b, cx);
        match self.limits_page(cx) {
            Some(page) => limits_part(b, page, &self.risk),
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
