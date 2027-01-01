//! What a strategy at work leaves in its record, and how it is read.

use std::path::Path;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::forward::{Event, What, score};
use flinttrade_store::strategy_record::{DB_NAME, Ran, RecordError, StrategyRecordDb};
use serde_json::{Value, json};

/// The trades shown of each version; the score counts them all.
const SHOWN_TRADES: usize = 200;

/// Writes one run's events.
pub struct Recorder {
    db: StrategyRecordDb,
    ran: Ran,
    /// Tells this run from every other.
    run: String,
}

impl Recorder {
    /// A record of `ran` in `workspace`, begun at `now`.
    pub fn new(workspace: &Path, ran: Ran, now: IstDateTime) -> Result<Self, RecordError> {
        Ok(Self {
            db: StrategyRecordDb::open(&workspace.join(DB_NAME))?,
            run: format!(
                "{} {}:{}",
                now.as_offset().unix_timestamp_nanos(),
                ran.exchange,
                ran.symbol
            ),
            ran,
        })
    }

    pub fn add(&self, at: IstDateTime, what: What) -> Result<(), RecordError> {
        let run = self.run.clone();
        self.db.add(&self.ran, &Event { run, at, what })
    }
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
            let newest: Vec<_> = trades.iter().rev().take(SHOWN_TRADES).collect();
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
