//! What a strategy at work leaves in its record, and how it is read.

use std::path::Path;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::forward::{Event, Trade, What, score};
use flinttrade_store::strategy_record::{DB_NAME, Ran, RecordError, StrategyRecordDb};
use serde_json::{Value, json};

use super::desk::Contract;

/// The trades shown of each version; the score counts them all.
const SHOWN_TRADES: usize = 200;

/// Writes one run's events.
pub struct Recorder {
    db: StrategyRecordDb,
    ran: Ran,
    /// When it began, which tells this run from every other.
    began: i128,
}

impl Recorder {
    /// A record of `ran` in `workspace`, begun at `now`.
    pub fn new(workspace: &Path, ran: Ran, now: IstDateTime) -> Result<Self, RecordError> {
        Ok(Self {
            db: StrategyRecordDb::open(&workspace.join(DB_NAME))?,
            began: now.as_offset().unix_timestamp_nanos(),
            ran,
        })
    }

    /// Writes `what`, done in `contract`: the one it was started on when
    /// `None`. Each contract is a run of its own, so that the units of two
    /// options are never paired.
    pub fn add(
        &self,
        at: IstDateTime,
        contract: Option<&Contract>,
        what: What,
    ) -> Result<(), RecordError> {
        let (exchange, symbol) = match contract {
            Some(contract) => (&contract.exchange, &contract.symbol),
            None => (&self.ran.exchange, &self.ran.symbol),
        };
        let run = format!("{} {exchange}:{symbol}", self.began);
        self.db.add(&self.ran, &Event { run, at, what })
    }
}

/// `trade`, with the contract it was in.
fn traded(trade: &Trade) -> Value {
    let mut told = json!(trade);
    told["symbol"] = json!(trade.run.rsplit(':').next());
    told
}

/// The record of `strategy`: each version with its settings and contract,
/// the one that last did something first.
pub fn shown(workspace: &Path, strategy: i64) -> Result<Value, RecordError> {
    let path = workspace.join(DB_NAME);
    let groups = if path.is_file() {
        StrategyRecordDb::open(&path)?.of(strategy)?
    } else {
        Vec::new()
    };
    let versions: Vec<Value> = groups
        .iter()
        .map(|(ran, events)| {
            let (trades, score) = score(events);
            let newest = trades.iter().rev().take(SHOWN_TRADES);
            let newest: Vec<_> = newest.map(traded).collect();
            json!({
                "version": ran.version,
                "name": ran.name,
                "settings": ran.settings,
                "exchange": ran.exchange,
                "symbol": ran.symbol,
                "product": ran.product,
                "from": events.first().map(|event| super::work::text(event.at)),
                "to": events.last().map(|event| super::work::text(event.at)),
                "score": score,
                "trades": newest,
            })
        })
        .collect();
    Ok(json!({ "strategy": strategy, "versions": versions }))
}
