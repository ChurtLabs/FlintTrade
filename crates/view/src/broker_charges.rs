//! What a broker says it charged ([`crate::engine::route::JOURNAL_CHARGES`]),
//! beside what FlintTrade estimated for the trades it kept of that account.

use flinttrade_core::Decimal;
use serde::Deserialize;

use crate::words::broker_charges as w;

/// The most days of one ask.
pub const MOST_DAYS: i64 = 366;

/// The brokers that say what they charged, by adapter.
pub const TELL: [&str; 1] = ["upstox"];

/// The engine's answer, inside an [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BrokerCharges {
    /// One for each kind of trading with a charge or a trade.
    pub segments: Vec<Segment>,
    /// All of them together.
    pub total: Total,
    /// The kinds the broker gave no answer for.
    #[serde(default)]
    pub unread: Vec<String>,
}

/// One kind of trading.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Segment {
    /// `shares`, `futures_options`, `commodities` or `currency`.
    pub segment: String,
    /// What the broker charged.
    pub charged: Charged,
    /// FlintTrade's estimate for the trades it kept; `None` when it has none.
    pub estimated: Option<Decimal>,
    /// How many trades it kept.
    pub trades: u32,
    /// For how many of them no charge could be worked out.
    pub not_estimated: u32,
}

/// A broker's charges, in rupees.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[allow(missing_docs)]
pub struct Charged {
    pub total: Decimal,
    pub brokerage: Decimal,
    pub gst: Decimal,
    pub stt: Decimal,
    pub stamp_duty: Decimal,
    pub exchange: Decimal,
    pub clearing: Decimal,
    pub ipft: Decimal,
    pub sebi: Decimal,
    pub depository: Decimal,
    pub others: Decimal,
}

/// Every kind together.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Total {
    /// What the broker charged.
    pub charged: Decimal,
    /// FlintTrade's estimate; `None` when it has none.
    pub estimated: Option<Decimal>,
}

impl BrokerCharges {
    /// What was charged, by what it was for, the largest first and without
    /// those of nothing. They add up to the broker's total where its own do.
    #[must_use]
    pub fn by_kind(&self) -> Vec<(&'static str, Decimal)> {
        let of = |amount: fn(&Charged) -> Decimal| -> Decimal {
            self.segments.iter().map(|one| amount(&one.charged)).sum()
        };
        let mut kinds = vec![
            (w::BROKERAGE, of(|c| c.brokerage)),
            (w::STT, of(|c| c.stt)),
            (w::GST, of(|c| c.gst)),
            (w::STAMP_DUTY, of(|c| c.stamp_duty)),
            (w::EXCHANGE, of(|c| c.exchange)),
            (w::CLEARING, of(|c| c.clearing)),
            (w::IPFT, of(|c| c.ipft)),
            (w::SEBI, of(|c| c.sebi)),
            (w::DEPOSITORY, of(|c| c.depository)),
            (w::OTHERS, of(|c| c.others)),
        ];
        kinds.retain(|(_, amount)| !amount.is_zero());
        kinds.sort_by_key(|(_, amount)| std::cmp::Reverse(*amount));
        kinds
    }

    /// Charged less estimated: above zero when the broker took more. Only
    /// where FlintTrade estimated every trade it kept.
    #[must_use]
    pub fn difference(&self) -> Option<Decimal> {
        let whole = self.segments.iter().all(Segment::whole);
        self.total
            .estimated
            .filter(|_| whole)
            .map(|estimated| self.total.charged - estimated)
    }

    /// Trades with no estimate, over every kind.
    #[must_use]
    pub fn not_estimated(&self) -> u32 {
        self.segments.iter().map(|one| one.not_estimated).sum()
    }
}

impl Segment {
    /// Whether the estimate covers every trade, so that it can be held
    /// against what was charged.
    fn whole(&self) -> bool {
        self.not_estimated == 0 && self.estimated.is_some()
    }

    /// As [`BrokerCharges::difference`], for this kind.
    #[must_use]
    pub fn difference(&self) -> Option<Decimal> {
        self.estimated
            .filter(|_| self.whole())
            .map(|estimated| self.charged.total - estimated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(estimated: &str, not_estimated: u32) -> BrokerCharges {
        serde_json::from_str(&format!(
            r#"{{"account":"upstox/main","segments":[{{"segment":"shares","charged":{{
            "total":"59.77","brokerage":"20","gst":"3.7","stt":"15","stamp_duty":"2",
            "exchange":"0.56","clearing":"0","ipft":"0","sebi":"0.01","depository":"18.5",
            "others":"0"}},"estimated":{estimated},"trades":2,"not_estimated":{not_estimated}}}],
            "total":{{"charged":"59.77","estimated":{estimated}}},"unread":["currency"]}}"#
        ))
        .expect("charges")
    }

    #[test]
    fn what_was_charged_is_listed_by_what_it_was_for() {
        let charges = read(r#""58.00""#, 0);
        let kinds = charges.by_kind();
        assert_eq!(kinds.len(), 7, "those of nothing are left out");
        assert_eq!(kinds[0].0, w::BROKERAGE);
        assert_eq!(
            kinds.iter().map(|(_, amount)| *amount).sum::<Decimal>(),
            charges.total.charged
        );
        assert_eq!(charges.unread, ["currency"]);
    }

    #[test]
    fn a_difference_needs_an_estimate_for_every_trade() {
        assert_eq!(
            read(r#""58.00""#, 0).difference(),
            Some(Decimal::new(177, 2))
        );
        assert_eq!(read(r#""58.00""#, 1).difference(), None);
        assert_eq!(read("null", 0).difference(), None);
        assert_eq!(read(r#""58.00""#, 1).segments[0].difference(), None);
    }
}
