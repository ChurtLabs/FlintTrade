//! FlintTrade's order limits as Settings shows and changes them: a box for
//! each limit the engine keeps, what was typed over it, and the Practice
//! account's day against the two loss steps.
//!
//! The engine holds the limits, checks every change and asks for the PIN;
//! this module only says what it would refuse before it is sent, and sends
//! no limit that was not changed.

use std::collections::BTreeMap;
use std::str::FromStr as _;

use flinttrade_core::Decimal;
use flinttrade_core::safety::limits::FIELDS;
use flinttrade_view::engine::{LimitRange, LimitValue, LossDay, OrderLimitsPage};
use flinttrade_view::{en_in, words::settings as w};

/// The most lots one order of the user's may have.
pub const LOTS: &str = "lots_per_order";

/// One limit's box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitBox {
    /// The limit's name on the wire.
    pub name: &'static str,
    /// Its name in words.
    pub label: String,
    /// The value in force, as the box starts with it.
    pub value: String,
    /// What it may be, in words.
    pub range: String,
    /// Whether what was typed cannot be sent.
    pub refused: bool,
}

/// What was typed over the limits, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Form {
    typed: BTreeMap<String, String>,
}

impl Form {
    /// Takes what the box for `name` holds now.
    pub fn set(&mut self, name: &str, text: &str) {
        self.typed.insert(name.to_owned(), text.trim().to_owned());
    }

    /// Whether nothing was typed since the boxes last took their values.
    #[must_use]
    pub fn untouched(&self) -> bool {
        self.typed.is_empty()
    }

    /// Forgets what was typed.
    pub fn clear(&mut self) {
        self.typed.clear();
    }

    /// Every box, in the engine's order.
    #[must_use]
    pub fn boxes(&self, page: &OrderLimitsPage) -> Vec<LimitBox> {
        FIELDS
            .iter()
            .filter_map(|field| {
                let value = page.limits.get(field.name)?.0;
                let range = page.ranges.get(field.name)?;
                let typed = self.typed.get(field.name);
                Some(LimitBox {
                    name: field.name,
                    label: range.label.clone(),
                    value: value.normalize().to_string(),
                    range: range_words(field.name, range),
                    refused: typed.is_some_and(|text| read(text, range).is_none()),
                })
            })
            .collect()
    }

    /// The limits to send: each one typed over with another value. `None`
    /// when one of them cannot be sent.
    #[must_use]
    pub fn changes(&self, page: &OrderLimitsPage) -> Option<Vec<(String, String)>> {
        let mut changes = Vec::new();
        for (name, text) in &self.typed {
            let (Some(now), Some(range)) = (page.limits.get(name), page.ranges.get(name)) else {
                continue;
            };
            let value = read(text, range)?;
            if value != now.0 {
                changes.push((name.clone(), value.normalize().to_string()));
            }
        }
        Some(changes)
    }
}

/// A limit as typed (`50,000` and `50000` alike), when it is in its range.
fn read(text: &str, range: &LimitRange) -> Option<Decimal> {
    let value = Decimal::from_str(&text.replace(',', "")).ok()?;
    let whole = !range.whole || value.fract().is_zero();
    (whole && value >= range.least && value <= range.most).then_some(value)
}

/// A limit's value with its unit.
fn amount(name: &str, value: Decimal) -> String {
    if name.ends_with("_pct") {
        format!("{}%", value.normalize())
    } else if name.ends_with("_rupees") {
        en_in::rupees(value, 0)
    } else {
        let count = en_in::quantity(i64::try_from(value).unwrap_or(i64::MAX));
        if name.ends_with("_seconds") {
            format!("{count} {}", w::SECONDS)
        } else {
            count
        }
    }
}

/// Every limit in force, in the order Settings shows them: its name and its
/// value with the unit, or that it is off.
#[must_use]
pub fn in_force(page: &OrderLimitsPage) -> Vec<(String, String)> {
    FIELDS
        .iter()
        .filter_map(|field| {
            let value = page.limits.get(field.name)?.0;
            let range = page.ranges.get(field.name)?;
            let words = if value.is_zero() && range.least.is_zero() {
                flinttrade_view::words::first_run::OFF.to_owned()
            } else {
                amount(field.name, value)
            };
            Some((range.label.clone(), words))
        })
        .collect()
}

fn range_words(name: &str, range: &LimitRange) -> String {
    let words = w::limit_range(&amount(name, range.least), &amount(name, range.most));
    if name.starts_with("loss_close_") || name.starts_with("price_guard_") {
        format!("{words}. {}", w::BOTH_ZERO_IS_OFF)
    } else if range.least.is_zero() {
        format!("{words}. {}", w::ZERO_IS_OFF)
    } else {
        words
    }
}

