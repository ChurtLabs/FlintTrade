//! The daily loss limit's watch over Live accounts.
//!
//! The limit closes an account only when something measures its day. Every
//! [`EVERY`], while a market is open, [`LossWatch::round`] measures each
//! account FlintTrade has sent a Live order to, and closes one whose loss
//! has reached the limit the user saved. The rules of the Python
//! `live_loss_watch`:
//!
//! - An account FlintTrade never sent a Live order to is neither read nor
//!   closed.
//! - While the saved limits cannot be read, the last ones read still hold.
//!   With none, nothing is closed.
//! - A day that cannot be measured closes nothing, and is measured again in
//!   the next round.
//! - An account that stays open is closed again, waiting longer each time. A
//!   close that has begun is finished, even when the loss gets smaller.
//! - An account in another currency is held to the share of its own money
//!   only, never to the amount in rupees.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::safety::emergency::DispatchResult;
use flinttrade_core::safety::limits::OrderLimits;
use flinttrade_core::safety::mtm::breached;
use flinttrade_engine::order_limits::loss_steps;
use flinttrade_store::live_attempts::{self, LiveAttemptsDb};
use flinttrade_store::order_limits::{self, OrderLimitsDb};

use super::live::LiveReads;
use super::loss_exit::LossExits;
use super::orders::LiveWriter;

/// How often the accounts are measured.
pub const EVERY: Duration = Duration::from_secs(30);
/// The longest wait before an account is closed again.
const LONGEST_WAIT: Duration = Duration::from_secs(600);

/// One account's day, as the broker has it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountDay {
    /// The day's profit or loss.
    pub pnl: Decimal,
    /// The part of it made outside delivery and MTF, which is what a broker's
    /// own daily loss exit counts.
    pub traded: Decimal,
    /// The money the day began with, when the broker says.
    pub opening: Option<Decimal>,
    /// Whether both are in rupees.
    pub rupees: bool,
    /// The contracts held, by exchange and symbol.
    pub held: Vec<(String, String)>,
    /// Whether any order still waits.
    pub waiting: bool,
}

/// What the watch reads, and how it closes an account.
pub trait WatchedAccounts {
    /// The accounts FlintTrade has sent a Live order to.
    fn accounts(&self) -> Vec<String>;
    /// The saved limits; `None` when they cannot be read.
    fn limits(&self) -> Option<OrderLimits>;
    /// Whether any exchange the account trades on is open.
    fn any_open(&self, selector: &str) -> bool;
    /// Whether an order in this contract could trade now. One that is not
    /// known counts as open, so that it never holds the close back.
    fn open(&self, exchange: &str, symbol: &str) -> bool;
    /// The account's day; `None` when it cannot be measured.
    fn day(&self, selector: &str) -> Option<AccountDay>;
    /// Whether the account's daily loss latch is set.
    fn latched(&self, selector: &str) -> bool;
    /// Whether a close of the account began and did not finish.
    fn unfinished(&self, selector: &str) -> bool;
    /// Latches the account, cancels its orders and closes its positions.
    fn close(&self, selector: &str, pnl: Decimal, limit: Decimal);
    /// The account's day was measured and is inside its limit, `limit`, a
    /// negative amount; `None` when there is none.
    fn inside(
        &self,
        _selector: &str,
        _day: &AccountDay,
        _limits: &OrderLimits,
        _limit: Option<Decimal>,
    ) {
    }
}

/// The Live accounts signed in here, as the watch reads and closes them.
pub struct LiveDesk {
    reads: Arc<LiveReads>,
    writer: Arc<LiveWriter>,
    limits: PathBuf,
    attempts: PathBuf,
    exits: Arc<LossExits>,
    record: Record,
}

/// Keeps one close: the account, its profit or loss, the limit and what came
/// of it.
pub type Record = Box<dyn Fn(&str, Decimal, Decimal, &DispatchResult) + Send + Sync>;

impl std::fmt::Debug for LiveDesk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveDesk").finish_non_exhaustive()
    }
}

