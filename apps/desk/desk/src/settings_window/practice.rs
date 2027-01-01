//! Settings, Practice: the money the Practice account starts with, and
//! starting that account again, which asks once more first.
//!
//! The account is the engine's: the desk shows what it last read and sends
//! the change. Nothing here reaches a broker.

use flinttrade_core::Decimal;
use flinttrade_screens::tracking::{Tone, page::Field, page::Look};
use flinttrade_view::en_in;
use flinttrade_view::engine::{PracticeFunds, route};
use flinttrade_view::words::practice_settings as w;
use gpui_kit::{App, Context, Task};
use serde::Deserialize;

use super::{SettingsView, press, section_heading};
use crate::engine::client::{LinkError, Local, Part};
use crate::page::{Builder, button};
use crate::settings_panel::Section;

/// What was typed, asked and answered.
#[derive(Default)]
pub struct PracticeForm {
    money: String,
    /// Moves when the box should empty.
    reset: u64,
    /// Starting again was pressed once.
    sure: bool,
    note: Option<(String, Tone)>,
    asking: Option<Task<()>>,
}

/// The engine's answer: the account's money after the change.
#[derive(Deserialize)]
struct Changed {}

/// The amount typed: rupees, with or without commas.
fn typed(text: &str) -> Option<Decimal> {
    let plain: String = text
        .chars()
        .filter(|c| !matches!(c, ',' | '₹' | ' '))
        .collect();
    let amount = Decimal::from_str_exact(&plain).ok()?;
    (amount >= Decimal::ONE_THOUSAND).then_some(amount)
}

impl SettingsView {
    /// Forgets what was typed when another section is shown.
    pub(super) fn sync_practice(&mut self, cx: &Context<'_, Self>) {
        if self.section(cx) != Section::Practice && self.practice.asking.is_none() {
            let reset = self.practice.reset + 1;
            self.practice = PracticeForm {
                reset,
                ..PracticeForm::default()
            };
        }
    }

    pub(super) fn practice_money_typed(&mut self, text: String, cx: &mut Context<'_, Self>) {
        self.practice.money = text;
        self.practice.note = None;
        cx.notify();
    }

    pub(super) fn press_practice(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let desk = self.desk.read(cx);
        if desk.desk_lock.read(cx).is_locked() || self.practice.asking.is_some() {
            return;
        }
        let form = &mut self.practice;
        form.note = None;
        match id {
            press::PRACTICE_MONEY_SAVE => {
                if let Some(money) = typed(&form.money) {
                    let body = serde_json::json!({"starting_capital": money.to_string()});
                    self.ask_practice(route::PRACTICE_MONEY, &body, w::MONEY_SAVED, cx);
                } else {
                    form.note = Some((w::MONEY_WRONG.to_owned(), Tone::Bad));
                }
            }
            press::PRACTICE_AGAIN => form.sure = true,
            press::PRACTICE_KEEP => form.sure = false,
            press::PRACTICE_CLEAR if form.sure => {
                let body = serde_json::json!({"confirm": true});
                self.ask_practice(route::PRACTICE_START_AGAIN, &body, w::CLEARED, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn ask_practice(
        &mut self,
        path: &'static str,
        body: &serde_json::Value,
        done: &'static str,
        cx: &mut Context<'_, Self>,
    ) {
        let link = self.engine_link(cx);
        let Some(reader) = link.read(cx).reader() else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        let generation = reader.generation;
        let body = body.to_string().into_bytes();
        let job = cx.background_executor().spawn(async move {
            let (client, session) = (&reader.client, &reader.session);
            client.local::<Changed>(session, path, Some(&body))
        });
        self.practice.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.practice.answered(&answer, done);
                match &answer {
                    Ok(Local::Told(_)) => {
                        let practice = this.desk.read(cx).practice.clone();
                        practice.update(cx, |practice, cx| practice.read_again(cx));
                    }
                    Err(error) => {
                        let link = this.engine_link(cx);
                        link.update(cx, |link, cx| link.read_failed(generation, error, cx));
                    }
                    Ok(_) => {}
                }
                cx.notify();
            });
        }));
    }

    /// The section.
    pub(super) fn practice_page(&self, b: &mut Builder, cx: &App) {
        let practice = self.desk.read(cx).practice.read(cx);
        let funds = practice.book().and_then(|book| match &book.funds {
            Part::Read(answer) => Some(&answer.funds),
            Part::NotAllowed | Part::NotOpen => None,
        });
        blocks(b, funds, practice.in_practice(), &self.practice);
    }
}

