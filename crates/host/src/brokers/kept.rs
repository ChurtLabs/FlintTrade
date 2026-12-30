//! Stops and targets a broker keeps for days, and their clean-up.
//!
//! A broker does not look at the position when a kept exit fires, so one that
//! outlives its position opens another the other way. [`KeptExits`] sits in
//! front of the sender of Live orders, remembers each one it left with a
//! broker, and [`KeptExits::round`] holds them to the positions:
//!
//! - More is kept than is open: the newest are cancelled, and one that covers
//!   part of what is left is cancelled and placed again for that part. It
//!   takes two looks [`SURE`] apart, so one wrong answer cancels nothing.
//! - Only those placed from here are touched. What a person keeps in the
//!   broker's own app is counted and listed, never cancelled.
//! - One with no clear answer is never sent again. It is found by what it
//!   waits for in the broker's list, or forgotten once it is not there.
//! - The stop and target that went to the broker with their entry are followed
//!   as it fills. They end with that entry, so where only a part of the
//!   position is left, or the rest of the entry is cancelled, a pair of its
//!   own takes their place, or a stop of the day for an intraday position.
//!   Neither follows the price any more.
//! - While FlintTrade is closed nobody does this. The list says so to the
//!   screens by naming what the broker keeps.
//!
//! An order of the day that would wait to close the same units is refused:
//! whichever came second would open a position. One that fills at the price now
//! goes, and the next round cancels what was kept.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use flinttrade_brokers::kept::{Kept, keeps, with_entry_id};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::gate::{ActorType, Mode, RequestIdentity};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::lifecycle::SETTLE_AFTER;
use flinttrade_engine::Response;
use flinttrade_engine::kept::{KeptOrder, Stop, WithEntry};
use flinttrade_engine::live::{LiveAccounts as _, OpenOrder, OrderBody};
use flinttrade_engine::live_orders::{LiveOrders, LiveWrite, Settle};
use flinttrade_store::emergency_journal::EmergencyJournal;
use flinttrade_store::live_attempts::{LiveAttemptsDb, LiveAttemptsError};
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::brackets::go_at_once;
use super::live::{Desk, LiveReads, closing};
use super::loss_exit::LossExits;
use super::seen::Row;

/// How often [`KeptExits::round`] is called.
pub const EVERY: Duration = Duration::from_secs(3);
/// How often an account with kept exits is looked at.
const LOOK: Duration = Duration::from_secs(15);
/// How long more must be kept than is open before any is cancelled.
const SURE: Duration = Duration::from_secs(9);
/// The longest wait before one is tried again.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// One exit left with a broker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Left {
    id: String,
    selector: String,
    /// Who placed it.
    by: String,
    session: String,
    symbol: String,
    exchange: String,
    side: Side,
    product: Product,
    quantity: i64,
    /// The stop's trigger and limit.
    stop: Option<(Decimal, Decimal)>,
    target: Option<Decimal>,
    /// When it last went to the broker.
    sent_at: IstDateTime,
    /// The broker's id; `None` until it answers, and while it is to be placed
    /// again.
    order_id: Option<String>,
    /// It went, and nobody knows whether it arrived.
    unclear: bool,
    /// Why it could not be placed again.
    trouble: Option<String>,
    /// It went in one order with an entry for this many units, and `quantity`
    /// is what filled of that and is still open.
    #[serde(default)]
    entry: Option<i64>,
    /// That entry is being cancelled, which takes the exits of what filled
    /// along. They are then placed again by themselves.
    #[serde(default)]
    let_go: bool,
}

/// The contract, product and side a kept exit closes.
type Place<'a> = (&'a str, &'a str, Product, Side);

