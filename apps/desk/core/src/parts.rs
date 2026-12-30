//! One order sent in parts: how it is split, and how far it has come.
//!
//! The parts are as large as the user said, with what is left over last. One
//! goes at a time, and the next only once the engine has answered for the one
//! before: a part that was refused, or whose answer never came, ends it
//! ([`Run::answered`]). In Practice the first part tells the engine how large
//! the whole order is and the others name the first
//! ([`Part`]), so the order counts as one entry.

use flinttrade_core::ist::IstDateTime;
use flinttrade_view::words::parts as w;

use crate::order_gate::Outcome;
use crate::practice_order::Part;

/// The most parts of one order.
pub const MOST_PARTS: u32 = 100;
/// The longest wait between two parts, in seconds: an hour.
pub const MOST_WAIT: u32 = 3_600;

/// Why an order can't be split as typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// The part is as large as the order, or larger.
    One,
    /// There are more than [`MOST_PARTS`].
    Many,
    /// A part is larger than one order may be: so many lots or shares.
    Large(u32),
}

impl Problem {
    /// Why, in words.
    #[must_use]
    pub fn words(self) -> String {
        match self {
            Self::One => w::ONE_PART.to_owned(),
            Self::Many => w::too_many(MOST_PARTS),
            Self::Large(most) => w::too_large(most),
        }
    }
}

/// An order of `total` lots, or shares, in parts of `each`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Split {
    total: u32,
    each: u32,
}

impl Split {
    /// `total` in parts of `each`, neither of them 0; one order may carry
    /// `most`.
    ///
    /// # Errors
    ///
    /// The [`Problem`] with it.
    pub const fn new(total: u32, each: u32, most: u32) -> Result<Self, Problem> {
        if each == 0 || each >= total {
            return Err(Problem::One);
        }
        if each > most {
            return Err(Problem::Large(most));
        }
        if total.div_ceil(each) > MOST_PARTS {
            return Err(Problem::Many);
        }
        Ok(Self { total, each })
    }

    /// The whole order.
    #[must_use]
    pub const fn total(self) -> u32 {
        self.total
    }

    /// The size of every part but the last.
    #[must_use]
    pub const fn each(self) -> u32 {
        self.each
    }

    /// How many parts.
    #[must_use]
    pub const fn count(self) -> u32 {
        self.total.div_ceil(self.each)
    }

    /// The last part, where it is smaller than the others.
    #[must_use]
    pub const fn rest(self) -> Option<u32> {
        match self.total % self.each {
            0 => None,
            rest => Some(rest),
        }
    }

    /// The size of part `at`, counted from 0; `None` past the last.
    #[must_use]
    pub fn part(self, at: usize) -> Option<u32> {
        let before = u32::try_from(at).ok()?.checked_mul(self.each)?;
        let left = self.total.checked_sub(before)?;
        (left > 0).then(|| left.min(self.each))
    }
}

/// Why no more parts go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// All of them went.
    Done,
    /// The user stopped it.
    Stopped,
    /// A part was refused.
    Refused,
    /// What became of a part is not known.
    Unknown,
    /// The desk's mode or the account orders go to changed.
    Changed,
    /// The widget was closed.
    Closed,
}

impl End {
    /// Why, in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Done => w::DONE,
            Self::Stopped => w::STOPPED,
            Self::Refused => w::REFUSED,
            Self::Unknown => w::UNKNOWN,
            Self::Changed => w::CHANGED,
            Self::Closed => w::CLOSED,
        }
    }
}

/// One part that was handed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    /// When.
    pub at: IstDateTime,
    /// How many lots or shares.
    pub lots: u32,
    /// What became of it; `None` until that is known.
    pub outcome: Option<Outcome>,
}

/// An order on its way in parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    split: Split,
    sent: Vec<Sent>,
    first: Option<String>,
    end: Option<End>,
}

impl Run {
    /// `split`, with nothing sent yet.
    #[must_use]
    pub const fn new(split: Split) -> Self {
        Self {
            split,
            sent: Vec::new(),
            first: None,
            end: None,
        }
    }

    /// How it is split.
    #[must_use]
    pub const fn split(&self) -> Split {
        self.split
    }

    /// The parts handed over, in order.
    #[must_use]
    pub fn sent(&self) -> &[Sent] {
        &self.sent
    }

    /// Why no more go, once that is so.
    #[must_use]
    pub const fn end(&self) -> Option<End> {
        self.end
    }

    /// The next part's size and what the engine is told of it, handed over at
    /// `at`. `None` when it has ended, or a part has not been answered yet.
    pub fn next(&mut self, at: IstDateTime) -> Option<(u32, Part)> {
        if self.end.is_some() || self.sent.last().is_some_and(|sent| sent.outcome.is_none()) {
            return None;
        }
        let lots = self.split.part(self.sent.len())?;
        let part = match &self.first {
            None => Part::First(self.split.total),
            Some(first) => Part::Of(first.clone()),
        };
        self.sent.push(Sent {
            at,
            lots,
            outcome: None,
        });
        Some((lots, part))
    }

