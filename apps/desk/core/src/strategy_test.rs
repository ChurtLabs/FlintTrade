//! Testing a strategy on past prices: what is asked of the engine, and what
//! its answers say.
//!
//! The engine runs the test on candles it keeps, in the background, and
//! nothing here reaches an order. Its trades have no charges and no
//! slippage: they are for laying beside another platform's list, so the page
//! never adds them up to a profit.

use flinttrade_core::Decimal;
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::CandleSize;
use flinttrade_view::engine::{TestRefusal, TestSide, TestTrade, route::iso_date};
use flinttrade_view::journal::parse_day;
use flinttrade_view::words::strategy_test as w;
use time::{Date, Duration};

/// India's clock, in minutes ahead of UTC.
pub const INDIA: i32 = 330;

/// What is tested.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// The latest version of a saved strategy.
    Saved(i64),
    /// One that is not saved.
    Unsaved(Box<StrategyFile>),
    /// A script, run unchanged through candles of this size.
    Script(String, CandleSize),
}

/// What it trades: a share, or an index by its points.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Traded {
    /// Its exchange's code: `NSE`.
    pub exchange: String,
    /// Its code: `ITC`.
    pub symbol: String,
    /// FlintTrade's id: `NSE:INE154A01025`.
    pub instrument: String,
}

/// The indices offered without a search.
#[must_use]
pub fn indices() -> [Traded; 3] {
    [
        ("NSE_INDEX", "NIFTY", "NSE_INDEX:Nifty 50"),
        ("NSE_INDEX", "BANKNIFTY", "NSE_INDEX:Nifty Bank"),
        ("BSE_INDEX", "SENSEX", "BSE_INDEX:SENSEX"),
    ]
    .map(|(exchange, symbol, instrument)| Traded {
        exchange: exchange.to_owned(),
        symbol: symbol.to_owned(),
        instrument: instrument.to_owned(),
    })
}

/// The lengths of time offered, by how many days.
pub const SPANS: [(i64, &str); 4] = [
    (30, w::MONTH),
    (91, w::QUARTER),
    (365, w::YEAR),
    (1_095, w::THREE_YEARS),
];

/// The first and last day of a span of `days` that ends the day before
/// `today`, written out: today's candles are not all there yet.
#[must_use]
pub fn span(days: i64, today: Date) -> (String, String) {
    let last = today - Duration::days(1);
    (iso_date(last - Duration::days(days - 1)), iso_date(last))
}

/// What the person filled in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// What it trades.
    pub traded: Option<Traded>,
    /// The first day, as written.
    pub from: String,
    /// The last.
    pub to: String,
    /// The starting money, as written.
    pub money: String,
    /// Another platform's list of trades and its clock's distance from UTC,
    /// in minutes.
    pub list: Option<(String, i32)>,
}

/// Money as written; `None` when the box is empty.
///
/// # Errors
///
/// What to say when it does not read.
pub fn money(text: &str) -> Result<Option<Decimal>, &'static str> {
    let text = text.trim().replace([',', '\u{20b9}', ' '], "");
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<Decimal>()
        .ok()
        .filter(|money| *money > Decimal::ZERO)
        .map(Some)
        .ok_or(w::NEEDS_MONEY)
}

impl Asked {
    /// The request that starts the test of `target`.
    ///
    /// # Errors
    ///
    /// What to say when something is missing or does not read.
    pub fn body(&self, target: &Target) -> Result<Vec<u8>, &'static str> {
        let traded = self.traded.as_ref().ok_or(w::NEEDS_SHARE)?;
        let (from, to) = parse_day(&self.from)
            .zip(parse_day(&self.to))
            .filter(|(from, to)| from <= to)
            .ok_or(w::NEEDS_DAYS)?;
        let mut body = serde_json::json!({
            "instrument": traded.instrument,
            "from": iso_date(from),
            "to": iso_date(to),
        });
        match target {
            Target::Saved(id) => body["id"] = serde_json::json!(id),
            Target::Unsaved(file) => body["strategy"] = serde_json::json!(file),
            Target::Script(text, candle) => {
                body["script"] = serde_json::json!({
                    "text": text,
                    "symbol": traded.symbol,
                    "exchange": traded.exchange,
                    "candle": candle.to_string(),
                });
            }
        }
        if let Some(money) = money(&self.money)? {
            body["money"] = serde_json::json!(money);
        }
        if let Some((text, zone)) = &self.list {
            body["list"] = serde_json::json!({ "text": text, "zone_minutes": zone });
        }
        Ok(body.to_string().into_bytes())
    }
}

