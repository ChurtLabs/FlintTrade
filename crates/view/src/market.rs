//! The view models of the Market and News widgets: how the whole market
//! stands, what the funds did, who holds the open futures and options, and
//! news of shares.
//!
//! The figures are the engine's answers ([`crate::engine::route`]). One that
//! was not given is `None`, which a client says and never shows as zero.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use serde::Deserialize;

/// [`crate::engine::route::PRICE_MARKET`]'s answer, inside an
/// [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct MarketNow {
    /// The prices are today's, from Upstox. Otherwise the last close.
    pub live: bool,
    /// Why they are not: `sign_in`, `busy` or `unavailable`.
    #[serde(default)]
    pub why_not_live: Option<String>,
    /// The day they are of, `2026-12-29`.
    pub day: String,
    /// When live prices were read.
    #[serde(default)]
    pub as_of: Option<IstDateTime>,
    /// How many shares rose and fell.
    pub breadth: Breadth,
    /// The indices, in the order to show them.
    pub indices: Vec<Index>,
    /// What could not be had: `indices`, `year_range`, `corporate_actions`.
    #[serde(default)]
    pub missing: Vec<String>,
}

/// How many of NSE's shares rose and fell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Breadth {
    /// Above the close before.
    pub up: u32,
    /// Below it.
    pub down: u32,
    /// At it.
    pub same: u32,
    /// At their highest of a year.
    pub year_highs: u32,
    /// At their lowest.
    pub year_lows: u32,
    /// Not counted: no trade, or a split or the like that day.
    #[serde(default)]
    pub left_out: u32,
}

/// What an index is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexOf {
    /// The market, or its larger or smaller shares.
    Market,
    /// How much NIFTY is expected to swing.
    Vix,
    /// One sector.
    Sector,
}

/// One index.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Index {
    /// NSE's name for it.
    pub name: String,
    /// What it is of.
    pub of: IndexOf,
    /// Its level.
    pub last: Decimal,
    /// From the close before, in percent.
    #[serde(default)]
    pub change_percent: Option<Decimal>,
}

impl MarketNow {
    /// India VIX.
    #[must_use]
    pub fn vix(&self) -> Option<&Index> {
        self.indices.iter().find(|index| index.of == IndexOf::Vix)
    }

    /// The indices of the whole market.
    pub fn market(&self) -> impl Iterator<Item = &Index> {
        self.indices
            .iter()
            .filter(|index| index.of == IndexOf::Market)
    }

    /// The sectors, the one that rose most first; those with no change known
    /// come last.
    #[must_use]
    pub fn sectors(&self) -> Vec<&Index> {
        let mut found: Vec<&Index> = self
            .indices
            .iter()
            .filter(|index| index.of == IndexOf::Sector)
            .collect();
        found.sort_by_key(|index| std::cmp::Reverse(index.change_percent));
        found
    }
}

/// [`crate::engine::route::PRICE_FUNDS`]'s answer, inside an
/// [`Answer`](crate::engine::Answer). Amounts are in crore rupees.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Funds {
    /// What the funds did with shares by day, the newest first, the saved days
    /// included; `None` when there is none and none could be had.
    pub days: Option<Vec<FundDay>>,
    /// Why there are no newer ones than the saved: `sign_in`, `busy` or `unavailable`.
    #[serde(default)]
    pub why_no_days: Option<String>,
    /// Who holds the open futures and options; `None` while NSE's file is
    /// not in.
    pub open: Option<OpenContracts>,
}

/// One day of the funds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FundDay {
    /// The day.
    pub day: String,
    /// Foreign funds (FII and FPI).
    pub foreign: Option<Traded>,
    /// Indian funds (DII).
    pub indian: Option<Traded>,
}

/// What was bought and sold, in crore rupees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Traded {
    /// Bought.
    pub bought: Decimal,
    /// Sold.
    pub sold: Decimal,
    /// Bought less sold.
    pub net: Decimal,
}

/// Who held the open futures and options at a day's end.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct OpenContracts {
    /// The day.
    pub day: String,
    /// The day `net_before` is of.
    #[serde(default)]
    pub before: Option<String>,
    /// Each kind of trader.
    pub held: Vec<HeldBy>,
}

/// A kind of trader, as NSE sorts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    /// People and companies who trade through a broker.
    Client,
    /// Indian funds.
    Indian,
    /// Foreign funds.
    Foreign,
    /// Brokers, for themselves.
    Pro,
}

/// What one kind of trader holds, in contracts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct HeldBy {
    /// Who.
    pub who: Who,
    /// Index futures.
    pub index_futures: Sides,
    /// Index calls.
    pub index_calls: Sides,
    /// Index puts.
    pub index_puts: Sides,
    /// Futures on shares.
    pub share_futures: Sides,
    /// Calls on shares.
    pub share_calls: Sides,
    /// Puts on shares.
    pub share_puts: Sides,
}

