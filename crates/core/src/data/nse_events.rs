//! What NSE says each day of companies' dividends, splits, bonuses and board
//! meetings, from its daily `archives/equities/bhavcopy/pr/PRDDMMYY.zip`.
//!
//! Three files of the zip are read:
//!
//! - `bc`, corporate actions. One is listed from a few days before its ex-day
//!   until that day, once per series.
//! - `bm`, board meetings told of that day only, often weeks ahead.
//! - `an`, the day's announcements: some board meetings are only here, and so
//!   is the day a company sent its results in, when the announcement names
//!   them. The figures are not. The files are made at about 17:00, so results
//!   sent in later are in the next session's.
//!
//! A purpose is short free text, so it is kept as written. [`Terms`] says
//! what could be read from it, and leaves out what could not: an amount that
//! is not there is unknown, never zero.

use std::collections::{BTreeMap, BTreeSet};

use time::Date;
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;

use crate::Decimal;
use crate::orders::nse_daily::{DailyFault, DailyFileError, fields, lines, refuse};

const DAY: &[BorrowedFormatItem<'_>] = format_description!("[year]-[month]-[day]");
/// How the files wrote a day until 2025.
const OLD_DAY: &[BorrowedFormatItem<'_>] = format_description!("[day]/[month]/[year]");
const MEETING_DAY: &[BorrowedFormatItem<'_>] =
    format_description!("[day]-[month repr:short case_sensitive:false]-[year]");
const ACTIONS: [&str; 10] = [
    "SERIES",
    "SYMBOL",
    "SECURITY",
    "RECORD_DT",
    "BC_STRT_DT",
    "BC_END_DT",
    "EX_DT",
    "ND_STRT_DT",
    "ND_END_DT",
    "PURPOSE",
];
const MEETINGS: &str = "COMPANY NAME SYMBOL : BM DATE : BM PURPOSE";
/// The series shares and trust units trade in, the usual one first. The rest
/// are bonds, or the same share again.
const SERIES: [&str; 9] = ["EQ", "BE", "BZ", "SM", "ST", "SZ", "IT", "RR", "IV"];
/// Words of an announcement about results that were put off, or were already
/// sent in. An `adjourned` meeting can be one that has since been held.
const NOT_NEW: [&str; 8] = [
    "adjournment",
    "clarification",
    "corrigendum",
    "revised",
    " resubmi",
    " re-submi",
    " re submi",
    " re - submi",
];
/// The most characters kept of a purpose.
const PURPOSE: usize = 400;

crate::codes::codes! {
    /// What an event is.
    EventKind, "event kind" {
        /// A corporate action, such as a dividend; its day is the ex-day.
        Action => "action",
        /// A board meeting; its day is the meeting's.
        Meeting => "meeting",
        /// The company sent its results in; its day is that day.
        Results => "results",
    }
}

/// One thing NSE said of a company.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Event {
    /// The company's code on NSE.
    pub symbol: String,
    /// What it is.
    pub kind: EventKind,
    /// The day it happens; `None` when NSE gives none.
    pub day: Option<Date>,
    /// Whoever holds the share at the end of this day gets what the action
    /// gives.
    pub record_day: Option<Date>,
    /// The day a meeting was first to be held, when it was moved.
    pub moved_from: Option<Date>,
    /// What NSE wrote of it.
    pub purpose: String,
}

impl Event {
    /// Whether it is a board meeting about results.
    #[must_use]
    pub fn is_for_results(&self) -> bool {
        self.kind == EventKind::Meeting
            && self
                .purpose
                .to_ascii_lowercase()
                .contains("financial results")
    }
}

/// Reads one day's three files, each given as its text.
///
/// # Errors
///
/// A [`DailyFileError`] naming the first line of `actions` or `meetings`
/// that does not fit. A day with neither an action nor a meeting reads.
pub fn from_nse(
    day: Date,
    actions: &str,
    meetings: &str,
    announcements: &str,
) -> Result<Vec<Event>, DailyFileError> {
    let mut found = read_actions(actions)?;
    let meetings = read_meetings(meetings)?;
    let told: BTreeSet<_> = meetings
        .iter()
        .map(|meeting| (meeting.symbol.clone(), meeting.day))
        .collect();
    found.extend(meetings);
    found.extend(
        read_announcements(day, announcements)
            .into_iter()
            .filter(|event| !told.contains(&(event.symbol.clone(), event.day))),
    );
    found.sort();
    found.dedup();
    Ok(found)
}

fn read_actions(text: &str) -> Result<Vec<Event>, DailyFileError> {
    let mut rows = lines(text);
    let (at, header) = rows.next().ok_or(refuse(DailyFault::BadHeader, 1))?;
    if fields(header) != ACTIONS {
        return Err(refuse(DailyFault::BadHeader, at));
    }
    // Each company's, from the most usual series it is listed in.
    let mut found: BTreeMap<String, (usize, Vec<Event>)> = BTreeMap::new();
    for (number, line) in rows {
        let bad = refuse(DailyFault::BadRow, number);
        let fields = fields(line);
        if fields.len() < ACTIONS.len() || fields[1].is_empty() {
            return Err(bad);
        }
        let Some(series) = SERIES.iter().position(|series| *series == fields[0]) else {
            continue;
        };
        let day = |text: &str| match text {
            "" => Ok(None),
            text => Date::parse(text, DAY)
                .or_else(|_| Date::parse(text, OLD_DAY))
                .map(Some)
                .map_err(|_| bad),
        };
        let symbol = fields[1].to_ascii_uppercase();
        let event = Event {
            symbol: symbol.clone(),
            kind: EventKind::Action,
            day: day(fields[6])?,
            record_day: day(fields[3])?,
            moved_from: None,
            purpose: tidy(&fields[9..].join(", ")),
        };
        let held = found.entry(symbol).or_insert((series, Vec::new()));
        if series < held.0 {
            *held = (series, Vec::new());
        }
        if series == held.0 {
            held.1.push(event);
        }
    }
    Ok(found.into_values().flat_map(|(_, events)| events).collect())
}

fn read_meetings(text: &str) -> Result<Vec<Event>, DailyFileError> {
    let mut rows = lines(text);
    let (at, header) = rows.next().ok_or(refuse(DailyFault::BadHeader, 1))?;
    if tidy(header) != MEETINGS {
        return Err(refuse(DailyFault::BadHeader, at));
    }
    let mut found: Vec<Event> = Vec::new();
    for (number, line) in rows {
        let Some(event) = meeting(line) else {
            // A purpose can run on over more lines.
            if found.is_empty() {
                return Err(refuse(DailyFault::BadRow, number));
            }
            continue;
        };
        found.push(event);
    }
    Ok(found)
}

/// `Company SYMBOL : 23-JAN-2027 : purpose`.
fn meeting(line: &str) -> Option<Event> {
    let (symbol, rest) = entry(line)?;
    let (day, purpose) = dated(rest)?;
    // A moved meeting is listed under its old day, with the new one inside.
    let moved = purpose
        .split_once(&format!("{symbol} : "))
        .and_then(|(_, rest)| dated(rest))
        .map(|(to, _)| to)
        .filter(|to| *to != day);
    Some(Event {
        symbol: symbol.to_owned(),
        kind: EventKind::Meeting,
        day: Some(moved.unwrap_or(day)),
        record_day: None,
        moved_from: moved.map(|_| day),
        purpose: tidy(purpose),
    })
}

fn read_announcements(on: Date, text: &str) -> Vec<Event> {
    const HELD_ON: &str = "to be held on ";
    lines(text)
        .filter_map(|(_, line)| {
            let (symbol, rest) = entry(line)?;
            let lower = rest.to_ascii_lowercase();
            if !lower.contains("financial result") {
                return None;
            }
            let (kind, day) = if rest.starts_with("Board Meeting Intimation") {
                let (_, held) = rest.split_once(HELD_ON)?;
                let day = Date::parse(held.split(' ').next()?, MEETING_DAY).ok()?;
                (EventKind::Meeting, day)
            } else if rest.starts_with("Outcome of Board Meeting")
                && !NOT_NEW.iter().any(|word| lower.contains(word))
            {
                (EventKind::Results, on)
            } else {
                return None;
            };
            Some(Event {
                symbol: symbol.to_owned(),
                kind,
                day: Some(day),
                record_day: None,
                moved_from: None,
                purpose: tidy(rest),
            })
        })
        .collect()
}

/// The code and the rest of a line that starts `Company SYMBOL : `.
fn entry(line: &str) -> Option<(&str, &str)> {
    let (named, rest) = line.split_once(" : ")?;
    let (company, symbol) = named.trim_end().rsplit_once(' ')?;
    let is_code = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || "&-".contains(c);
    (!company.trim().is_empty() && !symbol.is_empty() && symbol.chars().all(is_code))
        .then_some((symbol, rest))
}

/// The day and the rest of `23-JAN-2027 : purpose`.
fn dated(text: &str) -> Option<(Date, &str)> {
    let (day, rest) = text.split_once(" :")?;
    Some((Date::parse(day.trim(), MEETING_DAY).ok()?, rest.trim()))
}

/// `text` with single spaces, cut to the length kept.
fn tidy(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    words.join(" ").chars().take(PURPOSE).collect()
}

crate::codes::codes! {
    /// What a corporate action does.
    Term, "corporate action term" {
        /// Money for each share.
        Dividend => "dividend",
        /// Money for each unit of a trust.
        Distribution => "distribution",
        /// Each share becomes more of a smaller face value.
        Split => "split",
        /// Shares become fewer of a larger face value.
        Consolidation => "consolidation",
        /// Free shares for those held.
        Bonus => "bonus",
        /// New shares offered to holders at a price.
        Rights => "rights",
        /// The company offers to buy its shares back.
        BuyBack => "buy_back",
        /// The company cancels part of its capital.
        CapitalReduction => "capital_reduction",
        /// Part of the company becomes another one, or it joins one.
        Restructure => "restructure",
        /// A shareholders' meeting.
        ShareholdersMeeting => "shareholders_meeting",
    }
}

/// So many shares held before an action, and how many they are after it. The
/// price of one goes the other way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShareChange {
    /// The shares held before.
    pub before: Decimal,
    /// What they become.
    pub after: Decimal,
}

/// What could be read from a corporate action's purpose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Terms {
    /// What it does; empty when the text names nothing known.
    pub does: Vec<Term>,
    /// What it pays for one share or unit in all, in rupees; `None` when it
    /// pays nothing or an amount could not be read.
    pub pays: Option<Decimal>,
    /// How it changes the number of shares; `None` when it does not or the
    /// ratio could not be read.
    pub shares: Option<ShareChange>,
}