/// Why a test was refused or failed, a line each: ours first, then what the
/// engine added.
#[must_use]
pub fn why(refusal: &TestRefusal) -> Vec<String> {
    let mut lines = vec![w::failed(&refusal.error).to_owned()];
    // Where the code says it all, the engine's words only repeat it.
    if !matches!(
        refusal.error.as_str(),
        "strategy_mistakes" | "lot_size_needed"
    ) {
        lines.extend(refusal.message.clone());
    }
    lines.extend(refusal.problems.iter().map(|p| p.message.clone()));
    lines
}

/// The points a trade made for each unit, before charges.
#[must_use]
pub fn points(trade: &TestTrade) -> Decimal {
    match trade.side {
        TestSide::Buy => trade.exit_price - trade.entry_price,
        TestSide::Sell => trade.entry_price - trade.exit_price,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn asked() -> Asked {
        let (from, to) = span(365, date!(2026 - 12 - 29));
        Asked {
            traded: Some(Traded {
                exchange: "NSE".into(),
                symbol: "ITC".into(),
                instrument: "NSE:INE154A01025".into(),
            }),
            from,
            to,
            ..Asked::default()
        }
    }

    fn json(asked: &Asked, target: &Target) -> serde_json::Value {
        serde_json::from_slice(&asked.body(target).expect("a body")).expect("JSON")
    }

    #[::core::prelude::v1::test]
    fn a_span_ends_the_day_before_today() {
        assert_eq!(
            span(30, date!(2026 - 12 - 29)),
            ("2026-11-29".to_owned(), "2026-12-28".to_owned())
        );
    }

    #[::core::prelude::v1::test]
    fn a_saved_strategy_is_asked_for_by_its_number_and_nothing_else() {
        assert_eq!(
            json(&asked(), &Target::Saved(3)),
            serde_json::json!({
                "instrument": "NSE:INE154A01025",
                "from": "2025-12-29",
                "to": "2026-12-28",
                "id": 3,
            })
        );
    }

    #[::core::prelude::v1::test]
    fn a_script_names_what_it_trades_and_money_and_a_list_go_with_it() {
        let asked = Asked {
            money: "₹ 1,00,000".into(),
            list: Some(("a,b".into(), INDIA)),
            ..asked()
        };
        let body = json(
            &asked,
            &Target::Script("print()".into(), CandleSize::Minutes(5)),
        );
        assert_eq!(
            body["script"],
            serde_json::json!({
                "text": "print()", "symbol": "ITC", "exchange": "NSE", "candle": "5m",
            })
        );
        assert_eq!(body["money"], "100000");
        assert_eq!(body["list"]["zone_minutes"], 330);
    }

    #[::core::prelude::v1::test]
    fn what_is_missing_is_said_before_anything_is_sent() {
        let target = Target::Saved(1);
        let mut form = asked();
        form.traded = None;
        assert_eq!(form.body(&target), Err(w::NEEDS_SHARE));
        for (from, to) in [
            ("", "2026-12-28"),
            ("2026-02-30", "2026-12-28"),
            ("2026-12-28", "2026-01-01"),
        ] {
            let form = Asked {
                from: from.into(),
                to: to.into(),
                ..asked()
            };
            assert_eq!(form.body(&target), Err(w::NEEDS_DAYS));
        }
        for money in ["none", "0", "-5"] {
            let form = Asked {
                money: money.into(),
                ..asked()
            };
            assert_eq!(form.body(&target), Err(w::NEEDS_MONEY));
        }
    }

    #[::core::prelude::v1::test]
    fn a_refusal_is_told_in_words_with_the_engines_own_after() {
        let refusal: TestRefusal = serde_json::from_str(
            r#"{"error":"bad_list","message":"line 3: \"x\" is not a price"}"#,
        )
        .expect("reads");
        assert_eq!(
            why(&refusal),
            [w::failed("bad_list"), "line 3: \"x\" is not a price"]
        );
    }

    #[::core::prelude::v1::test]
    fn a_sold_trade_gains_when_the_price_falls() {
        let trade: TestTrade = serde_json::from_str(
            r#"{"side":"sell","units":"3","entry_time":"2026-12-24T10:05:00+05:30","entry_price":"410.5","exit_time":"2026-12-24T10:10:00+05:30","exit_price":"408","exit_reason":"stop"}"#,
        )
        .expect("reads");
        assert_eq!(points(&trade), Decimal::new(25, 1));
    }
}
