//! What changed at the broker while FlintTrade was not looking.
//!
//! A person may trade in the broker's own app, or the broker may close a
//! position itself, while FlintTrade is shut. What each account holds is kept
//! every [`KEPT_EVERY`] while a market is open, and the first time an account
//! is read after a start or a new sign-in it is compared with that:
//!
//! - Nothing is compared, and nothing kept, unless the positions, holdings
//!   and trades were all read whole and agree with each other.
//! - A contract past its last day and an intraday position of an earlier day
//!   ended by themselves, so their going is no change.
//! - Another person's sign-in under the same account name is a first look.
//!
//! It only tells. An order FlintTrade sent just before it was shut may fill
//! after the last look, so a change is not said to be made elsewhere.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use flinttrade_brokers::BrokerSession;
use flinttrade_core::codes::Product;
use flinttrade_core::instrument::SymbolStyle;
use flinttrade_core::instrument::symbol::{ContractExpiry, parse_contract};
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::live_attempts::{DB_NAME, LiveAttemptsDb, LiveAttemptsError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::Date;

use super::live::LiveReads;
use crate::link::AccountRef;

/// How often an account not compared yet is tried.
pub const EVERY: Duration = Duration::from_secs(15);
/// How often what an account holds is kept, while a market is open.
const KEPT_EVERY: time::Duration = time::Duration::seconds(60);

/// One contract or share held, in one product.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Row {
    /// The broker's key: a name may change once the contract list is loaded.
    pub(super) instrument: String,
    pub(super) symbol: String,
    pub(super) exchange: String,
    pub(super) product: String,
    /// Signed net units.
    pub(super) quantity: String,
}

/// What an account held at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Look {
    /// Whose account it was, by a name that does not give them away.
    by: String,
    at: IstDateTime,
    held: Vec<Row>,
}

/// One quantity that is not what it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Change {
    symbol: String,
    exchange: String,
    product: String,
    was: String,
    now: String,
}

/// What the first look of a session gave.
#[derive(Debug, Clone)]
enum Found {
    /// Nothing was kept of this account before.
    First,
    /// What was kept does not read.
    Unreadable,
    /// The changes since a moment.
    Since(IstDateTime, Vec<Change>),
}

/// An account compared in one session.
struct Compared {
    session: Arc<BrokerSession>,
    at: IstDateTime,
    found: Found,
    /// When what it holds was last kept.
    kept: Option<IstDateTime>,
}

/// The accounts compared since the start.
#[derive(Default)]
pub(super) struct Comparisons(Mutex<HashMap<AccountRef, Compared>>);

impl fmt::Debug for Comparisons {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Comparisons").finish_non_exhaustive()
    }
}

impl Comparisons {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<AccountRef, Compared>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The accounts signed in, each with what its first look gave.
    pub(super) fn told(&self, signed_in: &[(AccountRef, Arc<BrokerSession>)]) -> Value {
        let all = self.lock();
        let rows = signed_in.iter().map(|(account, session)| {
            let done = all
                .get(account)
                .filter(|done| Arc::ptr_eq(&done.session, session));
            let (state, since, changes) = match done.map(|done| &done.found) {
                None => ("waiting", None, &[][..]),
                Some(Found::First) => ("first_look", None, &[][..]),
                Some(Found::Unreadable) => ("unreadable", None, &[][..]),
                Some(Found::Since(since, changes)) => ("compared", Some(since), &changes[..]),
            };
            json!({
                "adapter_id": account.adapter,
                "account_id": account.account,
                "state": state,
                "since": since,
                "checked_at": done.map(|done| done.at),
                "changes": changes,
            })
        });
        json!({"accounts": rows.collect::<Vec<_>>()})
    }
}

/// Whether what `row` was, kept on `kept`, has ended by itself by `today`.
fn ended(row: &Row, kept: Date, today: Date) -> bool {
    if row.product == Product::Mis.code() && kept < today {
        return true;
    }
    match parse_contract(SymbolStyle::Canonical, &row.symbol).map(|contract| contract.expiry) {
        Some(ContractExpiry::Date(last)) => last < today,
        Some(ContractExpiry::Month { year, month }) => {
            (year, u8::from(month)) < (today.year(), u8::from(today.month()))
        }
        _ => false,
    }
}

