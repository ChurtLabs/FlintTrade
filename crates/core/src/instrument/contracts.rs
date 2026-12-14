//! Lookups over instrument tables the caller loads.
//!
//! [`InstrumentTable`] finds instruments by id, by symbol and by underlying.
//! [`reconcile_contracts`] and the lot lookups after it are today's Python
//! lot-size rules for instrument-master rows: the exchange revises a lot size
//! for new expiries only, so two sizes can be live for one underlying, and
//! a size is looked up per contract.

use std::collections::BTreeMap;

use time::Date;

use super::{Instrument, InstrumentError, InstrumentId, InstrumentKind};
use crate::codes::Exchange;

/// One instrument-master row, already read from the broker's columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractRow {
    /// The broker's instrument token or security id.
    pub security_id: String,
    /// The underlying name.
    pub underlying: String,
    /// The contract's expiry, if the row has one.
    pub expiry: Option<Date>,
    /// Units in one lot.
    pub lot_size: u64,
    /// The master's instrument class: `FUT`, `OPT` or the master's own word.
    pub class: String,
}

/// One listed contract after the masters' rows are reconciled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractLot {
    /// Every token or security id the masters give it, in row order.
    pub security_ids: Vec<String>,
    /// The underlying name, upper-case without spaces.
    pub underlying: String,
    /// The expiry, if dated.
    pub expiry: Option<Date>,
    /// Units in one lot.
    pub lot_size: u64,
    /// The instrument class.
    pub class: String,
}

/// A contract: underlying, expiry year and month, class.
type ContractKey = (String, Option<(i32, u8)>, String);

fn underlying_key(name: &str) -> String {
    name.trim().to_uppercase().replace(' ', "")
}

/// Groups rows into one record per contract: underlying, expiry month and
/// class.
///
/// Rows of different expiries of one underlying are different contracts and
/// may differ in size.
///
/// # Errors
///
/// [`InstrumentError::LotConflict`] when one contract, or one security id,
/// carries two lot sizes.
pub fn reconcile_contracts(rows: &[ContractRow]) -> Result<Vec<ContractLot>, InstrumentError> {
    // Group order is the order each contract first appears.
    let mut order: Vec<ContractKey> = Vec::new();
    let mut groups: BTreeMap<ContractKey, Vec<&ContractRow>> = BTreeMap::new();
    for row in rows {
        let key = (
            underlying_key(&row.underlying),
            row.expiry.map(|day| (day.year(), u8::from(day.month()))),
            row.class.clone(),
        );
        let group = groups.entry(key.clone()).or_default();
        if group.is_empty() {
            order.push(key);
        }
        group.push(row);
    }

    let mut contracts = Vec::with_capacity(order.len());
    let mut seen: BTreeMap<&str, u64> = BTreeMap::new();
    for key in &order {
        let items = &groups[key];
        let first = items[0];
        let conflict = || InstrumentError::LotConflict {
            underlying: key.0.clone(),
            expiry: first.expiry,
        };
        if items.iter().any(|row| row.lot_size != first.lot_size) {
            return Err(conflict());
        }
        let mut ids: Vec<String> = Vec::new();
        for row in items {
            if let Some(previous) = seen.insert(&row.security_id, row.lot_size)
                && previous != row.lot_size
            {
                return Err(conflict());
            }
            if !ids.contains(&row.security_id) {
                ids.push(row.security_id.clone());
            }
        }
        contracts.push(ContractLot {
            security_ids: ids,
            underlying: key.0.clone(),
            expiry: first.expiry,
            lot_size: first.lot_size,
            class: first.class.clone(),
        });
    }
    Ok(contracts)
}

fn unexpired(contracts: &[ContractLot], as_of: Date) -> impl Iterator<Item = &ContractLot> {
    contracts
        .iter()
        .filter(move |contract| contract.expiry.is_none_or(|expiry| expiry >= as_of))
}

/// The lot size of the contract with this token or security id, if it has
/// not expired by `as_of`.
#[must_use]
pub fn contract_lot_size(contracts: &[ContractLot], security_id: &str, as_of: Date) -> Option<u64> {
    let token = security_id.trim();
    if token.is_empty() {
        return None;
    }
    unexpired(contracts, as_of)
        .find(|contract| contract.security_ids.iter().any(|id| id == token))
        .map(|contract| contract.lot_size)
}

/// The dated contracts of an underlying, futures only when it has any,
/// soonest first.
fn underlying_contracts<'a>(
    underlying: &str,
    contracts: impl Iterator<Item = &'a ContractLot>,
) -> Vec<&'a ContractLot> {
    let key = underlying_key(underlying);
    let mine: Vec<&ContractLot> = contracts
        .filter(|contract| contract.underlying == key && contract.expiry.is_some())
        .collect();
    let futures: Vec<&ContractLot> = mine
        .iter()
        .copied()
        .filter(|contract| contract.class == "FUT")
        .collect();
    let mut chosen = if futures.is_empty() { mine } else { futures };
    chosen.sort_by_key(|contract| contract.expiry);
    chosen
}