impl Left {
    fn place(&self) -> Place<'_> {
        (&self.exchange, &self.symbol, self.product, self.side)
    }

    fn order(&self) -> KeptOrder {
        KeptOrder {
            symbol: self.symbol.clone(),
            exchange: self.exchange.clone(),
            side: self.side,
            product: self.product,
            quantity: self.quantity,
            stop: self.stop.map(|(trigger, limit)| Stop { trigger, limit }),
            target: self.target,
        }
    }

    /// The order of the day its stop would be. Intraday positions have no
    /// kept exits of their own.
    fn of_the_day(&self) -> Option<OrderBody> {
        let (trigger_price, price) = self.stop?;
        Some(OrderBody {
            symbol: self.symbol.clone(),
            exchange: self.exchange.clone(),
            side: self.side,
            quantity: self.quantity,
            product: self.product,
            order_type: OrderType::StopLimit,
            price,
            trigger_price,
            validity: None,
            last_price: None,
            strategy: String::new(),
            exit_only: true,
            instrument: None,
            note: String::new(),
            leverage: None,
            part: None,
        })
    }

    /// Takes over what the broker says of the exits of an entry: what filled
    /// of it, and where its stop has followed the price to.
    fn follow(&mut self, kept: &Kept) {
        self.quantity = units(kept.quantity);
        let (stop, _) = both(kept);
        if let (Some(stop), Some((trigger, limit))) = (stop, self.stop.as_mut()) {
            *limit += stop - *trigger;
            *trigger = stop;
        }
    }

    /// Whether `kept` is what this one asked for.
    fn is(&self, kept: &Kept, key: &str) -> bool {
        if let Some(entry) = self.entry {
            // Its stop may have moved already.
            let whole = kept.entry_left.map(|left| left + kept.quantity);
            return kept.instrument == key
                && kept.side == self.side
                && kept.product == self.product
                && whole == Some(Decimal::from(entry))
                && both(kept).1 == self.target;
        }
        let mut triggers: Vec<Decimal> = (self.stop.map(|(trigger, _)| trigger))
            .into_iter()
            .chain(self.target)
            .collect();
        triggers.sort_unstable();
        kept.entry_left.is_none()
            && kept.instrument == key
            && kept.side == self.side
            && kept.product == self.product
            && kept.quantity == Decimal::from(self.quantity)
            && kept.triggers == triggers
    }
}

/// The stop and the target of a pair: the worse price is the stop.
fn both(pair: &Kept) -> (Option<Decimal>, Option<Decimal>) {
    match (pair.triggers.as_slice(), pair.side) {
        ([low, high], Side::Sell) => (Some(*low), Some(*high)),
        ([low, high], Side::Buy) => (Some(*high), Some(*low)),
        _ => (None, None),
    }
}

/// What is remembered of the rounds.
#[derive(Debug, Default)]
struct Watch {
    /// When each account was last looked at.
    looked: HashMap<String, Duration>,
    /// Since when more is kept than is open, by account and what it closes.
    over: HashMap<String, Duration>,
    /// How often an exit failed to go, and when it may go again.
    tries: HashMap<String, (u32, Duration)>,
}

impl Watch {
    fn failed(&mut self, id: &str, now: Duration) {
        let (failed, next) = self.tries.entry(id.to_owned()).or_default();
        let wait = EVERY
            .saturating_mul(2_u32.saturating_pow(*failed))
            .min(LONGEST_WAIT);
        *failed = failed.saturating_add(1);
        *next = now.saturating_add(wait);
    }

    fn waits(&self, id: &str, now: Duration) -> bool {
        self.tries.get(id).is_some_and(|(_, next)| now < *next)
    }
}

/// Live orders, with the exits brokers keep held to the positions.
pub struct KeptExits<T> {
    orders: T,
    reads: Arc<LiveReads>,
    journal: EmergencyJournal,
    kept: PathBuf,
    loss_exits: Arc<LossExits>,
    watch: Mutex<Watch>,
}

impl<T> fmt::Debug for KeptExits<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeptExits").finish_non_exhaustive()
    }
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

fn refused(status: StatusCode, code: &str, message: &str) -> Response {
    let mut answer = Response::coded(status, code, message);
    answer.body["dispatch_outcome"] = json!("refused_before_dispatch");
    answer.body["retry_safe"] = json!(false);
    answer
}

fn not_saved() -> Response {
    refused(
        StatusCode::SERVICE_UNAVAILABLE,
        "kept_exit_not_saved",
        "Not sent. FlintTrade could not save which stop or target it leaves at the broker. Try again in a moment.",
    )
}

const NOT_WATCHED: &str = "FlintTrade could not save this stop or target, so it may not cancel it when the position is closed. Cancel it yourself then.";

fn not_read() -> Response {
    Response::coded(
        StatusCode::SERVICE_UNAVAILABLE,
        "kept_exits_unavailable",
        "What the broker keeps for this account could not be read. Try again in a moment.",
    )
}

