//! FlintTrade's own order limits: where the engine remembers them, the
//! routes that read and change them, and the day's loss.
//!
//! - `GET /api/v1/safety/limits`: the limits in force, the least and most
//!   each may be, and the Practice account's day, for a signed-in session.
//! - `PUT /api/v1/safety/limits` with `{"pin": …, "limits": {…}}`: changes
//!   the limits it names. Only from a screen, and only with the PIN.
//!
//! [`Remembered`] is `order_limits.sqlite`: the limits, each account's day
//! and its overtrading guard, so a restart changes none of them. While it
//! can't be read, no new entry is placed in either mode
//! ([`State::limits_ready`]); an exit is never held up by it.
//!
//! # The day's loss
//!
//! A day's loss is measured on the money the account began the day with, and
//! has two steps. At the first, new entries stop until the next day. At the
//! second, every resting order is cancelled and every position is closed at
//! its live price ([`State::watch_practice_loss`]), again on each check until
//! none is left, the next day too. A position that can't be closed yet keeps
//! its own stop. It runs on every tick of a contract the Practice account
//! holds, and with the square-off check. Live gets the same two steps on its
//! orders; closing a Live account's positions waits for the broker's own
//! order path.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::lots::Trader;
use flinttrade_core::practice::{IntradaySquareOff, PracticeStatus};
use flinttrade_core::safety::SafetyConfig;
use flinttrade_core::safety::daily::{self, Effect, Latch, StoredState};
use flinttrade_core::safety::limits::{FIELDS, LimitsError, OrderLimits};
use flinttrade_core::safety::overtrading::{GuardRecord, OvertradingGuard};
use flinttrade_store::order_limits::{
    AiEnd, AiEnding, AiPermission, AiPermissionChange, GroupStop, KillPress, OrderLimitsDb,
    OrderLimitsError, PositionExit, SavedLimits, ai_account,
};
use http::StatusCode;
use serde_json::{Value, json};
use time::Date;

use crate::http::{Request, Response};
use crate::live::LiveInputs;
use crate::mode_switch::automation_caller;
use crate::session::{Session, session};
use crate::{Market, Services, State};

/// The limits' route.
pub const LIMITS_PATH: &str = "/api/v1/safety/limits";

/// The name the day of every Live account together is kept under. No broker
/// has it.
const EVERY_LIVE_ACCOUNT: &str = "live:together";

/// The name the Practice account's day and guard are kept under.
pub const PRACTICE_ACCOUNT: &str = "practice:default";

/// What the engine remembers through a restart.
#[derive(Debug)]
pub struct Remembered {
    path: Option<PathBuf>,
    db: Option<OrderLimitsDb>,
    saved: SavedLimits,
    base: SafetyConfig,
    /// Each account's guard as last saved.
    guards: BTreeMap<String, GuardRecord>,
    /// What a day asked for that could not be saved. It holds here, and is
    /// tried again that day.
    unsaved: BTreeMap<(String, Date), Effect>,
    /// The accounts a day's loss is closing that may still hold something.
    closing: BTreeSet<String>,
    /// The kill switch's press as last saved, once anything was.
    press: Option<Option<KillPress>>,
    /// The AI permission given last.
    permission: Option<AiPermission>,
    /// How the AI permission was ended, while its record could not be removed.
    permission_to_end: Option<AiEnding>,
    /// The Live accounts the person paused.
    paused: BTreeSet<String>,
    /// The stops of groups of positions.
    pub(crate) groups: BTreeMap<i64, GroupStop>,
    /// Those whose last change could not be saved. It holds here.
    pub(crate) groups_unsaved: BTreeSet<i64>,
    /// The exits of single positions.
    pub(crate) exits: BTreeMap<i64, PositionExit>,
    /// Those whose last change could not be saved. It holds here.
    pub(crate) exits_unsaved: BTreeSet<i64>,
}

