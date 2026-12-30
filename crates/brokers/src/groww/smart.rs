//! Groww's triggers: GTT orders and OCO pairs, which rest until they fire.
//!
//! Its list gives at most a month at a time, one segment and one type. It
//! does not say which time the month is about: it is read as the time a
//! trigger was made. Nor does it say how long one may rest: a year and a
//! month are looked back over. The last month is read at every look, and
//! older ones a few a look until each was read; one found empty stays so, as
//! nothing new is made in it.

use time::{Date, Duration};

/// Days in one read: no month is shorter.
const MONTH: i64 = 28;
/// Months looked back over, the last one not counted.
const OLDER: i64 = 13;
/// Months looked at in turn, of one segment and type each. Groww answers 20
/// reads a second.
const TURN: usize = 8;

/// The books triggers rest in: segment, type and the code a cancel names
/// both by.
const BOOKS: [(&str, &str, &str); 4] = [
    ("CASH", "GTT", "CASH/GTT"),
    ("CASH", "OCO", "CASH/OCO"),
    ("FNO", "GTT", "FNO/GTT"),
    ("FNO", "OCO", "FNO/OCO"),
];

/// The code `code` stands for, when it is one of a book of triggers.
pub(super) fn book(code: &str) -> Option<&'static str> {
    BOOKS
        .iter()
        .find(|(_, _, known)| *known == code)
        .map(|(_, _, known)| *known)
}

/// One read of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Month {
    pub segment: &'static str,
    kind: &'static str,
    pub code: &'static str,
    from: Date,
    to: Date,
}

impl Month {
    pub fn query(&self) -> [(&'static str, String); 4] {
        [
            ("smart_order_type", self.kind.to_owned()),
            ("status", "ACTIVE".to_owned()),
            ("start_date_time", format!("{}T00:00:00", self.from)),
            ("end_date_time", format!("{}T23:59:59", self.to)),
        ]
    }
}

/// The months before the last one that may still hold a trigger.
#[derive(Debug, Clone)]
pub(super) struct Older {
    /// Those a trigger rests in.
    held: Vec<Month>,
    /// Those not read yet, the newest first.
    unread: Vec<Month>,
}

/// Every book over the month that ended `back` months before `today`.
fn months(today: Date, back: i64) -> impl Iterator<Item = Month> {
    let to = today.saturating_sub(Duration::days(back.saturating_mul(MONTH)));
    let from = to.saturating_sub(Duration::days(MONTH.saturating_sub(1)));
    BOOKS.into_iter().map(move |(segment, kind, code)| Month {
        segment,
        kind,
        code,
        from,
        to,
    })
}

impl Older {
    pub fn new(today: Date) -> Self {
        Self {
            held: Vec::new(),
            unread: (1..=OLDER).flat_map(|back| months(today, back)).collect(),
        }
    }

    /// What to read at this look, the last month first.
    pub fn next(&self, today: Date) -> Vec<Month> {
        months(today, 0)
            .chain(self.held.iter().copied())
            .chain(self.unread.iter().take(TURN).copied())
            .collect()
    }

    /// Notes that `month` was read, and whether a trigger rests in it.
    pub fn read(&mut self, month: Month, holds: bool, today: Date) {
        self.unread.retain(|other| *other != month);
        self.held.retain(|other| *other != month);
        if holds && !months(today, 0).any(|last| last == month) {
            self.held.push(month);
        }
    }

    /// Whether every month was read.
    pub fn done(&self) -> bool {
        self.unread.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn a_year_is_read_without_a_gap_or_a_day_twice() {
        let today = date!(2026 - 12 - 28);
        let mut older = Older::new(today);
        let mut read: Vec<Month> = Vec::new();
        while !older.done() {
            let next = older.next(today);
            assert!(next.len() <= TURN + BOOKS.len());
            for month in next {
                older.read(month, false, today);
                if !read.contains(&month) {
                    read.push(month);
                }
            }
        }
        for (_, _, code) in BOOKS {
            let mut book: Vec<_> = read.iter().filter(|month| month.code == code).collect();
            book.sort_by_key(|month| month.from);
            assert_eq!(book.last().map(|month| month.to), Some(today));
            assert!(book.iter().all(|m| m.to - m.from == Duration::days(27)));
            assert!(
                book.windows(2)
                    .all(|pair| pair[0].to + Duration::days(1) == pair[1].from)
            );
            assert!(today - book[0].from > Duration::days(365));
        }
    }

    #[test]
    fn a_month_with_a_trigger_is_read_again_until_it_is_empty() {
        let today = date!(2026 - 12 - 28);
        let mut older = Older::new(today);
        let month = older.unread[0];
        older.read(month, true, today);
        assert!(older.next(today).contains(&month));
        older.read(month, false, today);
        assert!(!older.next(today).contains(&month));
    }
}
