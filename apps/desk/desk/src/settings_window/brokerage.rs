//! Settings, Brokers, Brokerage: what one account's broker takes for an
//! order, for each kind of trade, and the user's own rate in place of the
//! published one. The estimates on the ticket and the basket use it
//! ([`crate::charges`]). The engine keeps it on this computer; nothing here
//! reaches a broker.

use flinttrade_desk_core::charges::{TypedRate, rate_notes, segment_words, selector};
use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Table},
    page::{Field, Look},
};
use flinttrade_view::brokers::masked_id;
use flinttrade_view::charges::{AccountBrokerage, BrokerageInUse, SegmentBrokerage};
use flinttrade_view::engine::route;
use flinttrade_view::words::charges as w;
use gpui_kit::{Context, Task};

use super::broker_sign_in::{id_of, listed};
use super::{SettingsView, press};
use crate::engine::client::{AccountId, LinkError, Local};
use crate::page::{Builder, button, column, noted};

/// What a press on the page does, after [`press::BROKERAGE`].
mod on {
    pub const OPEN: &str = "open:";
    pub const BACK: &str = "back";
    pub const CHANGE: &str = "change:";
    pub const BROKERS: &str = "brokers:";
    pub const SAVE: &str = "save";
}

/// The boxes, after [`press::BROKERAGE_FIELD`].
mod boxes {
    pub const FLAT: &str = "flat";
    pub const PCT: &str = "pct";
    pub const MINIMUM: &str = "minimum";
    pub const PER_LOT: &str = "per-lot";
}

/// The brokerage of one account.
pub struct Rates {
    id: AccountId,
    known: Option<AccountBrokerage>,
    /// The kind of trade whose rate is being typed, by its key.
    typing: Option<(String, TypedRate)>,
    /// Moves when the boxes should take what [`Self::typing`] holds.
    reset: u64,
    problem: Option<String>,
    asking: Option<Task<()>>,
}

impl Rates {
    const fn new(id: AccountId) -> Self {
        Self {
            id,
            known: None,
            typing: None,
            reset: 0,
            problem: None,
            asking: None,
        }
    }

    fn row(&self, segment: &str) -> Option<&SegmentBrokerage> {
        let known = self.known.as_ref()?;
        known.segments.iter().find(|row| row.segment == segment)
    }

    /// Opens the boxes for `segment`, holding the user's rate if there is
    /// one.
    fn change(&mut self, segment: &str) {
        let Some(row) = self.row(segment) else { return };
        let typed = TypedRate::of(row.own.as_ref());
        self.typing = Some((segment.to_owned(), typed));
        self.reset += 1;
        self.problem = None;
    }

    /// What Save sends, once a rate is typed.
    fn to_save(&self) -> Option<Vec<u8>> {
        let (segment, typed) = self.typing.as_ref()?;
        (self.asking.is_none() && !typed.is_empty())
            .then(|| typed.body(&selector(&self.id), segment))
    }

    /// Takes an answer. A read or a change that was made tells the whole
    /// account again.
    fn take(&mut self, answer: &Result<Local<AccountBrokerage>, LinkError>) {
        self.asking = None;
        self.problem = match answer {
            Ok(Local::Told(known)) => {
                self.known = Some(known.clone());
                self.typing = None;
                None
            }
            Ok(Local::Refused { why, .. }) => Some(why.clone()),
            Ok(Local::NotThere) => Some(w::NOT_THERE.to_owned()),
            Err(_) if self.known.is_some() => Some(w::NOT_SAVED.to_owned()),
            Err(_) => Some(w::NOT_READ.to_owned()),
        };
    }
}