impl Remembered {
    /// What is kept at `path`, or only in memory; `base` is every safety
    /// setting that is not one of [`OrderLimits`].
    #[must_use]
    pub const fn new(path: Option<PathBuf>, base: SafetyConfig) -> Self {
        Self {
            path,
            db: None,
            saved: SavedLimits {
                limits: OrderLimits::START,
                changed_ms: None,
            },
            base,
            guards: BTreeMap::new(),
            unsaved: BTreeMap::new(),
            closing: BTreeSet::new(),
            press: None,
            permission: None,
            permission_to_end: None,
            paused: BTreeSet::new(),
            groups: BTreeMap::new(),
            groups_unsaved: BTreeSet::new(),
            exits: BTreeMap::new(),
            exits_unsaved: BTreeSet::new(),
        }
    }

    /// Whether the limits have been read.
    #[must_use]
    pub const fn is_read(&self) -> bool {
        self.db.is_some()
    }

    /// The limits in force.
    #[must_use]
    pub const fn limits(&self) -> &OrderLimits {
        &self.saved.limits
    }

    /// The day `account` is having.
    #[must_use]
    pub fn day(&self, account: &str, day: Date) -> StoredState {
        match self.db.as_ref().map(|db| db.day(account, day)) {
            Some(Ok(Some(state))) => StoredState::Present(state),
            Some(Ok(None)) => StoredState::Missing,
            Some(Err(_)) | None => StoredState::Unavailable,
        }
    }

    /// The latch of `account`'s day that could not be saved, if any.
    #[must_use]
    pub fn unsaved(&self, account: &str, day: Date) -> Option<Latch> {
        self.unsaved
            .get(&(account.to_owned(), day))
            .and_then(|effect| effect.latch)
    }

    /// The day `account` is having as an order from `trader` meets it, and
    /// a latch of it that could not be saved. Whatever stops the user stops
    /// AI; what stopped only AI stops nothing of the user's.
    #[must_use]
    pub fn day_for(
        &self,
        (account, trader): (&str, Trader),
        day: Date,
    ) -> (StoredState, Option<Latch>) {
        let own = (self.day(account, day), self.unsaved(account, day));
        if trader == Trader::User {
            return own;
        }
        let ai = ai_account(account);
        let stored = match (own.0, self.day(&ai, day)) {
            (StoredState::Unavailable, _) | (_, StoredState::Unavailable) => {
                StoredState::Unavailable
            }
            (StoredState::Present(own), StoredState::Present(ai)) => {
                StoredState::Present(daily::State {
                    paused: own.paused || ai.paused,
                    ..own
                })
            }
            (StoredState::Missing, other) | (other, StoredState::Missing) => other,
        };
        (stored, own.1.or_else(|| self.unsaved(&ai, day)))
    }

    /// Whether the person paused `account`.
    #[must_use]
    pub fn is_paused(&self, account: &str) -> bool {
        self.paused.contains(account)
    }

    /// The Live accounts the person paused.
    #[must_use]
    pub const fn paused(&self) -> &BTreeSet<String> {
        &self.paused
    }

    /// Pauses `account` at `paused_ms`, or ends its pause; `false` when that
    /// could not be saved, and a pause then holds until the app stops.
    pub(crate) fn pause(&mut self, account: &str, paused_ms: Option<i64>) -> bool {
        if paused_ms.is_some() {
            self.paused.insert(account.to_owned());
        }
        let kept =
            (self.db.as_ref()).is_some_and(|db| db.save_account_pause(account, paused_ms).is_ok());
        if kept && paused_ms.is_none() {
            self.paused.remove(account);
        }
        kept
    }

    /// Whether the Live accounts' loss `together` holds new Live orders
    /// today. Once it has, it does until the next day.
    pub(crate) fn lost_together(&mut self, together: Option<Decimal>, today: Date) -> bool {
        let most = self.limits().loss_all_rupees;
        if most.is_zero() {
            return false;
        }
        let latched = self.unsaved(EVERY_LIVE_ACCOUNT, today).is_some()
            || match self.day(EVERY_LIVE_ACCOUNT, today) {
                StoredState::Present(day) => day.paused,
                StoredState::Missing => false,
                StoredState::Unavailable => true,
            };
        let reached = together.is_some_and(|pnl| pnl <= -most);
        if reached && !latched {
            self.keep_day(
                EVERY_LIVE_ACCOUNT,
                today,
                Effect {
                    freeze: Some(Decimal::ZERO),
                    latch: Some(Latch::Pause),
                },
            );
        }
        latched || reached
    }

