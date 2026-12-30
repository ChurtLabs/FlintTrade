//! NSE's daily files on shares: each share's price band and the
//! surveillance measures it is under.
//!
//! Two public files, one of each a day:
//!
//! - `content/equities/sec_list_DDMMYYYY.csv`: `Symbol,Series,Security
//!   Name,Band,Remarks`. The band is a percentage of the last close, or `No
//!   Band` for shares with futures and options and for many exchange-traded
//!   funds, so `No Band` does not say that a share has futures and options.
//! - `content/cm/REG1_INDDDMMYY.csv`: 63 columns of codes, laid out in
//!   NSE/SURV/65097 of 14 November 2024. A code of 100 means the share is not
//!   under that measure.
//!
//! The date in each name is the evening NSE made the file. It holds for the
//! next trading day, so a trading day needs the previous session's files. A
//! few symbols with a band are not in the surveillance file, and that is
//! normal.
//!
//! The day's F&O ban (`fo_secban.csv`) is read by the engine and the largest
//! order sizes by [`super::freeze::parse_nse_freeze_file`].
//!
//! Nothing here fetches a file. A file that does not fit its layout is
//! refused whole, so a changed column is never read as "no measure".

use std::collections::BTreeMap;

use super::round_paise;
use crate::Decimal;

crate::codes::codes! {
    /// Why a daily file was refused.
    DailyFault, "daily file fault" {
        /// The first line is not the header the file has.
        BadHeader => "bad_header",
        /// A line with the wrong number of fields, or a value outside the
        /// layout.
        BadRow => "bad_row",
        /// A share listed twice.
        DuplicateSymbol => "duplicate_symbol",
        /// A header and nothing under it.
        NoRows => "no_rows",
    }
}

/// A refused file, and the first line that did not fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyFileError {
    /// What was wrong.
    pub fault: DailyFault,
    /// The line, counting the header as 1.
    pub line: usize,
}

pub(crate) const fn refuse(fault: DailyFault, line: usize) -> DailyFileError {
    DailyFileError { fault, line }
}

/// A line's fields: split at commas outside double quotes, trimmed.
pub(crate) fn fields(line: &str) -> Vec<&str> {
    let mut quoted = false;
    line.split(|c| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ',' && !quoted
    })
    .map(|field| field.trim().trim_matches('"').trim())
    .collect()
}

/// The numbered lines that are not blank.
pub(crate) fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty())
}

fn header_starts(found: &[&str], wanted: &[&str]) -> bool {
    found.len() >= wanted.len()
        && found
            .iter()
            .zip(wanted)
            .all(|(found, wanted)| found.eq_ignore_ascii_case(wanted))
}

/// How far a share may move in a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    /// This percentage of the last close, up or down.
    Percent(u8),
    /// No fixed band.
    None,
}

impl Band {
    /// The lowest and highest price of the day from the last close, before
    /// the exchange rounds them to the share's price step. `None` with no
    /// band, or a close that is not a price.
    #[must_use]
    pub fn range(self, last_close: Decimal) -> Option<(Decimal, Decimal)> {
        let Self::Percent(pct) = self else {
            return None;
        };
        if last_close <= Decimal::ZERO {
            return None;
        }
        let move_by = last_close
            .checked_mul(Decimal::from(pct))?
            .checked_div(Decimal::ONE_HUNDRED)?;
        Some((
            round_paise(last_close.checked_sub(move_by)?),
            round_paise(last_close.checked_add(move_by)?),
        ))
    }
}

/// The series an ordinary share trades in, the usual one first. A share is
/// in one of them at a time; warrants, partly paid shares and the like have
/// others.
const SHARE_SERIES: [&str; 7] = ["EQ", "BE", "BZ", "SM", "ST", "SZ", "IT"];

/// The series settled by delivery only.
const DELIVERY_ONLY: [&str; 4] = ["BE", "BZ", "ST", "SZ"];

/// One day's price bands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceBands(BTreeMap<(String, String), Band>);

const BAND_HEADER: [&str; 5] = ["Symbol", "Series", "Security Name", "Band", "Remarks"];

impl PriceBands {
    /// Reads `sec_list_DDMMYYYY.csv`.
    ///
    /// # Errors
    ///
    /// A [`DailyFileError`] naming the first line that does not fit.
    pub fn from_nse(text: &str) -> Result<Self, DailyFileError> {
        let mut rows = lines(text);
        let (mut last, header) = rows.next().ok_or(refuse(DailyFault::BadHeader, 1))?;
        let header = fields(header);
        if header.len() != BAND_HEADER.len() || !header_starts(&header, &BAND_HEADER) {
            return Err(refuse(DailyFault::BadHeader, last));
        }
        let mut bands = BTreeMap::new();
        for (number, line) in rows {
            last = number;
            let bad = refuse(DailyFault::BadRow, number);
            let fields = fields(line);
            let [symbol, series, _, band, _] = fields.as_slice() else {
                return Err(bad);
            };
            if symbol.is_empty() || series.is_empty() {
                return Err(bad);
            }
            let band = if band.eq_ignore_ascii_case("No Band") {
                Band::None
            } else {
                match band.parse::<u8>() {
                    Ok(pct @ 1..=100) => Band::Percent(pct),
                    _ => return Err(bad),
                }
            };
            let key = (symbol.to_ascii_uppercase(), series.to_ascii_uppercase());
            if bands.insert(key, band).is_some() {
                return Err(refuse(DailyFault::DuplicateSymbol, number));
            }
        }
        if bands.is_empty() {
            return Err(refuse(DailyFault::NoRows, last));
        }
        Ok(Self(bands))
    }

