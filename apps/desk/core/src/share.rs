//! One listed share: its exchange and its code there (`RELIANCE` on NSE).
//!
//! The code is kept in place rather than in a `String`, so a share is as
//! cheap to copy as every other [`crate::instrument::Instrument`].

use std::fmt;

use flinttrade_view::words::desk;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

/// The longest code, in bytes. NSE's and BSE's own are shorter.
pub const MAX_CODE: usize = 20;

/// A share's code on its exchange: capitals, digits, `&`, `-` and `_`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Code([u8; MAX_CODE]);

impl Code {
    /// The code `text` holds, in capitals and without space at its ends.
    /// `None` when it is empty, too long or holds anything else.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        let fits = !text.is_empty()
            && text.len() <= MAX_CODE
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'&' | b'-' | b'_'));
        if !fits {
            return None;
        }
        let mut code = [0; MAX_CODE];
        for (slot, byte) in code.iter_mut().zip(text.bytes()) {
            *slot = byte.to_ascii_uppercase();
        }
        Some(Self(code))
    }

    /// A code written in the source: capitals, at most [`MAX_CODE`] long.
    #[must_use]
    pub(crate) const fn fixed(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut code = [0; MAX_CODE];
        let mut i = 0;
        while i < bytes.len() {
            code[i] = bytes[i];
            i += 1;
        }
        Self(code)
    }

    /// The code as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        let len = self.0.iter().position(|&b| b == 0).unwrap_or(MAX_CODE);
        std::str::from_utf8(&self.0[..len]).unwrap_or_default()
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

impl Serialize for Code {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Code {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Self::new(&text).ok_or_else(|| D::Error::custom("not a share's code"))
    }
}

/// Where a share is listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Listed {
    /// The National Stock Exchange.
    Nse,
    /// BSE.
    Bse,
}

impl Listed {
    /// The exchange's code: `NSE`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Nse => "NSE",
            Self::Bse => "BSE",
        }
    }

    /// The exchange `code` names.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "NSE" => Some(Self::Nse),
            "BSE" => Some(Self::Bse),
            _ => None,
        }
    }
}

/// One listed share.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Share {
    /// Where it is listed.
    pub exchange: Listed,
    /// Its code there.
    pub symbol: Code,
}

impl Share {
    /// The share with `symbol` on `exchange`, when the code can be one.
    #[must_use]
    pub fn new(exchange: Listed, symbol: &str) -> Option<Self> {
        Some(Self {
            exchange,
            symbol: Code::new(symbol)?,
        })
    }

    /// The share as the engine names it: `NSE:RELIANCE`.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}:{}", self.exchange.code(), self.symbol.as_str())
    }

    /// The code as the desk shows it. A BSE one says so, since the same
    /// company often has the same code on NSE: `RELIANCE (BSE)`.
    #[must_use]
    pub fn label(&self) -> String {
        match self.exchange {
            Listed::Nse => self.symbol.as_str().to_owned(),
            Listed::Bse => format!("{} ({})", self.symbol.as_str(), self.exchange.code()),
        }
    }
}

/// The share `text` names: its code on NSE, or `BSE:` and its code there.
#[must_use]
pub fn typed(text: &str) -> Option<Share> {
    let (exchange, code) = match text.split_once(':') {
        Some((at, code)) => (
            [Listed::Nse, Listed::Bse]
                .into_iter()
                .find(|one| one.code().eq_ignore_ascii_case(at.trim()))?,
            code,
        ),
        None => (Listed::Nse, text),
    };
    Share::new(exchange, code)
}

/// The shares a new desk's first watchlist holds: large companies most
/// people know, so the list is not empty. No price is kept with them.
#[must_use]
pub fn starters() -> Vec<Share> {
    desk::STARTER_SHARES
        .iter()
        .filter_map(|code| Share::new(Listed::Nse, code))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_typed_code_names_its_share_on_nse_unless_bse_is_said() {
        let named = |text| typed(text).map(|share| share.key());
        assert_eq!(named(" tcs ").as_deref(), Some("NSE:TCS"));
        assert_eq!(named("bse: TCS").as_deref(), Some("BSE:TCS"));
        for text in ["", "NFO:TCS", "Tata Consultancy", "a:b:c"] {
            assert_eq!(named(text), None, "{text}");
        }
    }

    #[test]
    fn a_code_reads_in_capitals_and_refuses_what_is_not_one() {
        assert_eq!(Code::new(" m&m ").expect("code").as_str(), "M&M");
        assert_eq!(
            Code::new("Bajaj-Auto").expect("code").as_str(),
            "BAJAJ-AUTO"
        );
        assert_eq!(Code::new("360ONE").expect("code").as_str(), "360ONE");
        let longest = "A".repeat(MAX_CODE);
        assert_eq!(Code::new(&longest).expect("code").as_str(), longest);
        for bad in ["", "  ", "A B", "A:B", "A,B", "रिलायंस"] {
            assert_eq!(Code::new(bad), None, "{bad}");
        }
        assert_eq!(Code::new(&"A".repeat(MAX_CODE + 1)), None);
    }

    #[test]
    fn the_same_code_on_two_exchanges_is_two_shares() {
        let nse = Share::new(Listed::Nse, "RELIANCE").expect("share");
        let bse = Share::new(Listed::Bse, "RELIANCE").expect("share");
        assert_ne!(nse, bse);
        assert_eq!(
            (nse.key(), nse.label()),
            ("NSE:RELIANCE".into(), "RELIANCE".into())
        );
        assert_eq!(
            (bse.key(), bse.label()),
            ("BSE:RELIANCE".into(), "RELIANCE (BSE)".into())
        );
        for listed in [Listed::Nse, Listed::Bse] {
            assert_eq!(Listed::from_code(listed.code()), Some(listed));
        }
        assert_eq!(Listed::from_code("NFO"), None);
    }

    #[test]
    fn a_share_saves_and_a_bad_one_is_refused() {
        let share = Share::new(Listed::Nse, "TCS").expect("share");
        let saved = json!({ "exchange": "NSE", "symbol": "TCS" });
        assert_eq!(serde_json::to_value(share).expect("json"), saved);
        assert_eq!(
            serde_json::from_value::<Share>(saved).expect("share"),
            share
        );
        for bad in [
            json!({ "exchange": "NFO", "symbol": "TCS" }),
            json!({ "exchange": "NSE", "symbol": "" }),
            json!({ "exchange": "NSE", "symbol": "T C S" }),
        ] {
            assert!(serde_json::from_value::<Share>(bad).is_err());
        }
    }

    #[test]
    fn every_starter_is_a_share() {
        assert_eq!(starters().len(), desk::STARTER_SHARES.len());
    }
}