    /// Whether a day's loss, today's or an earlier one, is still closing
    /// `account`.
    #[must_use]
    pub fn closing(&self, account: &str) -> bool {
        self.closing.contains(account)
    }

    /// `account` holds nothing more to close. Until that can be saved it is
    /// still closing.
    fn close_finished(&mut self, account: &str) {
        if self.closing.contains(account)
            && self
                .db
                .as_ref()
                .is_some_and(|db| db.close_finished(account).is_ok())
        {
            self.closing.remove(account);
        }
    }

    /// Saves what a check of the day asked for; `false` when it could not.
    /// What could not be saved still holds.
    pub fn keep_day(&mut self, account: &str, day: Date, effect: Effect) -> bool {
        if effect.latch == Some(Latch::HardStop) {
            self.closing.insert(account.to_owned());
        }
        let kept = self
            .db
            .as_ref()
            .is_some_and(|db| db.apply_day(account, day, effect).is_ok());
        let key = (account.to_owned(), day);
        if !kept && effect != Effect::default() {
            let held = self.unsaved.entry(key).or_default();
            held.freeze = held.freeze.or(effect.freeze);
            if held.latch != Some(Latch::HardStop) {
                held.latch = effect.latch.or(held.latch);
            }
        }
        kept
    }

    /// Tries again to save what could not be, and forgets the days before
    /// `today`.
    fn save_again(&mut self, today: Date) -> bool {
        let mut kept = true;
        for ((account, day), effect) in std::mem::take(&mut self.unsaved) {
            if day >= today {
                kept &= self.keep_day(&account, day, effect);
            }
        }
        kept
    }

    /// Saves the kill switch's last press, or that it was turned off; `false`
    /// when it could not.
    pub fn keep_press(&mut self, press: Option<&KillPress>) -> bool {
        if self.press.as_ref() == Some(&press.cloned()) {
            return true;
        }
        let kept = self
            .db
            .as_ref()
            .is_some_and(|db| db.save_kill_press(press).is_ok());
        if kept {
            self.press = Some(press.cloned());
        }
        kept
    }

    /// Saves a new group's stop; `None` when it could not be.
    pub(crate) fn add_group(&mut self, stop: GroupStop) -> Option<i64> {
        let id = self.db.as_ref()?.add_group_stop(&stop).ok()?;
        self.groups.insert(id, stop);
        Some(id)
    }

    /// Puts a group's stop as it now is, or removes it; `false`, and nothing
    /// changed, when that could not be saved.
    pub(crate) fn change_group(&mut self, id: i64, stop: Option<GroupStop>) -> bool {
        let kept = self
            .db
            .as_ref()
            .is_some_and(|db| db.save_group_stop(id, stop.as_ref()).is_ok());
        if kept {
            self.groups_unsaved.remove(&id);
            match stop {
                Some(stop) => self.groups.insert(id, stop),
                None => self.groups.remove(&id),
            };
        }
        kept
    }

    /// Keeps a step of the engine's own in a group's stop, saved or not.
    pub(crate) fn step_group(&mut self, id: i64, stop: GroupStop) {
        if !self.change_group(id, Some(stop.clone())) {
            self.groups.insert(id, stop);
            self.groups_unsaved.insert(id);
        }
    }

    /// Saves a position's new exit; `None` when it could not be.
    pub(crate) fn add_exit(&mut self, exit: PositionExit) -> Option<i64> {
        let id = self.db.as_ref()?.add_position_exit(&exit).ok()?;
        self.exits.insert(id, exit);
        Some(id)
    }

    /// Puts a position's exit as it now is, or removes it; `false`, and
    /// nothing changed, when that could not be saved.
    pub(crate) fn change_exit(&mut self, id: i64, exit: Option<PositionExit>) -> bool {
        let kept = self
            .db
            .as_ref()
            .is_some_and(|db| db.save_position_exit(id, exit.as_ref()).is_ok());
        if kept {
            self.exits_unsaved.remove(&id);
            match exit {
                Some(exit) => self.exits.insert(id, exit),
                None => self.exits.remove(&id),
            };
        }
        kept
    }

