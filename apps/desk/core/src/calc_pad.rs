//! The calculator widget's keys: what each press does to the number shown
//! and to the sum so far. The arithmetic is `flinttrade_core::calculator`'s,
//! exact in `Decimal`; this module only keeps track of the keys.
//!
//! A sign pressed twice in a row swaps the sign. Pressing a sign shows the
//! sum so far (only the running product before times or divide, since plus
//! and minus wait). `%` after plus or minus is that share of the sum before
//! it, elsewhere a hundredth. `=` shows the answer and, on the small line
//! under it, the sum it came from. An entry takes up to [`MAX_DIGITS`]
//! digits. Numbers are shown with en-IN grouping.

use flinttrade_core::{
    Decimal,
    calculator::{self, CalcError, Op},
};
use flinttrade_view::{en_in, words::desk};

/// The most digits one typed number takes.
pub const MAX_DIGITS: usize = 15;

/// One key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A digit, 0 to 9.
    Digit(u8),
    /// The decimal point.
    Point,
    /// A sign.
    Op(Op),
    /// Percent.
    Percent,
    /// Equals.
    Equals,
    /// Takes back the last digit typed.
    Back,
    /// Starts again.
    Clear,
}

impl Key {
    /// The pad, row by row: five keys a row, the 0 two wide.
    pub const PAD: [Self; 19] = [
        Self::Digit(7),
        Self::Digit(8),
        Self::Digit(9),
        Self::Percent,
        Self::Back,
        Self::Digit(4),
        Self::Digit(5),
        Self::Digit(6),
        Self::Op(Op::Subtract),
        Self::Op(Op::Divide),
        Self::Digit(1),
        Self::Digit(2),
        Self::Digit(3),
        Self::Op(Op::Add),
        Self::Op(Op::Multiply),
        Self::Digit(0),
        Self::Point,
        Self::Clear,
        Self::Equals,
    ];

    /// What the key shows.
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::Digit(d) => d.to_string(),
            Self::Point => ".".to_owned(),
            Self::Op(op) => sign(op).to_owned(),
            Self::Percent => "%".to_owned(),
            Self::Equals => "=".to_owned(),
            Self::Back => "\u{232B}".to_owned(),
            Self::Clear => desk::CALC_CLEAR.to_owned(),
        }
    }
}

/// A sign as the pad shows it.
#[must_use]
pub const fn sign(op: Op) -> &'static str {
    match op {
        Op::Add => "+",
        Op::Subtract => "\u{2212}",
        Op::Multiply => "\u{00D7}",
        Op::Divide => "\u{00F7}",
    }
}

/// The key a keystroke stands for: `key` is the key's name and `typed` the
/// character it types, if any. `None` for a key the calculator ignores, or
/// one pressed with Ctrl, Alt or the platform key.
#[must_use]
pub fn key_for(key: &str, typed: Option<&str>, held: bool) -> Option<Key> {
    if held {
        return None;
    }
    let named = match key {
        "enter" => Some(Key::Equals),
        "backspace" => Some(Key::Back),
        "escape" | "delete" => Some(Key::Clear),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    let text = typed.unwrap_or(key);
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    Some(match c {
        '0'..='9' => Key::Digit(u8::try_from(c.to_digit(10)?).ok()?),
        '.' | ',' => Key::Point,
        '+' => Key::Op(Op::Add),
        '-' | '\u{2212}' => Key::Op(Op::Subtract),
        '*' | 'x' | 'X' | '\u{00D7}' => Key::Op(Op::Multiply),
        '/' | '\u{00F7}' => Key::Op(Op::Divide),
        '%' => Key::Percent,
        '=' => Key::Equals,
        'c' | 'C' => Key::Clear,
        _ => return None,
    })
}

/// The key an NSH key event stands for: `key` is the key as the web names
/// it (`Enter`, `Backspace`, or the character typed) and `held` whether
/// Ctrl, Alt or the platform key was down. The same keys as [`key_for`].
#[must_use]
pub fn key_for_web(key: &str, held: bool) -> Option<Key> {
    if key.chars().count() == 1 {
        key_for(key, Some(key), held)
    } else {
        key_for(&key.to_ascii_lowercase(), None, held)
    }
}

/// The calculator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pad {
    /// The number shown, as typed or worked out: `12.`, `-0.5`.
    entry: String,
    /// The numbers keyed so far, each with the sign after it.
    terms: Vec<(Decimal, Op)>,
    /// The next digit starts a new number.
    fresh: bool,
    /// The number shown counts as keyed, so a sign after it adds a term
    /// rather than swapping the last sign.
    keyed: bool,
    /// The sum `=` worked out, for the small line.
    done: Option<String>,
    /// Why the last sum had no answer.
    error: Option<CalcError>,
}

