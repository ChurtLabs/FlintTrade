//! Catches a strategy that reads ahead.

use std::collections::BTreeSet;

use flinttrade_core::ist::IstDateTime;

use super::orders::{Decision, play};
use super::{Candle, PlayError, Setup, Strategy};

/// A decision that changed when later candles were hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peek {
    /// The candle the decision was made on, from 0.
    pub candle: usize,
    /// When it was made.
    pub at: IstDateTime,
}

/// Runs a strategy on all the candles, then again with the later candles
/// hidden, `cuts` times at different places, and returns the first decision
/// that differs. A fair strategy decides the same, since it cannot tell that
/// later candles exist.
///
/// `make` builds the strategy from the candles it may prepare on, so one that
/// works out its signals beforehand is caught too. The cuts are spread over
/// the candles where the strategy asked for something, each cut hiding all
/// that came after, then over the rest. No difference is good evidence and
/// not proof: more cuts find more.
///
/// # Errors
///
/// As [`Replay::run`](super::Replay::run).
pub fn find_peek<S: Strategy>(
    setup: &Setup,
    candles: &[Candle],
    cuts: usize,
    make: impl Fn(&[Candle]) -> S,
) -> Result<Option<Peek>, PlayError> {
    let full = play(setup, candles, candles.len(), &mut make(candles))?.1;
    let mut first: Option<Peek> = None;
    for length in lengths(&full, candles.len(), cuts) {
        let short = play(setup, candles, length, &mut make(&candles[..length]))?.1;
        let found = full
            .iter()
            .zip(&short)
            // A candle known late is shown at another moment in the short
            // run, so what follows it cannot be compared.
            .take_while(|(full, _)| full.before <= length)
            .find(|(full, short)| full.requests != short.requests)
            .map(|(full, _)| Peek {
                candle: full.candle,
                at: full.at,
            });
        if let Some(found) = found
            && first.is_none_or(|first| found.candle < first.candle)
        {
            first = Some(found);
        }
    }
    Ok(first)
}

/// How many candles each short run keeps: at most `cuts` lengths, ending
/// first at candles where the strategy asked for something.
fn lengths(full: &[Decision], candles: usize, cuts: usize) -> BTreeSet<usize> {
    let asked: Vec<usize> = full
        .iter()
        .filter(|decision| !decision.requests.is_empty() && decision.before < candles)
        .map(|decision| decision.before)
        .collect();
    let mut lengths: BTreeSet<usize> = spread(asked.len(), cuts).map(|at| asked[at]).collect();
    let every = candles.saturating_sub(1);
    for at in spread(every, cuts) {
        if lengths.len() < cuts {
            lengths.insert(at + 1);
        }
    }
    lengths
}

/// Up to `count` places spread evenly over `0..of`, the first and last among
/// them.
fn spread(of: usize, count: usize) -> impl Iterator<Item = usize> {
    let count = count.min(of);
    (0..count).map(move |at| {
        if count == 1 {
            0
        } else {
            at * (of - 1) / (count - 1)
        }
    })
}