impl LiveDesk {
    /// The accounts `writer` sends orders to, under the limits saved in
    /// `workspace`. `exits` are the brokers' own, and each close is given to
    /// `record`.
    #[must_use]
    pub fn new(
        reads: Arc<LiveReads>,
        writer: Arc<LiveWriter>,
        workspace: &Path,
        exits: Arc<LossExits>,
        record: Record,
    ) -> Self {
        Self {
            reads,
            writer,
            limits: workspace.join(order_limits::DB_NAME),
            attempts: workspace.join(live_attempts::DB_NAME),
            exits,
            record,
        }
    }
}

impl WatchedAccounts for LiveDesk {
    fn accounts(&self) -> Vec<String> {
        LiveAttemptsDb::open(&self.attempts)
            .and_then(|db| db.accounts())
            .unwrap_or_default()
    }

    fn limits(&self) -> Option<OrderLimits> {
        let db = OrderLimitsDb::open(&self.limits).ok()?;
        Some(db.limits().ok()?.limits)
    }

    fn any_open(&self, selector: &str) -> bool {
        self.reads.any_open(selector)
    }

    fn open(&self, exchange: &str, symbol: &str) -> bool {
        self.reads.open(exchange, Some(symbol))
    }

    fn day(&self, selector: &str) -> Option<AccountDay> {
        self.reads.day(selector)
    }

    fn latched(&self, selector: &str) -> bool {
        self.writer.loss_latched(selector).unwrap_or(false)
    }

    fn unfinished(&self, selector: &str) -> bool {
        self.writer.loss_close_unfinished(selector)
    }

    fn close(&self, selector: &str, pnl: Decimal, limit: Decimal) {
        let result = self.writer.close_for_loss(selector, pnl, limit);
        (self.record)(selector, pnl, limit, &result);
    }

    fn inside(
        &self,
        selector: &str,
        day: &AccountDay,
        limits: &OrderLimits,
        limit: Option<Decimal>,
    ) {
        self.exits.hold(selector, day, limits, limit);
    }
}

/// The closes asked for on one account since it was last within its limit.
#[derive(Debug, Clone, Copy)]
struct Asked {
    times: u32,
    /// When it may be asked for again.
    next: Duration,
}

/// The watch, between its rounds.
#[derive(Debug, Default)]
pub struct LossWatch {
    limits: Option<OrderLimits>,
    asked: HashMap<String, Asked>,
}

/// The day's limit as a negative amount of the account's money; `None` when
/// it is off. With no opening money known, only the limit in rupees counts.
fn limit(limits: &OrderLimits, day: &AccountDay) -> Option<Decimal> {
    let mut limits = *limits;
    if !day.rupees {
        limits.loss_close_rupees = Decimal::ZERO;
    }
    let close = match day.opening.filter(|money| *money > Decimal::ZERO) {
        Some(opening) => loss_steps(&limits, opening).1,
        None => Some(limits.loss_close_rupees).filter(|rupees| !rupees.is_zero()),
    };
    close.map(|loss| -loss)
}

impl LossWatch {
    /// Measures every account once, at `now` on a clock that only moves
    /// forward, and answers the accounts it closed.
    pub fn round(&mut self, desk: &impl WatchedAccounts, now: Duration) -> Vec<String> {
        let accounts = desk.accounts();
        let accounts: Vec<String> = accounts
            .into_iter()
            .filter(|selector| desk.any_open(selector))
            .collect();
        if accounts.is_empty() {
            return Vec::new();
        }
        self.limits = desk.limits().or(self.limits);
        let Some(limits) = self.limits else {
            return Vec::new();
        };
        accounts
            .into_iter()
            .filter(|selector| self.check(desk, &limits, selector, now))
            .collect()
    }