impl SettingsView {
    /// A press on the page, or the one that opens it.
    pub(super) fn press_brokerage(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if self.desk.read(cx).desk_lock.read(cx).is_locked() {
            return;
        }
        if let Some(i) = id.strip_prefix(on::OPEN) {
            let account = i
                .parse()
                .ok()
                .and_then(|i| listed(self.brokers.snapshot()?, i))
                .map(|(account, _)| id_of(account));
            if let Some(account) = account {
                let path = format!("{}{}", route::CHARGES_ACCOUNT, selector(&account));
                self.brokerage = Some(Rates::new(account));
                self.ask_brokerage(path, None, cx);
            }
        } else if let Some(rates) = self.brokerage.as_mut() {
            if id == on::BACK {
                // From the boxes to the list, and from the list to Brokers.
                if rates.typing.take().is_none() {
                    self.brokerage = None;
                } else {
                    rates.problem = None;
                }
            } else if let Some(segment) = id.strip_prefix(on::CHANGE) {
                rates.change(segment);
            } else if let Some(segment) = id.strip_prefix(on::BROKERS) {
                let body = serde_json::json!({
                    "account": selector(&rates.id), "segment": segment,
                });
                let body = body.to_string().into_bytes();
                self.ask_brokerage(route::CHARGES_RATE_BACK.to_owned(), Some(body), cx);
            } else if id == on::SAVE
                && let Some(body) = rates.to_save()
            {
                self.ask_brokerage(route::CHARGES_RATE.to_owned(), Some(body), cx);
            }
        }
        cx.notify();
    }

    /// A box changed.
    pub(super) fn brokerage_typed(&mut self, name: &str, text: String, cx: &mut Context<'_, Self>) {
        let rates = self.brokerage.as_mut();
        if let Some(rates) = rates
            && let Some((_, typed)) = rates.typing.as_mut()
        {
            match name {
                boxes::FLAT => typed.flat = text,
                boxes::PCT => typed.pct = text,
                boxes::MINIMUM => typed.minimum = text,
                boxes::PER_LOT => typed.per_lot = text,
                _ => return,
            }
            rates.problem = None;
            cx.notify();
        }
    }

    /// Asks `path` for the account's brokerage, or for a change of it.
    fn ask_brokerage(&mut self, path: String, body: Option<Vec<u8>>, cx: &mut Context<'_, Self>) {
        let link = self.engine_link(cx);
        let reader = link.read(cx).reader();
        let Some(rates) = self.brokerage.as_mut() else {
            return;
        };
        if rates.asking.is_some() {
            return;
        }
        let Some(reader) = reader else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        rates.problem = None;
        let (generation, id) = (reader.generation, rates.id.clone());
        let job = cx.background_executor().spawn(async move {
            let (client, session) = (&reader.client, &reader.session);
            client.local::<AccountBrokerage>(session, &path, body.as_deref())
        });
        rates.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(rates) = this.brokerage.as_mut().filter(|rates| rates.id == id) {
                    rates.take(&answer);
                }
                if let Err(error) = &answer {
                    let link = this.engine_link(cx);
                    link.update(cx, |link, cx| link.read_failed(generation, error, cx));
                }
                cx.notify();
            });
        }));
    }
}

/// The press that opens account `i`'s brokerage.
pub(super) fn open_press(i: usize) -> String {
    does(&format!("{}{i}", on::OPEN))
}

fn does(id: &str) -> String {
    format!("{}{id}", press::BROKERAGE)
}

/// The page, in place of the section.
pub(super) fn rates_page(b: &mut Builder, rates: &Rates) {
    let typing = rates.typing.as_ref();
    let row = typing.and_then(|(segment, typed)| Some((rates.row(segment)?, typed)));
    b.place(does(if row.is_some() { "rate" } else { "rates" }));
    let heading = row.map_or(w::BROKERAGE, |(row, _)| row.name.as_str());
    let whose = [
        rates.known.as_ref().map(|known| known.broker.clone()),
        Some(masked_id(&rates.id.account)),
    ];
    let whose: Vec<String> = whose.into_iter().flatten().collect();
    b.heading("brokerage", heading, Some(whose.join(" ")))
        .controls(
            "brokerage-back",
            vec![button(&does(on::BACK), w::BACK, Look::Outline, false)],
        )
        .quiet(
            "brokerage-detail",
            if row.is_some() {
                w::RATE_DETAIL
            } else {
                w::BROKERAGE_DETAIL
            },
        );
    match (row, &rates.known) {
        (Some((_, typed)), _) => rate_boxes(b, rates, typed),
        (None, Some(known)) => rate_list(b, known, rates.asking.is_some()),
        (None, None) if rates.problem.is_none() => {
            b.quiet("brokerage-reading", w::READING);
        }
        (None, None) => {}
    }
    // Last, so no box moves when it comes or goes.
    if let Some(problem) = &rates.problem {
        b.text("brokerage-problem", problem.as_str(), Tone::Bad);
    }
}