/// Units of `quantity`, a part of one as a whole one.
fn units(quantity: Decimal) -> i64 {
    i64::try_from(quantity.ceil()).unwrap_or(i64::MAX)
}

fn sum(units: impl Iterator<Item = i64>) -> i64 {
    units.fold(0, i64::saturating_add)
}

impl<T: LiveOrders> KeptExits<T> {
    /// Exits left with brokers through `orders`, read with `reads` and kept
    /// in the database at `kept`. `journal` says whether trading is stopped,
    /// and `loss_exits` are the brokers' own daily loss exits.
    #[must_use]
    pub fn new(
        orders: T,
        reads: Arc<LiveReads>,
        journal: EmergencyJournal,
        kept: PathBuf,
        loss_exits: Arc<LossExits>,
    ) -> Self {
        Self {
            orders,
            reads,
            journal,
            kept,
            loss_exits,
            watch: Mutex::default(),
        }
    }

    fn db(&self) -> Result<LiveAttemptsDb, LiveAttemptsError> {
        LiveAttemptsDb::open(&self.kept)
    }

    /// Every exit left with a broker, on every account.
    fn all(&self) -> Result<Vec<Left>, LiveAttemptsError> {
        let rows = self.db()?.kept_exits()?;
        rows.iter()
            .map(|text| serde_json::from_str(text).map_err(|_| LiveAttemptsError::Unreadable))
            .collect()
    }

    fn on(&self, selector: &str) -> Result<Vec<Left>, LiveAttemptsError> {
        let mut all = self.all()?;
        all.retain(|left| left.selector == selector);
        Ok(all)
    }

    /// Keeps `left` as it is now; `false` when it is no longer there.
    fn change(&self, left: &Left) -> bool {
        let text = serde_json::to_string(left).ok();
        let changed = text.and_then(|text| self.db().ok()?.change_kept_exit(&left.id, &text).ok());
        changed.unwrap_or(false)
    }

    fn forget(&self, id: &str) {
        // One left behind is looked for at the broker, and forgotten then.
        let _ = self.db().and_then(|db| db.forget_kept_exit(id));
        held(&self.watch).tries.remove(id);
    }

    /// Has the account looked at in the next round.
    pub(super) fn soon(&self, selector: &str) {
        held(&self.watch).looked.remove(selector);
    }

    /// Looks at the accounts that are due, at `now` on a clock that only
    /// moves forward. It blocks.
    pub fn round(&self, now: Duration) {
        // What could not be read is looked at in the next round.
        let all = self.all().unwrap_or_default();
        let accounts: BTreeSet<&str> = all.iter().map(|left| left.selector.as_str()).collect();
        for selector in accounts {
            let ours = || all.iter().filter(|left| left.selector == selector);
            let unsettled = ours().any(|left| left.order_id.is_none());
            let due = {
                let watch = held(&self.watch);
                let looked = watch.looked.get(selector);
                looked.is_none_or(|at| now.saturating_sub(*at) >= LOOK)
            };
            // Nothing fires while every market is closed.
            if !(unsettled || due && self.reads.any_open(selector)) {
                continue;
            }
            let Some(desk) = self.reads.desk(selector) else {
                continue;
            };
            let more = self.look(&desk, selector, ours().cloned().collect(), now);
            if !more {
                held(&self.watch).looked.insert(selector.to_owned(), now);
            }
        }
    }

