//! The test a reader must pass.

use flinttrade_backtest::proof::TryRecord;
use time::Date;

use crate::ProveError;

/// The fewest days a reader is judged on.
const FEWEST: usize = 60;

/// One past day a reader wrote a brief for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadDay {
    /// The day.
    pub day: Date,
    /// Whether the reader itself asked for a pause or raised the risk.
    pub warned: bool,
    /// Whether the event calendar already did.
    pub planned: bool,
    /// Whether there was trouble: a big move, say, or a stop taken.
    pub trouble: bool,
}

/// Whether a reader's warnings came before real trouble.
#[derive(Debug, Clone, PartialEq)]
pub struct Proof {
    /// Days that count: after its training ended, and not already covered by
    /// the calendar.
    pub days: usize,
    /// Those it warned about.
    pub warned: usize,
    /// Trouble on the days it warned about.
    pub caught: usize,
    /// Trouble on all of them.
    pub trouble: usize,
    /// The chance that as many warnings, given at random, catch as much.
    pub luck: f64,
    /// The largest chance of luck accepted, after counting every version.
    pub luck_mark: f64,
    /// Versions tried so far.
    pub tries: u64,
}

impl Proof {
    /// Whether it had enough days and warned of trouble the calendar did not,
    /// by more than luck.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.days >= FEWEST && self.luck <= self.luck_mark
    }
}

/// Judges a reader's briefs. Days up to `trained_until`, the last day its
/// model may have read about, are left out: it may simply remember them. So
/// are the days the event calendar warned about, since the simple rule covers
/// those.
///
/// # Errors
///
/// When the try could not be recorded.
pub fn prove(
    name: &str,
    version: &str,
    days: &[ReadDay],
    trained_until: Date,
    record: &mut impl TryRecord,
) -> Result<Proof, ProveError> {
    let tries = record.record(&format!("reader: {name}"), &[version])?;
    let fair: Vec<&ReadDay> = days
        .iter()
        .filter(|day| day.day > trained_until && !day.planned)
        .collect();
    let count = |fits: &dyn Fn(&ReadDay) -> bool| fair.iter().filter(|day| fits(day)).count();
    let warned = count(&|day| day.warned);
    let trouble = count(&|day| day.trouble);
    let caught = count(&|day| day.warned && day.trouble);
    Ok(Proof {
        days: fair.len(),
        warned,
        caught,
        trouble,
        luck: at_least(caught, warned, trouble, fair.len()),
        luck_mark: 0.05 / tries.max(1) as f64,
        tries,
    })
}

/// The chance that `drawn` days picked at random out of `all`, of which
/// `marked` had trouble, hold at least `hits` of those (Fisher's exact test).
fn at_least(hits: usize, drawn: usize, marked: usize, all: usize) -> f64 {
    let ln_factorial = |n: usize| (2..=n).map(|k| (k as f64).ln()).sum::<f64>();
    let ln_ways = |n: usize, k: usize| ln_factorial(n) - ln_factorial(k) - ln_factorial(n - k);
    let total = ln_ways(all, drawn);
    let chance: f64 = (hits..=drawn.min(marked))
        .filter(|hit| drawn - hit <= all - marked)
        .map(|hit| (ln_ways(marked, hit) + ln_ways(all - marked, drawn - hit) - total).exp())
        .sum();
    chance.min(1.0)
}

#[cfg(test)]
mod tests {
    use super::at_least;

    #[test]
    fn the_chance_is_fishers() {
        // Two marked cards in four, two drawn: both with chance 1/6.
        assert!((at_least(2, 2, 2, 4) - 1.0 / 6.0).abs() < 1e-12);
        assert!((at_least(1, 2, 2, 4) - 5.0 / 6.0).abs() < 1e-12);
        assert!((at_least(0, 2, 2, 4) - 1.0).abs() < 1e-12);
        assert!((at_least(0, 0, 0, 0) - 1.0).abs() < 1e-12);
    }
}
