//! Sending a Live order, once it has passed its checks.
//!
//! [`LiveOrders`] is the last step of the Live routes. The engine makes no
//! broker call itself: the host gives it a writer, and until it does every
//! write is answered by [`LiveLocked`], which sends nothing.
//!
//! - **One write at a time on an account** ([`Turns`]). A route takes the
//!   account's turn before it reads the account for the last time and gives
//!   it back once the broker has answered, so the next order is checked
//!   against an account that has this one in it.
//! - **The state is let go** while the account is read and while the broker
//!   is asked, so the kill switch, Practice and the ticks never wait for a
//!   broker.
//! - **The kill switch is asked again** just before a write leaves
//!   ([`LiveWrite::kill_switch`]). A press that closes Live accounts waits
//!   for the writes already on their way ([`Turns::finished`]), so what they
//!   open is closed too.

use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::safety::gate::RequestIdentity;
use flinttrade_core::safety::kill::KillSwitch;

use crate::http::Response;
use crate::kept::{KeptOrder, WithEntry};
use crate::live::{OpenOrder, OrderBody, live_path_locked};

/// Who a write is for and where it goes.
pub struct LiveWrite<'a> {
    /// The account, `upstox:main`.
    pub selector: &'a str,
    /// Who sends it, as the gate signs it.
    pub by: &'a RequestIdentity,
    /// A person's cancel, or an order of theirs that the account proves only
    /// closes a position: a stop or the daily loss limit does not hold it.
    pub reduces: bool,
    pub(crate) latch: &'a dyn Fn() -> KillSwitch,
}

impl<'a> LiveWrite<'a> {
    /// A write by `by` on `selector`, asking `latch` for the kill switch.
    #[must_use]
    pub const fn new(
        selector: &'a str,
        by: &'a RequestIdentity,
        latch: &'a dyn Fn() -> KillSwitch,
    ) -> Self {
        Self {
            selector,
            by,
            reduces: false,
            latch,
        }
    }

    /// The same write, saying whether it [`reduces`](Self::reduces).
    #[must_use]
    pub const fn reducing(&self, reduces: bool) -> Self {
        Self {
            selector: self.selector,
            by: self.by,
            reduces,
            latch: self.latch,
        }
    }

    /// The kill switch as it is now. It reads as on while the emergency
    /// journal can't be read. Ask it last, after anything that waits.
    #[must_use]
    pub fn kill_switch(&self) -> KillSwitch {
        (self.latch)()
    }
}

