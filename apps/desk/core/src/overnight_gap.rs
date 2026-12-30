//! What a share may open at tomorrow, for a position held overnight: how far
//! its opening prices jumped from the close before, over the days read, and
//! how many shares keep a bad jump within what the person can bear to lose.
//!
//! A stop does not help against a jump: it sells at the opening price, not
//! at its own. So the size is worked out from the jumps themselves.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_view::engine::PastCandle;
use time::Date;

/// The fewest nights that say anything about a bad one.
pub const FEWEST: usize = 60;

/// Jumps past this are kept apart: a share's price band is at most 20%, so
/// they are most likely a split, a bonus or a demerger, not a loss.
const ODD: Decimal = Decimal::from_parts(20, 0, 0, false, 2);

/// One night: the day it opened on, and its jump as a part of the close
/// before (`-0.03` for 3% lower).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Night {
    /// The day after the night.
    pub day: Date,
    /// The jump.
    pub jump: Decimal,
}

/// What the nights read show for one side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nights {
    /// How many were read, odd ones left out.
    pub count: usize,
    /// The middle jump, whichever way it went.
    pub usual: Decimal,
    /// The jump against the position that one night in twenty passed.
    pub bad: Decimal,
    /// The worst night for the position.
    pub worst: Night,
    /// Nights that look like a split or a bonus, newest first.
    pub odd: Vec<Night>,
}

/// The nights between `candles`, oldest first; `None` with fewer than
/// [`FEWEST`].
#[must_use]
pub fn nights(candles: &[PastCandle], side: Side) -> Option<Nights> {
    let (odd, kept): (Vec<Night>, Vec<Night>) = candles
        .windows(2)
        .filter_map(|pair| {
            let (before, after) = (&pair[0], &pair[1]);
            (before.4 > Decimal::ZERO && after.1 > Decimal::ZERO).then(|| Night {
                day: after.0.date(),
                jump: after.1 / before.4 - Decimal::ONE,
            })
        })
        .partition(|night| night.jump.abs() > ODD);
    if kept.len() < FEWEST {
        return None;
    }
    let mut sizes: Vec<Decimal> = kept.iter().map(|night| night.jump.abs()).collect();
    sizes.sort_unstable();
    // How much each night cost the position: a buyer loses on a fall.
    let cost = |night: &Night| match side {
        Side::Buy => -night.jump,
        Side::Sell => night.jump,
    };
    let mut costs: Vec<Decimal> = kept.iter().map(cost).collect();
    costs.sort_unstable();
    let worst = *kept.iter().max_by_key(|night| cost(night))?;
    let twentieth = costs.len() - 1 - costs.len() / 20;
    Some(Nights {
        count: kept.len(),
        usual: sizes[sizes.len() / 2],
        bad: costs[twentieth].max(Decimal::ZERO),
        worst,
        odd: odd.into_iter().rev().collect(),
    })
}

/// The most shares at `price` that lose no more than `bear` rupees when the
/// price jumps `jump` against them. `None` when the jump costs nothing, as
/// then no number of shares follows from it.
#[must_use]
pub fn shares_for(bear: Decimal, price: Decimal, jump: Decimal) -> Option<u64> {
    let each = price * jump.abs();
    if each <= Decimal::ZERO || bear <= Decimal::ZERO {
        return None;
    }
    (bear / each).floor().try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Duration;

    fn dec(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    /// Candles that close at 100 and open at each of `opens`.
    fn days(opens: &[&str]) -> Vec<PastCandle> {
        let start = Date::from_calendar_date(2026, time::Month::January, 1).expect("day");
        std::iter::once(&"100")
            .chain(opens)
            .enumerate()
            .map(|(n, open)| {
                let day = start + Duration::days(i64::try_from(n).expect("small"));
                let row = serde_json::json!([
                    format!("{day}T09:00:00+05:30"),
                    open,
                    "110",
                    "90",
                    "100",
                    1000,
                    0
                ]);
                serde_json::from_value(row).expect("candle")
            })
            .collect()
    }

    #[test]
    fn a_buyer_counts_falls_and_a_seller_rises() {
        let mut opens = vec!["101"; 94];
        opens.extend(["96", "95", "94", "93", "92", "109"]);
        let candles = days(&opens);
        let held = nights(&candles, Side::Buy).expect("enough");
        assert_eq!(held.count, 100);
        assert_eq!(held.usual, dec("0.01"));
        // The sixth worst rose, so a buyer's bad night cost nothing.
        assert_eq!(held.bad, Decimal::ZERO);
        assert_eq!(held.worst.jump, dec("-0.08"));
        let sold = nights(&candles, Side::Sell).expect("enough");
        assert_eq!(sold.bad, dec("0.01"));
        assert_eq!(sold.worst.jump, dec("0.09"));
    }

    #[test]
    fn one_night_in_twenty_is_the_bad_one() {
        // 100 nights: 1% to 10% lower ten times, else flat.
        let mut opens = vec!["100"; 90];
        opens.extend(["99", "98", "97", "96", "95", "94", "93", "92", "91", "90"]);
        let held = nights(&days(&opens), Side::Buy).expect("enough");
        // Five nights were worse than this one.
        assert_eq!(held.bad, dec("0.05"));
        assert_eq!(held.worst.jump, dec("-0.1"));
    }

    #[test]
    fn a_split_is_kept_apart_and_said() {
        let mut opens = vec!["99"; 80];
        opens.push("50");
        let held = nights(&days(&opens), Side::Buy).expect("enough");
        assert_eq!(held.count, 80);
        assert_eq!(held.worst.jump, dec("-0.01"));
        assert_eq!(held.odd.len(), 1);
        assert_eq!(held.odd[0].jump, dec("-0.5"));
    }

    #[test]
    fn a_new_share_says_nothing_yet() {
        assert_eq!(nights(&days(&["99"; FEWEST - 1]), Side::Buy), None);
        assert_eq!(nights(&[], Side::Buy), None);
        assert!(nights(&days(&["99"; FEWEST]), Side::Buy).is_some());
    }

    #[test]
    fn the_shares_never_lose_more_than_the_person_can_bear() {
        // ₹10,000 against 5% of ₹1,403: ₹70.15 a share.
        assert_eq!(
            shares_for(dec("10000"), dec("1403"), dec("0.05")),
            Some(142)
        );
        assert_eq!(shares_for(dec("50"), dec("1403"), dec("0.05")), Some(0));
        assert_eq!(shares_for(dec("10000"), dec("1403"), Decimal::ZERO), None);
        assert_eq!(shares_for(Decimal::ZERO, dec("1403"), dec("0.05")), None);
    }
}