    /// Keeps a step of the engine's own in a position's exit, saved or not.
    pub(crate) fn step_exit(&mut self, id: i64, exit: PositionExit) {
        if !self.change_exit(id, Some(exit.clone())) {
            self.exits.insert(id, exit);
            self.exits_unsaved.insert(id);
        }
    }

    /// The AI permission, which may be past its last day.
    #[must_use]
    pub const fn ai_permission(&self) -> Option<&AiPermission> {
        self.permission.as_ref()
    }

    /// The newest `most` lines of the AI permission's history; `None` when
    /// they can't be read.
    #[must_use]
    pub fn ai_permission_log(&self, most: u32) -> Option<Vec<AiPermissionChange>> {
        self.db.as_ref()?.ai_permission_log(most).ok()
    }

    /// `by` gives `permission` in place of any other; `false`, and nothing given,
    /// when it could not be saved.
    pub fn give_ai(&mut self, permission: AiPermission, by: &str) -> bool {
        let kept = self
            .db
            .as_mut()
            .is_some_and(|db| db.save_ai_permission(&permission, by).is_ok());
        if kept {
            self.permission = Some(permission);
            self.permission_to_end = None;
        }
        kept
    }

    /// Ends the AI permission at once; `false` when its record could not be
    /// removed. One in a file not read yet is ended when it is.
    pub fn end_ai(&mut self, ending: AiEnding) -> bool {
        if self.permission.take().is_some() || self.db.is_none() {
            self.permission_to_end.get_or_insert(ending);
        }
        self.end_ai_again()
    }

    /// Tries again to remove the record of a permission that was ended.
    pub fn end_ai_again(&mut self) -> bool {
        if let (Some(ending), Some(db)) = (&self.permission_to_end, &mut self.db)
            && db.end_ai_permission(ending).is_ok()
        {
            self.permission_to_end = None;
        }
        self.permission_to_end.is_none()
    }

    /// Saves `account`'s guard when it changed; `false` when it could not.
    pub fn keep_guard(
        &mut self,
        account: &str,
        guard: &OvertradingGuard,
        now: IstDateTime,
    ) -> bool {
        let record = guard.record(now);
        if self.guards.get(account) == Some(&record) {
            return true;
        }
        let kept = self
            .db
            .as_ref()
            .is_some_and(|db| db.save_guard(account, &record).is_ok());
        if kept {
            self.guards.insert(account.to_owned(), record);
        }
        kept
    }
}

impl State {
    /// Opens what the engine remembers and puts it in force, unless that was
    /// done; `false` when it can't be read. Each call tries again.
    pub fn open_limits(&mut self) -> bool {
        if self.remembered.db.is_some() {
            return true;
        }
        let opened = match &self.remembered.path {
            Some(path) => OrderLimitsDb::open(path),
            None => OrderLimitsDb::in_memory(),
        };
        let read = opened.and_then(|db| {
            let read = (
                db.limits()?,
                db.guards()?,
                db.unfinished_closes()?,
                db.kill_press()?,
                match db.ai_permission() {
                    // It must be given again.
                    Err(OrderLimitsError::Unreadable(_)) => None,
                    read => read?,
                },
                db.group_stops()?,
                db.position_exits()?,
                db.account_pauses()?,
            );
            Ok((read, db))
        });
        let Ok(((saved, guards, closing, press, permission, groups, exits, paused), db)) = read
        else {
            return false;
        };
        let config = saved.limits.overtrading();
        let mut restored = Vec::new();
        for (account, record) in guards {
            let Some(guard) = OvertradingGuard::recorded(config, &record) else {
                return false;
            };
            restored.push((account, record, guard));
        }
        for (account, record, guard) in restored {
            if account == PRACTICE_ACCOUNT {
                self.practice.book.overtrading = guard;
            } else {
                self.live_guards.restore(&account, guard);
            }
            self.remembered.guards.insert(account, record);
        }
        self.remembered.closing.extend(closing);
        self.remembered.groups.extend(groups);
        self.remembered.exits.extend(exits);
        self.remembered.paused.extend(paused);
        self.remembered.db = Some(db);
        self.remembered.press = Some(press.clone());
        // Ended here before the file could be read, it stays ended.
        if self.remembered.permission_to_end.is_none() {
            self.remembered.permission = permission;
        }
        let _ = self.remembered.end_ai_again();
        match (&mut self.kill.press, press) {
            // Pressed here before the file could be read. What an earlier
            // press closed on Live still needs Live to turn it off.
            (Some(now), before) => {
                now.live |= before.is_some_and(|before| before.live);
                let _ = self.remembered.keep_press(Some(now));
            }
            (None, Some(before)) => self.kill.remember(before),
            (None, None) => {}
        }
        if self.kill.press.is_some() || self.kill.switch.is_active() {
            let _ = self.end_ai_as_pressed();
        }
        self.put_in_force(saved);
        true
    }

