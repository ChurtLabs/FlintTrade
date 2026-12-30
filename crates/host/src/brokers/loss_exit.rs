//! The broker's own daily loss exit, as a second line behind FlintTrade's.
//!
//! FlintTrade closes an account at its daily loss limit
//! ([`loss_watch`](super::loss_watch)), but only while it runs. Where the
//! broker has such an exit of its own and the person asked for it,
//! [`LossExits::hold`] keeps it set for the day, so that it goes on when the
//! computer has stopped.
//!
//! - It is set a quarter beyond FlintTrade's limit. Both at one loss would
//!   send two orders to close one position, and the second would open another.
//! - One that the person set in the broker's app is never replaced or ended.
//!   Only a loss sent from here today, with no profit beside it, is ours.
//! - It is never set at a loss that is there already, which might fire at
//!   once.
//! - Once it is known to be on it is left alone until the limit changes. One
//!   that fired, or that the person ended at the broker, is not set again
//!   that day.
//! - What was sent is saved before it goes, so an answer that was lost, or a
//!   restart, does not make it look like the person's.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use flinttrade_brokers::loss_exit::{LossExit, takes};
use flinttrade_core::Decimal;
use flinttrade_core::safety::limits::OrderLimits;
use flinttrade_engine::Response;
use flinttrade_store::live_attempts::{LiveAttemptsDb, LiveAttemptsError};
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::live::{Desk, LiveReads};
use super::loss_watch::AccountDay;

/// How far beyond FlintTrade's limit the broker's is set, in hundredths.
const BEYOND: Decimal = Decimal::from_parts(125, 0, 0, false, 2);

/// Why the broker's exit is not known to be on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Trouble {
    /// The daily loss limit is switched off, so there is no loss to set.
    LimitOff,
    /// The limit is a share of money that is not known.
    LimitUnknown,
    /// The loss is there already.
    LossBeyond,
    /// The broker has one that was not set from here.
    SetElsewhere,
    /// The broker did not say what it has.
    NotRead,
    /// The broker did not confirm it.
    NotConfirmed,
    /// It could not be saved here, so it was not sent.
    NotSaved,
}

/// What a person asked for on one account, and how far it came.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Asked {
    /// The IST day the rest is about.
    day: String,
    /// The losses sent that day, the newest last.
    sent: Vec<Decimal>,
    /// Whether the broker was seen to have the newest.
    sure: bool,
    trouble: Option<Trouble>,
}

impl Asked {
    /// Whether `set` was sent from here today.
    fn is_ours(&self, set: &LossExit) -> bool {
        set.profit.is_none() && set.loss.is_some_and(|loss| self.sent.contains(&loss))
    }
}

/// Keeps brokers' own daily loss exits on the accounts a person asked for.
#[derive(Debug)]
pub struct LossExits {
    reads: Arc<LiveReads>,
    kept: PathBuf,
    /// One at a time: a round must not set what a person is just ending.
    turn: Mutex<()>,
}

fn unavailable(code: &str, message: &str) -> Response {
    Response::coded(StatusCode::SERVICE_UNAVAILABLE, code, message)
}

fn not_saved() -> Response {
    unavailable(
        "loss_exit_not_saved",
        "Not changed. FlintTrade could not save it. Try again in a moment.",
    )
}

impl LossExits {
    /// Those asked for in the database at `kept`, on accounts read with
    /// `reads`.
    #[must_use]
    pub const fn new(reads: Arc<LiveReads>, kept: PathBuf) -> Self {
        Self {
            reads,
            kept,
            turn: Mutex::new(()),
        }
    }

    fn asked(&self, selector: &str) -> Result<Option<Asked>, LiveAttemptsError> {
        LiveAttemptsDb::open(&self.kept)?
            .loss_exit(selector)?
            .map(|text| serde_json::from_str(&text).map_err(|_| LiveAttemptsError::Unreadable))
            .transpose()
    }

    /// Whether it was saved.
    fn keep(&self, selector: &str, asked: Option<&Asked>) -> bool {
        let text = asked.map(serde_json::to_string).transpose();
        let Ok(text) = text else {
            return false;
        };
        LiveAttemptsDb::open(&self.kept)
            .and_then(|db| db.keep_loss_exit(selector, text.as_deref()))
            .is_ok()
    }

    /// Sets the broker's exit on `selector`, when it was asked for and is not
    /// on yet. `day` is the account's day, still inside FlintTrade's `limit`,
    /// a negative amount.
    pub(super) fn hold(
        &self,
        selector: &str,
        day: &AccountDay,
        limits: &OrderLimits,
        limit: Option<Decimal>,
    ) {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let Ok(Some(before)) = self.asked(selector) else {
            return;
        };
        let today = self.reads.now().date().to_string();
        let mut asked = if before.day == today {
            before.clone()
        } else {
            Asked {
                day: today,
                ..Asked::default()
            }
        };
        let Some(desk) = self.reads.desk(selector) else {
            return;
        };
        if !takes(desk.at) || desk.session.read_only {
            return;
        }
        let off = limits.loss_close_pct.is_zero() && limits.loss_close_rupees.is_zero();
        let held = if off {
            self.end(&desk, &mut asked).and(Err(Trouble::LimitOff))
        } else {
            limit
                .ok_or(Trouble::LimitUnknown)
                .and_then(|limit| self.set(&desk, selector, &mut asked, day, limit))
        };
        asked.trouble = held.err();
        if asked != before {
            // Sent losses are saved before they go; the rest is found again.
            let _ = self.keep(selector, Some(&asked));
        }
    }

