//! Who holds the open futures and options on NSE, from its daily
//! `content/nsccl/fao_participant_oi_DDMMYYYY.csv`.
//!
//! NSE adds up every member's positions by the kind of trader: clients,
//! Indian funds (`DII`), foreign funds (`FII`) and the members' own (`Pro`).
//! Each figure is a count of contracts. The columns are read by their names,
//! so one NSE moves is never taken for another.

use time::Date;
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;

use crate::orders::nse_daily::{DailyFault, DailyFileError, fields, lines, refuse};

const DAY: &[BorrowedFormatItem<'_>] =
    format_description!("[month repr:short case_sensitive:false] [day padding:none], [year]");

/// How far what was bought and what was sold may be apart, in contracts: NSE
/// rounds each row by itself.
const ROUNDED: u64 = 4;

/// A kind of trader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Who {
    /// Everybody else: people and firms with an account at a broker.
    Client,
    /// Indian funds, banks and insurers.
    Indian,
    /// Foreign funds.
    Foreign,
    /// The brokers' own trades.
    Pro,
}

impl Who {
    /// Every kind, in NSE's order.
    pub const ALL: [Self; 4] = [Self::Client, Self::Indian, Self::Foreign, Self::Pro];

    /// NSE's name for it.
    const fn in_file(self) -> &'static str {
        match self {
            Self::Client => "Client",
            Self::Indian => "DII",
            Self::Foreign => "FII",
            Self::Pro => "Pro",
        }
    }

    /// FlintTrade's code for it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Indian => "indian",
            Self::Foreign => "foreign",
            Self::Pro => "pro",
        }
    }
}

/// What one kind of contract is held as: bought, or sold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sides {
    /// Contracts bought and still open.
    pub long: u64,
    /// Contracts sold and still open.
    pub short: u64,
}

impl Sides {
    /// Bought less sold.
    #[must_use]
    pub fn net(self) -> i64 {
        let of = |count: u64| i64::try_from(count).unwrap_or(i64::MAX);
        of(self.long).saturating_sub(of(self.short))
    }
}

/// What one kind of trader holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    /// Who.
    pub who: Who,
    /// Futures on indices.
    pub index_futures: Sides,
    /// Calls on indices.
    pub index_calls: Sides,
    /// Puts on indices.
    pub index_puts: Sides,
    /// Futures on shares.
    pub share_futures: Sides,
    /// Calls on shares.
    pub share_calls: Sides,
    /// Puts on shares.
    pub share_puts: Sides,
}

