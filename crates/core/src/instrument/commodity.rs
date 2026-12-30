//! What each MCX and currency contract is made of: how much one lot holds,
//! what its price is for, and how it ends.
//!
//! MCX quotes a price for a set amount that is not the lot: gold's is for 10
//! grams and its lot is a kilogram, so a lot is worth 100 times the price.
//! FlintTrade counts an MCX quantity in those price units
//! ([`Commodity::price_units`]), so that price times quantity is money here
//! as it is for a share. What a broker's order calls the quantity is another
//! matter, and unproven, so no order in one goes to a broker.
//!
//! NSE's currency contracts are counted the same way: a rupee price for one
//! dollar, euro or pound and a lot of 1,000, and for the yen a price for 100
//! and a lot of 100,000.
//!
//! A contract that is not in the tables has no size here, and FlintTrade does
//! not list it.

use rust_decimal::Decimal;
use time::{Date, Time, Weekday, macros::time};

use super::SymbolStyle;
use super::symbol::{ContractExpiry, normalise_symbol, parse_contract};
use crate::codes::Exchange;

/// How a commodity contract ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// The goods change hands. An open position can be called to give or
    /// take them on any of the last `days` trading days, expiry included.
    Delivery {
        /// The trading days.
        days: u8,
    },
    /// In money, at the final price.
    Cash,
    /// In money, at the rate the Reserve Bank of India publishes that day. It
    /// trades until 12:30 on its last day.
    Midday,
}

/// When a contract that ends at [`Ending::Midday`] is closed on its last day:
/// a quarter of an hour before its trading ends.
pub const MIDDAY_CLOSE: Time = time!(12:15);

impl Ending {
    /// When positions are closed on the last day, on an exchange whose usual
    /// closing time is `usual`.
    #[must_use]
    pub const fn closes_at(self, usual: Time) -> Time {
        match self {
            Self::Midday => MIDDAY_CLOSE,
            Self::Delivery { .. } | Self::Cash => usual,
        }
    }
}

/// One MCX or currency contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Commodity {
    /// Where it trades.
    pub exchange: Exchange,
    /// Its code: `GOLDM`.
    pub code: &'static str,
    /// Its name: `Gold Mini`.
    pub name: &'static str,
    /// What one lot holds: `100 grams`.
    pub lot: &'static str,
    /// What its price is for: `10 grams`.
    pub per: &'static str,
    /// The price units in one lot: a lot is worth this many times the price.
    pub price_units: u32,
    /// The step its future's prices move in, in hundredths of a paisa.
    step: u32,
    /// About how much of a future's worth a broker blocks as margin, in
    /// percent. MCX changes the real figure daily, and more so in a rush:
    /// these are the overnight ones Zerodha published on 30 December 2026
    /// (crude oil 31.25, natural gas 24.5, gold 9.25, silver 17, base metals
    /// 7.4 to 9.4; currencies 2.4 to 3.5), rounded up.
    pub margin_pct: u8,
    /// How its future ends.
    pub ending: Ending,
}

impl Commodity {
    /// The step its future's prices move in, in rupees.
    #[must_use]
    pub fn price_step(&self) -> Decimal {
        Decimal::new(i64::from(self.step), 4).normalize()
    }

    /// What one lot is worth at `price`; `None` if it overflows.
    #[must_use]
    pub fn lot_value(&self, price: Decimal) -> Option<Decimal> {
        price.checked_mul(Decimal::from(self.price_units))
    }

    /// About what each price unit of its future blocks as margin at `price`,
    /// by [`Commodity::margin_pct`]; `None` if it overflows.
    #[must_use]
    pub fn unit_margin(&self, price: Decimal) -> Option<Decimal> {
        price
            .abs()
            .checked_mul(Decimal::new(i64::from(self.margin_pct), 2))
    }
}

/// Bullion's delivery days. MCX's own pages could not be read, and brokers'
/// give 3 or 5: the longer one, so nobody is told too late.
const BULLION: Ending = Ending::Delivery { days: 5 };
/// Base metals' (MCX/TRD/646/2024, from the January 2025 expiry).
const METAL: Ending = Ending::Delivery { days: 3 };

macro_rules! commodities {
    ($exchange:expr; $($code:literal, $name:literal, $lot:literal, $per:literal, $units:literal, $step:literal, $margin:literal, $ending:expr;)*) => {
        &[$(Commodity {
            exchange: $exchange,
            code: $code,
            name: $name,
            lot: $lot,
            per: $per,
            price_units: $units,
            step: $step,
            margin_pct: $margin,
            ending: $ending,
        }),*]
    };
}