    /// Ends the AI permission because the kill switch was pressed.
    pub(crate) fn end_ai_as_pressed(&mut self) -> bool {
        self.remembered.end_ai(AiEnding {
            end: AiEnd::KillSwitch,
            at_ms: self.kill.press.as_ref().map(|press| press.pressed_ms),
            by: String::new(),
        })
    }

    fn put_in_force(&mut self, saved: SavedLimits) {
        let limits = saved.limits;
        self.remembered.saved = saved;
        self.lots = limits.lots;
        let base = self.remembered.base.clone();
        let own = SafetyConfig {
            // No cap on shares either: a derivative's is the freeze.
            qty_limits: base
                .qty_limits
                .keys()
                .map(|on| (on.clone(), i64::MAX))
                .collect(),
            ..base.clone()
        };
        self.safety = limits.for_trader(Trader::User).safety(own);
        self.ai_safety = limits.for_trader(Trader::Ai).safety(base);
        self.live_guards.set_config(limits.overtrading());
        self.practice
            .book
            .overtrading
            .set_config(limits.overtrading());
    }

    /// Whether a new entry may be checked: the limits are read, and what
    /// could not be saved before is saved now.
    ///
    /// # Errors
    ///
    /// HTTP 503 `order_limits_unavailable`.
    pub fn limits_ready(&mut self, now: IstDateTime) -> Result<(), Response> {
        let mut ready = self.open_limits();
        if ready {
            ready &= self.remembered.save_again(now.date());
            ready &= self.keep_practice_guard(now);
        }
        if ready {
            Ok(())
        } else {
            Err(Response::coded(
                StatusCode::SERVICE_UNAVAILABLE,
                "order_limits_unavailable",
                "Not placed. Your order limits could not be read or saved. You can still close positions.",
            ))
        }
    }

    /// Saves the Practice account's overtrading guard when it changed.
    pub fn keep_practice_guard(&mut self, now: IstDateTime) -> bool {
        self.remembered
            .keep_guard(PRACTICE_ACCOUNT, &self.practice.book.overtrading, now)
    }

    /// The Practice account's stored day. A day kept from before the account
    /// was started again is forgotten.
    fn practice_day(&mut self, trader: Trader, day: Date) -> (StoredState, Option<Latch>) {
        let account = (PRACTICE_ACCOUNT, trader);
        let stored = self.remembered.day_for(account, day);
        let book = &self.practice.book;
        let new = book.trades.is_empty() && book.orders.is_empty() && book.positions.is_empty();
        if new
            && let StoredState::Present(state) = &stored.0
            && (state.paused || state.killed || state.opening_risk_capital != book.day(day).opening)
        {
            let forgotten = self
                .remembered
                .db
                .as_ref()
                .is_some_and(|db| db.clear_day(PRACTICE_ACCOUNT, day).is_ok());
            if forgotten {
                self.remembered.closing.remove(PRACTICE_ACCOUNT);
                for kept in [PRACTICE_ACCOUNT.to_owned(), ai_account(PRACTICE_ACCOUNT)] {
                    self.remembered.unsaved.remove(&(kept, day));
                }
                return (StoredState::Missing, None);
            }
        }
        stored
    }

    /// What L4 reads about the Practice account's day at `now`, for an order
    /// from `trader`.
    pub fn practice_loss(&mut self, now: IstDateTime, trader: Trader) -> DayLoss {
        let day = now.date();
        let (mut stored, unsaved) = self.practice_day(trader, day);
        let money = self.practice.book.day(day);
        let closing = self.remembered.closing(PRACTICE_ACCOUNT);
        if closing && self.remembered.is_read() {
            // An earlier day's close goes on as if today had reached it.
            let opening_risk_capital = match &stored {
                StoredState::Present(state) => state.opening_risk_capital,
                StoredState::Missing | StoredState::Unavailable => money.opening,
            };
            stored = StoredState::Present(daily::State {
                opening_risk_capital,
                paused: true,
                killed: true,
            });
        }
        DayLoss {
            opening: money.opening,
            pnl: money.pnl,
            stored,
            unsaved,
            closing,
        }
    }

