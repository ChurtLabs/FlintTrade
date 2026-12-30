//! Each share's highest and lowest price in a year, from NSE's daily
//! `content/CM_52_wk_High_low_DDMMYYYY.csv`.
//!
//! The file is made in the morning for the session it is named by, and its
//! prices end with the session before. NSE adjusts them for splits, bonuses
//! and rights, sometimes a session late, and not for demergers. A share with
//! no price for a year has `-`.

use std::collections::BTreeMap;

use time::Date;
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;

use crate::Decimal;
use crate::orders::nse_daily::{DailyFault, DailyFileError, fields, lines, refuse};

const DAY: &[BorrowedFormatItem<'_>] = format_description!("[day]-[month repr:short]-[year]");
const HEADER: [&str; 6] = [
    "SYMBOL",
    "SERIES",
    "Adjusted_52_Week_High",
    "52_Week_High_Date",
    "Adjusted_52_Week_Low",
    "52_Week_Low_DT",
];

/// A share's highest and lowest price in a year.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YearRange {
    /// The highest.
    pub high: Decimal,
    /// The lowest.
    pub low: Decimal,
}

/// Reads the file: the session it is for, and each share's range by its
/// code. A share without one is left out.
///
/// # Errors
///
/// A [`DailyFileError`] naming the first line that does not fit.
pub fn from_nse(text: &str) -> Result<(Date, BTreeMap<String, YearRange>), DailyFileError> {
    let mut rows = lines(text);
    let header = refuse(DailyFault::BadHeader, 1);
    let _disclaimer = rows.next().ok_or(header)?;
    let (_, day) = rows.next().ok_or(header)?;
    let day = day
        .trim_matches('"')
        .strip_prefix("Effective for ")
        .and_then(|day| Date::parse(day.trim(), DAY).ok())
        .ok_or(refuse(DailyFault::BadHeader, 2))?;
    let (mut last, names) = rows.next().ok_or(refuse(DailyFault::BadHeader, 2))?;
    if fields(names) != HEADER {
        return Err(refuse(DailyFault::BadHeader, last));
    }
    let mut ranges = BTreeMap::new();
    for (number, line) in rows {
        last = number;
        let bad = refuse(DailyFault::BadRow, number);
        let fields = fields(line);
        let [symbol, _, high, _, low, _] = fields[..] else {
            return Err(bad);
        };
        if symbol.is_empty() {
            return Err(bad);
        }
        if high == "-" && low == "-" {
            continue;
        }
        let (Ok(high), Ok(low)) = (high.parse(), low.parse()) else {
            return Err(bad);
        };
        if low <= Decimal::ZERO || high < low {
            return Err(bad);
        }
        let range = YearRange { high, low };
        if ranges.insert(symbol.to_ascii_uppercase(), range).is_some() {
            return Err(refuse(DailyFault::DuplicateSymbol, number));
        }
    }
    if ranges.is_empty() {
        return Err(refuse(DailyFault::NoRows, last));
    }
    Ok((day, ranges))
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    const HEAD: &str = "\"Disclaimer - adjusted, see bhavcopy.\"\n\"Effective for 30-Dec-2026\"\n\
        \"SYMBOL\",\"SERIES\",\"Adjusted_52_Week_High\",\"52_Week_High_Date\",\"Adjusted_52_Week_Low\",\"52_Week_Low_DT\"\n";
    const ROW: &str =
        "\"20MICRONS\",\"EQ\",\"    233.53\",\"26-AUG-2026\",\"    .64\",\"30-MAR-2026\"";

    #[test]
    fn reads_the_ranges_and_leaves_out_shares_without_one() {
        let none = "\"1STCUS$\",\"EQ\",\"-\",\"-\",\"-\",\"-\"";
        let (day, ranges) = from_nse(&format!("{HEAD}{none}\n{ROW}\n")).expect("reads");
        assert_eq!(day, date!(2026 - 12 - 30));
        let range = YearRange {
            high: Decimal::new(23_353, 2),
            low: Decimal::new(64, 2),
        };
        assert_eq!(
            ranges.into_iter().collect::<Vec<_>>(),
            [("20MICRONS".to_owned(), range)]
        );
    }

    #[test]
    fn a_file_that_does_not_fit_is_refused_whole() {
        let refused = |text: &str| from_nse(text).expect_err("refused");
        assert_eq!(refused("<html>").fault, DailyFault::BadHeader);
        assert_eq!(refused(HEAD).fault, DailyFault::NoRows);
        let dated = HEAD.replace("30-Dec", "30/12");
        assert_eq!(refused(&format!("{dated}{ROW}")).line, 2);
        let twice = refused(&format!("{HEAD}{ROW}\n{ROW}"));
        assert_eq!((twice.fault, twice.line), (DailyFault::DuplicateSymbol, 5));
        for bad in [
            ROW.replace(".64", "-"),
            ROW.replace(".64", "0"),
            ROW.replace(".64", "300"),
            ROW.replace(",\"30-MAR-2026\"", ""),
        ] {
            let error = refused(&format!("{HEAD}{bad}"));
            assert_eq!((error.fault, error.line), (DailyFault::BadRow, 4), "{bad}");
        }
    }
}
