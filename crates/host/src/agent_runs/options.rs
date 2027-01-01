//! What the agent buys when it trades an index: one lot of a call when its AI
//! expects the index to rise, one lot of a put when it expects it to fall.
//!
//! It only ever buys, so the most a position can lose is what it cost. It
//! takes the strike nearest to the index, of the first expiry after today: an
//! option on its last day can lose all its worth within minutes.

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_core::instrument::expiry::format_day_month_year;
use flinttrade_core::instrument::symbol::format_option_symbol;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::listed::{OptionContract, OptionExpiry, Underlying};
use flinttrade_feed::model::InstrumentId;
use time::Date;

use super::work::PRODUCT;
use crate::listed::ListedBook;
use crate::strategy_runs::desk::Contract;

/// The indices it trades options on.
pub const INDICES: [&str; 2] = ["NIFTY", "SENSEX"];

/// The exchange of `index`'s options, by the code orders use.
pub fn venue(index: &str) -> &'static str {
    if index == "SENSEX" { "BFO" } else { "NFO" }
}

/// A call and a put of one strike.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub call: Contract,
    pub put: Contract,
    /// The units in one lot.
    pub lot: i64,
}

/// The options on one index, from the exchange's list for the day.
#[derive(Debug, Clone)]
pub struct Options {
    index: String,
    /// The index's own id for prices.
    pub spot: InstrumentId,
    expiry: Date,
    listed: OptionExpiry,
}

impl Options {
    /// Those on `index` that expire first after `today`; `None` while the
    /// day's list has not come.
    pub fn on(book: &ListedBook, index: &str, today: Date) -> Option<Self> {
        let file = if index == "SENSEX" {
            Exchange::Bse
        } else {
            Exchange::Nse
        };
        Self::of(
            book.contracts_list(file, today)?.underlying(index)?,
            index,
            today,
        )
    }

    fn of(underlying: &Underlying, index: &str, today: Date) -> Option<Self> {
        let (expiry, listed) = underlying.options.range(today.next_day()?..).next()?;
        Some(Self {
            index: index.to_owned(),
            spot: underlying.spot.clone(),
            expiry: *expiry,
            listed: listed.clone(),
        })
    }

    /// The call and the put whose strike is nearest to `price`, the lower of
    /// two as near.
    pub fn nearest(&self, price: Decimal) -> Option<Pair> {
        let side = |strike: Decimal, call: bool| {
            let mut all = self.listed.contracts.iter();
            all.find(|one| one.strike == strike && one.call == call)
        };
        let calls = self.listed.contracts.iter().filter(|one| one.call);
        let (call, put) = calls
            .filter_map(|call| Some((call, side(call.strike, false)?)))
            .min_by_key(|(call, _)| ((call.strike - price).abs(), call.strike))?;
        let lot = i64::from(self.listed.lot_size);
        (lot > 0).then(|| Pair {
            call: self.contract(call),
            put: self.contract(put),
            lot,
        })
    }

    /// The pair in the middle of the strikes.
    pub fn middle(&self) -> Option<Pair> {
        let mut strikes: Vec<_> = self.listed.contracts.iter().map(|one| one.strike).collect();
        strikes.sort_unstable();
        self.nearest(*strikes.get(strikes.len() / 2)?)
    }

    fn contract(&self, option: &OptionContract) -> Contract {
        let kind = if option.call {
            OptionKind::Call
        } else {
            OptionKind::Put
        };
        let expiry = format_day_month_year(self.expiry);
        Contract {
            exchange: venue(&self.index).to_owned(),
            symbol: format_option_symbol(&self.index, &expiry, option.strike, kind),
            instrument: option.instrument.to_string(),
            product: PRODUCT,
        }
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_feed::listed::Listed;
    use serde_json::{Value, json};
    use time::macros::{date, datetime};

    use super::*;

    fn option(expiry: time::OffsetDateTime, strike: i64, kind: &str) -> Value {
        json!({
            "segment": "NSE_FO", "instrument_type": kind, "underlying_symbol": "NIFTY",
            "asset_symbol": "NIFTY", "underlying_key": "NSE_INDEX|Nifty 50",
            "asset_key": "NSE_INDEX|Nifty 50", "expiry": expiry.unix_timestamp() * 1000,
            "strike_price": strike, "lot_size": 65, "tick_size": 5,
            "instrument_key": format!("NSE_FO|{}{strike}{}", expiry.day(), u8::from(kind == "CE")),
            "trading_symbol": "", "name": "NIFTY",
        })
    }

    fn book() -> ListedBook {
        let first = datetime!(2026-12-22 23:59:59 +5:30);
        let second = datetime!(2026-12-29 23:59:59 +5:30);
        let mut rows = vec![json!({
            "segment": "NSE_EQ", "isin": "INE154A01025", "name": "ITC LTD",
            "trading_symbol": "ITC", "instrument_key": "NSE_EQ|INE154A01025",
        })];
        for expiry in [first, second] {
            for strike in [25_900, 25_950, 26_000] {
                rows.push(option(expiry, strike, "CE"));
                rows.push(option(expiry, strike, "PE"));
            }
        }
        // A call alone is no choice between two sides.
        rows.push(option(second, 26_050, "CE"));
        let listed = Listed::from_upstox(Value::from(rows).to_string().as_bytes()).expect("file");
        let book = ListedBook::default();
        book.load(Exchange::Nse, date!(2026 - 12 - 18), listed);
        book
    }

    #[test]
    fn it_takes_the_strike_nearest_to_the_index() {
        let options = Options::on(&book(), "NIFTY", date!(2026 - 12 - 18)).expect("options");
        assert_eq!(options.spot.to_string(), "NSE_INDEX:Nifty 50");
        let symbols = |price: i64| {
            let pair = options.nearest(Decimal::from(price)).expect("pair");
            assert_eq!((pair.lot, pair.put.exchange.as_str()), (65, "NFO"));
            (pair.call.symbol, pair.put.symbol)
        };
        let pair = |call: &str, put: &str| (call.to_owned(), put.to_owned());
        assert_eq!(
            symbols(25_960),
            pair("NIFTY22DEC2625950CE", "NIFTY22DEC2625950PE")
        );
        assert_eq!(symbols(25_975).0, "NIFTY22DEC2625950CE", "the lower of two");
        assert_eq!(symbols(30_000).0, "NIFTY22DEC2626000CE");
    }

    #[test]
    fn it_never_takes_an_option_on_its_last_day() {
        let options = Options::on(&book(), "NIFTY", date!(2026 - 12 - 22)).expect("options");
        let pair = options.nearest(Decimal::from(26_050)).expect("pair");
        assert_eq!(
            pair.call.symbol, "NIFTY29DEC2626000CE",
            "one with both sides"
        );
    }

    #[test]
    fn without_the_days_list_there_is_nothing_to_buy() {
        let book = book();
        assert!(Options::on(&book, "SENSEX", date!(2026 - 12 - 18)).is_none());
        assert!(Options::on(&book, "NIFTY", date!(2026 - 12 - 29)).is_none());
    }
}
