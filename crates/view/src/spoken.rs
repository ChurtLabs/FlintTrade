//! A notice as a voice should read it: `BUY 130 NIFTY05JAN2724300CE at
//! ₹1,245.50` as "Buy 130 NIFTY 24300 call 05 JAN at 1245.50 rupees".

use crate::words::voice as w;

/// The longest text read out, in characters: past it a voice is still
/// speaking when the next thing happens.
pub const LONGEST: usize = 240;

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

/// `text` as it is read out, cut at a word at [`LONGEST`] characters.
#[must_use]
pub fn spoken(text: &str) -> String {
    let mut said = String::new();
    for word in text.split_whitespace() {
        let word = self::word(word);
        if said.chars().count() + word.chars().count() >= LONGEST {
            break;
        }
        // A dot between two things is a pause.
        if word == "," {
            said.push(',');
            continue;
        }
        if !said.is_empty() {
            said.push(' ');
        }
        said.push_str(&word);
    }
    said
}

fn word(word: &str) -> String {
    if matches!(word, "·" | "-" | "–" | "—") {
        return ",".to_owned();
    }
    let bare = word.trim_start_matches('(');
    let core = bare.trim_end_matches(['.', ',', ':', ';', ')', '?']);
    let after = &bare[core.len()..];
    let read = known(core)
        .map(str::to_owned)
        .or_else(|| amount(core))
        .or_else(|| contract(core))
        .unwrap_or_else(|| core.to_owned());
    // Never a bare `%`, which a Linux speech program takes as a code.
    format!("{read}{}", after.replace(')', "")).replace('%', w::PERCENT)
}

fn known(word: &str) -> Option<&'static str> {
    Some(match word {
        "BUY" => w::BUY,
        "SELL" => w::SELL,
        "CE" => w::CALL,
        "PE" => w::PUT,
        "FUT" => w::FUTURE,
        "MIS" => w::INTRADAY,
        "NRML" => w::CARRY_FORWARD,
        "CNC" => w::DELIVERY,
        "P&L" => w::PROFIT_AND_LOSS,
        _ => return None,
    })
}

/// A figure with no commas and no idle paise, its rupees named after it.
fn amount(word: &str) -> Option<String> {
    let (minus, rest) = match word.strip_prefix(['-', '−']) {
        Some(rest) => (true, rest),
        None => (false, word.strip_prefix('+').unwrap_or(word)),
    };
    if let Some(figure) = rest.strip_suffix('%') {
        let read = amount(figure)?;
        let minus = if minus { w::MINUS } else { "" };
        return Some(format!("{minus} {read}{}", w::PERCENT).trim().to_owned());
    }
    let (rupees, figure) = match rest.strip_prefix('₹') {
        Some(figure) => (true, figure),
        None => (false, rest),
    };
    if !figure.starts_with(|c: char| c.is_ascii_digit())
        || !figure
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ',' | '.'))
    {
        return None;
    }
    let figure = figure.replace(',', "");
    let figure = figure.strip_suffix(".00").unwrap_or(&figure);
    let minus = if minus { w::MINUS } else { "" };
    let rupees = if rupees { w::RUPEES } else { "" };
    Some(format!("{minus} {figure} {rupees}").trim().to_owned())
}

/// An exchange's name of a contract, taken apart.
fn contract(word: &str) -> Option<String> {
    let (rest, kind) = [("CE", w::CALL), ("PE", w::PUT), ("FUT", w::FUTURE)]
        .into_iter()
        .find_map(|(end, kind)| Some((word.strip_suffix(end)?, kind)))?;
    if !rest.is_ascii() {
        return None;
    }
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    // The day, month and year stand after the name, which may hold digits.
    let at = (1..rest.len().checked_sub(6)?).find(|&at| {
        digits(&rest[at..at + 2])
            && MONTHS.contains(&&rest[at + 2..at + 5])
            && digits(&rest[at + 5..at + 7])
    })?;
    let (name, day, month) = (&rest[..at], &rest[at..at + 2], &rest[at + 2..at + 5]);
    let strike = &rest[at + 7..];
    if strike.is_empty() {
        return Some(format!("{name} {kind} {day} {month}"));
    }
    strike
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'.')
        .then(|| format!("{name} {strike} {kind} {day} {month}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_is_read_as_a_person_would() {
        let read = [
            (
                "BUY 130 NIFTY05JAN2724300CE. Filled at ₹1,245.50 · NRML",
                "Buy 130 NIFTY 24300 call 05 JAN. Filled at 1245.50 rupees, carry forward",
            ),
            (
                "SELL 1,58,825 NIFTY05JAN27FUT (MIS).",
                "Sell 158825 NIFTY future 05 JAN intraday.",
            ),
            (
                "P&L -₹30,000.00, stop.",
                "profit and loss minus 30000 rupees, stop.",
            ),
            ("RELIANCE: refused", "RELIANCE: refused"),
            // A share whose code only ends like a contract's.
            ("RELIANCE FINANCE BAJFINANCE", "RELIANCE FINANCE BAJFINANCE"),
            ("IV 13.4%, +2,000%.", "IV 13.4 percent, 2000 percent."),
            ("", ""),
        ];
        for (text, said) in read {
            assert_eq!(spoken(text), said);
        }
    }

    #[test]
    fn a_long_notice_is_cut_at_a_word() {
        let said = spoken(&"seven ".repeat(200));
        assert!(said.chars().count() <= LONGEST && said.ends_with("seven"));
    }
}
