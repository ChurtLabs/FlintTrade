//! Covered calls: which held shares a call can be sold against, in whole
//! lots, and what each strike pays, keeps and gives up.
//!
//! Only shares that are free count: stock options settle in shares, so a
//! pledged share, or one not delivered yet, is not there to be handed over.
//! The figures are worked out from the price a buyer bids now, before
//! charges.

use flinttrade_core::Decimal;
use flinttrade_core::instrument::{InstrumentKind, SymbolStyle, symbol::parse_contract};
use flinttrade_view::engine::{AccountHolding, AccountList, AccountPosition};

use crate::{
    chain_view::ChainView,
    underlying::{Strike, Underlying},
};

/// Shares of one company an account holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owned {
    /// The share, as options on it are named.
    pub on: Underlying,
    /// How many are held.
    pub held: u64,
    /// Those neither pledged nor on their way.
    pub free: u64,
}

/// The shares held in `list`, each company once, most held first by name.
#[must_use]
pub fn owned(list: &AccountList<AccountHolding>) -> Vec<Owned> {
    let whole = |value: Decimal| u64::try_from(value.max(Decimal::ZERO).floor()).unwrap_or(0);
    let mut all: Vec<Owned> = Vec::new();
    for row in &list.rows {
        let code = row.symbol.strip_suffix("-EQ").unwrap_or(&row.symbol);
        let (Some(on), "NSE" | "BSE") = (Underlying::new(code), row.exchange.as_str()) else {
            continue;
        };
        let held = whole(row.quantity);
        let free = whole(row.quantity - row.pledged - row.awaiting_delivery);
        // An NSE fund coded like a commodity has no calls to sell.
        if on.is_index() || on.commodity().is_some() || held == 0 {
            continue;
        }
        match all.iter_mut().find(|one| one.on == on) {
            Some(one) => {
                one.held += held;
                one.free += free;
            }
            None => all.push(Owned { on, held, free }),
        }
    }
    all.sort_by(|a, b| a.on.as_str().cmp(b.on.as_str()));
    all
}

/// The units of calls on `on` that `positions` already has sold, which the
/// same shares can't cover twice. A bought call takes nothing off: the sold
/// one may still be exercised.
#[must_use]
pub fn sold_calls(positions: &AccountList<AccountPosition>, on: Underlying) -> u64 {
    positions
        .rows
        .iter()
        .filter(|row| row.quantity < Decimal::ZERO)
        .filter(|row| {
            let name = row.contract.as_deref().unwrap_or(&row.symbol);
            [SymbolStyle::Canonical, SymbolStyle::Exchange]
                .into_iter()
                .find_map(|style| parse_contract(style, name))
                .is_some_and(|c| c.kind == InstrumentKind::Call && c.underlying == on.as_str())
        })
        .map(|row| u64::try_from(row.quantity.abs().ceil()).unwrap_or(u64::MAX))
        .fold(0, u64::saturating_add)
}

/// How many whole lots of `lot` units `free` shares cover.
#[must_use]
pub fn lots(free: u64, lot: u32) -> u32 {
    if lot == 0 {
        return 0;
    }
    u32::try_from(free / u64::from(lot)).unwrap_or(u32::MAX)
}

/// One call that could be sold.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// Its strike.
    pub strike: Strike,
    /// What a buyer pays for one unit.
    pub price: Decimal,
    /// `price` is a buyer's bid now, not only the last trade.
    pub bid: bool,
    /// What all the units bring in.
    pub premium: Decimal,
    /// The same as a part of what the shares are worth now.
    pub kept: Decimal,
    /// The gain, with the premium, if the shares go at the strike, as a
    /// part of what they are worth now.
    pub called: Decimal,
    /// The call's delta: about how likely the price is to end above the
    /// strike.
    pub above: Option<f64>,
}

