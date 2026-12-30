//! Finding a share by its code or company: what the engine answered, and
//! what the widget says meanwhile. Nothing here draws or places an order.

use flinttrade_view::engine::PriceShares;
use flinttrade_view::words::desk;

use crate::feed::{Feed, TEST_SHARES, test_shares};
use crate::share::{Listed, Share};

/// The fewest characters that are looked up.
pub const FEWEST: usize = 2;
/// The most characters of a search.
pub const MOST: usize = 40;
/// The most shares a search shows.
pub const MOST_FOUND: usize = 12;

/// One share a search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The share.
    pub share: Share,
    /// Its company, or empty.
    pub company: String,
}

/// Where a search stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Stand {
    /// Nothing, or too little, is typed.
    #[default]
    Idle,
    /// The engine is looking.
    Looking,
    /// What it found, best first; empty when nothing matches.
    Found(Vec<Found>),
    /// The desk is not signed in to its engine.
    SignedOut,
    /// The engine could not look it up.
    Failed,
}

/// `text` as it is looked up: trimmed and at most [`MOST`] characters.
/// `None` when it is shorter than [`FEWEST`].
#[must_use]
pub fn query(text: &str) -> Option<String> {
    let text: String = text.trim().chars().take(MOST).collect();
    (text.chars().count() >= FEWEST).then_some(text)
}

/// The shares of the engine's answer, at most [`MOST_FOUND`]. A row that
/// does not read, or repeats one, is left out.
#[must_use]
pub fn read(answer: &PriceShares) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    for row in &answer.shares {
        let share = Listed::from_code(&row.exchange).and_then(|on| Share::new(on, &row.symbol));
        if let Some(share) = share
            && !found.iter().any(|f| f.share == share)
        {
            found.push(Found {
                share,
                company: row.company.trim().to_owned(),
            });
        }
        if found.len() == MOST_FOUND {
            break;
        }
    }
    found
}

/// The test market's shares `text` finds, by code or company.
#[must_use]
pub fn in_test_market(_: &Feed, text: &str) -> Vec<Found> {
    let text = text.to_lowercase();
    test_shares()
        .into_iter()
        .zip(TEST_SHARES)
        .filter(|(_, (code, company))| {
            code.to_lowercase().contains(&text) || company.to_lowercase().contains(&text)
        })
        .map(|(share, (_, company))| Found {
            share,
            company: company.to_owned(),
        })
        .collect()
}

impl Stand {
    /// What the widget says in place of a list, or empty when it has one or
    /// nothing is typed.
    #[must_use]
    pub fn note(&self) -> &'static str {
        match self {
            Self::Looking => desk::FINDING_SHARES,
            Self::Found(found) if found.is_empty() => desk::NO_SHARE_FOUND,
            Self::SignedOut => desk::FIND_SHARES_SIGNED_OUT,
            Self::Failed => desk::FIND_SHARES_FAILED,
            Self::Idle | Self::Found(_) => "",
        }
    }

    /// The shares found, or none.
    #[must_use]
    pub fn found(&self) -> &[Found] {
        match self {
            Self::Found(found) => found,
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::engine::PriceShare;

    fn row(exchange: &str, symbol: &str) -> PriceShare {
        PriceShare {
            exchange: exchange.to_owned(),
            symbol: symbol.to_owned(),
            company: " A Company ".to_owned(),
            instrument: format!("{exchange}:X"),
            price_step: None,
            band: None,
            surveillance: None,
        }
    }

    #[test]
    fn one_letter_is_not_looked_up() {
        assert_eq!(query(" r "), None);
        assert_eq!(query(" re "), Some("re".to_owned()));
        assert_eq!(
            query(&"\u{0930}".repeat(99)).expect("text").chars().count(),
            MOST
        );
    }

    #[test]
    fn an_answer_reads_leniently_and_shows_a_dozen_at_most() {
        let mut shares = vec![row("NSE", "TCS"), row("NSE", "TCS"), row("NFO", "TCS")];
        shares.push(row("BSE", "TCS"));
        let found = read(&PriceShares { shares });
        let names: Vec<String> = found.iter().map(|f| f.share.key()).collect();
        assert_eq!(names, ["NSE:TCS", "BSE:TCS"]);
        assert_eq!(found[0].company, "A Company");
        let many = (0..40).map(|i| row("NSE", &format!("S{i}"))).collect();
        assert_eq!(read(&PriceShares { shares: many }).len(), MOST_FOUND);
    }

    #[test]
    fn each_stand_says_what_to_do() {
        assert_eq!(Stand::Idle.note(), "");
        assert_eq!(Stand::Found(Vec::new()).note(), desk::NO_SHARE_FOUND);
        for stand in [Stand::Looking, Stand::SignedOut, Stand::Failed] {
            assert!(!stand.note().is_empty());
            assert!(stand.found().is_empty());
        }
    }
}
