//! How large each company on NSE is, and what it does.
//!
//! The size is the market capitalisation in rupees, all of the company's
//! shares at the day's close, from `mcapDDMMYYYY.csv` in NSE's daily file of
//! prices and events (`PRDDMMYY.zip`). What it does is NSE's own sector for
//! it, such as Financial Services, from the list of an index's shares
//! (`ind_niftytotalmarket_list.csv`), which NSE changes twice a year. A
//! company in neither is not guessed at.

use std::collections::BTreeMap;

use time::Date;
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;

use crate::Decimal;
use crate::orders::nse_daily::{DailyFault, DailyFileError, fields, lines, refuse};

const DAY: &[BorrowedFormatItem<'_>] =
    format_description!("[day] [month repr:short case_sensitive:false] [year]");

/// Where each of `wanted` is in the header `line`.
fn columns<const N: usize>(line: &str, wanted: [&str; N]) -> Option<[usize; N]> {
    let header = fields(line);
    let mut found = [0; N];
    for (at, name) in wanted.into_iter().enumerate() {
        found[at] = header
            .iter()
            .position(|column| column.eq_ignore_ascii_case(name))?;
    }
    Some(found)
}

/// Reads the day's sizes: the day, and each company's size in rupees by its
/// code. The rows that add others up have no series and are left out.
///
/// # Errors
///
/// A [`DailyFileError`] naming the first line that does not fit.
pub fn sizes(text: &str) -> Result<(Date, BTreeMap<String, Decimal>), DailyFileError> {
    let header = refuse(DailyFault::BadHeader, 1);
    let mut rows = lines(text);
    let (_, names) = rows.next().ok_or(header)?;
    let wanted = ["Trade Date", "Symbol", "Series", "Market Cap(Rs.)"];
    let [day, symbol, series, size] = columns(names, wanted).ok_or(header)?;
    let width = fields(names).len();
    let (mut made, mut sizes) = (None, BTreeMap::new());
    let mut last = 1;
    for (number, line) in rows {
        last = number;
        let bad = refuse(DailyFault::BadRow, number);
        let row = fields(line);
        if row.len() != width {
            return Err(bad);
        }
        if row[series].is_empty() {
            continue;
        }
        let of = Date::parse(row[day], DAY).map_err(|_| bad)?;
        if *made.get_or_insert(of) != of || row[symbol].is_empty() {
            return Err(bad);
        }
        let worth: Decimal = row[size].parse().map_err(|_| bad)?;
        if worth.is_sign_negative() {
            return Err(bad);
        }
        if worth.is_zero() {
            continue;
        }
        // A company can have a second, smaller kind of share.
        let kept = sizes
            .entry(row[symbol].to_ascii_uppercase())
            .or_insert(worth);
        *kept = (*kept).max(worth);
    }
    made.filter(|_| !sizes.is_empty())
        .map(|day| (day, sizes))
        .ok_or(refuse(DailyFault::NoRows, last))
}

/// Reads an index's shares: each company's sector by its code.
///
/// # Errors
///
/// As [`sizes`].
pub fn sectors(text: &str) -> Result<BTreeMap<String, String>, DailyFileError> {
    let header = refuse(DailyFault::BadHeader, 1);
    let mut rows = lines(text);
    let (_, names) = rows.next().ok_or(header)?;
    let [industry, symbol] = columns(names, ["Industry", "Symbol"]).ok_or(header)?;
    let width = fields(names).len();
    let mut sectors = BTreeMap::new();
    let mut last = 1;
    for (number, line) in rows {
        last = number;
        let row = fields(line);
        if row.len() != width || row[symbol].is_empty() || row[industry].is_empty() {
            return Err(refuse(DailyFault::BadRow, number));
        }
        let sector = row[industry].to_owned();
        if sectors
            .insert(row[symbol].to_ascii_uppercase(), sector)
            .is_some()
        {
            return Err(refuse(DailyFault::DuplicateSymbol, number));
        }
    }
    if sectors.is_empty() {
        return Err(refuse(DailyFault::NoRows, last));
    }
    Ok(sectors)
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    const HEAD: &str = "Trade Date,Symbol,Series,Security Name,Category,Last Trade Date,\
        Face Value(Rs.),Issue Size,Close Price/Paid up value(Rs.),Market Cap(Rs.)              \n";
    const ROW: &str = "02 NOV 2026,ITC,EQ,ITC LTD           ,Listed    ,02 NOV 2026,  \
        1.00,  35286502,  163.35,     5763697236.70 \n";

    #[test]
    fn reads_the_sizes_and_leaves_out_the_totals() {
        let small = ROW.replace(",EQ,", ",BE,").replace("5763697236.70", "12");
        let total = "02 NOV 2026,Total     ,  ,      ,     ,      , 0.00, 0, 0.00,478387.75\n";
        let (day, sizes) = self::sizes(&format!("{HEAD}{ROW}{small}{total}")).expect("reads");
        assert_eq!(day, date!(2026 - 11 - 02));
        let size = Decimal::new(576_369_723_670, 2);
        assert_eq!(
            sizes.into_iter().collect::<Vec<_>>(),
            [("ITC".into(), size)]
        );
    }

    #[test]
    fn a_file_of_sizes_that_does_not_fit_is_refused_whole() {
        let refused = |text: &str| sizes(text).expect_err("refused");
        assert_eq!(refused("<html>").fault, DailyFault::BadHeader);
        assert_eq!(refused(HEAD).fault, DailyFault::NoRows);
        let other = ROW.replace("02 NOV 2026,ITC", "03 NOV 2026,TCS");
        for bad in [
            format!("{ROW}{other}"),
            format!("{ROW}{}", ROW.replace("5763697236.70", "-1")),
            format!("{ROW}{}", ROW.replace("5763697236.70", "much")),
            format!("{ROW}{}", ROW.replace(",EQ,", ",")),
        ] {
            let error = refused(&format!("{HEAD}{bad}"));
            assert_eq!((error.fault, error.line), (DailyFault::BadRow, 3), "{bad}");
        }
    }

    #[test]
    fn reads_the_sectors_by_the_names_of_the_columns() {
        let text = "Company Name,Industry,Symbol,Series,ISIN Code\n\
            \"A, B and Co\",Financial Services,AB,EQ,INE000000000\nITC Ltd.,FMCG,ITC,EQ,X\n";
        let found = sectors(text).expect("reads");
        assert_eq!(found["AB"], "Financial Services");
        assert_eq!(found["ITC"], "FMCG");
        let fault = |text: &str| sectors(text).expect_err("refused").fault;
        assert_eq!(
            fault("Company Name,Symbol\nITC,ITC\n"),
            DailyFault::BadHeader
        );
        assert_eq!(
            fault("Industry,Symbol\nFMCG,ITC\nFMCG,ITC"),
            DailyFault::DuplicateSymbol
        );
        assert_eq!(fault("Industry,Symbol\n,ITC\n"), DailyFault::BadRow);
        assert_eq!(fault("Industry,Symbol\n"), DailyFault::NoRows);
    }
}