    /// The band of `symbol` in `series`; `None` when it is not listed.
    #[must_use]
    pub fn band(&self, symbol: &str, series: &str) -> Option<Band> {
        let key = (symbol.to_ascii_uppercase(), series.to_ascii_uppercase());
        self.0.get(&key).copied()
    }

    /// The band of the share `symbol`, in whichever share series it trades.
    #[must_use]
    pub fn share(&self, symbol: &str) -> Option<Band> {
        SHARE_SERIES
            .iter()
            .find_map(|series| self.band(symbol, series))
    }
}

/// The surveillance measures one share is under, by stage.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Measures {
    /// Graded surveillance (GSM): stage 0 to 4, or 6.
    pub gsm: Option<u8>,
    /// Long-term additional surveillance (ASM): stage 1 to 4.
    pub long_term_asm: Option<u8>,
    /// Short-term additional surveillance (ASM): stage 1 or 2.
    pub short_term_asm: Option<u8>,
    /// Enhanced surveillance of small companies (ESM): stage 1 or 2.
    pub esm: Option<u8>,
    /// Insolvency: 0 announced, 1 or 2 the stage.
    pub insolvency: Option<u8>,
    /// The share's series settles by delivery only, so it can't be traded
    /// intraday.
    pub delivery_only: bool,
}

impl Measures {
    /// Whether any staged measure applies.
    #[must_use]
    pub fn under_surveillance(&self) -> bool {
        [
            self.gsm,
            self.long_term_asm,
            self.short_term_asm,
            self.esm,
            self.insolvency,
        ]
        .iter()
        .any(Option::is_some)
    }
}

/// One day's surveillance list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Surveillance(BTreeMap<String, Measures>);

const SURVEILLANCE_COLUMNS: usize = 63;
const SURVEILLANCE_HEADER: [&str; 7] = [
    "ScripCode",
    "Symbol",
    "Nse Exclusive",
    "Status",
    "Series",
    "GSM",
    "Long_Term_Additional_Surveillance_Measure (Long Term ASM)",
];

/// A stage code: 100 is no measure, and one outside `stages` does not fit.
fn stage(code: &str, stages: &[u8]) -> Option<Option<u8>> {
    match code.parse::<u8>().ok()? {
        100 => Some(None),
        found => stages.contains(&found).then_some(Some(found)),
    }
}

impl Surveillance {
    /// Reads `REG1_INDDDMMYY.csv`.
    ///
    /// # Errors
    ///
    /// A [`DailyFileError`] naming the first line that does not fit.
    pub fn from_nse(text: &str) -> Result<Self, DailyFileError> {
        let mut rows = lines(text);
        let (mut last, header) = rows.next().ok_or(refuse(DailyFault::BadHeader, 1))?;
        let header = fields(header);
        if header.len() != SURVEILLANCE_COLUMNS || !header_starts(&header, &SURVEILLANCE_HEADER) {
            return Err(refuse(DailyFault::BadHeader, last));
        }
        let mut shares = BTreeMap::new();
        for (number, line) in rows {
            last = number;
            let bad = refuse(DailyFault::BadRow, number);
            let fields = fields(line);
            if fields.len() != SURVEILLANCE_COLUMNS || fields[1].is_empty() || fields[4].is_empty()
            {
                return Err(bad);
            }
            // The layout's columns count from 1.
            let code = |column: usize, stages: &[u8]| stage(fields[column - 1], stages).ok_or(bad);
            let series = fields[4].to_ascii_uppercase();
            let measures = Measures {
                gsm: code(6, &[0, 1, 2, 3, 4, 6])?,
                long_term_asm: code(7, &[1, 2, 3, 4])?,
                insolvency: code(9, &[0, 1, 2])?,
                short_term_asm: code(10, &[1, 2])?,
                esm: code(19, &[1, 2])?,
                delivery_only: DELIVERY_ONLY.contains(&series.as_str()),
            };
            let symbol = fields[1].to_ascii_uppercase();
            if shares.insert(symbol, measures).is_some() {
                return Err(refuse(DailyFault::DuplicateSymbol, number));
            }
        }
        if shares.is_empty() {
            return Err(refuse(DailyFault::NoRows, last));
        }
        Ok(Self(shares))
    }

    /// The measures `symbol` is under; `None` when the file does not list it.
    #[must_use]
    pub fn share(&self, symbol: &str) -> Option<&Measures> {
        self.0.get(&symbol.to_ascii_uppercase())
    }
}