/// The Practice account's day: each figure's label and value.
#[must_use]
pub fn day_rows(day: &LossDay) -> [(&'static str, String); 4] {
    [
        (w::DAY_OPENING, en_in::rupees(day.opening, 2)),
        (w::DAY_PNL, en_in::signed(day.pnl, 2)),
        (w::DAY_PAUSES_AT, step_words(day.pauses_at_loss)),
        (w::DAY_CLOSES_AT, step_words(day.closes_at_loss)),
    ]
}

fn step_words(at: Option<LimitValue>) -> String {
    at.map_or_else(|| w::LIMIT_OFF.to_owned(), |at| en_in::rupees(at.0, 2))
}

/// What the day's loss has stopped, in words, if anything.
#[must_use]
pub const fn day_words(day: &LossDay) -> Option<&'static str> {
    if day.closed {
        Some(w::DAY_CLOSED)
    } else if day.paused {
        Some(w::DAY_PAUSED)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_core::safety::limits::OrderLimits;

    fn page() -> OrderLimitsPage {
        let limits = OrderLimits::START
            .to_json()
            .into_iter()
            .map(|(name, value)| {
                let value: LimitValue = serde_json::from_value(value).expect("a value");
                (name, value)
            })
            .collect();
        let ranges = FIELDS
            .iter()
            .map(|field| {
                let range = LimitRange {
                    label: field.name.to_owned(),
                    least: field.least,
                    most: field.most,
                    whole: field.whole,
                };
                (field.name.to_owned(), range)
            })
            .collect();
        let rupees = |value: i64| Decimal::from(value);
        OrderLimitsPage {
            limits,
            ranges,
            practice_day: LossDay {
                opening: rupees(1_000_000),
                pnl: rupees(-120),
                pauses_at_loss: Some(LimitValue(rupees(30_000))),
                closes_at_loss: Some(LimitValue(rupees(50_000))),
                paused: false,
                closed: false,
            },
            paused_accounts: Vec::new(),
        }
    }

    #[test]
    fn every_limit_has_a_box_with_its_value_and_range() {
        let boxes = Form::default().boxes(&page());
        assert_eq!(boxes.len(), FIELDS.len());
        let of = |name: &str| boxes.iter().find(|b| b.name == name).expect("a box");
        assert_eq!(of(LOTS).value, "5");
        assert_eq!(of(LOTS).range, "From 0 to 500. 0 turns it off.");
        assert_eq!(of("ai_lots_per_order").range, "From 1 to 500");
        assert_eq!(
            of("losses_pause_seconds").range,
            "From 0 seconds to 86,400 seconds. 0 turns it off."
        );
        assert_eq!(
            of("loss_pause_pct").range,
            "From 0% to 50%. 0 turns it off."
        );
        assert_eq!(
            of("loss_close_rupees").range,
            "From ₹0 to ₹1,00,00,00,000. It is off when both the percent and the rupees are 0."
        );
        assert_eq!(
            of("entry_wait_seconds").range,
            "From 0 seconds to 3,600 seconds. 0 turns it off."
        );
        assert!(boxes.iter().all(|b| !b.refused));
    }

    #[test]
    fn only_a_changed_limit_is_sent() {
        let page = page();
        let mut form = Form::default();
        form.set(LOTS, "5");
        form.set("loss_close_rupees", " 40,000 ");
        assert_eq!(
            form.changes(&page),
            Some(vec![("loss_close_rupees".to_owned(), "40000".to_owned())])
        );
        form.clear();
        assert!(form.untouched());
        assert_eq!(form.changes(&page), Some(Vec::new()));
    }

    #[test]
    fn a_limit_that_cannot_be_sent_holds_the_whole_change() {
        let page = page();
        for text in ["", "abc", "-1", "501", "2.5"] {
            let mut form = Form::default();
            form.set(LOTS, text);
            form.set("open_positions", "8");
            assert_eq!(form.changes(&page), None, "{text}");
            let boxes = form.boxes(&page);
            assert!(boxes.iter().any(|b| b.name == LOTS && b.refused));
            assert!(
                boxes
                    .iter()
                    .any(|b| b.name == "open_positions" && !b.refused)
            );
        }
    }

    #[test]
    fn the_day_says_what_the_loss_has_stopped() {
        let mut day = page().practice_day;
        assert_eq!(day_words(&day), None);
        assert_eq!(day_rows(&day)[1], (w::DAY_PNL, "-120.00".to_owned()));
        assert_eq!(
            day_rows(&day)[2],
            (w::DAY_PAUSES_AT, "₹30,000.00".to_owned())
        );
        day.pauses_at_loss = None;
        assert_eq!(day_rows(&day)[2], (w::DAY_PAUSES_AT, "Off".to_owned()));
        day.paused = true;
        assert_eq!(day_words(&day), Some(w::DAY_PAUSED));
        day.closed = true;
        assert_eq!(day_words(&day), Some(w::DAY_CLOSED));
    }
}
