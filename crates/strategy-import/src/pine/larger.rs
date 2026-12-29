//! Values a script reads from larger candles than the chart's.

use flinttrade_strategy::file::{CandleSize, Expr, Larger};
use flinttrade_strategy::words::{self, Takes};

use super::value::{self, Val};
use super::{Place, Read, Reader};

/// The most parts a value may have once everything it reads is written out.
const MOST_PARTS: usize = 2000;

const AHEAD: &str =
    "it reads larger candles before they finish, so its test knew prices no live strategy can";

/// The larger candle Pine calls `code`.
pub fn candle(code: &str, own: CandleSize) -> Read<CandleSize> {
    let minutes = |code: &str| {
        let count: u16 = if code.is_empty() {
            1
        } else {
            code.parse().ok()?
        };
        Some(count)
    };
    let size = match code {
        "D" | "1D" => CandleSize::Day,
        "W" | "1W" => CandleSize::Week,
        _ => match minutes(code) {
            Some(count) if count > 0 => CandleSize::Minutes(count),
            _ => return Err(format!("FlintTrade has no candle for {code:?}")),
        },
    };
    let is_larger = match (own, size) {
        (CandleSize::Minutes(own), CandleSize::Minutes(size)) => own < size,
        (CandleSize::Minutes(_), _) => true,
        (CandleSize::Day, size) => size == CandleSize::Week,
        (CandleSize::Week, _) => false,
    };
    if is_larger {
        Ok(size)
    } else {
        Err("it reads smaller candles than the chart's".to_owned())
    }
}

impl Reader<'_> {
    /// Reads a value on larger candles.
    ///
    /// `ahead` is Pine's `lookahead_on`: every candle inside a larger one
    /// already sees its end. With every price taken from the larger candle
    /// before, that is no look ahead but yesterday's price all day long.
    pub fn on_larger(&mut self, value: Val, candle: CandleSize, ahead: bool) -> Read<Val> {
        if let Val::Tuple(values) = value {
            let values = values.into_iter();
            return Ok(Val::Tuple(
                values
                    .map(|value| self.on_larger(value, candle, ahead))
                    .collect::<Read<_>>()?,
            ));
        }
        let value = self.expr(value)?;
        let mut value = self.written_out(&value)?;
        if self.is_fixed(&value) {
            return Ok(value.into());
        }
        if !self.is_prices(&value) {
            return Err("it reads on larger candles what the rules change".to_owned());
        }
        if ahead {
            if value == value::name("open") && candle == CandleSize::Day {
                // The day's first price is known from its first candle on.
                let inputs = [value::name("new_day"), value];
                return Ok(self
                    .helper("day_open", value::call("value_when", inputs))
                    .into());
            }
            value = self.one_back(&value).ok_or(AHEAD)?;
        }
        let larger = Larger {
            candle,
            previous: ahead,
        };
        Ok(self.larger_helper(larger, value).into())
    }

    /// The value with every calculation it names written out, as it has to be
    /// worked out again on the larger candles.
    fn written_out(&self, expr: &Expr) -> Read<Expr> {
        let written = value::rewrite(expr, &mut |part| {
            let Expr::Name(name) = part else {
                return Ok(None);
            };
            if let Some(calculation) = self.file.calculations.iter().find(|c| c.name == *name) {
                if calculation.larger.is_some() {
                    return Err("it reads one larger candle from another".to_owned());
                }
                return self.written_out(&calculation.value).map(Some);
            }
            match self.known.get(name) {
                Some((_, Place::Rules)) => Err(format!(
                    "it reads {name} on larger candles, a value the rules change"
                )),
                _ => Ok(None),
            }
        })?;
        if value::size(&written) > MOST_PARTS {
            return Err("it is too long once written out".to_owned());
        }
        Ok(written)
    }

    /// The value one candle later, when nothing in it reads its latest
    /// candle.
    fn one_back(&self, expr: &Expr) -> Option<Expr> {
        let shifted = value::rewrite(expr, &mut |part| match part {
            Expr::Past { of, back } => match **back {
                Expr::Number(1.0) => Ok(Some((**of).clone())),
                Expr::Number(back) if back > 1.0 => {
                    Ok(Some(value::past((**of).clone(), value::num(back - 1.0))))
                }
                _ => Err(String::new()),
            },
            Expr::Name(name) => match self.known.get(name) {
                Some((_, Place::Setting)) => Ok(None),
                _ => Err(String::new()),
            },
            Expr::Call { name, .. } => {
                // Some read the candle without saying so, such as atr(14).
                let says = words::find_call(name).is_some_and(|word| {
                    word.inputs
                        .iter()
                        .any(|input| !matches!(input.takes, Takes::Period | Takes::Fixed))
                });
                if says { Ok(None) } else { Err(String::new()) }
            }
            _ => Ok(None),
        });
        shifted.ok()
    }
}