    /// Looks at one account; whether it is to be looked at again at once.
    fn look(&self, desk: &Desk, selector: &str, mut all: Vec<Left>, now: Duration) -> bool {
        if all.iter().any(|left| left.unclear || left.entry.is_some()) {
            let Some(rows) = self.reads.kept_at_broker(desk) else {
                return true;
            };
            self.find(desk, &rows, &mut all);
            self.follow(&rows, &mut all);
        }
        self.reads.written(desk, false);
        let Some((_, open)) = self.reads.whole(selector) else {
            return true;
        };
        let places: HashSet<Place<'_>> = all.iter().map(Left::place).collect();
        let mut over = Vec::new();
        for place in places {
            let (exchange, symbol, product, side) = place;
            let name = format!(
                "{selector} {exchange} {symbol} {} {}",
                product.code(),
                side.code()
            );
            // One whose name is not known now is left as it is.
            let Some(key) = self.reads.key(desk, exchange, symbol) else {
                continue;
            };
            let here = open
                .iter()
                .filter(|row| row.instrument == key && row.product == product.code());
            let open = sum(here.map(|row| closing(row, side)));
            let kept = sum(all
                .iter()
                .filter(|left| left.place() == place)
                .map(|left| left.quantity));
            let mut watch = held(&self.watch);
            if kept <= open {
                watch.over.remove(&name);
                continue;
            }
            let since = *watch.over.entry(name.clone()).or_insert(now);
            let sure = now.saturating_sub(since) >= SURE;
            drop(watch);
            let ours: Vec<Left> = all
                .iter()
                .filter(|left| left.place() == place)
                .cloned()
                .collect();
            over.push((sure, open, name, ours));
        }
        let mut again = false;
        for (sure, open, name, ours) in over {
            again = true;
            if sure && self.shrink(desk, ours, open, now) {
                held(&self.watch).over.remove(&name);
            }
        }
        for left in self.on(selector).unwrap_or_default() {
            if left.order_id.is_none() && !left.unclear {
                again = true;
                self.place_again(left, now);
            }
        }
        again
    }

    /// Finds those with no clear answer in `rows`, what the broker keeps. One
    /// that is there arrived; one that is not may still be on its way, and
    /// only after [`SETTLE_AFTER`] is it taken not to have.
    fn find(&self, desk: &Desk, rows: &[Kept], all: &mut Vec<Left>) {
        let at = self.reads.now().as_offset();
        let mut known: HashSet<String> =
            (all.iter().filter_map(|left| left.order_id.clone())).collect();
        all.retain_mut(|left| {
            if !left.unclear {
                return true;
            }
            let Some(key) = self.reads.key(desk, &left.exchange, &left.symbol) else {
                return true;
            };
            let found = rows
                .iter()
                .find(|kept| !known.contains(&kept.id) && left.is(kept, &key));
            let Some(found) = found else {
                if at - left.sent_at.as_offset() < SETTLE_AFTER {
                    return true;
                }
                self.forget(&left.id);
                return false;
            };
            known.insert(found.id.clone());
            left.order_id = Some(found.id.clone());
            left.unclear = false;
            self.change(left)
        });
    }

    /// Brings the exits that went with an entry up to `rows`, what the broker
    /// keeps. Those that are gone fired or were cancelled there; those that
    /// went because the entry was cancelled here are to be placed again.
    fn follow(&self, rows: &[Kept], all: &mut Vec<Left>) {
        let at = self.reads.now().as_offset();
        all.retain_mut(|left| {
            let (Some(_), Some(id)) = (left.entry, &left.order_id) else {
                return true;
            };
            let before = left.clone();
            if let Some(kept) = rows.iter().find(|kept| kept.id == *id) {
                left.follow(kept);
                left.let_go &= kept.entry_left.is_some_and(|units| !units.is_zero());
            } else if left.let_go && left.quantity > 0 {
                left.order_id = None;
                left.entry = None;
                left.let_go = false;
            } else if left.let_go || at - left.sent_at.as_offset() >= SETTLE_AFTER {
                self.forget(&left.id);
                return false;
            }
            *left == before || self.change(left)
        });
    }

    /// Marks the exits of the entries on `selector` that `named` names, which
    /// are about to be cancelled.
    fn letting_go(&self, selector: &str, named: impl Fn(&str) -> bool) {
        let mut ours = self.on(selector).unwrap_or_default();
        ours.retain(|left| {
            let id = left.order_id.as_deref();
            left.entry.is_some() && id.is_some_and(&named)
        });
        if ours.is_empty() {
            return;
        }
        let rows = (self.reads.desk(selector)).and_then(|desk| self.reads.kept_at_broker(&desk));
        for left in &mut ours {
            let row = (rows.iter().flatten()).find(|kept| left.order_id.as_ref() == Some(&kept.id));
            if let Some(kept) = row {
                left.follow(kept);
                // An entry that is in is no longer cancelled.
                if kept.entry_left.is_none_or(|units| units.is_zero()) {
                    continue;
                }
            }
            left.let_go = true;
            self.change(left);
        }
    }