    /// The safety layers' settings for an order from `trader`.
    #[must_use]
    pub fn safety_for(&self, trader: Trader) -> SafetyConfig {
        match trader {
            Trader::User => self.safety.clone(),
            Trader::Ai => self.ai_safety.clone(),
        }
    }

    /// The same on an account whose money is `rupees` or another currency.
    #[must_use]
    pub fn safety_on(&self, trader: Trader, rupees: bool) -> SafetyConfig {
        let safety = self.safety_for(trader);
        if rupees {
            safety
        } else {
            safety.outside_rupees()
        }
    }

    /// Keeps what a check of an order from `trader` on `account` asked for;
    /// `false` when it could not be saved.
    ///
    /// AI's own steps can come sooner than the user's. What they stop is kept
    /// apart and stops only AI: the user's day gets the step of their own
    /// that this loss has reached, if any.
    pub fn keep_check(
        &mut self,
        (account, trader): (&str, Trader),
        today: Date,
        effect: Effect,
        stored: &StoredState,
        inputs: &LiveInputs,
    ) -> bool {
        let capital = match stored {
            StoredState::Present(day) => Some(day.opening_risk_capital),
            StoredState::Missing | StoredState::Unavailable => effect.freeze,
        };
        let (Trader::Ai, Some(_), Some(capital), Some(pnl)) =
            (trader, effect.latch, capital, inputs.daily_pnl)
        else {
            return self.remembered.keep_day(account, today, effect);
        };
        let own = Effect {
            freeze: Some(capital),
            latch: daily::breach(
                &self.safety_on(Trader::User, inputs.rupees).daily_limits(),
                capital,
                pnl,
            )
            .map(|breach| breach.latch),
        };
        let ai = Effect {
            freeze: Some(capital),
            latch: Some(Latch::Pause),
        };
        let kept = self.remembered.keep_day(account, today, own);
        self.remembered.keep_day(&ai_account(account), today, ai) && kept
    }

    /// Whether the Practice account has an open position or a resting order.
    fn practice_stands(&self) -> bool {
        let book = &self.practice.book;
        book.positions.iter().any(|held| held.net_qty != 0)
            || book
                .orders
                .iter()
                .any(|order| order.status == PracticeStatus::Pending)
    }

    /// Checks the Practice account's day of loss and, once it has reached
    /// the second step, closes the whole account at live prices. Answers what
    /// was closed, or `None` when nothing was to be. A close that could not
    /// finish goes on the next day, before anything new is opened. While the
    /// limits can't be read nothing is closed: there is no step to close at.
    pub fn watch_practice_loss(
        &mut self,
        market: &dyn Market,
        now: IstDateTime,
    ) -> Option<IntradaySquareOff> {
        if !self.remembered.is_read() {
            return None;
        }
        if !self.practice_stands() {
            self.remembered.close_finished(PRACTICE_ACCOUNT);
            return None;
        }
        let loss = self.practice_loss(now, Trader::User);
        // Not `daily::check`: that stops at a pause already set, and a day
        // that was paused must still be closed when it goes on losing.
        let (capital, freeze) = match &loss.stored {
            StoredState::Present(day) => (day.opening_risk_capital, None),
            StoredState::Missing | StoredState::Unavailable => (loss.opening, Some(loss.opening)),
        };
        let reached = daily::breach(&self.safety.daily_limits(), capital, loss.pnl)
            .map(|breach| breach.latch);
        let latch = reached.filter(|latch| match latch {
            Latch::Pause => !loss.paused(),
            Latch::HardStop => !loss.closed(),
        });
        self.remembered
            .keep_day(PRACTICE_ACCOUNT, now.date(), Effect { freeze, latch });
        let close = loss.closed() || latch == Some(Latch::HardStop);
        let closed = close.then(|| self.practice.close_all(market, now));
        if close && !self.practice_stands() {
            self.remembered.close_finished(PRACTICE_ACCOUNT);
        }
        closed
    }
}

