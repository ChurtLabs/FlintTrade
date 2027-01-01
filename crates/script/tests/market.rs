//! What a script in the box is told, and what becomes of its orders.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_script::{Market, OrderStatus, Other, Setup};
use flinttrade_strategy::orders::{Candle, FillReason, Side};
use flinttrade_strategy::plain::trades;
use serde_json::{Value, json};

/// 09:15 IST on Monday 21 December 2026.
const MONDAY: i64 = 1_797_824_700_000;
const MINUTE: i64 = 60_000;

fn candle(at: i64, prices: [&str; 4]) -> Candle {
    let [open, high, low, close] =
        prices.map(|price| Decimal::from_str_exact(price).expect("a price"));
    Candle {
        open_time: IstDateTime::from_unix_millis(at).expect("a time"),
        close_time: IstDateTime::from_unix_millis(at + 5 * MINUTE).expect("a time"),
        open,
        high,
        low,
        close,
        volume: Decimal::ONE_HUNDRED,
    }
}

/// Four candles on Monday and one on Tuesday. The first is already past when
/// the script starts.
fn candles() -> Vec<Candle> {
    let tuesday = MONDAY + 24 * 60 * MINUTE;
    vec![
        candle(MONDAY, ["100", "101", "99", "100.5"]),
        candle(MONDAY + 5 * MINUTE, ["101", "104", "100", "103"]),
        candle(MONDAY + 10 * MINUTE, ["103.5", "106", "102", "105"]),
        candle(MONDAY + 15 * MINUTE, ["105", "107", "95", "96"]),
        candle(tuesday, ["90", "92", "88", "91"]),
    ]
}

struct Talk<'a>(Market<'a>);

impl Talk<'_> {
    fn ask(&mut self, question: &Value) -> Value {
        let answer = self.0.answer(question.to_string().as_bytes());
        serde_json::from_slice(&answer.expect("an answer")).expect("JSON")
    }

    fn next(&mut self) -> Value {
        self.ask(&json!({"ask": "next", "until": 0}))
    }

    fn place(&mut self, action: &str, kind: &str, quantity: &str, price: &str) -> Value {
        let (price, trigger) = if kind.starts_with("SL") {
            ("0", price)
        } else {
            (price, "0")
        };
        self.ask(&json!({
            "ask": "place", "symbol": "SBIN", "exchange": "NSE", "action": action, "kind": kind,
            "quantity": quantity, "price": price, "trigger": trigger, "product": "NRML",
        }))
    }

    fn look(&mut self, symbol: &str, have: usize) -> Value {
        self.ask(&json!({"ask": "look", "symbol": symbol, "exchange": "NSE", "have": have}))
    }

    /// The units held of the first symbol that any are held of.
    fn units(&mut self) -> String {
        let held = self.ask(&json!({"ask": "positions"}));
        let units = held["positions"][0]["units"].as_str();
        units.unwrap_or("0").to_owned()
    }
}

fn setup(candles: &[Candle]) -> Setup<'_> {
    Setup {
        symbol: "SBIN",
        exchange: "NSE",
        minutes: 5,
        candles,
        from: 1,
        others: &[],
    }
}

