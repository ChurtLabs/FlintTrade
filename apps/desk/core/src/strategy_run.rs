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
use crate::underlying::INDICES;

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

/// The indices with options, for a strategy that picks its own.
#[must_use]
pub fn indices() -> [Traded; 7] {
    INDICES.map(|index| Traded {
        exchange: match index.as_str() {
            "SENSEX" | "BANKEX" => "BSE_INDEX",
            _ => "NSE_INDEX",
        }
        .to_owned(),
        symbol: index.as_str().to_owned(),
    })
}

impl Traded {
    fn is_share(&self) -> bool {
        matches!(self.exchange.as_str(), "NSE" | "BSE")
    }

    /// The products it can be held as, by the engine's code, with their
    /// words.
    #[must_use]
    pub fn products(&self) -> [(&'static str, &'static str); 2] {
        let kept = if self.is_share() {
            ("CNC", w::DELIVERY)
        } else {
            ("NRML", w::CARRY)
        };
        [("MIS", w::INTRADAY), kept]
    }

    /// What they mean.
    #[must_use]
    pub fn products_detail(&self) -> &'static str {
        if self.is_share() {
            w::PRODUCT_SHARE
        } else {
            w::PRODUCT_CONTRACT
        }
    }
}

/// What the person filled in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// What it trades.
    pub traded: Option<Traded>,
    /// How it holds what it trades, by the engine's code; as the strategy
    /// says when `None`.
    pub product: Option<&'static str>,
    /// The money it works with, as written.
    pub money: String,
    /// The codes of the engine's warnings the person has read.
    pub understood: Vec<String>,
}

impl Asked {
    /// Takes what it trades. What was read or chosen for another does not
    /// stand.
    pub fn trade(&mut self, traded: Traded) {
        let offered = traded.products();
        self.product
            .take_if(|chosen| !offered.iter().any(|(code, _)| code == chosen));
        self.traded = Some(traded);
        self.understood.clear();
    }

    /// Takes the product with the engine's `code`; as the strategy says for
    /// any other.
    pub fn hold(&mut self, code: &str) {
        let offered = self.traded.as_ref().map(Traded::products);
        self.product = offered
            .into_iter()
            .flatten()
            .map(|(known, _)| known)
            .find(|known| *known == code);
        self.understood.clear();
    }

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
        if let Some(product) = self.product {
            body["product"] = product.into();
        }
        if !self.understood.is_empty() {
            body["understood"] = serde_json::json!(self.understood);
        }
        Ok(body.to_string().into_bytes())
    }
}

/// Whether one still works.
#[must_use]
pub const fn at_work(run: &StrategyRun) -> bool {
    matches!(run.state, AtWork::Preparing | AtWork::Running)
}

/// Whether it holds anything: what it trades, or options it picked.
#[must_use]
pub fn is_holding(run: &StrategyRun) -> bool {
    run.position.is_some() || run.legs.as_ref().is_some_and(|legs| !legs.is_empty())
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
    fn a_product_and_what_was_read_stand_only_for_what_they_were_chosen_for() {
        let traded = |exchange: &str| Traded {
            exchange: exchange.into(),
            symbol: "X".into(),
        };
        let json = |asked: &Asked| -> serde_json::Value {
            serde_json::from_slice(&asked.body(3).expect("a body")).expect("JSON")
        };
        let mut asked = Asked::default();
        asked.trade(traded("NSE"));
        asked.hold("CNC");
        asked.understood = vec!["position_held".into()];
        assert_eq!(json(&asked)["product"], "CNC");
        assert_eq!(
            json(&asked)["understood"],
            serde_json::json!(["position_held"])
        );
        // Delivery is for shares alone.
        asked.trade(traded("NFO"));
        assert_eq!((asked.product, asked.understood.len()), (None, 0));
        asked.hold("CNC");
        assert_eq!(asked.product, None);
        asked.hold("MIS");
        asked.trade(traded("BSE"));
        assert_eq!(asked.product, Some("MIS"));
        asked.understood = vec!["position_held".into()];
        asked.hold("");
        assert_eq!((asked.product, asked.understood.len()), (None, 0));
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
    fn an_index_is_offered_by_its_own_exchange_and_held_as_a_contract() {
        let offered = indices();
        assert_eq!(offered[0].exchange, "NSE_INDEX");
        assert_eq!(
            (&*offered[5].exchange, &*offered[5].symbol),
            ("BSE_INDEX", "SENSEX")
        );
        assert_eq!(offered[0].products()[1].0, "NRML");
    }

    #[::core::prelude::v1::test]
    fn options_it_picked_count_as_held() {
        assert!(!is_holding(&run(r#","state":"running","legs":[]"#)));
        assert!(is_holding(&run(
            r#","state":"running","legs":[{"symbol":"NIFTY29DEC2626000CE","side":"sell","units":"65","average_price":"120","since":"2026-12-30T10:05:00+05:30"}]"#
        )));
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
