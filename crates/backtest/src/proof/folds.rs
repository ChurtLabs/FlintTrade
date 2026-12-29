//! Splitting trading days into earlier and later dates.

use thiserror::Error;
use time::Date;

/// A run of days, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dates {
    /// The first day.
    pub from: Date,
    /// The last day.
    pub to: Date,
}

/// How to split the days. All lengths are in trading days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoldPlan {
    /// Days to pick a version on.
    pub train_days: usize,
    /// Days left out between picking and testing, so that nothing measured
    /// over several days touches both. At least 1, and at least as long as
    /// the longest look ahead in a label.
    pub gap_days: usize,
    /// Days to test on before picking again.
    pub test_days: usize,
    /// Whether picking always starts from the first day, instead of using
    /// only the latest `train_days`.
    pub anchored: bool,
}

/// One round: pick on `train`, then test on `test`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fold {
    /// The days a version is picked on.
    pub train: Dates,
    /// The later days it is tested on.
    pub test: Dates,
}

/// Why the days cannot be split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SplitError {
    /// A length is zero.
    #[error("training and testing each need at least one day")]
    NoDays,
    /// There is no gap.
    #[error("there must be a gap of at least one day between training and testing")]
    NoGap,
    /// The days are not in order, or one comes twice.
    #[error("the days are out of order")]
    OutOfOrder,
    /// There are not enough days for one test.
    #[error("there are too few days for one test")]
    TooFewDays,
}

/// Splits `days`, the trading days in order, into rounds. The tests follow
/// each other without overlapping; the last one takes the days that are left.
///
/// # Errors
///
/// [`SplitError`] when the plan or the days do not allow one honest test.
pub fn folds(days: &[Date], plan: &FoldPlan) -> Result<Vec<Fold>, SplitError> {
    if plan.train_days == 0 || plan.test_days == 0 {
        return Err(SplitError::NoDays);
    }
    if plan.gap_days == 0 {
        return Err(SplitError::NoGap);
    }
    if days.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(SplitError::OutOfOrder);
    }
    let first = plan
        .train_days
        .checked_add(plan.gap_days)
        .filter(|&first| first < days.len())
        .ok_or(SplitError::TooFewDays)?;
    Ok((first..days.len())
        .step_by(plan.test_days)
        .map(|test| {
            let train_end = test - plan.gap_days;
            let train = if plan.anchored {
                0
            } else {
                train_end - plan.train_days
            };
            Fold {
                train: Dates {
                    from: days[train],
                    to: days[train_end - 1],
                },
                test: Dates {
                    from: days[test],
                    to: days[days.len().min(test.saturating_add(plan.test_days)) - 1],
                },
            }
        })
        .collect())
}