/// One account's day of loss, as the checks read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayLoss {
    /// The money the day began with.
    pub opening: Decimal,
    /// The day's P&L.
    pub pnl: Decimal,
    /// What is kept about the day.
    pub stored: StoredState,
    /// A latch that could not be saved.
    pub unsaved: Option<Latch>,
    /// The account is still being closed, for this day's loss or an earlier
    /// one's.
    pub closing: bool,
}

impl DayLoss {
    /// Whether the second step was reached today, or an earlier day's close
    /// is not finished.
    #[must_use]
    pub const fn closed(&self) -> bool {
        self.closing
            || matches!(self.unsaved, Some(Latch::HardStop))
            || matches!(&self.stored, StoredState::Present(state) if state.killed)
    }

    /// Whether new entries are stopped today.
    #[must_use]
    pub const fn paused(&self) -> bool {
        self.closed()
            || self.unsaved.is_some()
            || matches!(&self.stored, StoredState::Present(state) if state.paused)
    }
}

/// The loss at which each step comes, in rupees, for a day begun with
/// `opening`: entries stop, then everything closes. `None` for a step that
/// is off.
#[must_use]
pub fn loss_steps(limits: &OrderLimits, opening: Decimal) -> (Option<Decimal>, Option<Decimal>) {
    let on = |value: Decimal| (!value.is_zero()).then_some(value);
    let share =
        |pct: Decimal| on(pct).map(|pct| (opening * pct / Decimal::ONE_HUNDRED).max(Decimal::ZERO));
    let least = |one: Option<Decimal>, other: Option<Decimal>| one.into_iter().chain(other).min();
    let close = least(share(limits.loss_close_pct), on(limits.loss_close_rupees));
    let pause =
        share(limits.loss_pause_pct).map(|pause| close.map_or(pause, |close| pause.min(close)));
    (pause, close)
}

fn refusal_words(error: &LimitsError) -> String {
    match error {
        LimitsError::Empty => "Not changed. No limit was given.".to_owned(),
        LimitsError::Unknown(name) => format!("Not changed. There is no limit called {name}."),
        LimitsError::NotNumber(name) => {
            format!("Not changed. {} must be a number.", label(name))
        }
        LimitsError::OutOfRange(field) => format!(
            "Not changed. {} must be from {} to {}.",
            label(field.name),
            field.least.normalize(),
            field.most.normalize()
        ),
        LimitsError::CloseNotAbovePause => {
            "Not changed. The loss that closes everything must be above the loss that pauses entries."
                .to_owned()
        }
        LimitsError::AiAboveUser => {
            "Not changed. AI can't have more lots per order than you.".to_owned()
        }
    }
}

/// A limit's name in words.
#[must_use]
pub fn label(name: &str) -> &'static str {
    match name {
        "lots_per_order" => "Lots per order",
        "ai_lots_per_order" => "Lots per AI order",
        "loss_pause_pct" => "The daily loss that pauses entries",
        "loss_close_pct" => "The daily loss that closes everything",
        "loss_close_rupees" => "The daily loss in rupees that closes everything",
        "loss_all_rupees" => {
            "The daily loss over all Live accounts together that holds new Live orders"
        }
        "open_positions" => "Open positions",
        "margin_pct" => "Margin in use",
        "entry_wait_seconds" => "The wait between entries",
        "entries_per_contract" => "Entries per contract a day",
        "losses_in_a_row" => "Losses in a row",
        "losses_pause_seconds" => "The pause after losses",
        "price_guard_pct" => "How far past the market a price may be",
        _ => "How far past the market a price may be in rupees",
    }
}

