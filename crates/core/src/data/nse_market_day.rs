//! How a whole day went on NSE: how many shares rose and fell, and where
//! each index closed, from `pdDDMMYYYY.csv` in its daily
//! `archives/equities/bhavcopy/pr/PRDDMMYY.zip`.
//!
//! The file lists the indices first, India VIX among them, then shares,
//! bonds and the rest under headings of their own. Exchange-traded funds are
//! the last part: they follow an index or a metal, so they are not counted
//! with the shares.

use std::collections::HashSet;

use crate::Decimal;
use crate::orders::nse_daily::{DailyFault, DailyFileError, fields, lines, refuse};

const HEADER: [&str; 16] = [
    "MKT",
    "SERIES",
    "SYMBOL",
    "SECURITY",
    "PREV_CL_PR",
    "OPEN_PRICE",
    "HIGH_PRICE",
    "LOW_PRICE",
    "CLOSE_PRICE",
    "NET_TRDVAL",
    "NET_TRDQTY",
    "IND_SEC",
    "CORP_IND",
    "TRADES",
    "HI_52_WK",
    "LO_52_WK",
];
/// The heading over the exchange-traded funds.
const FUNDS: &str = "EXCHANGE TRADED FUND";
/// The series ordinary shares trade in.
const SHARES: [&str; 6] = ["EQ", "BE", "BZ", "SM", "ST", "SZ"];

/// One index's day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDay {
    /// Its name as NSE writes it: `Nifty Bank`.
    pub name: String,
    /// The close before.
    pub previous: Decimal,
    /// Its close.
    pub close: Decimal,
}

/// One share's day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareDay {
    /// Its code on NSE.
    pub symbol: String,
    /// The close before, not adjusted for a split.
    pub previous: Decimal,
    /// The day's highest price.
    pub high: Decimal,
    /// The day's lowest.
    pub low: Decimal,
    /// The close.
    pub close: Decimal,
    /// The highest price of the year, this day included.
    pub year_high: Decimal,
    /// The lowest.
    pub year_low: Decimal,
}

/// The whole market's day.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarketDay {
    /// The indices, in NSE's order.
    pub indices: Vec<IndexDay>,
    /// The shares that traded.
    pub shares: Vec<ShareDay>,
}

/// How many shares went which way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Breadth {
    /// Above the close before.
    pub up: usize,
    /// Below it.
    pub down: usize,
    /// At it.
    pub same: usize,
    /// At the highest price of the year during the day.
    pub year_highs: usize,
    /// At the lowest.
    pub year_lows: usize,
}

impl Breadth {
    /// Counts one share's close, or last price, against the close before.
    pub fn count(&mut self, previous: Decimal, close: Decimal) {
        match close.cmp(&previous) {
            std::cmp::Ordering::Greater => self.up += 1,
            std::cmp::Ordering::Less => self.down += 1,
            std::cmp::Ordering::Equal => self.same += 1,
        }
    }
}

impl MarketDay {
    /// Counts the shares, without those of `changed`: a share that split has
    /// a new price, and did not fall.
    #[must_use]
    pub fn breadth(&self, changed: &HashSet<String>) -> Breadth {
        let mut found = Breadth::default();
        for share in &self.shares {
            if changed.contains(&share.symbol) {
                continue;
            }
            found.count(share.previous, share.close);
            found.year_highs += usize::from(share.high >= share.year_high);
            found.year_lows += usize::from(share.low <= share.year_low);
        }
        found
    }
}

