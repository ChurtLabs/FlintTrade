//! Keeps what was traded at the brokers for the journal
//! ([`flinttrade_store::broker_trades`]).
//!
//! A broker lists only the day's fills, so while the app runs each signed-in
//! account is read again and again: every [`BY_DAY`] until the exchanges for
//! shares and their contracts have closed, then every [`BY_EVENING`], for
//! commodities and for a first look at a day's trades late. A day the app
//! did not run is not in the journal. It only reads.
//!
//! Delta Exchange is left out: its money is not rupees, and the journal adds
//! amounts up.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::brokers::Broker;
use flinttrade_store::broker_trades::{AccountDay, BrokerTradesDb, DB_NAME};
use time::Time;
use time::macros::time;

use super::live::LiveReads;

/// How often the accounts are looked at for one that is due.
pub const EVERY: Duration = Duration::from_secs(30);
/// How long after one read an account is read again, by day.
const BY_DAY: Duration = Duration::from_secs(5 * 60);
/// And in the evening.
const BY_EVENING: Duration = Duration::from_secs(30 * 60);
/// Before this a broker may still list the last day's trades.
const BEGINS: Time = time!(9:00);
/// From here nothing more fills in shares and their contracts.
const ENDED: Time = time!(16:00);

/// Whether FlintTrade named every contract of `day` that its files list. As
/// the app starts they may not be here yet, so such a day is read again at
/// the next round. Commodities and currencies are in no file.
fn named(day: &AccountDay) -> bool {
    let listed = ["NSE", "NFO", "BSE", "BFO"];
    let mut unnamed = day.unnamed.iter();
    !unnamed.any(|[exchange, ..]| listed.contains(&exchange.as_str()))
}

/// The keeper, between its rounds.
#[derive(Debug)]
pub struct TradeKeeper {
    reads: Arc<LiveReads>,
    path: PathBuf,
    /// When each account is due again, on a clock that only moves forward.
    due: HashMap<String, Duration>,
}

impl TradeKeeper {
    /// Keeps the trades of the accounts `reads` reads in `workspace`.
    #[must_use]
    pub fn new(reads: Arc<LiveReads>, workspace: &std::path::Path) -> Self {
        Self {
            reads,
            path: workspace.join(DB_NAME),
            due: HashMap::new(),
        }
    }

    /// Reads every account that is due at `now` and keeps its day; how many
    /// were kept. One that could not be read is tried again next round.
    pub fn round(&mut self, now: Duration) -> usize {
        let clock = self.reads.now().time();
        if clock < BEGINS {
            return 0;
        }
        let ended = clock >= ENDED;
        let accounts = self.reads.accounts().unwrap_or_default();
        let delta = format!("{}:", Broker::Delta.code());
        let mut kept = 0;
        for (selector, here) in accounts {
            let due = self.due.get(&selector).is_none_or(|due| now >= *due);
            if !here || !due || selector.starts_with(&delta) {
                continue;
            }
            let Some(day) = self.reads.trades(&selector, ended) else {
                continue;
            };
            let written =
                BrokerTradesDb::open(&self.path).and_then(|mut db| db.keep(&selector, &day));
            if let Err(error) = written {
                eprintln!("flinttrade-host: the day's trades can't be kept: {error}");
                continue;
            }
            let wait = if ended { BY_EVENING } else { BY_DAY };
            if named(&day) {
                self.due.insert(selector, now.saturating_add(wait));
            }
            kept += 1;
        }
        kept
    }
}