impl Default for Pad {
    fn default() -> Self {
        Self {
            entry: "0".to_owned(),
            terms: Vec::new(),
            fresh: true,
            keyed: true,
            done: None,
            error: None,
        }
    }
}

impl Pad {
    /// The number shown, grouped the en-IN way, or why there is none.
    #[must_use]
    pub fn display(&self) -> String {
        match self.error {
            Some(CalcError::DivisionByZero) => desk::CALC_DIVIDE_BY_ZERO.to_owned(),
            Some(CalcError::TooLarge) => desk::CALC_TOO_LARGE.to_owned(),
            None => show(&self.entry),
        }
    }

    /// Whether the last sum had no answer.
    #[must_use]
    pub const fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// The small line: the sum `=` worked out, or the one being keyed.
    #[must_use]
    pub fn note(&self) -> String {
        if let Some(done) = &self.done {
            return done.clone();
        }
        describe(&self.terms, None)
    }

    /// Presses `key`.
    pub fn press(&mut self, key: Key) {
        match key {
            Key::Clear => *self = Self::default(),
            Key::Back => self.back(),
            Key::Digit(d) => self.digit(d),
            Key::Point => self.point(),
            Key::Op(op) => self.op(op),
            Key::Percent => self.percent(),
            Key::Equals => self.equals(),
        }
    }

    /// The number shown, as a value.
    fn value(&self) -> Decimal {
        self.entry.parse().unwrap_or(Decimal::ZERO)
    }

    /// The sum keyed so far, ending in `last`: its first number and the rest.
    fn sum(&self, last: Option<Decimal>) -> (Decimal, Vec<(Op, Decimal)>) {
        let mut numbers = self.terms.iter().map(|(n, _)| *n).chain(last);
        let first = numbers.next().unwrap_or(Decimal::ZERO);
        let rest = self.terms.iter().map(|(_, op)| *op).zip(numbers).collect();
        (first, rest)
    }

    fn fail(&mut self, error: CalcError) {
        *self = Self {
            error: Some(error),
            ..Self::default()
        };
    }

    /// Starts afresh after an answer or an error, when a digit is typed.
    fn settle(&mut self) {
        if self.error.is_some() || self.done.is_some() {
            *self = Self::default();
        }
    }

    fn digits(&self) -> usize {
        self.entry.bytes().filter(u8::is_ascii_digit).count()
    }

    fn digit(&mut self, d: u8) {
        self.settle();
        let d = char::from(b'0' + d.min(9));
        if self.fresh {
            self.entry = d.to_string();
            self.fresh = false;
            self.keyed = true;
        } else if self.entry == "0" {
            self.entry = d.to_string();
        } else if self.digits() < MAX_DIGITS {
            self.entry.push(d);
        }
    }

    fn point(&mut self) {
        self.settle();
        if self.fresh {
            self.entry = "0.".to_owned();
            self.fresh = false;
            self.keyed = true;
        } else if !self.entry.contains('.') && self.digits() < MAX_DIGITS {
            self.entry.push('.');
        }
    }

    fn op(&mut self, op: Op) {
        if self.error.is_some() {
            return;
        }
        if !self.keyed
            && let Some(last) = self.terms.last_mut()
        {
            // A sign straight after a sign: swap it.
            last.1 = op;
        } else {
            let value = self.value();
            self.terms.push((value, op));
        }
        // Show what is settled so far: the sum without the pending sign.
        let (first, rest) = self.sum(None);
        match calculator::running(first, &rest, op) {
            Ok(v) => self.entry = calculator::tidy(v).to_string(),
            Err(e) => return self.fail(e),
        }
        self.fresh = true;
        self.keyed = false;
        self.done = None;
    }

    fn percent(&mut self) {
        if self.error.is_some() {
            return;
        }
        let base = match self.terms.last() {
            Some((_, Op::Add | Op::Subtract)) => {
                let (first, rest) = self.sum(None);
                match calculator::evaluate(first, &rest) {
                    Ok(v) => Some(v),
                    Err(e) => return self.fail(e),
                }
            }
            _ => None,
        };
        match calculator::percent(self.value(), base) {
            Ok(v) => self.entry = calculator::tidy(v).to_string(),
            Err(e) => return self.fail(e),
        }
        self.fresh = true;
        self.keyed = true;
        self.done = None;
    }