/// Reads the file. The day is only in its name.
///
/// # Errors
///
/// A [`DailyFileError`] naming the first line that does not fit.
pub fn from_nse(text: &str) -> Result<MarketDay, DailyFileError> {
    let mut rows = lines(text);
    let (mut last, header) = rows.next().ok_or(refuse(DailyFault::BadHeader, 1))?;
    if fields(header) != HEADER {
        return Err(refuse(DailyFault::BadHeader, last));
    }
    let mut found = MarketDay::default();
    for (number, line) in rows {
        last = number;
        let bad = refuse(DailyFault::BadRow, number);
        let fields = fields(line);
        if fields.len() != HEADER.len() {
            return Err(bad);
        }
        let figure = |at: usize| fields[at].parse::<Decimal>().map_err(|_| bad);
        match fields[0] {
            "" if fields[3] == FUNDS => break,
            "Y" => {
                let (previous, close) = (figure(4)?, figure(8)?);
                // One made that day has no close before.
                if previous > Decimal::ZERO && close > Decimal::ZERO {
                    found.indices.push(IndexDay {
                        name: fields[3].to_owned(),
                        previous,
                        close,
                    });
                }
            }
            "N" if SHARES.contains(&fields[1]) => {
                let share = ShareDay {
                    symbol: fields[2].to_ascii_uppercase(),
                    previous: figure(4)?,
                    high: figure(6)?,
                    low: figure(7)?,
                    close: figure(8)?,
                    year_high: figure(14)?,
                    year_low: figure(15)?,
                };
                if share.symbol.is_empty() {
                    return Err(bad);
                }
                // On its first day a share has no close before.
                if share.previous > Decimal::ZERO && share.close > Decimal::ZERO {
                    found.shares.push(share);
                }
            }
            _ => {}
        }
    }
    if found.shares.is_empty() || found.indices.is_empty() {
        return Err(refuse(DailyFault::NoRows, last));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "\
MKT,SERIES,SYMBOL,SECURITY,PREV_CL_PR,OPEN_PRICE,HIGH_PRICE,LOW_PRICE,CLOSE_PRICE,NET_TRDVAL,NET_TRDQTY,IND_SEC,CORP_IND,TRADES,HI_52_WK,LO_52_WK
Y, , ,Nifty Bank,  100.50, 101.00, 102.00, 99.00, 101.25,0.00,0,Y, ,0,  110.00, 90.00
Y, , ,India VIX,12.0000,12.0000,13.0000,11.0000,12.6000,0,0,Y, ,0,20.0000,8.0000
Y, , ,Made Today,0.00,1,1,1,1,0,0,Y, ,0,0,0
 , , , , , , , , , , , , , , ,\x20
 , , ,NIFTY 50 Sec, , , , , , , , , , , ,\x20
N,EQ,AAA,A LTD, 100.00, 100.00, 120.00, 99.00, 110.00, 5,5,Y, ,5, 120.00, 50.00
N,BE,BBB,B LTD, 100.00, 100.00, 101.00, 80.00, 90.00, 5,5,N, ,5, 130.00, 80.00
N,SM,CCC,C LTD, 10.00, 10.00, 10.00, 10.00, 10.00, 5,5,N, ,5, 13.00, 8.00
N,EQ,SPLIT,S LTD, 100.00, 20.00, 20.00, 19.00, 20.00, 5,5,N,Y,5, 130.00, 19.00
N,EQ,NEW,N LTD, 0.00, 20.00, 20.00, 19.00, 20.00, 5,5,N, ,5, 20.00, 19.00
N,GS,BOND,GOI, 100.00, 20.00, 20.00, 19.00, 20.00, 5,5,N, ,5, 130.00, 19.00
 , , ,EXCHANGE TRADED FUND, , , , , , , , , , , ,\x20
N,EQ,GOLDBEES,F, 100.00, 20.00, 20.00, 19.00, 20.00, 5,5,N, ,5, 130.00, 19.00
";

    #[test]
    fn counts_shares_and_leaves_out_bonds_funds_and_splits() {
        let day = from_nse(FILE).expect("reads");
        let changed = HashSet::from(["SPLIT".to_owned()]);
        assert_eq!(
            day.breadth(&changed),
            Breadth {
                up: 1,
                down: 1,
                same: 1,
                year_highs: 1,
                year_lows: 1,
            }
        );
        let codes: Vec<_> = day.shares.iter().map(|of| of.symbol.as_str()).collect();
        assert_eq!(codes, ["AAA", "BBB", "CCC", "SPLIT"]);
    }

    #[test]
    fn reads_the_indices_with_a_close_before() {
        let day = from_nse(FILE).expect("reads");
        let names: Vec<_> = day.indices.iter().map(|of| of.name.as_str()).collect();
        assert_eq!(names, ["Nifty Bank", "India VIX"]);
        assert_eq!(day.indices[1].close, Decimal::new(126, 1));
    }

    #[test]
    fn a_file_that_does_not_fit_is_refused_whole() {
        let refused = |text: &str| from_nse(text).expect_err("refused");
        assert_eq!(refused("<html>").fault, DailyFault::BadHeader);
        let head = FILE.lines().next().expect("header");
        assert_eq!(refused(head).fault, DailyFault::NoRows);
        let bad = refused(&FILE.replace(" 110.00, 5,5,Y", " x, 5,5,Y"));
        assert_eq!((bad.fault, bad.line), (DailyFault::BadRow, 7));
        let short = refused(&FILE.replace(",Y, ,5, 120.00, 50.00", ""));
        assert_eq!(short.fault, DailyFault::BadRow);
    }

    /// Reads a real file, which is never kept here: its path is given.
    #[test]
    #[ignore = "needs a downloaded file"]
    #[allow(clippy::print_stdout)]
    fn reads_a_real_file() {
        let path = std::env::var("NSE_PD").expect("NSE_PD");
        let day = from_nse(&std::fs::read_to_string(path).expect("file")).expect("reads");
        println!(
            "{} indices, {:?}",
            day.indices.len(),
            day.breadth(&HashSet::new())
        );
    }
}