    /// Cancels of `ours`, all on one position, what is more than `open`; the
    /// newest go first. Whether nothing more is kept than that.
    fn shrink(&self, desk: &Desk, mut ours: Vec<Left>, open: i64, now: Duration) -> bool {
        let Some(rows) = self.reads.kept_at_broker(desk) else {
            return false;
        };
        // Those that fired, ran out or were cancelled there are done.
        ours.retain(|left| {
            let there = left.entry.is_some()
                || left
                    .order_id
                    .as_ref()
                    .is_none_or(|id| rows.iter().any(|kept| kept.id == *id));
            if !there {
                self.forget(&left.id);
            }
            there
        });
        let mut excess = sum(ours.iter().map(|left| left.quantity)).saturating_sub(open);
        for mut left in ours.into_iter().rev() {
            if excess <= 0 {
                return true;
            }
            // Nothing filled of its entry yet.
            if left.quantity == 0 {
                continue;
            }
            let stays = left.quantity.saturating_sub(excess).max(0);
            if left.unclear || held(&self.watch).waits(&left.id, now) {
                return false;
            }
            if let Some(id) = &left.order_id {
                let answer = self.sending(&left, |write| self.orders.cancel_kept(write, id));
                if !answer.status.is_success() {
                    held(&self.watch).failed(&left.id, now);
                    return false;
                }
            }
            excess = excess.saturating_sub(left.quantity.saturating_sub(stays));
            if stays == 0 {
                self.forget(&left.id);
            } else {
                left.quantity = stays;
                left.order_id = None;
                left.entry = None;
                self.change(&left);
                // The broker needs a moment to let go of the cancelled one.
                held(&self.watch).failed(&left.id, now);
            }
        }
        excess <= 0
    }

    /// Places one again for the units that are left.
    fn place_again(&self, mut left: Left, now: Duration) {
        if held(&self.watch).waits(&left.id, now) {
            return;
        }
        left.unclear = true;
        left.sent_at = self.reads.now();
        // Cancelled by the person meanwhile, or not kept: nothing goes.
        if !self.change(&left) {
            return;
        }
        let answer = self.sending(&left, |write| {
            if left.product != Product::Mis {
                return self.orders.keep(write, &left.order());
            }
            let Some(mut order) = left.of_the_day() else {
                return refused(StatusCode::BAD_REQUEST, "exit_missing", "Not sent.");
            };
            let desk = self.reads.desk(&left.selector);
            let last =
                desk.and_then(|desk| self.reads.last_price(&desk, &order.exchange, &order.symbol));
            go_at_once(&mut order, last);
            self.orders.place(write, &order, last)
        });
        if answer.body["order_outcome"] == "unknown" {
            return;
        }
        left.unclear = false;
        if answer.status.is_success() && left.product == Product::Mis {
            // An order of the day, listed with the others.
            self.forget(&left.id);
            return;
        }
        if answer.status.is_success() {
            left.took(&answer);
            held(&self.watch).tries.remove(&left.id);
        } else if answer.code() == "exit_already_waiting" {
            // Another exit covers all that is open.
            self.forget(&left.id);
            return;
        } else {
            left.trouble = Some(answer.code().to_owned());
            held(&self.watch).failed(&left.id, now);
        }
        self.change(&left);
    }

    /// Saves `exit` before it goes, so that a crash leaves none nobody
    /// watches; `None` when it could not be. `entry` is the units of the entry
    /// it goes with.
    fn leaving(&self, write: &LiveWrite<'_>, exit: &KeptOrder, entry: Option<i64>) -> Option<Left> {
        let mut id = [0_u8; 16];
        getrandom::fill(&mut id).ok()?;
        let left = Left {
            id: format!("{:032x}", u128::from_be_bytes(id)),
            selector: write.selector.to_owned(),
            by: write.by.actor_id.clone(),
            session: write.by.jti.clone(),
            symbol: exit.symbol.clone(),
            exchange: exit.exchange.clone(),
            side: exit.side,
            product: exit.product,
            // Nothing is in yet.
            quantity: if entry.is_some() { 0 } else { exit.quantity },
            stop: exit.stop.map(|stop| (stop.trigger, stop.limit)),
            target: exit.target,
            sent_at: self.reads.now(),
            order_id: None,
            unclear: true,
            trouble: None,
            entry,
            let_go: false,
        };
        let text = serde_json::to_string(&left).ok()?;
        let db = self.db().ok()?;
        db.add_kept_exit(&left.id, &left.selector, &text).ok()?;
        Some(left)
    }

