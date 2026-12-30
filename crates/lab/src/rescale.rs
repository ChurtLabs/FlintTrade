//! Tells a price put on another scale from a price corrected.

use std::collections::BTreeMap;

use flinttrade_backtest::replay::Candle;
use flinttrade_core::Decimal;
use flinttrade_core::data::bar::Bar;
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::candles::Kept;

use crate::History;

/// Rescaled prices are rounded, so they fit their scale only this closely: to
/// a thousandth, or to five paise for a low price.
const CLOSE: Decimal = Decimal::from_parts(1, 0, 0, false, 3);
const PAISE: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// Each candle once, on the newest scale, with the values first told of it.
/// `versions` holds every value each candle had, as they became known.
pub(crate) fn on_one_scale(versions: &[Kept]) -> History {
    let mut by_open: BTreeMap<IstDateTime, (Kept, Kept)> = BTreeMap::new();
    for kept in versions {
        by_open
            .entry(kept.open_at)
            .and_modify(|(_, newest)| *newest = *kept)
            .or_insert((*kept, *kept));
    }
    let pairs: Vec<(Kept, Kept)> = by_open.into_values().collect();
    let mut history = History {
        candles: Vec::with_capacity(pairs.len()),
        rescaled: 0,
        corrected: 0,
        stretched: 0,
    };
    // A split changes whole days, so a day has one scale: the middle one of
    // its prices, which a few corrected candles do not move.
    for day in pairs.chunk_by(|a, b| a.0.open_at.date() == b.0.open_at.date()) {
        let scale = scale(day);
        for (first, newest) in day {
            let bar = if first.bar == newest.bar {
                first.bar
            } else if fits(&first.bar, &newest.bar, scale) {
                if scale != Decimal::ONE {
                    history.rescaled += 1;
                }
                let volume = if scale == Decimal::ONE {
                    first.bar.volume
                } else {
                    newest.bar.volume
                };
                Bar {
                    volume,
                    ..newest.bar
                }
            } else {
                history.corrected += 1;
                moved(&first.bar, scale)
            };
            // An auction's trade can lie just outside the range the source
            // gives for its minute, which no candle can have.
            let whole = Bar {
                high: bar.high.max(bar.open).max(bar.close),
                low: bar.low.min(bar.open).min(bar.close),
                ..bar
            };
            history.stretched += usize::from(whole != bar);
            history.candles.push(Candle {
                open_at: first.open_at,
                end_at: first.end_at,
                known_at: first.known_at,
                bar: whole,
            });
        }
    }
    history
}

const fn prices(bar: &Bar) -> [Decimal; 4] {
    [bar.open, bar.high, bar.low, bar.close]
}

/// What the day's first prices were multiplied by; one when they were not.
fn scale(day: &[(Kept, Kept)]) -> Decimal {
    let mut ratios: Vec<Decimal> = day
        .iter()
        .flat_map(|(first, newest)| {
            let pairs = prices(&first.bar).into_iter().zip(prices(&newest.bar));
            pairs.filter_map(|(old, new)| new.checked_div(old))
        })
        .collect();
    ratios.sort_unstable();
    let middle = ratios
        .get(ratios.len() / 2)
        .copied()
        .unwrap_or(Decimal::ONE);
    if (middle - Decimal::ONE).abs() <= CLOSE {
        Decimal::ONE
    } else {
        middle
    }
}

fn fits(first: &Bar, newest: &Bar, scale: Decimal) -> bool {
    if scale == Decimal::ONE {
        // On the same scale any other price is a correction.
        return prices(first) == prices(newest);
    }
    prices(first)
        .into_iter()
        .zip(prices(newest))
        .all(|(old, new)| (new - old * scale).abs() <= (new * CLOSE).max(PAISE))
}

fn moved(bar: &Bar, scale: Decimal) -> Bar {
    if scale == Decimal::ONE {
        return *bar;
    }
    let price = |old: Decimal| (old * scale).round_dp(2);
    Bar {
        open: price(bar.open),
        high: price(bar.high),
        low: price(bar.low),
        close: price(bar.close),
        volume: bar
            .volume
            .and_then(|volume| volume.checked_div(scale))
            .map(|volume| volume.round_dp(0)),
        oi: bar.oi,
    }
}