impl PracticeForm {
    fn answered(&mut self, answer: &Result<Local<Changed>, LinkError>, done: &str) {
        self.asking = None;
        self.sure = false;
        self.note = Some(match answer {
            Ok(Local::Told(_)) => {
                self.money.clear();
                self.reset += 1;
                (done.to_owned(), Tone::Up)
            }
            Ok(Local::Refused { why, .. }) => (why.clone(), Tone::Bad),
            Ok(Local::NotThere) => (w::NOT_THERE.to_owned(), Tone::Bad),
            Err(_) => (w::NOT_KNOWN.to_owned(), Tone::Bad),
        });
    }
}

fn blocks(b: &mut Builder, funds: Option<&PracticeFunds>, open: bool, form: &PracticeForm) {
    section_heading(b, "practice-money", w::MONEY);
    if let Some(funds) = funds {
        b.text(
            "practice-money-now",
            w::money_now(
                &en_in::rupees(funds.starting_capital, 0),
                &en_in::rupees(funds.current_balance, 0),
            ),
            Tone::Plain,
        );
    }
    if !open {
        b.quiet("practice-closed", w::NEEDS_PRACTICE);
        return;
    }
    let busy = form.asking.is_some();
    b.field(
        press::PRACTICE_MONEY,
        Field {
            label: Some(w::MONEY_BOX.to_owned()),
            numeric: true,
            submit: Some(press::PRACTICE_MONEY_SAVE.to_owned()),
            reset: form.reset,
            width: Some(260.0),
            ..Field::default()
        },
    )
    .quiet("practice-money-detail", w::MONEY_DETAIL)
    .controls(
        "practice-money-acts",
        vec![button(
            press::PRACTICE_MONEY_SAVE,
            w::MONEY_SAVE,
            Look::Outline,
            busy || form.money.trim().is_empty(),
        )],
    );
    section_heading(b, "practice-again", w::AGAIN);
    b.quiet("practice-again-detail", w::AGAIN_DETAIL);
    if form.sure {
        b.warning("practice-sure", w::SURE).controls(
            "practice-sure-acts",
            vec![
                button(press::PRACTICE_CLEAR, w::CLEAR, Look::Primary, busy),
                button(press::PRACTICE_KEEP, w::KEEP, Look::Ghost, busy),
            ],
        );
    } else {
        b.controls(
            "practice-again-acts",
            vec![button(press::PRACTICE_AGAIN, w::AGAIN, Look::Outline, busy)],
        );
    }
    if let Some((note, tone)) = &form.note {
        b.small("practice-note", note.clone(), *tone);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::tests as page;

    fn drawn(form: &PracticeForm, open: bool) -> Vec<String> {
        page::buttons(&page::drawn(|b| blocks(b, None, open, form)))
    }

    #[::core::prelude::v1::test]
    fn an_amount_is_read_as_people_type_it() {
        assert_eq!(typed("₹5,00,000"), Some(Decimal::from(500_000)));
        for wrong in ["", "999", "-5000", "five"] {
            assert_eq!(typed(wrong), None, "{wrong}");
        }
    }

    #[::core::prelude::v1::test]
    fn starting_again_asks_once_more_first() {
        let mut form = PracticeForm::default();
        let buttons = drawn(&form, true);
        assert!(buttons.contains(&press::PRACTICE_AGAIN.to_owned()));
        assert!(!buttons.contains(&press::PRACTICE_CLEAR.to_owned()));
        form.sure = true;
        let buttons = drawn(&form, true);
        assert!(buttons.contains(&press::PRACTICE_CLEAR.to_owned()));
        assert!(buttons.contains(&press::PRACTICE_KEEP.to_owned()));
        // Any answer ends the question, and a refusal is shown as it came.
        let refused = Ok(Local::Refused {
            code: None,
            why: "Not changed.".to_owned(),
        });
        form.answered(&refused, w::CLEARED);
        assert!(!form.sure);
        assert_eq!(form.note, Some(("Not changed.".to_owned(), Tone::Bad)));
        assert!(drawn(&form, false).is_empty(), "nothing outside Practice");
    }
}
