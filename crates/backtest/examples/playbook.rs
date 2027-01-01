//! Tests an example playbook on your own candles:
//!
//! ```text
//! cargo run --release -p flinttrade-backtest --example playbook -- PLAYBOOK FOLDER SYMBOL...
//! ```
//!
//! PLAYBOOK is `opening_range` or `daily_trend`. FOLDER holds `SYMBOL.json`
//! for each share, or exchange-traded fund of Indian shares, on NSE: a list of
//! five-minute candles as `[time, open, high, low, close, volume, ...]`, the
//! oldest first. The record of tries is kept there too, in
//! `backtest_tries.db`. The year 2026 is sealed, and opened once, only if
//! every check on the years before it passes.

#![expect(clippy::print_stdout, reason = "a command prints its answer")]

use std::error::Error;
use std::path::Path;
use std::time::SystemTime;

use flinttrade_backtest::playbooks::{daily_trend, opening_range};
use flinttrade_backtest::proof::{
    Case, FoldPlan, Marks, Seal, Version, examine, sealed_check, walk_forward,
};
use flinttrade_backtest::replay::{Brokerage, Candle, Margin, Setup, Slippage};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Product};
use flinttrade_core::data::bar::Bar;
use flinttrade_core::instrument::{
    Instrument, InstrumentId, InstrumentKind, LotSchedule, LotTerms, SettlementKind,
};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::charges::FundKind;
use flinttrade_store::tries::TriesDb;
use serde_json::Value;
use time::format_description::well_known::Rfc3339;
use time::macros::{date, time};
use time::{Duration, OffsetDateTime};

type Failure = Box<dyn Error>;

fn main() -> Result<(), Failure> {
    let mut words = std::env::args().skip(1);
    // A slow playbook trades too rarely to judge in rounds of three months.
    let (playbook, product, test_days) = match words.next().as_deref() {
        Some("opening_range") => (opening_range(), Product::Mis, 60),
        Some("daily_trend") => (daily_trend(), Product::Cnc, 120),
        _ => return Err("the playbook is opening_range or daily_trend".into()),
    };
    let folder = words.next().ok_or("give the folder and the symbols")?;
    let folder = Path::new(&folder);
    let cases = words
        .map(|symbol| {
            let candles = read(&folder.join(format!("{symbol}.json")))?;
            println!("{symbol}: {} candles", candles.len());
            Ok(Case {
                setup: setup(&symbol, product)?,
                candles,
            })
        })
        .collect::<Result<Vec<_>, Failure>>()?;
    let (cases, seal) = Seal::close(cases, date!(2026 - 01 - 01));

    let versions: Vec<_> = playbook
        .versions
        .into_iter()
        .map(|(name, file)| Version::of_file(name, file))
        .collect();
    let simple = Version::of_file("simple", playbook.simple);
    let plan = FoldPlan {
        train_days: 250,
        gap_days: 5,
        test_days,
        anchored: false,
    };
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    let mut tries = TriesDb::open(&folder.join("backtest_tries.db"))?;
    let mut record = tries.at(i64::try_from(now.as_millis())?);

    let walk = walk_forward(playbook.name, &cases, &versions, &plan, &mut record)?;
    for pick in &walk.picks {
        let (from, to) = (pick.fold.test.from, pick.fold.test.to);
        println!("{from} to {to}: {}", versions[pick.version].name());
    }
    let report = examine(&walk, &cases, &versions, &simple, &Marks::default())?;
    println!("{report:#?}");
    if !report.passed() {
        println!("It did not pass, so the sealed year stays closed.");
        return Ok(());
    }
    let Some(last) = walk.picks.last() else {
        return Ok(());
    };
    let version = &versions[last.version];
    let sealed = sealed_check(playbook.name, &seal, version, &simple, &mut record)?;
    println!("{sealed:#?}");
    Ok(())
}

/// ₹1,00,000 for each symbol and no borrowing, at Dhan's published price with
/// 0.02% of slippage on every trade.
fn setup(symbol: &str, product: Product) -> Result<Setup, Failure> {
    Ok(Setup {
        instrument: Instrument {
            id: InstrumentId::new(Exchange::Nse, symbol)?,
            symbol: symbol.into(),
            underlying: symbol.into(),
            kind: InstrumentKind::Equity,
            expiry: None,
            strike: None,
            tick_size: Decimal::new(1, 2),
            settlement: Some(SettlementKind::Delivery),
            lots: LotSchedule::fixed(date!(2020 - 01 - 01), LotTerms::per_unit(1)),
            broker_quantities: Vec::new(),
        },
        product,
        // NSE's exchange-traded funds of Indian shares by the name most have.
        fund: symbol.ends_with("BEES").then_some(FundKind::Equity),
        capital: Decimal::from(100_000),
        margin: Margin::Full,
        brokerage: Brokerage::Published {
            broker: "dhan".into(),
            plan: None,
        },
        slippage: Slippage {
            fraction: Decimal::new(2, 4),
            ticks: 0,
        },
        square_off: Some(time!(15:20)),
        settlement_price: None,
        cost_multiple: 1,
        late_candles: 0,
        trade_from: None,
        rules_on: None,
        perpetual: None,
        facts: Default::default(),
    })
}

fn read(path: &Path) -> Result<Vec<Candle>, Failure> {
    let rows: Vec<Vec<Value>> = serde_json::from_slice(&std::fs::read(path)?)?;
    rows.iter()
        .map(|row| {
            let number = |at: usize| -> Result<Decimal, Failure> {
                Ok(row.get(at).ok_or("a short row")?.to_string().parse()?)
            };
            let at = row.first().and_then(Value::as_str).ok_or("no time")?;
            let open_at = OffsetDateTime::parse(at, &Rfc3339)?;
            let end_at = IstDateTime::from_offset(open_at + Duration::minutes(5));
            let (open, close) = (number(1)?, number(4)?);
            Ok(Candle {
                open_at: IstDateTime::from_offset(open_at),
                end_at,
                known_at: end_at,
                bar: Bar {
                    open,
                    // An opening trade can lie outside the range given.
                    high: number(2)?.max(open).max(close),
                    low: number(3)?.min(open).min(close),
                    close,
                    volume: Some(number(5)?),
                    oi: None,
                },
            })
        })
        .collect()
}
