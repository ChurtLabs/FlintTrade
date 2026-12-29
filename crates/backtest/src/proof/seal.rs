//! The sealed period.

use time::Date;

use super::Case;

/// The newest dates, locked away. Only [`sealed_check`](super::sealed_check)
/// reads them, and it uses up the playbook's one look first.
#[derive(Debug, Clone)]
pub struct Seal {
    from: Date,
    cases: Vec<Case>,
}

impl Seal {
    /// Splits `cases` into the candles before `from` and the sealed rest. A
    /// case with nothing before `from` is only in the seal.
    #[must_use]
    pub fn close(cases: Vec<Case>, from: Date) -> (Vec<Case>, Self) {
        let mut open = Vec::new();
        for case in &cases {
            let end = case
                .candles
                .partition_point(|candle| candle.open_at.date() < from);
            if end > 0 {
                open.push(Case {
                    setup: case.setup.clone(),
                    candles: case.candles[..end].to_vec(),
                });
            }
        }
        (open, Self { from, cases })
    }

    /// The first sealed day.
    #[must_use]
    pub const fn from(&self) -> Date {
        self.from
    }

    pub(super) fn cases(&self) -> &[Case] {
        &self.cases
    }
}