/// Each kind of trade: the rate over whose it is, and the presses that
/// change it.
fn rate_list(b: &mut Builder, known: &AccountBrokerage, busy: bool) {
    let press = |label, id: String| {
        if busy {
            Cell::default()
        } else {
            Cell::press(label, does(&id))
        }
    };
    b.table(
        "brokerage-rows",
        Table {
            columns: vec![
                column("", 200.0, false),
                column("", 260.0, true),
                column("", 110.0, false),
                column("", 110.0, false),
            ],
            rows: known
                .segments
                .iter()
                .map(|row| {
                    let (rate, whose) = segment_words(row, &known.broker);
                    let own = row.in_use == BrokerageInUse::Own;
                    let change = if own { w::CHANGE } else { w::SET_OWN };
                    let tone = if row.in_use == BrokerageInUse::Unknown {
                        Tone::Muted
                    } else {
                        Tone::Plain
                    };
                    vec![
                        noted(row.name.as_str(), None, Tone::Plain),
                        noted(rate, Some(whose), tone),
                        press(change, format!("{}{}", on::CHANGE, row.segment)),
                        if own {
                            press(w::USE_BROKERS, format!("{}{}", on::BROKERS, row.segment))
                        } else {
                            Cell::default()
                        },
                    ]
                })
                .collect(),
        },
    );
    for (i, words) in rate_notes(known).into_iter().enumerate() {
        b.quiet(&format!("brokerage-note-{i}"), words);
    }
}

/// The boxes for one rate, and Save.
fn rate_boxes(b: &mut Builder, rates: &Rates, typed: &TypedRate) {
    for (name, label, value) in [
        (boxes::FLAT, w::PER_ORDER, &typed.flat),
        (boxes::PCT, w::PERCENT, &typed.pct),
        (boxes::MINIMUM, w::LEAST, &typed.minimum),
        (boxes::PER_LOT, w::PER_LOT, &typed.per_lot),
    ] {
        b.field(
            &format!("{}{name}", press::BROKERAGE_FIELD),
            Field {
                label: Some(label.to_owned()),
                value: Some(value.clone()),
                numeric: true,
                submit: Some(does(on::SAVE)),
                reset: rates.reset,
                width: Some(260.0),
                ..Field::default()
            },
        );
    }
    let label = if rates.asking.is_some() {
        w::SAVING
    } else {
        w::SAVE
    };
    b.controls(
        "brokerage-save",
        vec![button(
            &does(on::SAVE),
            label,
            Look::Primary,
            rates.to_save().is_none(),
        )],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told() -> Result<Local<AccountBrokerage>, LinkError> {
        let known = serde_json::json!({"account": "upstox:AB12CD34", "broker": "Upstox",
            "segments": [{"segment": "equity_options", "name": "Index and stock options",
            "in_use": "own", "own": {"flat": "10", "pct": null, "minimum": null, "per_lot": null},
            "broker": null}]});
        Ok(Local::Told(serde_json::from_value(known).expect("reads")))
    }

    fn rates() -> Rates {
        Rates::new(AccountId {
            adapter: "upstox".to_owned(),
            account: "AB12CD34".to_owned(),
        })
    }

    fn page(rates: &Rates) -> String {
        let mut b = Builder::window();
        rates_page(&mut b, rates);
        serde_json::to_string(&b.finish()).expect("json")
    }

    #[::core::prelude::v1::test]
    fn the_page_lists_each_rate_and_never_the_whole_account_id() {
        let mut rates = rates();
        assert!(page(&rates).contains(w::READING));
        rates.take(&told());
        let list = page(&rates);
        assert!(list.contains("₹10.00 an order") && list.contains(w::USE_BROKERS));
        assert!(!list.contains("AB12CD34"));
    }

    #[::core::prelude::v1::test]
    fn a_rate_is_typed_saved_and_a_refused_one_keeps_its_boxes() {
        let mut rates = rates();
        rates.take(&told());
        rates.change("nothing");
        assert!(rates.typing.is_none());
        rates.change("equity_options");
        let typed = &rates.typing.as_ref().expect("boxes").1;
        assert_eq!(typed.flat, "10");
        assert!(rates.to_save().is_some());
        rates.take(&Ok(Local::Refused {
            code: None,
            why: "Type a number.".to_owned(),
        }));
        assert!(rates.typing.is_some() && page(&rates).contains("Type a number."));
        rates.take(&told());
        assert!(rates.typing.is_none() && rates.to_save().is_none());
    }
}