    fn equals(&mut self) {
        if self.error.is_some() {
            return;
        }
        let value = self.value();
        let (first, rest) = self.sum(Some(value));
        match calculator::evaluate(first, &rest) {
            Ok(v) => {
                let note = format!("{} =", describe(&self.terms, Some(value)));
                *self = Self {
                    entry: calculator::tidy(v).to_string(),
                    done: Some(note),
                    ..Self::default()
                };
            }
            Err(e) => self.fail(e),
        }
    }

    fn back(&mut self) {
        if self.error.is_some() {
            *self = Self::default();
            return;
        }
        if self.done.is_some() {
            self.done = None;
            return;
        }
        // Only a number being typed can be taken back.
        if self.fresh {
            return;
        }
        self.entry.pop();
        if self.entry.is_empty() || self.entry == "-" {
            self.entry = "0".to_owned();
        }
    }
}

/// A number as text, grouped the en-IN way with a real minus sign:
/// `-1234567.50` reads `−12,34,567.50`. What was typed after the point is
/// kept as it is, a trailing point included.
#[must_use]
pub fn show(text: &str) -> String {
    let (minus, body) = match text.strip_prefix('-') {
        Some(rest) => ("\u{2212}", rest),
        None => ("", text),
    };
    let (whole, fraction) = match body.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (body, None),
    };
    let whole = if whole.is_empty() { "0" } else { whole };
    let grouped = en_in::group(whole);
    match fraction {
        Some(f) => format!("{minus}{grouped}.{f}"),
        None => format!("{minus}{grouped}"),
    }
}