/// The limits in force as the routes answer them.
pub(crate) fn report(state: &mut State, now: IstDateTime) -> Response {
    let loss = state.practice_loss(now, Trader::User);
    let opening = match &loss.stored {
        StoredState::Present(day) => day.opening_risk_capital,
        _ => loss.opening,
    };
    let remembered = &state.remembered;
    let (pause, close) = loss_steps(remembered.limits(), opening);
    let ranges: serde_json::Map<String, Value> = FIELDS
        .iter()
        .map(|field| {
            let range = json!({
                "label": label(field.name),
                "least": field.least.normalize().to_string(),
                "most": field.most.normalize().to_string(),
                "whole": field.whole,
            });
            (field.name.to_owned(), range)
        })
        .collect();
    Response::new(
        StatusCode::OK,
        json!({
            "status": "success",
            "data": {
                "limits": remembered.limits().to_json(),
                "changed_ms": remembered.saved.changed_ms,
                "ranges": ranges,
                "paused_accounts": remembered.paused,
                "practice_day": {
                    "opening": opening.round_dp(2).to_string(),
                    "pnl": loss.pnl.round_dp(2).to_string(),
                    "pauses_at_loss": pause.map(|loss| loss.round_dp(2).to_string()),
                    "closes_at_loss": close.map(|loss| loss.round_dp(2).to_string()),
                    "paused": loss.paused(),
                    "closed": loss.closed(),
                },
            },
        }),
    )
}

/// The session of a request that is signed in all the way.
pub(crate) fn full_session(services: &Services, request: &Request) -> Option<Session> {
    session(services.verifier.as_ref(), request).filter(Session::is_full_session)
}

pub(crate) fn signed_in(services: &Services, request: &Request) -> bool {
    full_session(services, request).is_some()
}

/// `GET /api/v1/safety/limits`.
pub fn read(state: &mut State, services: &Services, request: &Request) -> Response {
    if !signed_in(services, request) {
        return Response::error(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    let now = services.clock.now();
    if !state.open_limits() {
        return Response::coded(
            StatusCode::SERVICE_UNAVAILABLE,
            "order_limits_unavailable",
            "Your order limits could not be read. No new order is placed until they can be.",
        );
    }
    if let Err(refused) = state.practice.sync(now) {
        return refused;
    }
    report(state, now)
}

/// `PUT /api/v1/safety/limits`: who asks, then what they ask, then the PIN.
/// `state` is taken only once the PIN is right.
pub fn change(
    services: &Services,
    request: &Request,
    state: impl FnOnce() -> Response,
) -> Response {
    if automation_caller(request).is_some() {
        return Response::coded(
            StatusCode::FORBIDDEN,
            "limits_screen_only",
            "Order limits can be changed only from the FlintTrade screen you signed in on. Nothing was changed.",
        );
    }
    if !signed_in(services, request) {
        return Response::error(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    let body = request.json_object();
    let named = body.get("limits").and_then(Value::as_object);
    if !named.is_some_and(|limits| !limits.is_empty()) {
        return refused(&LimitsError::Empty);
    }
    let pin = body.get("pin").and_then(Value::as_str).unwrap_or_default();
    if let Some(refused) = services.pin.check(pin, &request.peer).refusal() {
        return refused;
    }
    state()
}

fn refused(error: &LimitsError) -> Response {
    Response::coded(StatusCode::BAD_REQUEST, error.code(), &refusal_words(error))
}

/// Saves the change `request` asks for, now that the PIN was right.
pub fn save(state: &mut State, services: &Services, request: &Request) -> Response {
    let not_saved = || {
        Response::coded(
            StatusCode::SERVICE_UNAVAILABLE,
            "order_limits_unavailable",
            "Not changed. Your order limits could not be saved. Try again in a moment.",
        )
    };
    let now = services.clock.now();
    // What a step stopped has to be saved before it can be lifted.
    if !state.open_limits() || !state.remembered.save_again(now.date()) {
        return not_saved();
    }
    let body = request.json_object();
    let named = body.get("limits").and_then(Value::as_object);
    let limits = match state
        .remembered
        .limits()
        .change(named.unwrap_or(&serde_json::Map::new()))
    {
        Ok(limits) => limits,
        Err(error) => return refused(&error),
    };
    let changed_ms = now.unix_millis();
    let kept = state
        .remembered
        .db
        .as_ref()
        .is_some_and(|db| db.save_limits(&limits, changed_ms, now.date()).is_ok());
    if !kept {
        return not_saved();
    }
    state.put_in_force(SavedLimits {
        limits,
        changed_ms: Some(changed_ms),
    });
    report(state, now)
}