fn changes(before: &Look, after: &Look) -> Vec<Change> {
    let by_key = |rows: &'_ [Row]| -> BTreeMap<(String, String), Row> {
        rows.iter()
            .map(|row| ((row.instrument.clone(), row.product.clone()), row.clone()))
            .collect()
    };
    let (kept, today) = (before.at.date(), after.at.date());
    let mut was = by_key(&before.held);
    was.retain(|_, row| !ended(row, kept, today));
    let now = by_key(&after.held);
    let keys: BTreeSet<_> = was.keys().chain(now.keys()).collect();
    keys.into_iter()
        .filter_map(|key| {
            let (was, now) = (was.get(key), now.get(key));
            let row = now.or(was)?;
            let units = |row: Option<&Row>| row.map_or_else(|| "0".into(), |r| r.quantity.clone());
            let (was, now) = (units(was), units(now));
            (was != now).then(|| Change {
                symbol: row.symbol.clone(),
                exchange: row.exchange.clone(),
                product: row.product.clone(),
                was,
                now,
            })
        })
        .collect()
}

/// Forgets what `account` held, once it is removed from FlintTrade.
pub(super) fn forget(workspace: &Path, account: &AccountRef) -> Result<(), LiveAttemptsError> {
    let path = workspace.join(DB_NAME);
    if !path.exists() {
        return Ok(());
    }
    let (db, selector) = (LiveAttemptsDb::open(&path)?, selector(account));
    db.keep_seen(&selector, None)?;
    // What a broker keeps stays there, and nobody can cancel it from here.
    db.keep_loss_exit(&selector, None)?;
    db.forget_kept_exits(&selector)
}

fn selector(account: &AccountRef) -> String {
    format!("{}:{}", account.adapter, account.account)
}

/// The check over the accounts signed in here.
pub struct Seen {
    reads: Arc<LiveReads>,
    db: PathBuf,
}

impl fmt::Debug for Seen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Seen").finish_non_exhaustive()
    }
}

impl Seen {
    /// The check over what `reads` reads, kept in `workspace`.
    #[must_use]
    pub fn new(reads: Arc<LiveReads>, workspace: &Path) -> Self {
        Self {
            reads,
            db: workspace.join(DB_NAME),
        }
    }

    /// Compares each account not compared yet, and keeps what the others hold
    /// when it is time to. It blocks. One that cannot be read, or whose record
    /// cannot be opened, waits for the next round.
    pub fn round(&self) {
        for (account, session) in self.reads.signed_in() {
            self.look(&account, &session);
        }
    }

    fn look(&self, account: &AccountRef, session: &Arc<BrokerSession>) -> Option<()> {
        let selector = selector(account);
        let all = self.reads.comparisons();
        let now = self.reads.now();
        let kept = {
            let all = all.lock();
            let done = all.get(account);
            done.filter(|done| Arc::ptr_eq(&done.session, session))
                .map(|done| done.kept)
        };
        let compared = kept.is_some();
        let fresh = kept.flatten().is_some_and(|kept| {
            let age = now.as_offset() - kept.as_offset();
            age >= time::Duration::ZERO && age < KEPT_EVERY
        });
        if compared && (fresh || !self.reads.any_open(&selector)) {
            return None;
        }
        let (read_in, held) = self.reads.whole(&selector)?;
        if !Arc::ptr_eq(&read_in, session) {
            return None;
        }
        let look = Look {
            by: super::hex_sha256("flinttrade.broker-user", &session.user_id),
            at: now,
            held,
        };
        let db = LiveAttemptsDb::open(&self.db).ok()?;
        if !compared {
            let found = match db.seen(&selector).ok()? {
                None => Found::First,
                Some(text) => match serde_json::from_str::<Look>(&text) {
                    Err(_) => Found::Unreadable,
                    Ok(before) if before.by != look.by => Found::First,
                    Ok(before) => Found::Since(before.at, changes(&before, &look)),
                },
            };
            let done = Compared {
                session: Arc::clone(session),
                at: now,
                found,
                kept: None,
            };
            all.lock().insert(account.clone(), done);
        }
        let text = serde_json::to_string(&look).ok()?;
        db.keep_seen(&selector, Some(&text)).ok()?;
        let mut all = all.lock();
        all.get_mut(account)?.kept = Some(now);
        Some(())
    }
}