/// MCX's contracts FlintTrade knows the size of, most traded kinds first,
/// each before its smaller ones.
pub const COMMODITIES: &[Commodity] = commodities! {
    Exchange::Mcx;
    "CRUDEOIL", "Crude Oil", "100 barrels", "barrel", 100, 10_000, 35, Ending::Cash;
    "CRUDEOILM", "Crude Oil Mini", "10 barrels", "barrel", 10, 10_000, 35, Ending::Cash;
    "NATURALGAS", "Natural Gas", "1,250 mmBtu", "mmBtu", 1250, 1_000, 30, Ending::Cash;
    "NATGASMINI", "Natural Gas Mini", "250 mmBtu", "mmBtu", 250, 1_000, 30, Ending::Cash;
    "GOLD", "Gold", "1 kg", "10 grams", 100, 10_000, 12, BULLION;
    "GOLDM", "Gold Mini", "100 grams", "10 grams", 10, 10_000, 12, BULLION;
    "GOLDTEN", "Gold Ten", "10 grams", "10 grams", 1, 10_000, 12, BULLION;
    "GOLDGUINEA", "Gold Guinea", "8 grams", "8 grams", 1, 10_000, 12, BULLION;
    "GOLDPETAL", "Gold Petal", "1 gram", "gram", 1, 10_000, 12, BULLION;
    "SILVER", "Silver", "30 kg", "kg", 30, 10_000, 20, BULLION;
    "SILVERM", "Silver Mini", "5 kg", "kg", 5, 10_000, 20, BULLION;
    "SILVERMIC", "Silver Micro", "1 kg", "kg", 1, 10_000, 20, BULLION;
    "SILVER100", "Silver 100", "100 grams", "10 grams", 10, 10_000, 20, BULLION;
    "COPPER", "Copper", "2,500 kg", "kg", 2500, 500, 12, METAL;
    "ZINC", "Zinc", "5,000 kg", "kg", 5000, 500, 12, METAL;
    "ZINCMINI", "Zinc Mini", "1,000 kg", "kg", 1000, 500, 12, METAL;
    "LEAD", "Lead", "5,000 kg", "kg", 5000, 500, 12, METAL;
    "LEADMINI", "Lead Mini", "1,000 kg", "kg", 1000, 500, 12, METAL;
    "ALUMINIUM", "Aluminium", "5,000 kg", "kg", 5000, 500, 12, METAL;
    "ALUMINI", "Aluminium Mini", "1,000 kg", "kg", 1000, 500, 12, METAL;
};

/// NSE's currency contracts on the rupee, most traded first.
pub const CURRENCIES: &[Commodity] = commodities! {
    Exchange::Cds;
    "USDINR", "US Dollar", "1,000 dollars", "dollar", 1000, 25, 3, Ending::Midday;
    "EURINR", "Euro", "1,000 euros", "euro", 1000, 25, 3, Ending::Midday;
    "GBPINR", "British Pound", "1,000 pounds", "pound", 1000, 25, 3, Ending::Midday;
    "JPYINR", "Japanese Yen", "100,000 yen", "100 yen", 1000, 25, 4, Ending::Midday;
};

/// Whether `exchange` is one whose contracts are in the tables: `MCX`, `CDS`.
#[must_use]
pub fn in_tables(exchange: &str) -> bool {
    [Exchange::Mcx, Exchange::Cds]
        .iter()
        .any(|one| one.code() == exchange)
}

/// The contract coded `code`, written in any case.
#[must_use]
pub fn commodity(code: &str) -> Option<&'static Commodity> {
    let code = normalise_symbol(code);
    COMMODITIES
        .iter()
        .chain(CURRENCIES)
        .find(|one| one.code == code)
}

/// The last day to be in a contract that expires on `expiry`: the trading
/// day before its delivery days for one that ends in goods, else its expiry.
/// `trades` says whether the exchange trades on a day, `None` when it is not
/// known; a weekday then counts as one that does.
#[must_use]
pub fn last_day(ending: Ending, expiry: Date, trades: impl Fn(Date) -> Option<bool>) -> Date {
    let Ending::Delivery { days } = ending else {
        return expiry;
    };
    let mut day = expiry;
    // The expiry is one of the days; a month's holidays bound the walk.
    let (mut left, mut looked) = (days, 0_u8);
    while left > 0 && looked < 40 {
        let Some(before) = day.previous_day() else {
            return day;
        };
        day = before;
        looked += 1;
        let weekday = !matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday);
        if trades(day).unwrap_or(weekday) {
            left -= 1;
        }
    }
    day
}

/// A contract of the table by its symbol: `GOLDM05FEB27FUT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dated {
    /// What it is a contract on.
    pub commodity: &'static Commodity,
    /// Its expiry.
    pub expiry: Date,
    /// How it ends. An option on goods leaves nobody with them on its own
    /// expiry, so it counts as one that ends in money.
    pub ending: Ending,
}