    /// What became of the part last handed over.
    pub fn answered(&mut self, outcome: Outcome) {
        let end = match &outcome {
            Outcome::Filled { order_id, .. }
            | Outcome::Resting { order_id, .. }
            | Outcome::Accepted { order_id, .. } => {
                self.first.get_or_insert_with(|| order_id.clone());
                self.split
                    .part(self.sent.len())
                    .is_none()
                    .then_some(End::Done)
            }
            Outcome::Refused(_) | Outcome::EngineRefused(_) => Some(End::Refused),
            Outcome::Sent | Outcome::Unknown => Some(End::Unknown),
        };
        if let Some(sent) = self.sent.last_mut() {
            sent.outcome = Some(outcome);
        }
        // One stopped while the part was on its way is told how that went,
        // and stays stopped, unless that was the last of it.
        match (self.end, end) {
            (None, end) => self.end = end,
            (Some(_), Some(end)) => self.end = Some(end),
            (Some(_), None) => {}
        }
    }

    /// Sends no more, because of `why`. One that ended before keeps its end.
    pub fn stop(&mut self, why: End) {
        self.end.get_or_insert(why);
    }

    /// How many parts were placed, and their lots or shares in all.
    #[must_use]
    pub fn placed(&self) -> (usize, u32) {
        let placed = self.sent.iter().filter(|sent| {
            matches!(
                sent.outcome,
                Some(Outcome::Filled { .. } | Outcome::Resting { .. } | Outcome::Accepted { .. })
            )
        });
        placed.fold((0, 0), |(count, lots), sent| (count + 1, lots + sent.lots))
    }

    /// A part is on its way.
    #[must_use]
    pub fn waiting(&self) -> bool {
        self.sent.last().is_some_and(|sent| sent.outcome.is_none())
    }

    /// The last thing the engine warned about, if any.
    #[must_use]
    pub fn warning(&self) -> Option<&str> {
        self.sent
            .iter()
            .rev()
            .filter_map(|sent| match &sent.outcome {
                Some(
                    Outcome::Filled { warning, .. }
                    | Outcome::Resting { warning, .. }
                    | Outcome::Accepted { warning, .. },
                ) => Some(warning.as_str()),
                _ => None,
            })
            .find(|warning| !warning.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> IstDateTime {
        IstDateTime::from_unix_millis(1_797_310_230_000).expect("time")
    }

    fn filled(id: &str) -> Outcome {
        Outcome::Filled {
            order_id: id.to_owned(),
            warning: String::new(),
        }
    }

    #[test]
    fn what_is_left_over_goes_last() {
        let split = Split::new(450, 100, 50_000).expect("a split");
        let parts: Vec<u32> = (0..).map_while(|at| split.part(at)).collect();
        assert_eq!(parts, [100, 100, 100, 100, 50]);
        assert_eq!((split.count(), split.rest()), (5, Some(50)));
        let even = Split::new(400, 100, 50_000).expect("a split");
        assert_eq!((even.count(), even.rest()), (4, None));
        assert_eq!(even.part(4), None);
        assert_eq!(even.part(usize::MAX), None);
    }

    #[test]
    fn an_order_that_is_no_parts_or_too_many_is_refused() {
        assert_eq!(Split::new(100, 100, 500), Err(Problem::One));
        assert_eq!(Split::new(100, 0, 500), Err(Problem::One));
        assert_eq!(Split::new(1_000, 501, 500), Err(Problem::Large(500)));
        assert_eq!(Split::new(101, 1, 500), Err(Problem::Many));
        assert_eq!(Split::new(100, 1, 500).map(Split::count), Ok(100));
    }

    #[test]
    fn the_first_part_names_the_size_and_the_rest_name_the_first() {
        let mut run = Run::new(Split::new(25, 10, 100).expect("a split"));
        assert_eq!(run.next(at()), Some((10, Part::First(25))));
        // Nothing more goes until that is answered.
        assert!(run.waiting() && run.next(at()).is_none());
        run.answered(filled("7"));
        assert_eq!(run.next(at()), Some((10, Part::Of("7".to_owned()))));
        run.answered(filled("8"));
        assert_eq!(run.next(at()), Some((5, Part::Of("7".to_owned()))));
        assert_eq!(run.end(), None);
        run.answered(filled("9"));
        assert_eq!(run.end(), Some(End::Done));
        assert_eq!(run.placed(), (3, 25));
        assert_eq!(run.next(at()), None);
    }

    #[test]
    fn a_part_refused_or_not_known_ends_it() {
        for (outcome, end) in [
            (Outcome::EngineRefused("No.".to_owned()), End::Refused),
            (Outcome::Unknown, End::Unknown),
        ] {
            let mut run = Run::new(Split::new(30, 10, 100).expect("a split"));
            run.next(at());
            run.answered(filled("1"));
            run.next(at());
            run.answered(outcome);
            assert_eq!(run.end(), Some(end));
            assert_eq!(run.placed(), (1, 10));
            assert_eq!(run.next(at()), None);
        }
    }

    #[test]
    fn one_stopped_half_way_still_learns_of_the_part_on_its_way() {
        let mut run = Run::new(Split::new(30, 10, 100).expect("a split"));
        run.next(at());
        run.stop(End::Stopped);
        run.answered(filled("1"));
        assert_eq!((run.end(), run.placed()), (Some(End::Stopped), (1, 10)));
        assert_eq!(run.next(at()), None);
        run.stop(End::Changed);
        assert_eq!(run.end(), Some(End::Stopped));
    }
}