    /// One write in the name of whoever placed `left`. A stop does not hold
    /// back what only closes; one that cannot be read holds back everything.
    fn sending(&self, left: &Left, write: impl FnOnce(&LiveWrite<'_>) -> Response) -> Response {
        let by = RequestIdentity {
            jti: left.session.clone(),
            actor_type: ActorType::Human,
            actor_id: left.by.clone(),
            mode: Mode::Live,
            intent_source: None,
            external_nonce_hash: None,
        };
        let latch = || {
            let mut switch = KillSwitch::new();
            if self.journal.check().is_err() {
                switch.restore_episode();
            }
            switch
        };
        write(&LiveWrite::new(&left.selector, &by, &latch).reducing(true))
    }

    /// Refuses an order of the day that would wait to close what a kept exit
    /// closes already. What cannot be read holds no exit back.
    fn covered(
        &self,
        write: &LiveWrite<'_>,
        order: &OrderBody,
        last: Option<Decimal>,
    ) -> Option<Response> {
        let waits = match order.order_type {
            OrderType::Market => false,
            OrderType::Limit => last.is_some_and(|last| match order.side {
                Side::Sell => order.price > last,
                Side::Buy => order.price < last,
            }),
            OrderType::StopLimit | OrderType::StopMarket => true,
        };
        if !waits || !(write.reduces || order.exit_only) {
            return None;
        }
        let place = (
            order.exchange.as_str(),
            order.symbol.as_str(),
            order.product,
            order.side,
        );
        let ours = self.on(write.selector).ok()?;
        if !ours.iter().any(|left| left.place() == place) {
            return None;
        }
        let desk = self.reads.desk(write.selector)?;
        let (open, free) = self.reads.free_to_close(
            &desk,
            write.selector,
            (place.0, place.1),
            (order.side, order.product),
        )?;
        (open > 0 && free < order.quantity).then(|| {
            refused(
                StatusCode::CONFLICT,
                "kept_exit_waiting",
                "Not sent. A stop or target kept at the broker already waits to close this position. Cancel it first, or close at the price now.",
            )
        })
    }

    /// What the account keeps and how each position is covered.
    fn told(&self, selector: &str) -> Option<Value> {
        let desk = self.reads.desk(selector)?;
        let can = keeps(desk.at);
        self.reads.written(&desk, false);
        let rows = if can.one {
            Some(self.reads.kept_at_broker(&desk)?)
        } else {
            None
        };
        let mut ours = self.on(selector).ok()?;
        if let Some(rows) = &rows {
            self.find(&desk, rows, &mut ours);
            self.follow(rows, &mut ours);
            // Those that fired, ran out or were cancelled there are done.
            let at = self.reads.now().as_offset();
            ours.retain(|left| {
                let there = left.order_id.as_ref().is_none_or(|id| {
                    rows.iter().any(|kept| kept.id == *id)
                        || at - left.sent_at.as_offset() < SETTLE_AFTER
                });
                if !there {
                    self.forget(&left.id);
                }
                there
            });
        }
        let resting = self.reads.open_orders(selector)?;
        let (_, open) = self.reads.whole(selector)?;
        let kept: Option<Vec<Seen>> =
            rows.map(|rows| rows.into_iter().map(|kept| Seen::of(kept, &ours)).collect());
        let positions: Vec<Value> = open
            .iter()
            .filter(|row| row.quantity != "0")
            .map(|row| self.covering(row, kept.as_deref(), &resting))
            .collect();
        let waiting: Vec<Value> = ours
            .iter()
            .filter(|left| left.order_id.is_none())
            .map(|left| {
                json!({
                    "order_id": left.id,
                    "symbol": left.symbol,
                    "exchange": left.exchange,
                    "product": left.product.code(),
                    "action": left.side.code(),
                    "quantity": left.quantity,
                    "stoploss": left.stop.map(|(trigger, _)| trigger),
                    "target": left.target,
                    "state": if left.unclear { "unclear" } else { "not_placed" },
                    "code": left.trouble,
                })
            })
            .collect();
        let kept = kept.map(|kept| {
            let rows = kept
                .iter()
                .map(|kept| kept.told(self.reads.kept_name(&desk, &kept.row)));
            rows.collect::<Vec<_>>()
        });
        Some(json!({
            "status": "success",
            "can": can,
            "kept": kept,
            "waiting": waiting,
            "positions": positions,
        }))
    }

    /// How one open position is covered.
    fn covering(&self, row: &Row, kept: Option<&[Seen]>, resting: &[OpenOrder]) -> Value {
        let side = if closing(row, Side::Sell) > 0 {
            Side::Sell
        } else {
            Side::Buy
        };
        let open = closing(row, side);
        let day = sum(resting
            .iter()
            .filter(|order| order.symbol == row.symbol && order.exchange == row.exchange)
            .filter(|order| order.side == side && order.product.code() == row.product)
            .filter(|order| {
                matches!(
                    order.order_type,
                    OrderType::StopLimit | OrderType::StopMarket
                )
            })
            .map(|order| order.quantity));
        let at_broker = |stop: Option<bool>| {
            kept.map(|kept| {
                sum(kept
                    .iter()
                    .filter(|seen| seen.row.instrument == row.instrument)
                    .filter(|seen| seen.row.side == side)
                    .filter(|seen| seen.row.product.code() == row.product)
                    .filter(|seen| seen.stops() == stop)
                    .map(|seen| units(seen.row.quantity)))
            })
        };
        let stop = at_broker(Some(true));
        let covered = day.saturating_add(stop.unwrap_or_default());
        json!({
            "symbol": row.symbol,
            "exchange": row.exchange,
            "product": row.product,
            "quantity": row.quantity,
            "exit_action": side.code(),
            "stop_at_broker": stop,
            "stop_for_the_day": day,
            // One placed elsewhere may be a stop or a target.
            "not_known": at_broker(None),
            "without_stop": open.saturating_sub(covered).max(0),
        })
    }
}

impl Left {
    /// Takes over what the broker took.
    fn took(&mut self, answer: &Response) {
        self.order_id = answer.body["order_id"].as_str().map(str::to_owned);
        if let Some(quantity) = answer.body["quantity"].as_i64() {
            self.quantity = quantity;
        }
        self.unclear = false;
        self.trouble = None;
    }
}

/// One the broker keeps, and what is known of it here.
struct Seen {
    row: Kept,
    ours: bool,
    stop: Option<Decimal>,
    target: Option<Decimal>,
}

impl Seen {
    fn of(row: Kept, ours: &[Left]) -> Self {
        let left = ours
            .iter()
            .find(|left| left.order_id.as_ref() == Some(&row.id));
        let (stop, target) = left.map_or_else(
            || both(&row),
            |left| (left.stop.map(|(trigger, _)| trigger), left.target),
        );
        Self {
            ours: left.is_some(),
            row,
            stop,
            target,
        }
    }

