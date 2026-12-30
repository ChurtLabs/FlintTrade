//! How much of each share's trading was delivered, from NSE's daily
//! `products/content/sec_bhavdata_full_DDMMYYYY.csv`.
//!
//! The rest was bought and sold the same day. A `-` means NSE gives no
//! figure, which is not zero. On a holiday NSE can send the last session's
//! file under the holiday's name, so the day is read from inside.
//!
//! The same file has each share's closing price ([`ShareCloses`]).

use std::collections::BTreeMap;

use time::Date;
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;

use crate::Decimal;
use crate::instrument::symbol::normalise_symbol;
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
    each(text, |fields| {
        let traded = fields[10].parse().ok()?;
        let delivered = match fields[13] {
            "-" => None,
            quantity => Some(quantity.parse().ok()?),
        };
        delivered
            .is_none_or(|delivered| delivered <= traded)
            .then(|| Delivery {
                symbol: fields[0].to_ascii_uppercase(),
                series: fields[1].to_ascii_uppercase(),
                traded,
                delivered,
            })
    })
}

/// Reads every row with `read`: the day the file is of, and what it made of
/// each. A row it makes nothing of does not fit.
fn each<T>(
    text: &str,
    read: impl Fn(&[&str]) -> Option<T>,
) -> Result<(Date, Vec<T>), DailyFileError> {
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
        found.push(read(&fields).ok_or(bad)?);
    }
    let day = day.ok_or(refuse(DailyFault::NoRows, last))?;
    Ok((day, found))
}

/// The series ordinary shares trade in, the main one first. The rest of the
/// file is bonds and other things under a company's symbol.
const SHARES: [&str; 6] = ["EQ", "BE", "BZ", "SM", "ST", "SZ"];

/// What each share closed at on a day, by FlintTrade's symbols.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShareCloses(BTreeMap<String, BTreeMap<String, Decimal>>);

impl ShareCloses {
    /// Reads the file: the day it is of, and each share's close.
    ///
    /// # Errors
    ///
    /// As [`from_nse`].
    pub fn from_nse(text: &str) -> Result<(Date, Self), DailyFileError> {
        let (day, rows) = each(text, |fields| {
            let close = fields[8].parse().ok()?;
            (close > Decimal::ZERO).then(|| {
                let symbol = normalise_symbol(fields[0]);
                (symbol, fields[1].to_ascii_uppercase(), close)
            })
        })?;
        let mut closes = Self::default();
        for (symbol, series, close) in rows {
            if SHARES.contains(&series.as_str()) {
                closes.0.entry(symbol).or_default().insert(series, close);
            }
        }
        Ok((day, closes))
    }

    /// The close of `symbol`: of the series it names (`IDEA-BE`), else of
    /// the main one, else of the only one it traded in.
    #[must_use]
    pub fn of(&self, symbol: &str) -> Option<Decimal> {
        if let Some(series) = self.0.get(symbol) {
            let only = || series.values().next().filter(|_| series.len() == 1);
            return series.get(SHARES[0]).or_else(only).copied();
        }
        let (plain, series) = symbol.rsplit_once('-')?;
        self.0.get(plain)?.get(series).copied()
    }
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
    fn a_shares_close_is_of_its_own_series_and_never_a_bonds() {
        let row = |symbol: &str, series: &str, close: &str| {
            EQ.replace("20MICRONS, EQ", &format!("{symbol}, {series}"))
                .replace("160.79", close)
        };
        let rows = [
            row("ITC", "EQ", "400.5"),
            row("ITC", "N1", "1000"),
            row("BAJAJ-AUTO", "EQ", "9000"),
            row("IDEA", "BE", "7.1"),
            row("TWO", "EQ", "10"),
            row("TWO", "BE", "11"),
            row("ODD", "BE", "12"),
            row("ODD", "BZ", "13"),
            row("BOND", "GS", "100"),
        ];
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        let (day, closes) = ShareCloses::from_nse(&file(&rows)).expect("reads");
        assert_eq!(day, date!(2026 - 12 - 28));
        let of = |symbol: &str| closes.of(symbol).map(|close| close.to_string());
        for (symbol, close) in [
            ("ITC", Some("400.5")),
            ("BAJAJ-AUTO", Some("9000")),
            ("IDEA", Some("7.1")),
            ("IDEA-BE", Some("7.1")),
            ("TWO", Some("10")),
            ("TWO-BE", Some("11")),
            ("ODD", None),
            ("ODD-BZ", Some("13")),
            ("BOND", None),
            ("ITC-N1", None),
            ("NONE", None),
        ] {
            assert_eq!(of(symbol).as_deref(), close, "{symbol}");
        }
        for bad in ["-", "0", ""] {
            let error = ShareCloses::from_nse(&file(&[&row("ITC", "EQ", bad)]));
            assert_eq!(error.map_err(|e| e.fault), Err(DailyFault::BadRow));
        }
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