impl Terms {
    /// Reads `purpose`, such as `FVSPLT FRM RS 10 TO RS 2`.
    #[must_use]
    pub fn read(purpose: &str) -> Self {
        let text = tidy(&purpose.to_ascii_uppercase())
            .replace("&AMP;", "&")
            // `RS. 5` is five, but `RS.5` could also be a half.
            .replace("RS. ", "RS")
            .replace("RE. ", "RE")
            .replace(' ', "")
            .replace("SUB-DIVISION", "SPLIT")
            .replace("SUBDIVISION", "SPLIT")
            .replace("AGMT", "ARRANGEMENT");
        let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
        let named: [(Term, &[&str]); 10] = [
            (Term::Dividend, &["DIV", "DV"]),
            (Term::Distribution, &["DIST"]),
            (Term::Split, &["SPLT", "SPLIT"]),
            (Term::Consolidation, &["CNSLD", "CONSOL"]),
            (Term::Bonus, &["BONUS"]),
            (Term::Rights, &["RIGHTS", "RGHT", "RHTS"]),
            (Term::BuyBack, &["BUYBACK"]),
            (Term::CapitalReduction, &["CAPRED", "CAPITALREDUC"]),
            (
                Term::Restructure,
                &["DEMERG", "MERGER", "AMALG", "SCHEME", "ARRANG"],
            ),
            (Term::ShareholdersMeeting, &["AGM", "EGM", "GENERALMEETING"]),
        ];
        let does: Vec<Term> = named
            .into_iter()
            .filter(|(_, words)| has(words))
            .map(|(term, _)| term)
            .collect();
        // With two things in one text, an amount could belong to either.
        let mut giving = does
            .iter()
            .filter(|term| **term != Term::ShareholdersMeeting);
        let only = giving.next().filter(|_| giving.next().is_none()).copied();
        let payments = match only {
            Some(Term::Dividend) => text.matches("DIV").count() + text.matches("DV").count(),
            Some(Term::Distribution) => text.matches("DIST").count(),
            _ => 0,
        };
        Self {
            pays: (payments > 0)
                .then(|| amounts(&text, payments))
                .flatten()
                .map(|amounts| amounts.iter().sum()),
            shares: only.and_then(|only| share_change(only, &text)),
            does,
        }
    }
}

