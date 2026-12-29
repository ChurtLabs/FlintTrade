//! What a calculation is worth on each of the tests' candles.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::orders::{Ask, Candle, Quantity};
use flinttrade_strategy::plain::{PlainFiller, PlainRules};
use flinttrade_strategy::runner::replay;
use flinttrade_strategy::{Runner, code};
use serde_json::Value;

pub fn candles() -> Vec<Candle> {
    let vectors: Value =
        serde_json::from_str(include_str!("../../strategy/tests/vectors/pine.json")).unwrap();
    let rows = vectors["candles"].as_array().unwrap();
    rows.iter()
        .map(|row| {
            let millis = row[0].as_i64().unwrap() * 1000;
            let number = |index: usize| Decimal::from_str_exact(&row[index].to_string()).unwrap();
            Candle {
                open_time: IstDateTime::from_unix_millis(millis).unwrap(),
                close_time: IstDateTime::from_unix_millis(millis + 900_000).unwrap(),
                open: number(1),
                high: number(2),
                low: number(3),
                close: number(4),
                volume: number(5),
            }
        })
        .collect()
}

/// A calculation's value at every candle, seen through the size of an order.
pub fn values(
    calculations: &str,
    output: &str,
    ema_start: &str,
    candles: &[Candle],
) -> Result<Vec<Option<f64>>, String> {
    let text = format!(
        "strategy(\"t\", candle=\"15m\", holding=\"overnight\")\n{calculations}\nexits(open_entries=100000)\n\
         test(ema_start=\"{ema_start}\")\ndef on_candle():\n    cancel()\n    \
         buy(units={output} * 1000 + 1000000000, limit=0.01)"
    );
    let file = code::read(&text).map_err(|e| format!("{e:?}"))?;
    let instrument = InstrumentId::new(Exchange::Nse, "2885").unwrap();
    let mut runner = Runner::new(&file, instrument).map_err(|e| format!("{e:?}"))?;
    let mut filler = PlainFiller::new(PlainRules::of(&file, Decimal::ONE, None));
    let mut found = Vec::new();
    replay(&mut runner, &mut filler, candles, &mut |_, _, decision| {
        found.push(decision.requests.iter().find_map(|r| match &r.ask {
            Ask::Enter {
                quantity: Quantity::Units(units),
                ..
            } => Some((units.to_string().parse::<f64>().unwrap() - 1e9) / 1000.0),
            _ => None,
        }));
    })
    .unwrap();
    Ok(found)
}