/// The calls in `view` at or above `spot` for `units` shares, lowest strike
/// first. Strikes with no price are left out.
#[must_use]
pub fn calls(view: &ChainView, spot: Decimal, units: u64) -> Vec<Call> {
    if spot <= Decimal::ZERO {
        return Vec::new();
    }
    view.rows
        .iter()
        .filter_map(|row| {
            let strike = Strike::new(Decimal::try_from(row.strike).ok()?.round_dp(2))?;
            if strike.price() < spot {
                return None;
            }
            let bid = row.call.bid.filter(|bid| *bid > Decimal::ZERO);
            let price = bid.or(row.call.last).filter(|p| *p > Decimal::ZERO)?;
            Some(Call {
                strike,
                price,
                bid: bid.is_some(),
                premium: price * Decimal::from(units),
                kept: price / spot,
                called: (strike.price() - spot + price) / spot,
                above: row.call.greeks.map(|g| g.delta),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{chain_view, feed::Feed};

    fn dec(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    fn row(symbol: &str, exchange: &str, quantity: u32, pledged: u32) -> serde_json::Value {
        serde_json::json!({
            "symbol": symbol, "exchange": exchange, "quantity": quantity.to_string(),
            "awaiting_delivery": "10", "pledged": pledged.to_string()
        })
    }

    #[test]
    fn only_free_shares_count_and_a_company_is_named_once() {
        let rows = [
            row("TCS-EQ", "NSE", 400, 100),
            row("RELIANCE", "NSE", 600, 0),
            row("RELIANCE", "BSE", 50, 0),
            row("SOMEBOND", "MCX", 50, 0),
            row("INFY", "NSE", 5, 0),
        ];
        let list = AccountList {
            rows: rows
                .into_iter()
                .map(|r| serde_json::from_value(r).expect("holding"))
                .collect(),
            unread: Vec::new(),
        };
        let all = owned(&list);
        let told: Vec<(&str, u64, u64)> = all
            .iter()
            .map(|o| (o.on.as_str(), o.held, o.free))
            .collect();
        assert_eq!(
            told,
            [("INFY", 5, 0), ("RELIANCE", 650, 630), ("TCS", 400, 290)]
        );
    }

    #[test]
    fn calls_already_sold_on_the_share_are_counted() {
        let position = |symbol: &str, contract: Option<&str>, quantity: i64| {
            serde_json::from_value(serde_json::json!({
                "symbol": symbol, "contract": contract, "exchange": "NFO",
                "product": "NRML", "quantity": quantity.to_string()
            }))
            .expect("position")
        };
        let list = AccountList {
            rows: vec![
                position("X", Some("RELIANCE26JAN271420CE"), -500),
                position("RELIANCE27JAN1440CE", None, -500),
                position("X", Some("RELIANCE26JAN271500CE"), 500),
                position("X", Some("RELIANCE26JAN271300PE"), -500),
                position("X", Some("TCS26JAN273000CE"), -175),
                position("RELIANCE", None, -10),
            ],
            unread: Vec::new(),
        };
        let on = |code| Underlying::new(code).expect("share");
        assert_eq!(sold_calls(&list, on("RELIANCE")), 1_000);
        assert_eq!(sold_calls(&list, on("TCS")), 175);
        assert_eq!(sold_calls(&list, on("INFY")), 0);
    }

    #[test]
    fn lots_are_whole() {
        assert_eq!(lots(1_499, 500), 2);
        assert_eq!(lots(499, 500), 0);
        assert_eq!(lots(499, 0), 0);
    }

    #[test]
    fn a_call_says_what_it_pays_and_gives_up() {
        let feed = Feed::test_market(
            5,
            time::Date::from_calendar_date(2026, time::Month::December, 14).expect("date"),
        );
        let mut view = chain_view::build(&feed, feed.expiry, 3);
        let row = view.rows.last_mut().expect("row");
        row.call.bid = Some(dec("10"));
        let strike = dec("24500");
        row.strike = 24_500.0;
        let spot = dec("24000");
        let all = calls(&view, spot, 150);
        assert!(all.iter().all(|call| call.strike.price() >= spot));
        let last = all.last().expect("call");
        assert_eq!(last.strike.price(), strike);
        assert!(last.bid);
        assert_eq!(last.premium, dec("1500"));
        assert_eq!(last.kept, dec("10") / spot);
        assert_eq!(last.called, dec("510") / spot);
        // Nobody bids and it never traded: no price is made up.
        let row = view.rows.last_mut().expect("row");
        row.call.bid = None;
        row.call.last = None;
        assert_eq!(calls(&view, spot, 150).len(), all.len() - 1);
        assert!(calls(&view, Decimal::ZERO, 150).is_empty());
    }
}
