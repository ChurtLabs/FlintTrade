//! Values a script reads from larger candles than the chart's.

use flinttrade_strategy::file::{CandleSize, Expr, Larger, SymbolRef};
use flinttrade_strategy::words::{self, Takes};

use super::value::{self, Val};
use super::{Place, Read, Reader};

/// The most parts a value may have once everything it reads is written out.
const MOST_PARTS: usize = 2000;

const AHEAD: &str =
    "it reads larger candles before they finish, so its test knew prices no live strategy can";

/// The months of a candle Pine calls `code`: `M`, `1M` or `3M`.
pub fn months(code: &str) -> Option<u8> {
    let count = match code.strip_suffix('M')? {
        "" => 1,
        count => count.parse().ok()?,
    };
    [1, 2, 3, 4, 6, 12].contains(&count).then_some(count)
}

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
        _ if months(code).is_some() => CandleSize::Months(months(code).unwrap_or(1)),
        _ => match minutes(code) {
            Some(count) if count > 0 => CandleSize::Minutes(count),
            _ => return Err(format!("FlintTrade has no candle for {code:?}")),
        },
    };
    let is_larger = match (own, size) {
        (CandleSize::Minutes(own), CandleSize::Minutes(size)) => own < size,
        (CandleSize::Minutes(_), _) => true,
        (CandleSize::Day, size) => matches!(size, CandleSize::Week | CandleSize::Months(_)),
        (CandleSize::Months(own), CandleSize::Months(size)) => {
            own < size && size.is_multiple_of(own)
        }
        (CandleSize::Week | CandleSize::Months(_), _) => false,
    };
    if is_larger {
        Ok(size)
    } else {
        Err("it reads smaller candles than the chart's".to_owned())
    }
}

/// Whether a calculation is given what it reads. Others, such as `atr(14)`,
/// read the candle.
fn says_its_prices(name: &str) -> bool {
    words::find_call(name).is_some_and(|word| {
        let mut inputs = word.inputs.iter();
        inputs.any(|input| !matches!(input.takes, Takes::Period | Takes::Fixed))
    })
}

impl Reader<'_> {
    /// Reads a value on larger candles, or on those of another instrument.
    ///
    /// `ahead` is Pine's `lookahead_on`: every candle inside a larger one
    /// already sees its end. With every price taken from the larger candle
    /// before, that is no look ahead but yesterday's price all day long.
    pub fn on_larger(
        &mut self,
        value: Val,
        candle: CandleSize,
        of: Option<&SymbolRef>,
        ahead: bool,
    ) -> Read<Val> {
        if let Val::Tuple(values) = value {
            let values = values.into_iter();
            return Ok(Val::Tuple(
                values
                    .map(|value| self.on_larger(value, candle, of, ahead))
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
            if value == value::name("open") && candle == CandleSize::Day && of.is_none() {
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
            of: of.cloned(),
            previous: ahead,
        };
        Ok(self.larger_helper(larger, value).into())
    }

    /// The value with Heikin Ashi prices in the place of the candle's own.
    pub fn on_heikin_ashi(&mut self, value: Val) -> Read<Val> {
        if let Val::Tuple(values) = value {
            let values = values.into_iter().map(|value| self.on_heikin_ashi(value));
            return Ok(Val::Tuple(values.collect::<Read<_>>()?));
        }
        let value = self.expr(value)?;
        let value = self.written_out(&value)?;
        if !self.is_prices(&value) {
            return Err("it reads on Heikin Ashi candles what the rules change".to_owned());
        }
        let price = value::name;
        let two = value::add(price("open"), price("high"));
        let all = value::add(value::add(two, price("low")), price("close"));
        let close = self.helper("ha_close", value::div(all, value::num(4.0)));
        // Each open is halfway between the open and close before it, which is
        // an average that forgets by half.
        let average = value::call("rma", [close.clone(), value::num(2.0)]);
        let open = self.helper("ha_open", value::before(average));
        let beyond = |word: &str| {
            let ends = value::call(word, [open.clone(), close.clone()]);
            value::call(
                word,
                [price(if word == "max" { "high" } else { "low" }), ends],
            )
        };
        let (high, low) = (beyond("max"), beyond("min"));
        self.note(
            "the first Heikin Ashi candles differ a little, as each is made from the one before",
        );
        value::rewrite(&value, &mut |part| match part {
            Expr::Name(name) => Ok(match name.as_str() {
                "open" => Some(open.clone()),
                "high" => Some(high.clone()),
                "low" => Some(low.clone()),
                "close" => Some(close.clone()),
                _ => None,
            }),
            Expr::Call { name, .. } if !says_its_prices(name) => {
                Err(format!("FlintTrade has no {name} on Heikin Ashi candles"))
            }
            _ => Ok(None),
        })
        .map(Val::Expr)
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
                if says_its_prices(name) {
                    Ok(None)
                } else {
                    Err(String::new())
                }
            }
            _ => Ok(None),
        });
        shifted.ok()
    }
}