/// Contracts held bought and sold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Sides {
    /// Bought.
    pub long: u64,
    /// Sold.
    pub short: u64,
    /// Bought less sold.
    pub net: i64,
    /// The same, the trading day before.
    #[serde(default)]
    pub net_before: Option<i64>,
}

impl Sides {
    /// How much `net` moved since the day before.
    #[must_use]
    pub fn change(&self) -> Option<i64> {
        self.net.checked_sub(self.net_before?)
    }

    /// The part held bought, in percent.
    #[must_use]
    pub fn long_percent(&self) -> Option<Decimal> {
        let all = Decimal::from(self.long).checked_add(self.short.into())?;
        Decimal::from(self.long)
            .checked_mul(Decimal::ONE_HUNDRED)?
            .checked_div(all)
    }
}

/// [`crate::engine::route::PRICE_NEWS`]'s answer, inside an
/// [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct News {
    /// Who gives it.
    pub from: String,
    /// The stories, the newest first.
    pub stories: Vec<Story>,
}

/// One story. Its words are a stranger's.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Story {
    /// When it came.
    pub at: IstDateTime,
    /// Its title.
    pub title: String,
    /// Its first lines.
    #[serde(default)]
    pub text: String,
    /// The article.
    #[serde(default)]
    pub link: Option<String>,
    /// The shares asked for that it names.
    #[serde(default)]
    pub symbols: Vec<String>,
}

impl Story {
    /// The article's address, when it is one to open.
    #[must_use]
    pub fn page(&self) -> Option<&str> {
        self.link
            .as_deref()
            .filter(|link| link.starts_with("https://"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_market_reads_and_its_sectors_stand_by_how_far_they_rose() {
        let now: MarketNow = serde_json::from_str(
            r#"{"live": false, "why_not_live": "sign_in", "day": "2026-12-29", "as_of": null,
            "breadth": {"up": 1, "down": 2, "same": 0, "year_highs": 1, "year_lows": 1, "left_out": 1},
            "indices": [{"name": "Nifty 50", "of": "market", "last": "26000", "change_percent": "0.5"},
                {"name": "India VIX", "of": "vix", "last": "12.6", "change_percent": "5"},
                {"name": "Nifty Auto", "of": "sector", "last": "10", "change_percent": null},
                {"name": "Nifty IT", "of": "sector", "last": "197", "change_percent": "-1.5"},
                {"name": "Nifty Bank", "of": "sector", "last": "51000", "change_percent": "2"}],
            "missing": []}"#,
        )
        .expect("reads");
        assert_eq!(now.vix().expect("vix").last, Decimal::new(126, 1));
        assert_eq!(now.market().count(), 1);
        let order: Vec<&str> = now.sectors().iter().map(|of| of.name.as_str()).collect();
        assert_eq!(order, ["Nifty Bank", "Nifty IT", "Nifty Auto"]);
    }

    #[test]
    fn the_funds_read_and_a_part_not_had_is_none() {
        let side = r#"{"long": 30, "short": 90, "net": -60, "net_before": -50}"#;
        let text = format!(
            r#"{{"unit": "crore", "days": null, "why_no_days": "sign_in",
            "open": {{"day": "2026-12-29", "before": "2026-12-28", "held": [{{"who": "foreign",
            "index_futures": {side}, "index_calls": {side}, "index_puts": {side},
            "share_futures": {side}, "share_calls": {side}, "share_puts": {side}}}]}}}}"#
        );
        let funds: Funds = serde_json::from_str(&text).expect("reads");
        assert_eq!(funds.days, None);
        let held = funds.open.expect("open").held[0];
        assert_eq!(held.who, Who::Foreign);
        assert_eq!(held.index_futures.change(), Some(-10));
        assert_eq!(held.index_futures.long_percent(), Some(Decimal::from(25)));
        assert_eq!(Sides::default().long_percent(), None);
        assert_eq!(Sides::default().change(), None);
    }

    #[test]
    fn only_a_secure_address_opens() {
        let news: News = serde_json::from_str(
            r#"{"from": "Upstox", "stories": [
            {"at": "2026-12-30T09:30:00+05:30", "title": "A", "text": "", "link": "javascript:x"},
            {"at": "2026-12-30T09:30:00+05:30", "title": "B", "link": "https://example.com/b"}]}"#,
        )
        .expect("reads");
        assert_eq!(news.stories[0].page(), None);
        assert_eq!(news.stories[1].page(), Some("https://example.com/b"));
    }
}