/// Reads the file: the day it is of, and what each kind of trader holds.
///
/// # Errors
///
/// A [`DailyFileError`] naming the first line that does not fit. A file with
/// more contracts bought than sold does not: every contract has a buyer and
/// a seller.
pub fn from_nse(text: &str) -> Result<(Date, Vec<Held>), DailyFileError> {
    let mut rows = lines(text);
    let (at, title) = rows.next().ok_or(refuse(DailyFault::BadHeader, 1))?;
    let day = title
        .split_once("as on ")
        .and_then(|(_, day)| Date::parse(day.trim_end_matches([',', '"', ' ']), DAY).ok())
        .ok_or(refuse(DailyFault::BadHeader, at))?;
    let (mut last, header) = rows.next().ok_or(refuse(DailyFault::BadHeader, at))?;
    let names = fields(header);
    let column = |name: &str| {
        let mut found = (0..names.len()).filter(|&at| names[at].eq_ignore_ascii_case(name));
        let at = found.next().filter(|_| found.next().is_none());
        at.ok_or(refuse(DailyFault::BadHeader, last))
    };
    let who = column("Client Type")?;
    let sides = |of: &str| {
        Ok((
            column(&format!("{of} Long"))?,
            column(&format!("{of} Short"))?,
        ))
    };
    let columns = [
        sides("Future Index")?,
        sides("Option Index Call")?,
        sides("Option Index Put")?,
        sides("Future Stock")?,
        sides("Option Stock Call")?,
        sides("Option Stock Put")?,
    ];
    let mut found: Vec<Held> = Vec::new();
    for (number, line) in rows {
        last = number;
        let bad = refuse(DailyFault::BadRow, number);
        let fields = fields(line);
        let name = fields.get(who).copied().ok_or(bad)?;
        let Some(who) = Who::ALL
            .into_iter()
            .find(|who| who.in_file().eq_ignore_ascii_case(name))
        else {
            continue;
        };
        if found.iter().any(|held| held.who == who) {
            return Err(refuse(DailyFault::DuplicateSymbol, number));
        }
        let count = |at: usize| fields.get(at).and_then(|text| text.parse().ok()).ok_or(bad);
        let mut held = [Sides::default(); 6];
        for (held, (long, short)) in held.iter_mut().zip(columns) {
            *held = Sides {
                long: count(long)?,
                short: count(short)?,
            };
        }
        let [
            index_futures,
            index_calls,
            index_puts,
            share_futures,
            share_calls,
            share_puts,
        ] = held;
        found.push(Held {
            who,
            index_futures,
            index_calls,
            index_puts,
            share_futures,
            share_calls,
            share_puts,
        });
    }
    if found.len() != Who::ALL.len() {
        return Err(refuse(DailyFault::NoRows, last));
    }
    let even = |of: fn(&Held) -> Sides| {
        let all = |side: fn(Sides) -> u64| found.iter().map(|held| side(of(held))).sum::<u64>();
        all(|sides| sides.long).abs_diff(all(|sides| sides.short)) <= ROUNDED
    };
    let parts: [fn(&Held) -> Sides; 6] = [
        |held| held.index_futures,
        |held| held.index_calls,
        |held| held.index_puts,
        |held| held.share_futures,
        |held| held.share_calls,
        |held| held.share_puts,
    ];
    if !parts.into_iter().all(even) {
        return Err(refuse(DailyFault::BadRow, last));
    }
    Ok((day, found))
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    const FILE: &str = "\
\"\"Participant wise Open Interest (no. of contracts) in Equity Derivatives as on Dec 29, 2026\"\",,,,,,,,,,,,,,
Client Type,Future Index Long,Future Index Short,Future Stock Long,Future Stock Short\t,Option Index Call Long,Option Index Put Long,Option Index Call Short,Option Index Put Short,Option Stock Call Long,Option Stock Put Long,Option Stock Call Short,Option Stock Put Short,Total Long Contracts\t,Total Short Contracts
Client,70,20,5,5,40,30,10,20,1,1,1,1,0,0
DII,10,10,5,5,0,10,0,0,1,1,1,1,0,0
FII,10,50,5,5,10,20,30,40,1,1,1,1,0,0
Pro,10,20,5,5,10,20,20,20,1,1,1,1,0,0
TOTAL,100,100,20,20,60,80,60,80,4,4,4,4,0,0
";

    #[test]
    fn reads_each_column_by_its_name() {
        let (day, held) = from_nse(FILE).expect("reads");
        assert_eq!(day, date!(2026 - 12 - 29));
        let foreign = held[2];
        assert_eq!(foreign.who, Who::Foreign);
        assert_eq!(foreign.index_futures.net(), -40);
        assert_eq!(
            foreign.index_calls,
            Sides {
                long: 10,
                short: 30
            }
        );
        assert_eq!(
            foreign.index_puts,
            Sides {
                long: 20,
                short: 40
            }
        );
        assert_eq!(held[0].index_futures.net(), 50);
    }

    #[test]
    fn a_file_that_does_not_fit_is_refused_whole() {
        let refused = |text: &str| from_nse(text).expect_err("refused").fault;
        assert_eq!(refused("<html>"), DailyFault::BadHeader);
        assert_eq!(
            refused(&FILE.replace("Option Index Put Long", "Something")),
            DailyFault::BadHeader
        );
        assert_eq!(refused(&FILE.replace("Pro,", "Other,")), DailyFault::NoRows);
        assert_eq!(
            refused(&FILE.replace("Pro,", "FII,")),
            DailyFault::DuplicateSymbol
        );
        assert_eq!(
            refused(&FILE.replace("FII,10", "FII,-")),
            DailyFault::BadRow
        );
        // As many are bought as sold.
        assert_eq!(
            refused(&FILE.replace("FII,10", "FII,21")),
            DailyFault::BadRow
        );
        // But each row is rounded by itself.
        assert!(from_nse(&FILE.replace("FII,10", "FII,11")).is_ok());
    }

    /// Reads a real file, which is never kept here: its path is given.
    #[test]
    #[ignore = "needs a downloaded file"]
    #[allow(clippy::print_stdout)]
    fn reads_a_real_file() {
        let path = std::env::var("NSE_PARTICIPANTS").expect("NSE_PARTICIPANTS");
        let file = std::fs::read_to_string(path).expect("file");
        println!("{:#?}", from_nse(&file).expect("reads"));
    }
}
