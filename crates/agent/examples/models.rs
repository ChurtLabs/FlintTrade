//! Tests the forecaster and the chooser on your own candles:
//!
//! ```text
//! cargo run --release -p flinttrade-agent --example models -- FOLDER SYMBOL...
//! ```
//!
//! FOLDER holds `SYMBOL.json` for each share, or exchange-traded fund of
//! Indian shares, on NSE: a list of five-minute candles as `[time, open,
//! high, low, close, volume, ...]`, the oldest first. The record of tries is
//! kept there too, in `backtest_tries.db`. The forecaster is tested first.
//! The chooser then judges the trades of one opening range breakout with its
//! forecasts, each made by a rule that had not seen its day. The year 2026 is
//! sealed, and this command leaves it so.

#![expect(clippy::print_stdout, reason = "a command prints its answer")]

use std::error::Error;
use std::path::Path;
use std::time::SystemTime;

use flinttrade_agent::choose::{self, Entries, WideOrCalm, cases};
use flinttrade_agent::forecast::{self, Hours, Inputs, Learned, questions};
use flinttrade_backtest::money::to_f64;
use flinttrade_backtest::playbooks::opening_range;
use flinttrade_backtest::proof::{Case, FoldPlan, Seal};
use flinttrade_backtest::replay::{Brokerage, Candle, Margin, Setup, Slippage, StrategyReplay};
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

/// The version of the playbook whose trades the chooser judges.
const PLAYED: &str = "until 09:45";

fn main() -> Result<(), Failure> {
    let mut words = std::env::args().skip(1);
    let folder = words.next().ok_or("give the folder and the symbols")?;
    let folder = Path::new(&folder);
    let all = words
        .map(|symbol| {
            Ok(Case {
                setup: setup(&symbol, Product::Mis)?,
                candles: read(&folder.join(format!("{symbol}.json")))?,
            })
        })
        .collect::<Result<Vec<_>, Failure>>()?;
    let sealed = date!(2026 - 01 - 01);
    let (open, _) = Seal::close(all, sealed);
    let plan = FoldPlan {
        train_days: 250,
        gap_days: 5,
        test_days: 60,
        anchored: true,
    };
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    let mut tries = TriesDb::open(&folder.join("backtest_tries.db"))?;
    let mut record = tries.at(i64::try_from(now.as_millis())?);

    let hours = Hours::nse_cash();
    let asked: Vec<_> = open
        .iter()
        .flat_map(|case| questions(&case.setup.instrument.symbol, &case.candles, &hours, None))
        .collect();
    let versions: Vec<Box<dyn forecast::Method>> = vec![
        Box::new(Learned::new(Inputs::Averages, 0.5)),
        Box::new(Learned::new(Inputs::Today, 0.5)),
    ];
    // Shares count as more tries of the idea first recorded for funds.
    let forecaster = forecast::prove(
        "NSE funds, range to the close",
        &asked,
        &versions,
        &plan,
        sealed,
        &mut record,
    )?;
    println!(
        "Forecaster: {} questions, {} days tested",
        asked.len(),
        forecaster.days
    );
    for (days, version) in &forecaster.picks {
        println!("{} to {}: {version}", days.from, days.to);
    }
    println!(
        "miss {:.4}\nweighted average {:?}\nday, week and month {:?}",
        forecaster.loss, forecaster.weighted, forecaster.day_week_month
    );
    println!(
        "luck accepted {:.4} after {} tries, inside its range {:.3}, odds error {:.4} against {:.4}",
        forecaster.luck_mark,
        forecaster.tries,
        forecaster.inside,
        forecaster.odds_error,
        forecaster.plain_odds_error
    );
    answer(&forecaster.checks());

    let forecasts: Vec<_> = forecaster
        .forecasts
        .into_iter()
        .map(|scored| scored.forecast)
        .collect();
    let (_, file) = opening_range()
        .versions
        .into_iter()
        .find(|(name, _)| name == PLAYED)
        .ok_or("the playbook has no such version")?;
    let mut raised = Vec::new();
    for case in &open {
        let ran = StrategyReplay::run(&case.setup, &case.candles, &file)?;
        let trades = &ran.replay.trades;
        let Some(first) = trades.first() else {
            continue;
        };
        // The cost is known beforehand: it depends on the price alone.
        let cost = to_f64(first.charges) / (to_f64(first.entry) * first.units as f64);
        let symbol = &case.setup.instrument.symbol;
        let found = cases(
            symbol,
            trades,
            &case.candles,
            &forecasts,
            Entries::AtOpen,
            cost,
        );
        println!(
            "{symbol}: {} trades, {} with a forecast",
            trades.len(),
            found.len()
        );
        raised.extend(found);
    }
    let versions: Vec<Box<dyn choose::Method>> =
        vec![Box::new(WideOrCalm), Box::new(choose::Learned::new(0.5))];
    let chooser = choose::prove(
        "opening range breakout, until 09:45",
        &raised,
        &versions,
        &plan,
        sealed,
        &mut record,
    )?;
    answer(&chooser.checks());
    println!("{chooser:#?}");
    Ok(())
}

fn answer(checks: &[(&str, bool)]) {
    for (check, passed) in checks {
        println!("{} {check}", if *passed { "passed:" } else { "FAILED:" });
    }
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