    /// Whether it stops a loss; `None` when that is not known.
    const fn stops(&self) -> Option<bool> {
        match (self.stop, self.target) {
            (Some(_), _) => Some(true),
            (None, Some(_)) => Some(false),
            (None, None) => None,
        }
    }

    fn told(&self, name: Option<String>) -> Value {
        json!({
            "order_id": self.row.id,
            "symbol": name.as_ref().unwrap_or(&self.row.symbol),
            "exchange": self.row.exchange.code(),
            "product": self.row.product.code(),
            "action": self.row.side.code(),
            "quantity": self.row.quantity,
            "triggers": self.row.triggers,
            "stoploss": self.stop,
            "target": self.target,
            "expires_at": self.row.expires_at,
            "entry_left": self.row.entry_left,
            "placed_here": self.ours,
        })
    }
}

impl<T: LiveOrders> LiveOrders for KeptExits<T> {
    fn place(&self, write: &LiveWrite<'_>, order: &OrderBody, last: Option<Decimal>) -> Response {
        if let Some(refused) = self.covered(write, order, last) {
            return refused;
        }
        let answer = self.orders.place(write, order, last);
        self.soon(write.selector);
        answer
    }

    fn modify(
        &self,
        write: &LiveWrite<'_>,
        current: &OpenOrder,
        to: &OrderBody,
        last: Option<Decimal>,
    ) -> Response {
        self.orders.modify(write, current, to, last)
    }