    fn set(
        &self,
        desk: &Desk,
        selector: &str,
        asked: &mut Asked,
        day: &AccountDay,
        limit: Decimal,
    ) -> Result<(), Trouble> {
        let loss = limit
            .abs()
            .checked_mul(BEYOND)
            .ok_or(Trouble::LimitUnknown)?
            .ceil();
        if asked.sure && asked.sent.last() == Some(&loss) {
            return Ok(());
        }
        asked.sure = false;
        if -day.traded >= loss {
            return Err(Trouble::LossBeyond);
        }
        let has = |set: Option<LossExit>| {
            set.is_some_and(|set| set.profit.is_none() && set.loss == Some(loss))
        };
        let on = self.reads.loss_exit(desk).ok_or(Trouble::NotRead)?;
        if on.is_some_and(|set| !asked.is_ours(&set)) {
            return Err(Trouble::SetElsewhere);
        }
        if !has(on) {
            asked.sent.retain(|sent| *sent != loss);
            asked.sent.push(loss);
            if !self.keep(selector, Some(asked)) {
                return Err(Trouble::NotSaved);
            }
            // Whatever it answers, what it then has is what counts.
            self.reads.set_loss_exit(desk, loss);
            if !has(self.reads.loss_exit(desk).ok_or(Trouble::NotConfirmed)?) {
                return Err(Trouble::NotConfirmed);
            }
        }
        // The newest is the one that is on.
        asked.sent.retain(|sent| *sent != loss);
        asked.sent.push(loss);
        asked.sure = true;
        Ok(())
    }

    /// Ends the one set from here, if it is still on.
    fn end(&self, desk: &Desk, asked: &mut Asked) -> Result<(), Trouble> {
        if asked.sent.is_empty() {
            return Ok(());
        }
        asked.sure = false;
        let ours = |asked: &Asked| {
            let on = self.reads.loss_exit(desk);
            on.map(|on| on.is_some_and(|set| asked.is_ours(&set)))
        };
        if ours(asked).ok_or(Trouble::NotRead)? {
            self.reads.end_loss_exit(desk);
            if ours(asked).ok_or(Trouble::NotConfirmed)? {
                return Err(Trouble::NotConfirmed);
            }
        }
        asked.sent.clear();
        Ok(())
    }

    /// What a person asks on `selector`: how it is, or `on` or off.
    pub(super) fn answer(&self, selector: &str, on: Option<bool>) -> Response {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(desk) = self.reads.desk(selector) else {
            return unavailable(
                "broker_not_connected",
                "This account is not signed in. Sign in to the broker first.",
            );
        };
        if !takes(desk.at) {
            return Response::coded(
                StatusCode::NOT_IMPLEMENTED,
                "loss_exit_unsupported",
                "This broker has no daily loss exit of its own that FlintTrade can set. FlintTrade's own limit works while FlintTrade runs.",
            );
        }
        let Ok(mut asked) = self.asked(selector) else {
            return unavailable(
                "loss_exit_unavailable",
                "What was asked for on this account could not be read. Try again in a moment.",
            );
        };
        if on.is_some() && desk.session.read_only {
            return Response::coded(
                StatusCode::FORBIDDEN,
                "read_only_session",
                "Not changed. This account was connected for reading only.",
            );
        }
        match (on, &mut asked) {
            (Some(true), None) => {
                asked = Some(Asked::default());
                if !self.keep(selector, asked.as_ref()) {
                    return not_saved();
                }
            }
            (Some(false), Some(kept)) => {
                // Yesterday's ended with yesterday.
                if kept.day == self.reads.now().date().to_string() && self.end(&desk, kept).is_err()
                {
                    return unavailable(
                        "loss_exit_not_ended",
                        "Not changed. The broker did not confirm that its daily loss exit is off, so it may still close your positions. Try again, or end it in the broker's own app.",
                    );
                }
                if !self.keep(selector, None) {
                    return not_saved();
                }
                asked = None;
            }
            _ => {}
        }
        Response::new(StatusCode::OK, self.told(&desk, asked.as_ref()))
    }

    fn told(&self, desk: &Desk, asked: Option<&Asked>) -> Value {
        let on = self.reads.loss_exit(desk);
        let today = self.reads.now().date().to_string();
        let ours = |set: &LossExit| asked.is_some_and(|a| a.day == today && a.is_ours(set));
        json!({
            "status": "success",
            "asked_for": asked.is_some(),
            // What the broker has now, or whether it did not say.
            "read": on.is_some(),
            "at_broker": on.flatten().map(|set| json!({
                "loss": set.loss,
                "profit": set.profit,
                "set_here": ours(&set),
            })),
            "waiting_for": asked.and_then(|a| if a.day == today { a.trouble } else { None }),
        })
    }
}
