//! How much of each share's trading was delivered, from NSE's daily
//! `products/content/sec_bhavdata_full_DDMMYYYY.csv`.
//!
//! The rest was bought and sold the same day. A `-` means NSE gives no
//! figure, which is not zero. On a holiday NSE can send the last session's
//! file under the holiday's name, so the day is read from inside.

use time::Date;
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;

use crate::orders::nse_daily::{DailyFault, DailyFileError, fields, lines, refuse};

const DAY: &[BorrowedFormatItem<'_>] = format_description!("[day]-[month repr:short]-[year]");
const HEADER: [&str; 15] = [
    "SYMBOL",
    "SERIES",
    "DATE1",
    "PREV_CLOSE",
    "OPEN_PRICE",
    "HIGH_PRICE",
    "LOW_PRICE",
    "LAST_PRICE",
    "CLOSE_PRICE",
    "AVG_PRICE",
    "TTL_TRD_QNTY",
    "TURNOVER_LACS",
    "NO_OF_TRADES",
    "DELIV_QTY",
    "DELIV_PER",
];

/// One share's trading on a day, in one series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    /// Its code on NSE.
    pub symbol: String,
    /// The series it traded in.
    pub series: String,
    /// The shares traded.
    pub traded: u64,
    /// The shares delivered; `None` when NSE gives no figure.
    pub delivered: Option<u64>,
}

/// Reads the file: the day it is of, and its rows.
///
/// # Errors
///
/// A [`DailyFileError`] naming the first line that does not fit. A file with
/// two days in it, or more delivered than traded, does not.
pub fn from_nse(text: &str) -> Result<(Date, Vec<Delivery>), DailyFileError> {
    let mut rows = lines(text);
    let (mut last, header) = rows.next().ok_or(refuse(DailyFault::BadHeader, 1))?;
    if fields(header) != HEADER {
        return Err(refuse(DailyFault::BadHeader, last));
    }
    let mut day = None;
    let mut found = Vec::new();
    for (number, line) in rows {
        last = number;
        let bad = refuse(DailyFault::BadRow, number);
        let fields = fields(line);
        if fields.len() != HEADER.len() || fields[0].is_empty() || fields[1].is_empty() {
            return Err(bad);
        }
        let on = Date::parse(fields[2], DAY).map_err(|_| bad)?;
        if *day.get_or_insert(on) != on {
            return Err(bad);
        }
        let traded = fields[10].parse().map_err(|_| bad)?;
        let delivered = match fields[13] {
            "-" => None,
            quantity => Some(quantity.parse().map_err(|_| bad)?),
        };
        if delivered.is_some_and(|delivered| delivered > traded) {
            return Err(bad);
        }
        found.push(Delivery {
            symbol: fields[0].to_ascii_uppercase(),
            series: fields[1].to_ascii_uppercase(),
            traded,
            delivered,
        });
    }
    let day = day.ok_or(refuse(DailyFault::NoRows, last))?;
    Ok((day, found))
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    fn file(rows: &[&str]) -> String {
        format!("{}\n{}\n", HEADER.join(", "), rows.join("\n"))
    }

    const EQ: &str = "20MICRONS, EQ, 28-Dec-2026, 167.17, 166.50, 167.10, 160.01, 160.02, 160.79, 162.39, 51394, 83.46, 2053, 32209, 62.67";
    const NO_FIGURE: &str = "21STCENMGM, BE, 28-Dec-2026, 50.96, 48.50, 53.25, 48.45, 51.85, 51.85, 49.03, 4423, 2.17, 106, -, -";

    #[test]
    fn a_missing_figure_is_not_zero() {
        let (day, rows) = from_nse(&file(&[EQ, NO_FIGURE])).expect("reads");
        assert_eq!(day, date!(2026 - 12 - 28));
        assert_eq!(rows[0].symbol, "20MICRONS");
        assert_eq!((rows[0].traded, rows[0].delivered), (51394, Some(32209)));
        assert_eq!((rows[1].series.as_str(), rows[1].delivered), ("BE", None));
    }

    #[test]
    fn a_file_that_does_not_fit_is_refused_whole() {
        let refused = |text: &str| from_nse(text).expect_err("refused");
        assert_eq!(refused("<html>").fault, DailyFault::BadHeader);
        assert_eq!(refused(&file(&[])).fault, DailyFault::NoRows);
        for bad in [
            EQ.replace("28-Dec-2026", "25-Dec-2026"),
            EQ.replace("28-Dec-2026", "28/12/2026"),
            EQ.replace("32209", "51395"),
            EQ.replace("32209", ""),
            EQ.replace("51394", "-"),
            EQ.replace(", 62.67", ""),
        ] {
            let error = refused(&file(&[NO_FIGURE, &bad]));
            assert_eq!((error.fault, error.line), (DailyFault::BadRow, 3), "{bad}");
        }
    }
}