fn share_change(term: Term, text: &str) -> Option<ShareChange> {
    let amounts = amounts(text, 2);
    let (before, after) = match (term, amounts.as_deref()) {
        (Term::Split, Some([from, to])) if from > to => (*to, *from),
        (Term::Consolidation, Some([from, to])) if from < to => (*to, *from),
        (Term::Bonus, _) => {
            let (_, ratio) = text.split_once("BONUS")?;
            let (new, held) = ratio.trim_start_matches('-').split_once(':')?;
            let (new, held): (u32, u32) = (new.parse().ok()?, held.parse().ok()?);
            if new == 0 {
                return None;
            }
            (held.into(), Decimal::from(held) + Decimal::from(new))
        }
        _ => return None,
    };
    (before > Decimal::ZERO && after > Decimal::ZERO).then_some(ShareChange { before, after })
}

/// The `count` amounts in `text`, in order: those written `RS5`, or when that
/// is not how many there are, also `&5`, `-5`, `/5`, `TO5` and `PER5`. `None`
/// when there are still more or fewer.
fn amounts(text: &str, count: usize) -> Option<Vec<Decimal>> {
    let digit = |c: char| c.is_ascii_digit();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find(digit).map(|next| at + next) {
        let end = text[start..]
            .find(|c: char| !digit(c) && c != '.')
            .map_or(text.len(), |length| start + length);
        let (before, after) = (&text[..start], &text[end..]);
        let ends = |marks: &[&str]| marks.iter().any(|mark| before.ends_with(mark));
        // Not `50TH`, `100%` or `1:1`.
        let other = ["ST", "ND", "RD", "TH", "%", ":"];
        let in_rupees = ends(&["RS", "RE"]);
        let plain = ends(&["&", "-", "/", "TO", "PER"])
            && !other.iter().any(|mark| after.starts_with(mark));
        if in_rupees || plain {
            let amount = text[start..end].trim_end_matches('.').parse().ok()?;
            found.push((in_rupees, amount));
        }
        at = end;
    }
    let all: Vec<Decimal> = found.iter().map(|(_, amount)| *amount).collect();
    let rupees = found.into_iter().filter(|(in_rupees, _)| *in_rupees);
    let rupees: Vec<Decimal> = rupees.map(|(_, amount)| amount).collect();
    [rupees, all]
        .into_iter()
        .find(|amounts| amounts.len() == count)
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    const TODAY: Date = date!(2026 - 12 - 28);
    const NO_MEETINGS: &str = "COMPANY NAME    SYMBOL     : BM DATE    : BM PURPOSE\n";

    fn actions(rows: &str) -> String {
        format!("{}\n{rows}", ACTIONS.join(","))
    }

    fn event(symbol: &str, kind: EventKind, day: Date, purpose: &str) -> Event {
        Event {
            symbol: symbol.to_owned(),
            kind,
            day: Some(day),
            record_day: None,
            moved_from: None,
            purpose: purpose.to_owned(),
        }
    }

    #[test]
    fn an_action_is_read_once_in_either_layout_and_bonds_are_left_out() {
        let new = actions(
            "BE,IOC,INDIAN OIL CORP LTD,2026-12-30,,,2026-12-30,,,INT DIV - RS 3 PER SH\n\
             EQ,IOC,Indian Oil Corp. Ltd.,2026-12-30,,,2026-12-30,,,INT DIV - RS 3 PER SH\n\
             N5,IIFL,IIFL Finance,2026-12-30,,,2026-12-30,,,INTEREST PAYMENT\n\
             EQ,MITTAL,Mittal Life Style Limited,2026-12-15,,,,,,CNSLDATNRE1 TO RS10\n",
        );
        let found = from_nse(TODAY, &new, NO_MEETINGS, "").expect("reads");
        let mut ioc = event(
            "IOC",
            EventKind::Action,
            date!(2026 - 12 - 30),
            "INT DIV - RS 3 PER SH",
        );
        ioc.record_day = ioc.day;
        assert_eq!(found[0], ioc);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[1].day, None);
        assert_eq!(found[1].record_day, Some(date!(2026 - 12 - 15)));

        let old = actions(
            "BE,SAGCEM,SagarCements-Roll Sett, ,20/06/2024,26/06/2024,19/06/2024, , ,AGM/DIV-RE 0.70 PER SH   \r\n\r\n",
        );
        let found = from_nse(TODAY, &old, NO_MEETINGS, "").expect("reads");
        assert_eq!(
            found,
            [event(
                "SAGCEM",
                EventKind::Action,
                date!(2024 - 6 - 19),
                "AGM/DIV-RE 0.70 PER SH"
            )]
        );
    }

    /// Seen for BEL on 4 March 2026: the ex-day was another in EQ.
    #[test]
    fn the_series_a_share_usually_trades_in_is_the_one_read() {
        let rows = actions(
            "BE,BEL,Bharat Electronics,2026-03-06,,,2026-03-05,,,INTDIV - RS 1.95 PER SH\n\
             EQ,BEL,Bharat Electronics,2026-03-06,,,2026-03-06,,,INTDIV - RS 1.95 PER SH\n\
             ST,ABC,ABC Ltd,2026-03-06,,,2026-03-05,,,BONUS 1:1\n",
        );
        let found = from_nse(TODAY, &rows, NO_MEETINGS, "").expect("reads");
        let days: Vec<_> = found
            .iter()
            .map(|event| (event.symbol.as_str(), event.day))
            .collect();
        assert_eq!(
            days,
            [
                ("ABC", Some(date!(2026 - 3 - 5))),
                ("BEL", Some(date!(2026 - 3 - 6)))
            ]
        );
    }

    #[test]
    fn a_meeting_may_run_over_lines_and_a_moved_one_has_its_new_day() {
        let meetings = format!(
            "{NO_MEETINGS}Goodluck India Limited GOODLUCK : 30-DEC-2026 : Other business matters inter alia:\r\n\r\n\
             1.\tScheme of Amalgamation, meeting at 10 : 30\n\
             Kotak Mahindra Bank Limited KOTAKBANK : 23-JAN-2027 : Financial Results To consider\n\
             Amara Raja Energy & Mobility Limited ARE&M : 05-FEB-2027 : Financial Results To consider\n\
             Sabar Flex India Limited SABAR : 26-DEC-2026 : Financial Results/Other business matters SABAR : 30-Dec-2026 :  The meeting was moved\n"
        );
        let found = from_nse(TODAY, &actions(""), &meetings, "").expect("reads");
        let days: Vec<_> = found
            .iter()
            .map(|event| (event.symbol.as_str(), event.day, event.moved_from))
            .collect();
        assert_eq!(
            days,
            [
                ("ARE&M", Some(date!(2027 - 2 - 5)), None),
                ("GOODLUCK", Some(date!(2026 - 12 - 30)), None),
                ("KOTAKBANK", Some(date!(2027 - 1 - 23)), None),
                (
                    "SABAR",
                    Some(date!(2026 - 12 - 30)),
                    Some(date!(2026 - 12 - 26))
                ),
            ]
        );
        assert_eq!(found[2].purpose, "Financial Results To consider");
    }

    #[test]
    fn announcements_add_meetings_not_listed_and_results_sent_in() {
        let meetings = format!(
            "{NO_MEETINGS}Ujin Pharma Limited UJINPHARMA : 30-DEC-2026 : Financial Results To consider\n"
        );
        let angel = "Board Meeting Intimation ANGEL ONE LIMITED has informed the Exchange about Board Meeting to be held on 14-Jan-2027 to consider the Unaudited Financial results of the Company";
        let matangi = "Outcome of Board Meeting MATANGI : Matangi Rubber Limited has submitted to the Exchange, the financial results for the period ended September 30, 2026.";
        let reliance = "Please find attached Consolidated and Standalone unaudited financial results for the quarter ended June 30, 2026.";
        let announcements = format!(
            "Angel One Limited ANGELONE : {angel}\n\
             Ujin Pharma Limited UJINPHARMA : Board Meeting Intimation UJIN PHARMA LIMITED Board Meeting to be held on 30-Dec-2026 to consider the Unaudited Financial results\n\
             Matangi Rubber Limited MATANGI : {matangi}\n\
             Exim Routes Limited EXIMROUTES : Clarification - Financial Results EXIMROUTES : The Exchange has sought clarification\n\
             Reliance Industries Limited RELIANCE : Outcome of Board Meeting {reliance}\n\
             Aditya Vision Limited AVL : Outcome of Board Meeting Corrigendum to the Statement of Unaudited Financial Results\n\
             Kesoram Industries Limited KESORAMIND : Outcome of Board Meeting Adjournment of the meeting for Financial Results\n\
             Sejal Limited SEJALLTD : Outcome of Board Meeting Clarification on the financial results\n\
             Vigor Limited VIGOR : Outcome of Board Meeting Re - submitted the revised financial results\n\
             ABC Limited ABC : Board Meeting Intimation Board Meeting to be held on 30-Dec-2026 to consider Fund Raising\n"
        );
        let found = from_nse(TODAY, &actions(""), &meetings, &announcements).expect("reads");
        assert_eq!(
            found,
            [
                event("ANGELONE", EventKind::Meeting, date!(2027 - 1 - 14), angel),
                event("MATANGI", EventKind::Results, TODAY, matangi),
                event(
                    "RELIANCE",
                    EventKind::Results,
                    TODAY,
                    &format!("Outcome of Board Meeting {reliance}")
                ),
                event(
                    "UJINPHARMA",
                    EventKind::Meeting,
                    date!(2026 - 12 - 30),
                    "Financial Results To consider"
                ),
            ]
        );
    }

    #[test]
    fn files_that_do_not_fit_are_refused() {
        let refused = |actions: &str, meetings: &str| {
            let error = from_nse(TODAY, actions, meetings, "").expect_err("refused");
            (error.fault, error.line)
        };
        let row = "EQ,IOC,Indian Oil,2026-12-30,,,2026-12-30,,,DIV";
        assert_eq!(refused("<html>", NO_MEETINGS), (DailyFault::BadHeader, 1));
        assert_eq!(refused(&actions(""), ""), (DailyFault::BadHeader, 1));
        for bad in [
            row.replace("30,,,DIV", "32,,,DIV"),
            row.replace(",,,DIV", ",DIV"),
            row.replace("IOC", ""),
        ] {
            let bad = actions(&bad);
            assert_eq!(refused(&bad, NO_MEETINGS), (DailyFault::BadRow, 2), "{bad}");
        }
        let new_layout = format!("{NO_MEETINGS}KOTAKBANK;2027-01-23;Financial Results\n");
        assert_eq!(refused(&actions(row), &new_layout), (DailyFault::BadRow, 2));
    }

    fn number(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    #[test]
    fn dividends_are_added_up_or_unknown() {
        for (purpose, dividend) in [
            ("INT DIV - RS 8.50 PER SH", Some("8.50")),
            ("AGM/DIV-RE 0.70 PER SH", Some("0.70")),
            ("INTDIV- RS12 SPLDV RS 6", Some("18")),
            ("DIV/SPDV - RS 2 & RS 2", Some("4")),
            ("INT DIV - RS 6 PER SHARE", Some("6")),
            ("DIV/SPDV - RS 5", None),
            ("DIV - RS.5 PER SH", None),
            ("DIV - RS. 1.20 PER SH", Some("1.20")),
            ("DIV - RS. 10 PER SH", Some("10")),
            ("DIVSPDV - RS 2 &amp; 0.75", Some("2.75")),
            ("INTDVSPDVRS 7.50 & 86.50", Some("94")),
            ("SPLDIV-1.50/INTDIV-1.50", Some("3")),
            ("DIV - RE PER 0.125 SH", Some("0.125")),
            ("50TH ANNIV DIV", None),
            ("DIV - 100%", None),
            ("DIV RS 5/FVSPLT FRM RS 10 TO RS 2", None),
            ("DIVIDEND", None),
        ] {
            let terms = Terms::read(purpose);
            assert_eq!(terms.does.first(), Some(&Term::Dividend), "{purpose}");
            assert_eq!(terms.pays, dividend.map(number), "{purpose}");
            assert_eq!(terms.shares, None, "{purpose}");
        }
    }

    #[test]
    fn a_change_in_shares_is_read_or_unknown() {
        for (purpose, term, change) in [
            ("FVSPLT FRM RS 10 TO RS 2", Term::Split, Some(("2", "10"))),
            ("FVSPLT FRM RS 5 TO RE 1", Term::Split, Some(("1", "5"))),
            ("SUB-DIVISION RS 10 TO RE 1", Term::Split, Some(("1", "10"))),
            (
                "CNSLDATNRE1 TO RS10",
                Term::Consolidation,
                Some(("10", "1")),
            ),
            ("FV SPLT FRM RS 10 TO 1", Term::Split, Some(("1", "10"))),
            ("BONUS 1:2", Term::Bonus, Some(("2", "3"))),
            ("BONUS 3:1", Term::Bonus, Some(("1", "4"))),
            ("FVSPLT FRM RS 2 TO RS 10", Term::Split, None),
            ("BONUS 0:1", Term::Bonus, None),
            ("BONUS", Term::Bonus, None),
        ] {
            let terms = Terms::read(purpose);
            assert_eq!(terms.does, [term], "{purpose}");
            let change = change.map(|(before, after)| ShareChange {
                before: number(before),
                after: number(after),
            });
            assert_eq!((terms.shares, terms.pays), (change, None), "{purpose}");
        }
        let both = Terms::read("BONUS 1:1/FVSPLT RS 10 TO RS 2");
        assert_eq!(both.does, [Term::Split, Term::Bonus]);
        assert_eq!(both.shares, None, "which one it is cannot be told");
    }

    #[test]
    fn a_trusts_payout_is_read_however_it_is_spelt() {
        for (purpose, pays) in [
            ("DISTRIBUTION - RS 3.25", "3.25"),
            ("DISTRBUTN - RS 1.97 PU", "1.97"),
            ("DISTRIBUTION - RS 3.187 PER UNIT", "3.187"),
            ("DISTRIBUTION - 3", "3"),
        ] {
            let terms = Terms::read(purpose);
            assert_eq!(terms.does, [Term::Distribution], "{purpose}");
            assert_eq!(terms.pays, Some(number(pays)), "{purpose}");
        }
    }

    #[test]
    fn the_rest_is_named_without_an_amount() {
        for (purpose, does) in [
            ("RIGHTS 22:63@PRMRS3.60/-", vec![Term::Rights]),
            ("RGHTS 1:6 @PRM RS 110/-", vec![Term::Rights]),
            ("RHTS 161:250@PRM RE 0.45", vec![Term::Rights]),
            ("CAP RED", vec![Term::CapitalReduction]),
            ("CAPITAL REDUCTION", vec![Term::CapitalReduction]),
            (
                "SCH AGMT-BONUS NCRPS 4:1",
                vec![Term::Bonus, Term::Restructure],
            ),
            ("BUY BACK", vec![Term::BuyBack]),
            ("ANNUAL GENERAL MEETING", vec![Term::ShareholdersMeeting]),
            ("DEMERGER", vec![Term::Restructure]),
            ("FIRSTCAL RS 453 PER SH", vec![]),
        ] {
            let read = Terms::read(purpose);
            assert_eq!(
                read,
                Terms {
                    does,
                    ..Terms::default()
                },
                "{purpose}"
            );
        }
    }
}