/// The dated contracts of an underlying that have not expired by `as_of`,
/// futures only when it has any, soonest first.
///
/// The front two are what a lot label names when a revision makes the next
/// month's size differ.
#[must_use]
pub fn live_contracts<'a>(
    contracts: &'a [ContractLot],
    underlying: &str,
    as_of: Date,
) -> Vec<&'a ContractLot> {
    underlying_contracts(underlying, unexpired(contracts, as_of))
}

/// The near-month lot size of an underlying as of `as_of`.
///
/// Only the front contract: a later expiry may carry another size. An
/// underlying with no dated contract falls back to its first undated one.
#[must_use]
pub fn near_month_lot_size(
    contracts: &[ContractLot],
    underlying: &str,
    as_of: Date,
) -> Option<u64> {
    if let Some(front) = live_contracts(contracts, underlying, as_of).first() {
        return Some(front.lot_size);
    }
    let key = underlying_key(underlying);
    unexpired(contracts, as_of)
        .find(|contract| contract.underlying == key && contract.expiry.is_none())
        .map(|contract| contract.lot_size)
}

/// The last listed lot of an underlying none of whose contracts is live:
/// the size and expiry of the latest expired contract, when every expired
/// contract of it carries that same size.
///
/// For display only; it does not make an expired contract tradable.
#[must_use]
pub fn last_listed_lot(
    contracts: &[ContractLot],
    underlying: &str,
    as_of: Date,
) -> Option<(u64, Date)> {
    let expired: Vec<&ContractLot> = underlying_contracts(underlying, contracts.iter())
        .into_iter()
        .filter(|contract| contract.expiry.is_some_and(|expiry| expiry < as_of))
        .collect();
    let last = expired.last()?;
    if expired
        .iter()
        .any(|contract| contract.lot_size != last.lot_size)
    {
        return None;
    }
    Some((last.lot_size, last.expiry?))
}

/// Instruments the caller has loaded, with lookups.
#[derive(Debug, Clone, Default)]
pub struct InstrumentTable {
    instruments: Vec<Instrument>,
    by_id: BTreeMap<InstrumentId, usize>,
    by_symbol: BTreeMap<(Exchange, String), usize>,
}

impl InstrumentTable {
    /// A table of `instruments`.
    ///
    /// # Errors
    ///
    /// The first instrument that fails [`Instrument::validate`], or
    /// [`InstrumentError::Invalid`] when two share an id or an exchange and
    /// symbol.
    pub fn new(instruments: Vec<Instrument>) -> Result<Self, InstrumentError> {
        let mut by_id = BTreeMap::new();
        let mut by_symbol = BTreeMap::new();
        for (position, instrument) in instruments.iter().enumerate() {
            instrument.validate()?;
            if by_id.insert(instrument.id.clone(), position).is_some() {
                return Err(InstrumentError::Invalid {
                    field: "id",
                    reason: "two instruments share an id",
                });
            }
            let key = (instrument.id.exchange(), instrument.symbol.clone());
            if by_symbol.insert(key, position).is_some() {
                return Err(InstrumentError::Invalid {
                    field: "symbol",
                    reason: "two instruments share an exchange and symbol",
                });
            }
        }
        Ok(Self {
            instruments,
            by_id,
            by_symbol,
        })
    }

    /// Every instrument, in the order given.
    #[must_use]
    pub fn instruments(&self) -> &[Instrument] {
        &self.instruments
    }

    /// The instrument with this id.
    #[must_use]
    pub fn get(&self, id: &InstrumentId) -> Option<&Instrument> {
        self.by_id.get(id).map(|&at| &self.instruments[at])
    }

    /// The instrument listed as `symbol` on `exchange` (exact, upper-case).
    #[must_use]
    pub fn by_symbol(&self, exchange: Exchange, symbol: &str) -> Option<&Instrument> {
        self.by_symbol
            .get(&(exchange, symbol.to_owned()))
            .map(|&at| &self.instruments[at])
    }

    /// The live contracts of `kind` on `underlying` as of `as_of`, soonest
    /// expiry first, then by strike.
    #[must_use]
    pub fn contracts(
        &self,
        underlying: &str,
        kind: InstrumentKind,
        as_of: Date,
    ) -> Vec<&Instrument> {
        let key = underlying_key(underlying);
        let mut found: Vec<&Instrument> = self
            .instruments
            .iter()
            .filter(|instrument| {
                instrument.kind == kind
                    && instrument.underlying == key
                    && instrument.expiry.is_some_and(|expiry| expiry >= as_of)
            })
            .collect();
        found.sort_by_key(|instrument| (instrument.expiry, instrument.strike));
        found
    }

