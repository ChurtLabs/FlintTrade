//! Prints how many milliseconds a backtest of one year of one-minute candles
//! takes: one instrument, an EMA crossover, slippage and a flat commission.
//! `scripts/measure-desk.py` reads the number every night.
//!
//! The prices are made up, and are the same in every run.
#![allow(clippy::print_stdout)]

use std::time::Instant;

use flinttrade_backtest::{EngineError, TickSimulator};

const DAYS: u32 = 250;
const MINUTES: u32 = 375;

fn main() -> Result<(), EngineError> {
    let mut seed = 7_u32;
    let mut close = 24_000.0_f64;
    let bars: Vec<[f64; 6]> = (0..DAYS * MINUTES)
        .map(|minute| {
            let mut step = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                f64::from(seed >> 16) / 65_536.0
            };
            let open = close;
            close = ((open + (step() - 0.5) * 20.0) * 20.0).round() / 20.0;
            let high = open.max(close) + 2.5;
            let low = open.min(close) - 2.5;
            [f64::from(minute) * 60.0, open, high, low, close, 100.0]
        })
        .collect();
    let begun = Instant::now();
    let result = TickSimulator::default().run_ema_crossover(&bars, 9, 21)?;
    let took = begun.elapsed();
    if result.total_trades == 0 {
        return Err(EngineError::invalid_input("the backtest made no trade"));
    }
    println!("{:.1}", took.as_secs_f64() * 1000.0);
    Ok(())
}