/// Sends Live orders. Each answer is the route's: what the broker took, or
/// why it was not sent, or that nobody knows.
pub trait LiveOrders: Send + Sync {
    /// Places `order`; `last` is the price it was checked at.
    fn place(&self, write: &LiveWrite<'_>, order: &OrderBody, last: Option<Decimal>) -> Response;
    /// Makes the resting order `current` into `to`. `last` is the price it
    /// was checked at, when the checks needed one.
    fn modify(
        &self,
        write: &LiveWrite<'_>,
        current: &OpenOrder,
        to: &OrderBody,
        last: Option<Decimal>,
    ) -> Response;
    /// Cancels the resting order `order_id`.
    fn cancel(&self, write: &LiveWrite<'_>, order_id: &str) -> Response;
    /// Cancels every resting order.
    fn cancel_all(&self, write: &LiveWrite<'_>) -> Response;
    /// Cancels every resting order and closes every position.
    fn exit_all(&self, write: &LiveWrite<'_>) -> Response;
    /// The account's orders with no clear answer, each with the orders at the
    /// broker now that may be it. Sends nothing.
    fn unclear(&self, write: &LiveWrite<'_>) -> Response;
    /// Ends one of them on what a person says became of it. Sends nothing.
    fn settle(&self, write: &LiveWrite<'_>, said: &Settle) -> Response;
    /// Places `entry` and keeps `exit`, its stop or target, to be sent as the
    /// entry fills. `last` is the price the entry was checked at.
    fn bracket(
        &self,
        _write: &LiveWrite<'_>,
        _entry: &OrderBody,
        _last: Option<Decimal>,
        _exit: &OrderBody,
    ) -> Response {
        live_path_locked()
    }
    /// Whether the broker of `selector` takes an entry with its stop and
    /// target in one order, and holds them from then on.
    fn takes_whole(&self, _selector: &str) -> bool {
        false
    }
    /// Places `entry` with the stop and target the broker is to hold for it.
    /// Only asked where it [`takes_whole`](Self::takes_whole).
    fn whole_bracket(
        &self,
        _write: &LiveWrite<'_>,
        _entry: &OrderBody,
        _last: Option<Decimal>,
        _with: &WithEntry,
    ) -> Response {
        live_path_locked()
    }
    /// The account's brackets not done yet, and what each still waits for.
    /// Sends nothing.
    fn brackets(&self, _write: &LiveWrite<'_>) -> Response {
        live_path_locked()
    }
    /// Leaves `exit` with the broker, for days if need be.
    fn keep(&self, _write: &LiveWrite<'_>, _exit: &KeptOrder) -> Response {
        live_path_locked()
    }
    /// What the broker keeps for the account, and which positions have a stop
    /// and of which kind. Sends nothing.
    fn kept(&self, _write: &LiveWrite<'_>) -> Response {
        live_path_locked()
    }
    /// Cancels the kept exit `id`.
    fn cancel_kept(&self, _write: &LiveWrite<'_>, _id: &str) -> Response {
        live_path_locked()
    }
    /// The broker's own daily loss exit: as it is, or asked for (`on`) or
    /// ended.
    fn loss_exit(&self, _write: &LiveWrite<'_>, _on: Option<bool>) -> Response {
        live_path_locked()
    }
}

/// What a person says became of an order that got no clear answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settle {
    /// Which one, as [`LiveOrders::unclear`] names it.
    pub id: String,
    /// The orders at the broker they were shown for it.
    pub seen: Vec<String>,
    /// Which of those it was; `None` when it was none of them.
    pub found: Option<String>,
}

impl<T: LiveOrders + ?Sized> LiveOrders for Arc<T> {
    fn place(&self, write: &LiveWrite<'_>, order: &OrderBody, last: Option<Decimal>) -> Response {
        (**self).place(write, order, last)
    }

    fn modify(
        &self,
        write: &LiveWrite<'_>,
        current: &OpenOrder,
        to: &OrderBody,
        last: Option<Decimal>,
    ) -> Response {
        (**self).modify(write, current, to, last)
    }

    fn cancel(&self, write: &LiveWrite<'_>, order_id: &str) -> Response {
        (**self).cancel(write, order_id)
    }

    fn cancel_all(&self, write: &LiveWrite<'_>) -> Response {
        (**self).cancel_all(write)
    }

    fn exit_all(&self, write: &LiveWrite<'_>) -> Response {
        (**self).exit_all(write)
    }

    fn unclear(&self, write: &LiveWrite<'_>) -> Response {
        (**self).unclear(write)
    }

    fn settle(&self, write: &LiveWrite<'_>, said: &Settle) -> Response {
        (**self).settle(write, said)
    }

    fn bracket(
        &self,
        write: &LiveWrite<'_>,
        entry: &OrderBody,
        last: Option<Decimal>,
        exit: &OrderBody,
    ) -> Response {
        (**self).bracket(write, entry, last, exit)
    }

    fn takes_whole(&self, selector: &str) -> bool {
        (**self).takes_whole(selector)
    }

    fn whole_bracket(
        &self,
        write: &LiveWrite<'_>,
        entry: &OrderBody,
        last: Option<Decimal>,
        with: &WithEntry,
    ) -> Response {
        (**self).whole_bracket(write, entry, last, with)
    }

    fn brackets(&self, write: &LiveWrite<'_>) -> Response {
        (**self).brackets(write)
    }

    fn keep(&self, write: &LiveWrite<'_>, exit: &KeptOrder) -> Response {
        (**self).keep(write, exit)
    }

    fn kept(&self, write: &LiveWrite<'_>) -> Response {
        (**self).kept(write)
    }

    fn cancel_kept(&self, write: &LiveWrite<'_>, id: &str) -> Response {
        (**self).cancel_kept(write, id)
    }

    fn loss_exit(&self, write: &LiveWrite<'_>, on: Option<bool>) -> Response {
        (**self).loss_exit(write, on)
    }
}

/// Live is locked: every write answers `live_path_locked` and sends nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct LiveLocked;

impl LiveOrders for LiveLocked {
    fn place(&self, _: &LiveWrite<'_>, _: &OrderBody, _: Option<Decimal>) -> Response {
        live_path_locked()
    }

    fn modify(
        &self,
        _: &LiveWrite<'_>,
        _: &OpenOrder,
        _: &OrderBody,
        _: Option<Decimal>,
    ) -> Response {
        live_path_locked()
    }

    fn cancel(&self, _: &LiveWrite<'_>, _: &str) -> Response {
        live_path_locked()
    }

    fn cancel_all(&self, _: &LiveWrite<'_>) -> Response {
        live_path_locked()
    }

    fn exit_all(&self, _: &LiveWrite<'_>) -> Response {
        live_path_locked()
    }

    fn unclear(&self, _: &LiveWrite<'_>) -> Response {
        live_path_locked()
    }

    fn settle(&self, _: &LiveWrite<'_>, _: &Settle) -> Response {
        live_path_locked()
    }
}

/// Whose turn it is to write to each account.
#[derive(Debug, Default)]
pub struct Turns {
    writing: Mutex<BTreeSet<String>>,
    ended: Condvar,
}

/// An account's turn, given back when dropped.
#[derive(Debug)]
#[must_use = "the turn ends when this is dropped"]
pub struct Turn<'a> {
    turns: &'a Turns,
    selector: String,
}

impl Turns {
    fn writing(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.writing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes `selector`'s turn, waiting up to `limit` for the write before
    /// it; `None` when that one is still not done.
    pub fn take(&self, selector: &str, limit: Duration) -> Option<Turn<'_>> {
        let (mut writing, late) = self
            .ended
            .wait_timeout_while(self.writing(), limit, |writing| writing.contains(selector))
            .unwrap_or_else(PoisonError::into_inner);
        if late.timed_out() && writing.contains(selector) {
            return None;
        }
        writing.insert(selector.to_owned());
        Some(Turn {
            turns: self,
            selector: selector.to_owned(),
        })
    }

    /// Whether any write is on its way.
    #[must_use]
    pub fn any(&self) -> bool {
        !self.writing().is_empty()
    }

    /// Waits up to `limit` until no write is on its way; whether none is.
    #[must_use]
    pub fn finished(&self, limit: Duration) -> bool {
        self.ended
            .wait_timeout_while(self.writing(), limit, |writing| !writing.is_empty())
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .is_empty()
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.turns.writing().remove(&self.selector);
        self.turns.ended.notify_all();
    }
}