impl Dated {
    /// The contract `symbol` names on `exchange`; `None` when it is not in
    /// that exchange's table, or its symbol gives no day.
    #[must_use]
    pub fn read(exchange: &str, symbol: &str) -> Option<Self> {
        let contract = parse_contract(SymbolStyle::Canonical, symbol)?;
        let commodity =
            commodity(&contract.underlying).filter(|one| one.exchange.code() == exchange)?;
        let ContractExpiry::Date(expiry) = contract.expiry else {
            return None;
        };
        Some(Self {
            commodity,
            expiry,
            ending: match commodity.ending {
                Ending::Delivery { .. } if contract.strike.is_some() => Ending::Cash,
                ending => ending,
            },
        })
    }

    /// [`last_day`] of this contract.
    #[must_use]
    pub fn last_day(&self, trades: impl Fn(Date) -> Option<bool>) -> Date {
        last_day(self.ending, self.expiry, trades)
    }
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn a_lot_is_worth_its_price_units_times_the_price() {
        let value = |code: &str, price: i64| {
            commodity(code).and_then(|one| one.lot_value(Decimal::from(price)))
        };
        assert_eq!(value("GOLD", 72_000), Some(Decimal::from(7_200_000)));
        assert_eq!(value("goldm", 72_000), Some(Decimal::from(720_000)));
        assert_eq!(value("CRUDEOIL", 6_000), Some(Decimal::from(600_000)));
        assert_eq!(value("SILVER", 90_000), Some(Decimal::from(2_700_000)));
        assert_eq!(value("RELIANCE", 1), None);
        let crude = commodity("CRUDEOIL").expect("crude oil");
        let margin = crude.unit_margin(Decimal::from(6_000));
        assert_eq!(margin, Some(Decimal::from(2_100)));
    }

    #[test]
    fn codes_are_listed_once_with_a_step() {
        let all: Vec<_> = COMMODITIES.iter().chain(CURRENCIES).collect();
        for (at, one) in all.iter().enumerate() {
            assert!(one.price_units > 0 && one.price_step() > Decimal::ZERO);
            assert!(
                !all[..at].iter().any(|before| before.code == one.code),
                "{}",
                one.code
            );
        }
        assert_eq!(
            commodity("ZINC").map(Commodity::price_step),
            Some(Decimal::new(5, 2))
        );
    }

    #[test]
    fn a_contract_is_read_from_its_symbol() {
        let future = Dated::read("MCX", "GOLDM05FEB27FUT").expect("a contract");
        assert_eq!(future.commodity.code, "GOLDM");
        assert_eq!(future.expiry, date!(2027 - 02 - 05));
        assert_eq!(future.ending, BULLION);
        // The option ends before its future's delivery days.
        let option = Dated::read("MCX", "GOLDM28JAN27140000CE").expect("a contract");
        assert_eq!(option.last_day(|_| None), date!(2027 - 01 - 28));
        for other in ["NIFTY29DEC26FUT", "COTTON29JAN27FUT", "GOLDM", ""] {
            assert_eq!(Dated::read("MCX", other), None, "{other}");
        }
        assert_eq!(Dated::read("CDS", "GOLDM05FEB27FUT"), None);
    }

    #[test]
    fn a_currency_lot_is_a_thousand_prices_and_ends_at_midday() {
        let dollar = commodity("usdinr").expect("the dollar");
        assert_eq!(dollar.price_step(), Decimal::new(25, 4));
        let value = dollar.lot_value(Decimal::new(938_625, 4));
        assert_eq!(value, Some(Decimal::new(938_625, 1)));
        for symbol in ["USDINR27JAN27FUT", "USDINR27JAN2793.25CE"] {
            let contract = Dated::read("CDS", symbol).expect(symbol);
            assert_eq!(contract.commodity, dollar);
            assert_eq!(contract.expiry, date!(2027 - 01 - 27));
            assert_eq!(contract.last_day(|_| None), contract.expiry);
            assert_eq!(contract.ending.closes_at(time!(15:20)), MIDDAY_CLOSE);
        }
        assert_eq!(Dated::read("MCX", "USDINR27JAN27FUT"), None);
        assert_eq!(BULLION.closes_at(time!(23:20)), time!(23:20));
    }

    #[test]
    fn a_position_is_out_before_its_delivery_days() {
        let known = |day: Date| {
            Some(!matches!(
                day.weekday(),
                Weekday::Saturday | Weekday::Sunday
            ))
        };
        // Thursday 31 December: the 29th, 30th and 31st are its delivery days.
        let expiry = date!(2026 - 12 - 31);
        assert_eq!(last_day(METAL, expiry, known), date!(2026 - 12 - 28));
        assert_eq!(last_day(METAL, expiry, |_| None), date!(2026 - 12 - 28));
        assert_eq!(last_day(Ending::Cash, expiry, known), expiry);
        // Five of them run over a weekend and Christmas.
        let shut = |day: Date| Some(known(day) == Some(true) && day != date!(2026 - 12 - 25));
        assert_eq!(last_day(BULLION, expiry, shut), date!(2026 - 12 - 23));
    }
}
