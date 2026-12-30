//! A saved strategy at work on the Practice account: what starting one asks
//! of the engine, what it may trade, and what the engine's answers say.
//!
//! The engine runs it, and has no way from there to a Live account. The
//! desk only starts it, shows it and stops it, each on the user's press.

use flinttrade_view::engine::{AtWork, RunOrder, StrategyRun, TestRefusal};
use flinttrade_view::words::{strategy_run as w, strategy_test as tw};

use crate::instrument::Instrument;
use crate::live::book::IdBook;
use crate::strategy_test::money;

/// What one trades, by the codes an order names it with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Traded {
    /// `NSE`, `NFO`.
    pub exchange: String,
    /// `ITC`, `NIFTY29DEC26FUT`.
    pub symbol: String,
}

/// The contracts and shares of `shown` that `book` knows how to trade, each
/// once and in the order given.
pub fn on_screen(book: &IdBook, shown: impl IntoIterator<Item = Instrument>) -> Vec<Traded> {
    let mut found: Vec<Traded> = Vec::new();
    for instrument in shown {
        let Some(contract) = book.contract(instrument) else {
            continue;
        };
        let traded = Traded {
            exchange: contract.exchange.to_owned(),
            symbol: contract.symbol,
        };
        if !found.contains(&traded) {
            found.push(traded);
        }
    }
    found
}

/// What the person filled in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// What it trades.
    pub traded: Option<Traded>,
    /// The money it works with, as written.
    pub money: String,
}

impl Asked {
    /// The request that starts saved strategy `id`, at its latest version.
    ///
    /// # Errors
    ///
    /// What to say when something is missing or does not read.
    pub fn body(&self, id: i64) -> Result<Vec<u8>, &'static str> {
        let traded = self.traded.as_ref().ok_or(tw::NEEDS_SHARE)?;
        let mut body = serde_json::json!({
            "id": id,
            "exchange": traded.exchange,
            "symbol": traded.symbol,
        });
        if let Some(money) = money(&self.money)? {
            body["money"] = serde_json::json!(money);
        }
        Ok(body.to_string().into_bytes())
    }
}

/// Whether one still works.
#[must_use]
pub const fn at_work(run: &StrategyRun) -> bool {
    matches!(run.state, AtWork::Preparing | AtWork::Running)
}

/// Why one was not started or stopped, a line each: ours first, then what
/// the engine added.
#[must_use]
pub fn why(refusal: &TestRefusal) -> Vec<String> {
    let mut lines = vec![w::refused(&refusal.error).to_owned()];
    // Where the code says it all, the engine's words only repeat it.
    if refusal.error != "strategy_mistakes" {
        lines.extend(refusal.message.clone());
    }
    lines.extend(refusal.problems.iter().map(|p| p.message.clone()));
    lines
}

/// Why one ended by itself, a line each; none when the user stopped it or
/// it still works.
#[must_use]
pub fn ended(run: &StrategyRun) -> Vec<String> {
    match run.reason.as_deref() {
        None | Some("user") => Vec::new(),
        Some("order_unclear") => vec![w::ended("order_unclear").to_owned()],
        Some(code) => std::iter::once(w::ended(code).to_owned())
            // Only a strategy's own fault is told in the engine's words.
            .chain(run.message.clone().filter(|_| code == "strategy_stopped"))
            .collect(),
    }
}

/// Whether `order` is one that did not do what the strategy wanted.
#[must_use]
pub fn went_wrong(order: &RunOrder) -> bool {
    matches!(order.state.as_str(), "refused" | "not_done")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book;
    use crate::underlying::Underlying;

    fn run(more: &str) -> StrategyRun {
        serde_json::from_str(&format!(
            r#"{{"id":1,"strategy":3,"version":null,"name":"Cross","exchange":"NSE","symbol":"ITC","product":"MIS","candle":"5m","started":"2026-12-30T10:00:00+05:30"{more}}}"#
        ))
        .expect("reads")
    }

    #[::core::prelude::v1::test]
    fn a_start_names_the_strategy_what_it_trades_and_the_money() {
        let mut asked = Asked::default();
        assert_eq!(asked.body(3), Err(tw::NEEDS_SHARE));
        asked.traded = Some(Traded {
            exchange: "NSE".into(),
            symbol: "ITC".into(),
        });
        let json = |asked: &Asked| -> serde_json::Value {
            serde_json::from_slice(&asked.body(3).expect("a body")).expect("JSON")
        };
        assert_eq!(
            json(&asked),
            serde_json::json!({"id": 3, "exchange": "NSE", "symbol": "ITC"})
        );
        asked.money = "₹ 1,00,000".into();
        assert_eq!(json(&asked)["money"], "100000");
        asked.money = "0".into();
        assert_eq!(asked.body(3), Err(tw::NEEDS_MONEY));
    }

    #[::core::prelude::v1::test]
    fn a_contract_on_screen_is_offered_once_by_its_own_code() {
        let book = IdBook::from_engine(&book::testing::engine_answer());
        let future = Instrument::Future {
            underlying: Underlying::NIFTY,
        };
        let offered = on_screen(&book, [future, future]);
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].exchange, "NFO");
        assert!(offered[0].symbol.starts_with("NIFTY") && offered[0].symbol.ends_with("FUT"));
        assert!(on_screen(&IdBook::default(), [future]).is_empty());
    }

    #[::core::prelude::v1::test]
    fn an_end_the_user_did_not_ask_for_says_why() {
        assert!(ended(&run(r#","state":"running","reason":null"#)).is_empty());
        assert!(ended(&run(r#","state":"stopped","reason":"user""#)).is_empty());
        assert_eq!(
            ended(&run(r#","state":"stopped","reason":"kill_switch""#)),
            [w::ended("kill_switch")]
        );
        assert_eq!(
            ended(&run(
                r#","state":"failed","reason":"strategy_stopped","message":"No number.""#
            )),
            [w::ended("strategy_stopped"), "No number."]
        );
    }

    #[::core::prelude::v1::test]
    fn a_refused_order_shows_the_engines_own_words() {
        let order = |json: &str| -> RunOrder { serde_json::from_str(json).expect("reads") };
        let refused = order(
            r#"{"at":"2026-12-30T10:05:00+05:30","state":"refused","code":"cooldown","message":"Wait 40 seconds."}"#,
        );
        assert!(went_wrong(&refused));
        assert_eq!(w::because(&refused), "Wait 40 seconds.");
        let skipped = order(
            r#"{"at":"2026-12-30T10:05:00+05:30","state":"skipped","id":"long","code":"no_size"}"#,
        );
        assert!(!went_wrong(&skipped));
        assert_eq!(w::because(&skipped), "Its size came to less than one lot.");
        for (state, code, says) in [
            (
                "skipped",
                "too_late",
                "It was past the time for new entries.",
            ),
            (
                "refused",
                "too_late",
                "The signal was too old by the time it came.",
            ),
            (
                "skipped",
                "lost_too_much",
                "It has lost as much as its own limit allows.",
            ),
        ] {
            let turned_away = order(&format!(
                r#"{{"at":"2026-12-30T10:05:00+05:30","state":"{state}","code":"{code}"}}"#
            ));
            assert_eq!(w::because(&turned_away), says);
        }
        let filled = order(
            r#"{"at":"2026-12-30T10:05:00+05:30","state":"filled","side":"sell","units":"3","price":"411.5","reason":"stop"}"#,
        );
        assert_eq!(w::did(&filled, "3", "411.50"), "Sold 3 at 411.50");
        assert_eq!(w::because(&filled), "Stop");
    }
}