    fn cancel(&self, write: &LiveWrite<'_>, order_id: &str) -> Response {
        // The broker lists an entry by its own number.
        let exits = with_entry_id(order_id);
        self.letting_go(write.selector, |id| id == exits);
        let answer = self.orders.cancel(write, order_id);
        self.soon(write.selector);
        answer
    }

    fn cancel_all(&self, write: &LiveWrite<'_>) -> Response {
        self.letting_go(write.selector, |_| true);
        let mut answer = self.orders.cancel_all(write);
        self.soon(write.selector);
        // They protect positions, so they stay; the person is told.
        let left = self.on(write.selector).map_or(0, |ours| ours.len());
        if left > 0 {
            answer.body["kept_exits"] = json!(left);
        }
        answer
    }

    fn exit_all(&self, write: &LiveWrite<'_>) -> Response {
        let answer = self.orders.exit_all(write);
        self.soon(write.selector);
        answer
    }

    fn unclear(&self, write: &LiveWrite<'_>) -> Response {
        self.orders.unclear(write)
    }

    fn settle(&self, write: &LiveWrite<'_>, said: &Settle) -> Response {
        self.orders.settle(write, said)
    }

    fn bracket(
        &self,
        write: &LiveWrite<'_>,
        entry: &OrderBody,
        last: Option<Decimal>,
        exit: &OrderBody,
    ) -> Response {
        self.orders.bracket(write, entry, last, exit)
    }

    fn takes_whole(&self, selector: &str) -> bool {
        self.orders.takes_whole(selector)
    }

    fn whole_bracket(
        &self,
        write: &LiveWrite<'_>,
        entry: &OrderBody,
        last: Option<Decimal>,
        with: &WithEntry,
    ) -> Response {
        let Some(mut left) = self.leaving(write, &with.exit, Some(entry.quantity)) else {
            return not_saved();
        };
        let mut answer = self.orders.whole_bracket(write, entry, last, with);
        if answer.status.is_success() {
            left.order_id = answer.body["order_id"].as_str().map(with_entry_id);
            left.unclear = false;
            if !self.change(&left) {
                answer.body["warning"] = json!(NOT_WATCHED);
            }
        } else if answer.body["order_outcome"] != "unknown" {
            self.forget(&left.id);
        }
        answer
    }

    fn brackets(&self, write: &LiveWrite<'_>) -> Response {
        self.orders.brackets(write)
    }

    fn keep(&self, write: &LiveWrite<'_>, exit: &KeptOrder) -> Response {
        let Some(mut left) = self.leaving(write, exit, None) else {
            return not_saved();
        };
        let mut answer = self.orders.keep(write, exit);
        if answer.status.is_success() {
            left.took(&answer);
            if !self.change(&left) {
                answer.body["warning"] = json!(NOT_WATCHED);
            }
        } else if answer.body["order_outcome"] != "unknown" {
            self.forget(&left.id);
        }
        answer
    }

    fn kept(&self, write: &LiveWrite<'_>) -> Response {
        self.told(write.selector)
            .map_or_else(not_read, |told| Response::new(StatusCode::OK, told))
    }

    fn cancel_kept(&self, write: &LiveWrite<'_>, id: &str) -> Response {
        let ours = self.on(write.selector).unwrap_or_default();
        // One that is not at the broker now is only let go of here.
        let here = ours
            .iter()
            .find(|left| left.id == id && left.order_id.is_none() && !left.unclear);
        if let Some(left) = here {
            self.forget(&left.id);
            return Response::new(
                StatusCode::OK,
                json!({
                    "status": "success",
                    "order_id": id,
                    "message": "It is not placed again.",
                    "cancel_confirmed": true,
                }),
            );
        }
        let answer = self.orders.cancel_kept(write, id);
        if answer.status.is_success() {
            let same = |left: &&Left| left.order_id.as_deref() == Some(id);
            if let Some(left) = ours.iter().find(same) {
                self.forget(&left.id);
            }
        }
        answer
    }

    fn loss_exit(&self, write: &LiveWrite<'_>, on: Option<bool>) -> Response {
        self.loss_exits.answer(write.selector, on)
    }
}