/// Runs `steps` and lists each trade as side, units, entry, exit and reason.
fn traded(steps: impl FnOnce(&mut Talk<'_>)) -> Vec<(Side, String, String, String, FillReason)> {
    let candles = candles();
    let mut talk = Talk(Market::new("", &setup(&candles)));
    steps(&mut talk);
    let (_, updates) = talk.0.finish();
    trades(&updates)
        .into_iter()
        .map(|t| {
            (
                t.entry.side,
                t.entry.units.to_string(),
                t.entry.price.to_string(),
                t.exit.price.to_string(),
                t.exit.reason,
            )
        })
        .collect()
}

#[test]
fn the_script_sees_the_past_and_only_the_opening_of_the_candle_it_is_in() {
    let candles = candles();
    let mut talk = Talk(Market::new("print(1)", &setup(&candles)));
    assert_eq!(talk.ask(&json!({"ask": "script"}))["script"], "print(1)");
    let start = talk.ask(&json!({"ask": "start"}));
    assert_eq!(start["minutes"], 5);
    assert_eq!(start["at"], MONDAY + 5 * MINUTE);
    assert_eq!(start["then"], MONDAY + 10 * MINUTE);
    let seen = talk.look("SBIN", 0);
    let past = json!([[MONDAY, "100", "101", "99", "100.5", "100"]]);
    assert_eq!(seen["past"], past);
    let now = json!([MONDAY + 5 * MINUTE, "101", "101", "101", "101"]);
    assert_eq!(seen["now"], now);

    assert_eq!(talk.next()["at"], MONDAY + 10 * MINUTE);
    let seen = talk.look("SBIN", 1);
    let past = json!([[MONDAY + 5 * MINUTE, "101", "104", "100", "103", "100"]]);
    assert_eq!(seen["past"], past);
    assert_eq!(seen["now"][4], "103.5");
}

#[test]
fn a_long_wait_passes_several_candles_and_the_end_is_said() {
    let candles = candles();
    let mut talk = Talk(Market::new("", &setup(&candles)));
    let next = talk.ask(&json!({"ask": "next", "until": MONDAY + 16 * MINUTE}));
    assert_eq!(next["at"], MONDAY + 15 * MINUTE);
    let past = talk.look("SBIN", 1);
    assert_eq!(past["past"].as_array().expect("candles").len(), 2);
    talk.next();
    let last = talk.next();
    assert_eq!(last, json!({"over": true}));
    assert_eq!(talk.next(), json!({"over": true}));
}

#[test]
fn it_tells_how_much_of_the_candles_is_behind_it() {
    let candles = candles();
    let mut setup = setup(&candles);
    setup.from = 1;
    let mut market = Market::new("", &setup);
    assert_eq!(market.percent(), 0);
    for _ in 1..=candles.len() {
        market.answer(br#"{"ask":"next","until":0}"#);
    }
    assert_eq!(market.percent(), 100);
}

#[test]
fn a_market_order_fills_at_the_price_the_script_sees() {
    let trades = traded(|talk| {
        assert_eq!(talk.place("BUY", "MARKET", "10", "0"), json!({"order": 1}));
        assert_eq!(talk.units(), "10");
        talk.next();
        talk.place("SELL", "MARKET", "10", "0");
        assert_eq!(talk.units(), "0");
    });
    let one = (
        Side::Buy,
        "10".into(),
        "101".into(),
        "103.5".into(),
        FillReason::Close,
    );
    assert_eq!(trades, [one]);
}

#[test]
fn an_order_larger_than_the_position_turns_it_round() {
    let trades = traded(|talk| {
        talk.place("BUY", "MARKET", "10", "0");
        talk.next();
        talk.place("SELL", "MARKET", "25", "0");
        assert_eq!(talk.units(), "-15");
        talk.next();
        talk.place("BUY", "MARKET", "5", "0");
        assert_eq!(talk.units(), "-10");
    });
    let sides: Vec<_> = trades.iter().map(|t| (t.0, t.1.as_str())).collect();
    assert_eq!(sides, [(Side::Buy, "10"), (Side::Sell, "5")]);
}

#[test]
fn a_limit_order_waits_for_its_price() {
    let trades = traded(|talk| {
        talk.place("BUY", "LIMIT", "1", "102.5");
        // Better than asked, because the price is already below it.
        assert_eq!(talk.units(), "1");
        talk.place("SELL", "LIMIT", "1", "106");
        talk.next();
        assert_eq!(talk.units(), "1");
        talk.next();
        assert_eq!(talk.units(), "0");
    });
    assert_eq!(trades[0].2, "101");
    assert_eq!(
        (trades[0].3.as_str(), trades[0].4),
        ("106", FillReason::Target)
    );
}

#[test]
fn a_stop_fills_at_its_price_or_at_a_worse_opening() {
    let inside = traded(|talk| {
        talk.place("BUY", "MARKET", "1", "0");
        talk.place("SELL", "SL-M", "1", "100");
        talk.next();
    });
    assert_eq!(
        (inside[0].3.as_str(), inside[0].4),
        ("100", FillReason::Stop)
    );
    let gap = traded(|talk| {
        talk.ask(&json!({"ask": "next", "until": MONDAY + 15 * MINUTE}));
        talk.place("BUY", "MARKET", "1", "0");
        talk.place("SELL", "SL-M", "1", "94");
        talk.next();
        assert_eq!(talk.units(), "0");
    });
    assert_eq!(gap[0].3, "90");
}

#[test]
fn a_stop_with_a_limit_waits_when_the_price_jumps_past_it() {
    let candles = candles();
    let mut talk = Talk(Market::new("", &setup(&candles)));
    talk.ask(&json!({"ask": "next", "until": MONDAY + 15 * MINUTE}));
    talk.place("BUY", "MARKET", "1", "0");
    talk.ask(&json!({
        "ask": "place", "symbol": "SBIN", "exchange": "NSE", "action": "SELL", "kind": "SL", "quantity": "1",
        "price": "93", "trigger": "94", "product": "NRML",
    }));
    talk.next();
    assert_eq!(talk.units(), "1", "it opened at 90, below the limit of 93");
}

#[test]
fn an_intraday_position_is_closed_with_the_day() {
    let candles = candles();
    let mut talk = Talk(Market::new("", &setup(&candles)));
    let answer = talk.ask(&json!({
        "ask": "place", "symbol": "SBIN", "exchange": "NSE", "action": "BUY", "kind": "MARKET", "quantity": "1",
        "price": "0", "trigger": "0", "product": "MIS",
    }));
    assert_eq!(answer, json!({"order": 1}));
    talk.ask(&json!({
        "ask": "place", "symbol": "SBIN", "exchange": "NSE", "action": "SELL", "kind": "SL-M", "quantity": "1",
        "price": "0", "trigger": "50", "product": "MIS",
    }));
    talk.ask(&json!({"ask": "next", "until": MONDAY + 24 * 60 * MINUTE}));
    assert_eq!(talk.units(), "0");
    let notes = talk.0.notes();
    assert!(
        notes
            .iter()
            .any(|note| note.contains("last price of the day"))
    );
    assert!(
        notes
            .iter()
            .any(|note| note.contains("between two trading days"))
    );
    let (orders, updates) = talk.0.finish();
    assert_eq!(trades(&updates)[0].exit.price, Decimal::from(96));
    assert_eq!(orders[1].status, OrderStatus::Cancelled);
}

#[test]
fn a_waiting_order_can_be_cancelled_and_looked_up() {
    let candles = candles();
    let mut talk = Talk(Market::new("", &setup(&candles)));
    talk.place("BUY", "LIMIT", "1", "50");
    let orders = talk.ask(&json!({"ask": "orders"}));
    assert_eq!(orders["orders"][0]["status"], "open");
    let cancel = json!({"ask": "cancel", "order": 1});
    assert_eq!(talk.ask(&cancel), json!({"done": true}));
    assert_eq!(talk.ask(&cancel), json!({"done": false}));
    let orders = talk.ask(&json!({"ask": "orders"}));
    assert_eq!(orders["orders"][0]["status"], "cancelled");
}

#[test]
fn an_order_that_makes_no_sense_is_refused_and_kept() {
    let candles = candles();
    let mut talk = Talk(Market::new("", &setup(&candles)));
    for (action, kind, quantity, price) in [
        ("BUY", "MARKET", "0", "0"),
        ("BUY", "MARKET", "-5", "0"),
        ("BUY", "MARKET", "1.5", "0"),
        ("BUY", "MARKET", "lots", "0"),
        ("BUY", "MARKET", "1e30", "0"),
        ("HOLD", "MARKET", "1", "0"),
        ("BUY", "ICEBERG", "1", "0"),
        ("BUY", "LIMIT", "1", "0"),
        ("BUY", "SL-M", "1", "0"),
    ] {
        let answer = talk.place(action, kind, quantity, price);
        assert!(answer["refused"].is_string(), "{action} {kind} {quantity}");
    }
    assert_eq!(talk.units(), "0");
    assert!(talk.0.notes().iter().any(|note| note.contains('9')));
}

#[test]
fn nonsense_and_a_script_that_never_waits_end_the_test() {
    let candles = candles();
    let mut market = Market::new("", &setup(&candles));
    for question in [&b"\xff\xfe"[..], b"{}", b"[]", br#"{"ask":"keys"}"#] {
        assert_eq!(market.answer(question), None);
    }
    assert!(market.stopped().is_some());

    let mut market = Market::new("", &setup(&candles));
    let asked = (0..1_000_000)
        .take_while(|_| market.answer(br#"{"ask":"positions"}"#).is_some())
        .count();
    assert!(asked < 100_000);
    assert!(market.stopped().expect("a reason").contains("wait"));
}

#[test]
fn the_reason_the_script_side_gives_is_kept() {
    let candles = candles();
    let mut market = Market::new("", &setup(&candles));
    let stop = br#"{"ask":"stop","why":"client.optionchain"}"#;
    assert_eq!(market.answer(stop), None);
    assert_eq!(market.stopped(), Some("client.optionchain"));
    assert_eq!(market.answer(br#"{"ask":"positions"}"#), None);
}

#[test]
fn a_changed_order_keeps_its_number_and_a_bad_change_leaves_it_alone() {
    let candles = candles();
    let mut talk = Talk(Market::new("", &setup(&candles)));
    talk.place("BUY", "LIMIT", "1", "50");
    let mut change = json!({
        "ask": "change", "order": 1, "action": "BUY", "kind": "LIMIT", "quantity": "x",
        "price": "102", "trigger": "0", "product": "NRML",
    });
    assert!(talk.ask(&change)["refused"].is_string());
    let orders = talk.ask(&json!({"ask": "orders"}));
    assert_eq!(orders["orders"][0]["price"], "50");
    assert_eq!(orders["orders"][0]["status"], "open");

    change["quantity"] = "2".into();
    assert_eq!(talk.ask(&change), json!({"order": 1}));
    assert_eq!(talk.units(), "2", "102 is above the opening of 101");
    assert!(talk.ask(&change)["refused"].is_string(), "it has filled");
}

#[test]
fn a_note_is_kept_once_and_there_is_a_most() {
    let candles = candles();
    let mut talk = Talk(Market::new("", &setup(&candles)));
    for number in [1, 1, 2] {
        talk.ask(&json!({"ask": "note", "what": format!("note {number}")}));
    }
    assert_eq!(talk.0.notes(), ["note 1", "note 2"]);
    for number in 0..1000 {
        talk.ask(&json!({"ask": "note", "what": format!("note {number}")}));
    }
    assert!(talk.0.notes().len() <= 50);
}

/// A second symbol, with no candle at 09:25 and one of its own at 09:35.
fn others() -> Vec<Other> {
    vec![Other {
        symbol: "ITC".to_owned(),
        exchange: "NSE".to_owned(),
        candles: vec![
            candle(MONDAY, ["400", "401", "399", "400"]),
            candle(MONDAY + 5 * MINUTE, ["400", "404", "396", "402"]),
            candle(MONDAY + 15 * MINUTE, ["403", "405", "401", "404"]),
            candle(MONDAY + 20 * MINUTE, ["410", "411", "409", "410"]),
        ],
    }]
}

#[test]
fn each_symbol_has_its_own_prices_and_position() {
    let (candles, others) = (candles(), others());
    let mut setup = setup(&candles);
    setup.others = &others;
    let mut talk = Talk(Market::new("", &setup));
    let buy = |product: &str| {
        json!({
            "ask": "place", "symbol": "ITC", "exchange": "NSE", "action": "BUY", "kind": "MARKET",
            "quantity": "5", "price": "0", "trigger": "0", "product": product,
        })
    };
    // One is carried while the other is for the day.
    talk.ask(&buy("MIS"));
    talk.place("SELL", "MARKET", "1", "0");
    let held = talk.ask(&json!({"ask": "positions"}));
    assert_eq!(held["positions"][0]["units"], "-1");
    assert_eq!(held["positions"][1]["symbol"], "ITC");
    assert_eq!(held["positions"][1]["average"], "400");

    talk.next();
    let seen = talk.look("ITC", 2);
    assert_eq!(seen, json!({"past": [], "now": null}), "nothing was traded");
    talk.ask(&buy("MIS"));
    assert_eq!(
        talk.ask(&json!({"ask": "orders"}))["orders"][2]["status"],
        "open"
    );
    talk.next();
    let order = &talk.ask(&json!({"ask": "orders"}))["orders"][2];
    assert_eq!(
        (&order["average"], &order["product"]),
        (&json!("403"), &json!("MIS"))
    );
    assert_eq!(
        talk.next()["at"],
        MONDAY + 20 * MINUTE,
        "only the second has one"
    );
    assert_eq!(talk.look("SBIN", 4)["now"], Value::Null);

    talk.next();
    let held = talk.ask(&json!({"ask": "positions"}));
    assert_eq!(held["positions"].as_array().expect("a list").len(), 1);
    let (orders, updates) = talk.0.finish();
    assert_eq!(
        (orders[0].symbol.as_str(), orders[1].symbol.as_str()),
        ("ITC", "SBIN")
    );
    let exits: Vec<_> = trades(&updates)
        .iter()
        .map(|t| t.exit.price.to_string())
        .collect();
    assert_eq!(exits, ["410", "410"]);
}

#[test]
fn a_symbol_it_was_not_given_is_named() {
    let candles = candles();
    let mut market = Market::new("", &setup(&candles));
    let look = br#"{"ask":"look","symbol":"TCS","exchange":"NSE","have":0}"#;
    assert_eq!(market.answer(look), None);
    assert_eq!(market.needed(), Some(("TCS", "NSE")));
    assert!(market.stopped().expect("a reason").contains("TCS on NSE"));
}

/// The prices inside the first candle of the test, one by one.
fn inside(talk: &mut Talk<'_>) -> Vec<f64> {
    let mut prices = Vec::new();
    loop {
        let seen = talk.look("SBIN", 1);
        if seen["now"][0] != MONDAY + 5 * MINUTE {
            return prices;
        }
        prices.push(
            seen["now"][4]
                .as_str()
                .expect("a price")
                .parse()
                .expect("a number"),
        );
        talk.ask(&json!({"ask": "price"}));
    }
}

#[test]
fn live_prices_go_to_both_ends_and_first_to_the_one_that_hurts() {
    let candles = candles();
    // Open 101, high 104, low 100, close 103.
    for (side, low_first) in [(None, true), (Some("BUY"), true), (Some("SELL"), false)] {
        let mut setup = setup(&candles);
        setup.from = 0;
        let mut talk = Talk(Market::new("", &setup));
        talk.ask(&json!({"ask": "start", "live": true}));
        if let Some(side) = side {
            talk.place(side, "MARKET", "1", "0");
        }
        while talk.look("SBIN", 0)["now"][0] == MONDAY {
            talk.ask(&json!({"ask": "price"}));
        }
        let prices = inside(&mut talk);
        assert!((10..=40).contains(&prices.len()), "{}", prices.len());
        assert_eq!((prices[0], prices[prices.len() - 1]), (101.0, 103.0));
        let at = |wanted: f64| {
            let same = |price: &f64| (price - wanted).abs() < 1e-9;
            prices.iter().position(same).expect("it got there")
        };
        assert_eq!(at(100.0) < at(104.0), low_first, "{side:?}");
        let farthest = prices.windows(2).map(|two| (two[0] - two[1]).abs());
        assert!(farthest.fold(0.0, f64::max) < 0.5);
    }
}

#[test]
fn orders_follow_the_live_prices() {
    let candles = candles();
    let mut talk = Talk(Market::new("", &setup(&candles)));
    talk.ask(&json!({"ask": "start", "live": true}));
    talk.place("BUY", "MARKET", "1", "0");
    talk.place("SELL", "SL-M", "1", "100.5");
    talk.place("SELL", "LIMIT", "1", "103.9");
    let first = talk.ask(&json!({"ask": "price"}));
    assert!(first["at"].as_i64().expect("a time") < MONDAY + 10 * MINUTE);
    assert_eq!(talk.units(), "1");
    inside(&mut talk);
    let (orders, updates) = talk.0.finish();
    let price = |index: usize| match &orders[index].status {
        OrderStatus::Filled(price) => price.to_string(),
        status => panic!("{status:?}"),
    };
    assert_eq!(
        (price(1), price(2)),
        ("100.5".to_owned(), "103.9".to_owned())
    );
    assert_eq!(trades(&updates)[0].exit.reason, FillReason::Stop);
}
