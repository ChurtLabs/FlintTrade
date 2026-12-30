//! Falls and jumps of a share's price that are nobody's loss or gain.
//!
//! The kept prices are adjusted for splits and bonuses only. A test that held
//! a share into the day its company split off a part shows a loss that no
//! holder had. NSE's files of each day name the cause, but a test over years
//! would need hundreds of them, so only the days that can matter are looked
//! up: those it was held into that opened far from the close before.

use flinttrade_backtest::replay::Candle;
use flinttrade_core::Decimal;
use flinttrade_strategy::orders::{FillReason, OrderState, OrderUpdate};
use serde_json::{Value, json};
use time::Date;

use crate::listed::ListedBook;
use crate::nse_days::DailyRoutes;

/// How far an opening is from the close before for its day to be looked up:
/// a twentieth.
const FAR: Decimal = Decimal::from_parts(5, 0, 0, false, 2);
/// The most days looked up for one test, the largest moves first.
const MOST: usize = 20;

/// The days of `candles` that opened far from the close before, the largest
/// moves first.
pub fn far_openings(candles: &[Candle]) -> Vec<Date> {
    let mut far: Vec<(Decimal, Date)> = candles
        .windows(2)
        .filter_map(|two| {
            let (before, day) = (two[0].open_at.date(), two[1].open_at.date());
            let moved = two[1].bar.open.checked_div(two[0].bar.close)? - Decimal::ONE;
            (before != day && moved.abs() >= FAR).then_some((moved.abs(), day))
        })
        .collect();
    far.sort_by(|a, b| b.cmp(a));
    far.into_iter().map(|(_, day)| day).collect()
}

/// Those of `days` that something bought or sold before was held into.
pub fn held_into(days: &[Date], updates: &[OrderUpdate]) -> Vec<Date> {
    let is_held = |day: &Date| {
        let units = updates.iter().filter_map(|update| match &update.state {
            OrderState::Filled(fill) if fill.time.date() < *day => {
                Some(if fill.reason == FillReason::Entry {
                    fill.units
                } else {
                    -fill.units
                })
            }
            _ => None,
        });
        !units.sum::<Decimal>().is_zero()
    };
    days.iter().copied().filter(is_held).collect()
}

/// What NSE wrote of `days` that moves the price of the share with `isin`,
/// and the days that could not be looked up.
pub async fn causes(days: &[Date], isin: &str, book: &ListedBook, files: &DailyRoutes) -> Value {
    let symbol = book.symbol_of(isin);
    let mut breaks = Vec::new();
    let mut unchecked = Vec::new();
    for (at, day) in days.iter().enumerate() {
        let found = match &symbol {
            Some(symbol) if at < MOST => files.breaks(symbol, *day).await,
            _ => None,
        };
        match found {
            Some(causes) if causes.is_empty() => {}
            Some(causes) => breaks.push((*day, causes)),
            None => unchecked.push(*day),
        }
    }
    breaks.sort();
    unchecked.sort();
    let shown =
        |(day, causes): &(Date, Vec<String>)| json!({"day": day.to_string(), "causes": causes});
    json!({
        "found": breaks.iter().map(shown).collect::<Vec<_>>(),
        "not_checked": unchecked.iter().map(ToString::to_string).collect::<Vec<_>>(),
    })
}