    /// The live expiries of `underlying`'s contracts of `kind`, soonest first.
    #[must_use]
    pub fn expiries(&self, underlying: &str, kind: InstrumentKind, as_of: Date) -> Vec<Date> {
        let mut dates: Vec<Date> = self
            .contracts(underlying, kind, as_of)
            .into_iter()
            .filter_map(|instrument| instrument.expiry)
            .collect();
        dates.dedup();
        dates
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::{LotSchedule, LotTerms, SettlementKind};
    use rust_decimal::Decimal;
    use time::macros::date;

    fn row(id: &str, underlying: &str, expiry: Option<Date>, lot: u64, class: &str) -> ContractRow {
        ContractRow {
            security_id: id.into(),
            underlying: underlying.into(),
            expiry,
            lot_size: lot,
            class: class.into(),
        }
    }

    #[test]
    fn two_expiries_may_differ_one_contract_may_not() {
        let rows = [
            row("1", "NIFTY", Some(date!(2025 - 12 - 30)), 75, "FUT"),
            row("2", "NIFTY", Some(date!(2026 - 01 - 27)), 65, "FUT"),
            row("1", "nifty", Some(date!(2025 - 12 - 30)), 75, "FUT"),
        ];
        let contracts = reconcile_contracts(&rows).unwrap();
        assert_eq!(contracts.len(), 2);
        assert_eq!(contracts[0].security_ids, ["1"]);
        assert_eq!(
            contract_lot_size(&contracts, "2", date!(2025 - 12 - 01)),
            Some(65)
        );
        assert_eq!(
            near_month_lot_size(&contracts, "NIFTY", date!(2025 - 12 - 01)),
            Some(75)
        );
        assert_eq!(
            near_month_lot_size(&contracts, "NIFTY", date!(2025 - 12 - 31)),
            Some(65)
        );
        assert_eq!(
            last_listed_lot(&contracts, "NIFTY", date!(2026 - 02 - 01)),
            None,
            "the expired sizes disagree"
        );
        let live: Vec<(u64, Option<Date>)> =
            live_contracts(&contracts, "nifty", date!(2025 - 12 - 01))
                .iter()
                .map(|contract| (contract.lot_size, contract.expiry))
                .collect();
        assert_eq!(
            live,
            [
                (75, Some(date!(2025 - 12 - 30))),
                (65, Some(date!(2026 - 01 - 27)))
            ]
        );
        assert!(live_contracts(&contracts, "NIFTY", date!(2026 - 01 - 28)).is_empty());

        let clash = [
            row("1", "NIFTY", Some(date!(2025 - 12 - 30)), 75, "FUT"),
            row("9", "NIFTY", Some(date!(2025 - 12 - 02)), 65, "FUT"),
        ];
        assert_eq!(
            reconcile_contracts(&clash),
            Err(InstrumentError::LotConflict {
                underlying: "NIFTY".into(),
                expiry: Some(date!(2025 - 12 - 30))
            })
        );
    }

    #[test]
    fn table_lookups() {
        let make = |token: &str, symbol: &str, expiry: Date, strike: &str| Instrument {
            id: InstrumentId::new(Exchange::Nfo, token).unwrap(),
            symbol: symbol.into(),
            underlying: "NIFTY".into(),
            kind: InstrumentKind::Call,
            expiry: Some(expiry),
            strike: Some(strike.parse::<Decimal>().unwrap()),
            tick_size: "0.05".parse().unwrap(),
            settlement: Some(SettlementKind::Cash),
            lots: LotSchedule::fixed(date!(2025 - 01 - 01), LotTerms::per_unit(75)),
            broker_quantities: Vec::new(),
        };
        let table = InstrumentTable::new(vec![
            make("3", "NIFTY25D3026000CE", date!(2025 - 12 - 30), "26000"),
            make("1", "NIFTY25D2325000CE", date!(2025 - 12 - 23), "25000"),
            make("2", "NIFTY25D2326000CE", date!(2025 - 12 - 23), "26000"),
        ])
        .unwrap();
        let id = InstrumentId::new(Exchange::Nfo, "2").unwrap();
        assert_eq!(table.get(&id).unwrap().symbol, "NIFTY25D2326000CE");
        assert!(
            table
                .by_symbol(Exchange::Nfo, "NIFTY25D3026000CE")
                .is_some()
        );
        let live: Vec<_> = table
            .contracts("nifty", InstrumentKind::Call, date!(2025 - 12 - 01))
            .iter()
            .map(|instrument| instrument.id.token().to_owned())
            .collect();
        assert_eq!(live, ["1", "2", "3"]);
        assert_eq!(
            table.expiries("NIFTY", InstrumentKind::Call, date!(2025 - 12 - 24)),
            [date!(2025 - 12 - 30)]
        );
        let twice = InstrumentTable::new(vec![
            make("1", "A", date!(2025 - 12 - 23), "1"),
            make("1", "B", date!(2025 - 12 - 23), "1"),
        ]);
        assert!(twice.is_err());
    }
}
