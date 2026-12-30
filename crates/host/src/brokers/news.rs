//! Listens to the brokers that say when an order changed, so that a stop
//! follows its entry at once instead of at the next look.
//!
//! One connection is held for each account signed in to here, at the brokers
//! that offer one ([`flinttrade_brokers::news`]). A message is only a bell:
//! what was read of the account is forgotten, and the rounds over the
//! [`brackets`](super::brackets) and the [`kept`](super::kept) exits run
//! then, by the same rules and from the same books as on their clock. That
//! clock keeps running, so a connection that is lost, or a message that never
//! comes, costs only the head start.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use flinttrade_brokers::news::Bell;
use flinttrade_brokers::{BrokerAccount, BrokerSession, ReadError};
use flinttrade_engine::live_orders::LiveOrders;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep};

use super::kept::KeptExits;
use super::live::LiveReads;
use crate::link::AccountRef;

/// How often the accounts signed in to are compared with those listened to.
const FOLLOW: Duration = Duration::from_secs(15);
/// How long more messages are waited for after one: a broker often sends a
/// few for one fill, some before its books show it.
const GATHER: Duration = Duration::from_millis(300);
/// The shortest time between two early rounds, so that a busy account does
/// not use up what the broker lets FlintTrade ask.
const APART: Duration = Duration::from_secs(1);
/// The first wait before a lost connection is opened again. It doubles.
const FIRST_WAIT: Duration = Duration::from_secs(5);
/// The longest.
const LONGEST_WAIT: Duration = Duration::from_secs(300);
/// A connection that lasted this long was a good one.
const STEADY: Duration = Duration::from_secs(60);

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The accounts whose bell rang and that nobody has looked at since.
#[derive(Debug, Default)]
struct Rang {
    accounts: Mutex<HashSet<AccountRef>>,
    any: Notify,
}

/// One account's connection, open until this is dropped.
#[derive(Debug)]
struct Listener {
    session: Arc<BrokerSession>,
    task: JoinHandle<()>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Holds a connection to `broker` open for as long as it takes the session.
async fn listen(broker: Arc<dyn BrokerAccount>, session: Arc<BrokerSession>, bell: Bell) {
    let mut wait = FIRST_WAIT;
    loop {
        let opened = Instant::now();
        // The books say when a session has ended; this only stops asking.
        if let Err(ReadError::Unsupported | ReadError::SignInNeeded) =
            broker.listen(&session, bell.clone()).await
        {
            return;
        }
        if opened.elapsed() >= STEADY {
            wait = FIRST_WAIT;
        }
        sleep(wait).await;
        wait = wait.saturating_mul(2).min(LONGEST_WAIT);
    }
}

/// Listens for the accounts signed in to here.
#[derive(Debug)]
pub struct OrderListener {
    reads: Arc<LiveReads>,
    rang: Arc<Rang>,
    open: Mutex<HashMap<AccountRef, Listener>>,
}

impl OrderListener {
    /// Over `reads`' accounts. Nothing is opened before [`Self::follow`].
    #[must_use]
    pub fn new(reads: Arc<LiveReads>) -> Self {
        Self {
            reads,
            rang: Arc::default(),
            open: Mutex::default(),
        }
    }

    /// Opens a connection for each account that signed in, and closes those
    /// of accounts that are gone or have a newer session. It blocks, and must
    /// not run on the runtime's own threads.
    pub fn follow(&self) {
        let signed_in: HashMap<_, _> = self.reads.signed_in().into_iter().collect();
        let mut open = held(&self.open);
        open.retain(|account, listener| {
            let now = signed_in.get(account);
            now.is_some_and(|session| Arc::ptr_eq(session, &listener.session))
        });
        for (account, session) in signed_in {
            if open.contains_key(&account) {
                continue;
            }
            let Some(broker) = self.reads.broker(&account) else {
                continue;
            };
            let (rang, whose) = (Arc::clone(&self.rang), account.clone());
            let bell = Bell::new(move || {
                held(&rang.accounts).insert(whose.clone());
                rang.any.notify_one();
            });
            let task = listen(broker, Arc::clone(&session), bell);
            let task = self.reads.runtime().spawn(task);
            open.insert(account, Listener { session, task });
        }
    }

    /// Waits until a bell rings, and says whose rang.
    pub async fn heard(&self) -> Vec<AccountRef> {
        loop {
            self.rang.any.notified().await;
            sleep(GATHER).await;
            let accounts: Vec<_> = held(&self.rang.accounts).drain().collect();
            if !accounts.is_empty() {
                return accounts;
            }
        }
    }

    /// Has the next rounds read these accounts afresh. It blocks.
    pub fn afresh<T: LiveOrders>(&self, accounts: &[AccountRef], kept: &KeptExits<T>) {
        for account in accounts {
            self.reads.forget(account);
            kept.soon(&format!("{}:{}", account.adapter, account.account));
        }
    }
}

/// Listens for as long as the app runs, and calls `wake` when the rounds are
/// to run at once.
pub async fn run<T: LiveOrders + 'static>(
    listener: OrderListener,
    kept: Arc<KeptExits<T>>,
    wake: impl Fn() + Send,
) {
    let listener = Arc::new(listener);
    let following = async {
        let mut every = interval(FOLLOW);
        every.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            let listener = Arc::clone(&listener);
            // One that panicked must not end the listening.
            let _ = tokio::task::spawn_blocking(move || listener.follow()).await;
        }
    };
    let waking = async {
        loop {
            let accounts = listener.heard().await;
            let (listener, kept) = (Arc::clone(&listener), Arc::clone(&kept));
            let afresh = move || listener.afresh(&accounts, &kept);
            let _ = tokio::task::spawn_blocking(afresh).await;
            wake();
            sleep(APART).await;
        }
    };
    tokio::join!(following, waking);
}