/// The sum `terms` (each number with the sign after it), then `last`.
fn describe(terms: &[(Decimal, Op)], last: Option<Decimal>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (n, op) in terms {
        parts.push(show(&calculator::tidy(*n).to_string()));
        parts.push(sign(*op).to_owned());
    }
    if let Some(n) = last {
        parts.push(show(&calculator::tidy(n).to_string()));
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(pad: &mut Pad, text: &str) {
        for c in text.chars() {
            let key = key_for(&c.to_string(), None, false).expect("key");
            pad.press(key);
        }
    }

    fn run(text: &str) -> Pad {
        let mut pad = Pad::default();
        keys(&mut pad, text);
        pad
    }

    #[::core::prelude::v1::test]
    fn sums_follow_precedence() {
        assert_eq!(run("2+3*4=").display(), "14");
        assert_eq!(run("2+3*4=").note(), "2 + 3 \u{00D7} 4 =");
        assert_eq!(run("10-4/2=").display(), "8");
        assert_eq!(run("0.1+0.2=").display(), "0.3");
        assert_eq!(run("1/3=").display(), "0.3333333333");
        assert_eq!(run("7-9=").display(), "\u{2212}2");
        // Pressing a sign shows what is settled: the whole sum before plus,
        // the running product before times.
        assert_eq!(run("2+3*").display(), "3");
        assert_eq!(run("2+3*4+").display(), "14");
        assert_eq!(run("2+3*4*").display(), "12");
        assert_eq!(run("2+3*4").note(), "2 + 3 \u{00D7}");
        // A sign twice swaps it.
        assert_eq!(run("6+*2=").display(), "12");
        assert_eq!(run("6+*2=").note(), "6 \u{00D7} 2 =");
        // Typing after an answer starts afresh; a sign carries it on.
        assert_eq!(run("2+2=5=").display(), "5");
        assert_eq!(run("2+2=*10=").display(), "40");
    }

    #[::core::prelude::v1::test]
    fn percent_is_a_share_after_plus_or_minus() {
        assert_eq!(run("200+10%").display(), "20");
        assert_eq!(run("200+10%=").display(), "220");
        assert_eq!(run("200-10%=").display(), "180");
        assert_eq!(run("50*10%=").display(), "5");
        assert_eq!(run("10%").display(), "0.1");
        assert_eq!(run("100+50*10%=").display(), "105");
    }

    #[::core::prelude::v1::test]
    fn division_by_zero_and_overflow_say_so() {
        let mut pad = run("5/0=");
        assert!(pad.failed());
        assert_eq!(pad.display(), desk::CALC_DIVIDE_BY_ZERO);
        // Signs do nothing until a digit or a clear; a digit starts afresh.
        keys(&mut pad, "+");
        assert_eq!(pad.display(), desk::CALC_DIVIDE_BY_ZERO);
        keys(&mut pad, "4");
        assert_eq!(pad.display(), "4");
        assert!(!pad.failed());
        // Dividing by zero mid-sum fails when the next sign is pressed.
        assert!(run("1+6/0*").failed());
        let big = "999999999999999";
        let mut pad = run(big);
        keys(&mut pad, "*");
        keys(&mut pad, big);
        keys(&mut pad, "=");
        assert_eq!(pad.display(), desk::CALC_TOO_LARGE);
        pad.press(Key::Back);
        assert_eq!(pad.display(), "0");
    }

    #[::core::prelude::v1::test]
    fn long_entries_stop_at_fifteen_digits_and_group_en_in() {
        let pad = run("12345678901234567890");
        assert_eq!(pad.display(), "12,34,56,78,90,12,345");
        let pad = run("1234567.505");
        assert_eq!(pad.display(), "12,34,567.505");
        // One point only; a leading point reads as 0.
        assert_eq!(run(".5.5").display(), "0.55");
        assert_eq!(run("0.").display(), "0.");
        assert_eq!(run("0007").display(), "7");
        // Back takes the last digit; an empty entry is 0.
        let mut pad = run("123");
        pad.press(Key::Back);
        assert_eq!(pad.display(), "12");
        pad.press(Key::Back);
        pad.press(Key::Back);
        pad.press(Key::Back);
        assert_eq!(pad.display(), "0");
        // Back after = only clears the note.
        let mut pad = run("12+3=");
        pad.press(Key::Back);
        assert_eq!((pad.display().as_str(), pad.note().as_str()), ("15", ""));
        // Clear starts again.
        let mut pad = run("9*9");
        pad.press(Key::Clear);
        assert_eq!(pad, Pad::default());
        assert_eq!(show("-1234567.50"), "\u{2212}12,34,567.50");
        assert_eq!(show("100000"), "1,00,000");
        // An exact long answer, grouped.
        assert_eq!(
            run("999999999999999+1=").display(),
            "1,00,00,00,00,00,00,000"
        );
    }

    #[::core::prelude::v1::test]
    fn keystrokes_map_to_keys() {
        assert_eq!(key_for("7", None, false), Some(Key::Digit(7)));
        assert_eq!(key_for("=", Some("+"), false), Some(Key::Op(Op::Add)));
        assert_eq!(key_for("8", Some("*"), false), Some(Key::Op(Op::Multiply)));
        assert_eq!(key_for("x", None, false), Some(Key::Op(Op::Multiply)));
        assert_eq!(key_for("/", None, false), Some(Key::Op(Op::Divide)));
        assert_eq!(key_for("-", None, false), Some(Key::Op(Op::Subtract)));
        assert_eq!(key_for("5", Some("%"), false), Some(Key::Percent));
        assert_eq!(key_for(",", None, false), Some(Key::Point));
        assert_eq!(key_for("enter", None, false), Some(Key::Equals));
        assert_eq!(key_for("=", None, false), Some(Key::Equals));
        assert_eq!(key_for("backspace", None, false), Some(Key::Back));
        assert_eq!(key_for("escape", None, false), Some(Key::Clear));
        assert_eq!(key_for("c", None, false), Some(Key::Clear));
        // Shortcuts and other keys are left alone.
        assert_eq!(key_for("c", None, true), None);
        assert_eq!(key_for("a", None, false), None);
        assert_eq!(key_for("tab", None, false), None);
        assert_eq!(key_for("space", Some(" "), false), None);
        // NSH names keys as the web does.
        assert_eq!(key_for_web("7", false), Some(Key::Digit(7)));
        assert_eq!(key_for_web("*", false), Some(Key::Op(Op::Multiply)));
        assert_eq!(key_for_web("Enter", false), Some(Key::Equals));
        assert_eq!(key_for_web("Backspace", false), Some(Key::Back));
        assert_eq!(key_for_web("Escape", false), Some(Key::Clear));
        assert_eq!(key_for_web("Delete", false), Some(Key::Clear));
        assert_eq!(key_for_web("c", true), None);
        assert_eq!(key_for_web("Tab", false), None);
        assert_eq!(key_for_web("Unidentified", false), None);
        assert_eq!(key_for_web(" ", false), None);
        // Every pad key has a label, and the pad is 19 keys.
        let labels: Vec<String> = Key::PAD.iter().map(|k| k.label()).collect();
        assert_eq!(labels.len(), 19);
        assert!(labels.iter().all(|l| !l.is_empty()));
    }
}