    fn check(
        &mut self,
        desk: &impl WatchedAccounts,
        limits: &OrderLimits,
        selector: &str,
        now: Duration,
    ) -> bool {
        let Some(day) = desk.day(selector) else {
            return false;
        };
        let unfinished = desk.unfinished(selector);
        let loss = limit(limits, &day);
        let reached = loss.filter(|limit| unfinished || breached(day.pnl, *limit));
        let Some(limit) = reached else {
            desk.inside(selector, &day, limits, loss);
            self.asked.remove(selector);
            return false;
        };
        let quiet = day.held.is_empty() && !day.waiting;
        if quiet && !unfinished && desk.latched(selector) {
            self.asked.remove(selector);
            return false;
        }
        // The exchange would refuse every close.
        if !day.held.is_empty()
            && !(day.held.iter()).any(|(exchange, symbol)| desk.open(exchange, symbol))
        {
            return false;
        }
        let times = match self.asked.get(selector) {
            Some(asked) if now < asked.next => return false,
            Some(asked) => asked.times,
            None => 0,
        };
        let wait = EVERY
            .saturating_mul(2_u32.saturating_pow(times))
            .min(LONGEST_WAIT);
        self.asked.insert(
            selector.to_owned(),
            Asked {
                times: times.saturating_add(1),
                next: now.saturating_add(wait),
            },
        );
        desk.close(selector, day.pnl, limit);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    const MAIN: &str = "upstox:main";

    struct Desk {
        limits: Cell<Option<OrderLimits>>,
        day: RefCell<Option<AccountDay>>,
        any_open: Cell<bool>,
        contract_open: Cell<bool>,
        latched: Cell<bool>,
        unfinished: Cell<bool>,
        closed: RefCell<Vec<(String, Decimal, Decimal)>>,
    }

    fn day(pnl: i64) -> AccountDay {
        AccountDay {
            pnl: pnl.into(),
            traded: pnl.into(),
            opening: Some(200_000.into()),
            rupees: true,
            held: vec![("NFO".to_owned(), "NIFTY05JAN2726000CE".to_owned())],
            waiting: false,
        }
    }

    fn desk(day: AccountDay) -> Desk {
        Desk {
            limits: Cell::new(Some(OrderLimits::START)),
            day: RefCell::new(Some(day)),
            any_open: Cell::new(true),
            contract_open: Cell::new(true),
            latched: Cell::new(false),
            unfinished: Cell::new(false),
            closed: RefCell::default(),
        }
    }

    impl WatchedAccounts for Desk {
        fn accounts(&self) -> Vec<String> {
            vec![MAIN.to_owned()]
        }
        fn limits(&self) -> Option<OrderLimits> {
            self.limits.get()
        }
        fn any_open(&self, _: &str) -> bool {
            self.any_open.get()
        }
        fn open(&self, _: &str, _: &str) -> bool {
            self.contract_open.get()
        }
        fn day(&self, _: &str) -> Option<AccountDay> {
            self.day.borrow().clone()
        }
        fn latched(&self, _: &str) -> bool {
            self.latched.get()
        }
        fn unfinished(&self, _: &str) -> bool {
            self.unfinished.get()
        }
        fn close(&self, selector: &str, pnl: Decimal, limit: Decimal) {
            self.latched.set(true);
            (self.closed.borrow_mut()).push((selector.to_owned(), pnl, limit));
        }
    }

    const fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn a_loss_at_the_limit_closes_the_account_and_one_short_of_it_does_not() {
        // 5% of 2,00,000.
        let short = desk(day(-9_999));
        assert!(LossWatch::default().round(&short, at(0)).is_empty());
        let at_limit = desk(day(-10_000));
        assert_eq!(LossWatch::default().round(&at_limit, at(0)), [MAIN]);
        assert_eq!(
            *at_limit.closed.borrow(),
            [(MAIN.to_owned(), (-10_000).into(), (-10_000).into())]
        );
    }

    #[test]
    fn the_lower_of_the_share_and_the_rupees_counts() {
        let rich = |pnl| AccountDay {
            opening: Some(10_000_000.into()),
            ..day(pnl)
        };
        assert!(
            LossWatch::default()
                .round(&desk(rich(-49_999)), at(0))
                .is_empty()
        );
        assert_eq!(
            LossWatch::default().round(&desk(rich(-50_000)), at(0)),
            [MAIN]
        );
    }

    #[test]
    fn with_no_opening_money_only_the_rupees_count() {
        for opening in [None, Some(Decimal::ZERO)] {
            let unknown = |pnl| AccountDay {
                opening,
                ..day(pnl)
            };
            assert!(
                LossWatch::default()
                    .round(&desk(unknown(0)), at(0))
                    .is_empty()
            );
            assert!(
                LossWatch::default()
                    .round(&desk(unknown(-49_999)), at(0))
                    .is_empty()
            );
            assert_eq!(
                LossWatch::default().round(&desk(unknown(-50_000)), at(0)),
                [MAIN]
            );
        }
    }

    #[test]
    fn a_limit_switched_off_closes_nothing() {
        let desk = desk(day(-190_000));
        desk.limits.set(Some(OrderLimits {
            loss_close_pct: Decimal::ZERO,
            loss_close_rupees: Decimal::ZERO,
            ..OrderLimits::START
        }));
        assert!(LossWatch::default().round(&desk, at(0)).is_empty());
    }

    #[test]
    fn the_last_limits_read_hold_while_they_cannot_be_read() {
        let desk = desk(day(-20_000));
        desk.limits.set(None);
        let mut watch = LossWatch::default();
        assert!(watch.round(&desk, at(0)).is_empty(), "none was ever read");
        desk.limits.set(Some(OrderLimits::START));
        *desk.day.borrow_mut() = Some(day(0));
        assert!(watch.round(&desk, at(30)).is_empty());
        desk.limits.set(None);
        *desk.day.borrow_mut() = Some(day(-20_000));
        assert_eq!(watch.round(&desk, at(60)), [MAIN]);
    }

    #[test]
    fn a_day_that_cannot_be_measured_closes_nothing() {
        let desk = desk(day(-20_000));
        *desk.day.borrow_mut() = None;
        assert!(LossWatch::default().round(&desk, at(0)).is_empty());
    }

    #[test]
    fn nothing_is_closed_while_its_market_is_shut() {
        let desk = desk(day(-20_000));
        let mut watch = LossWatch::default();
        desk.any_open.set(false);
        assert!(watch.round(&desk, at(0)).is_empty());
        desk.any_open.set(true);
        desk.contract_open.set(false);
        assert!(watch.round(&desk, at(30)).is_empty());
        desk.contract_open.set(true);
        assert_eq!(watch.round(&desk, at(60)), [MAIN]);
    }

    #[test]
    fn an_account_with_nothing_open_is_latched_once() {
        let desk = desk(AccountDay {
            held: Vec::new(),
            ..day(-20_000)
        });
        let mut watch = LossWatch::default();
        assert_eq!(watch.round(&desk, at(0)), [MAIN]);
        assert!(watch.round(&desk, at(3_600)).is_empty());
        desk.day.borrow_mut().as_mut().expect("a day").waiting = true;
        assert_eq!(
            watch.round(&desk, at(3_630)),
            [MAIN],
            "an order still waits"
        );
    }

    #[test]
    fn an_account_that_stays_open_is_closed_again_after_longer_waits() {
        let desk = desk(day(-20_000));
        let mut watch = LossWatch::default();
        let closed: Vec<u64> = (0..=60)
            .map(|round| round * 30)
            .filter(|seconds| !watch.round(&desk, at(*seconds)).is_empty())
            .collect();
        assert_eq!(closed, [0, 30, 90, 210, 450, 930, 1_530]);
        *desk.day.borrow_mut() = Some(day(0));
        assert!(watch.round(&desk, at(1_830)).is_empty());
        *desk.day.borrow_mut() = Some(day(-20_000));
        assert_eq!(
            watch.round(&desk, at(1_860)),
            [MAIN],
            "a new breach goes at once"
        );
    }

    #[test]
    fn a_close_that_began_is_finished_though_the_loss_got_smaller() {
        let desk = desk(day(-20_000));
        let mut watch = LossWatch::default();
        assert_eq!(watch.round(&desk, at(0)), [MAIN]);
        *desk.day.borrow_mut() = Some(day(-100));
        desk.unfinished.set(true);
        assert_eq!(watch.round(&desk, at(30)), [MAIN]);
        desk.unfinished.set(false);
        assert!(watch.round(&desk, at(600)).is_empty());
    }

    #[test]
    fn dollars_are_never_held_to_an_amount_in_rupees() {
        let dollars = |pnl, opening| AccountDay {
            rupees: false,
            opening,
            ..day(pnl)
        };
        let rich = Some(Decimal::from(10_000_000));
        assert!(
            LossWatch::default()
                .round(&desk(dollars(-60_000, rich)), at(0))
                .is_empty()
        );
        assert_eq!(
            LossWatch::default().round(&desk(dollars(-500_000, rich)), at(0)),
            [MAIN]
        );
        assert!(
            LossWatch::default()
                .round(&desk(dollars(-60_000, None)), at(0))
                .is_empty()
        );
    }
}
