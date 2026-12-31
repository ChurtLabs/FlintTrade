//! The 17 kinds of trader the first release is for, each from the first
//! order to the last: it goes in the way that trader goes in, is protected or
//! watched the way they do it, and comes out with its charges counted.
//!
//! Finding a trade (scans, calendars, order flow, the option chain) and the
//! screens have their own tests, in the host and the desk.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_core::orders::nse_daily::Measures;
use flinttrade_core::practice::crypto::Perpetual;
use flinttrade_engine::{Engine, InProcess, Response};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use support::*;
use time::macros::{date, time};
use time::{Date, Time};

const PAIR: &str = "/api/v1/orders/pair";
const GROUPS: &str = "/api/v1/group-stops";
const NIFTY_PUT: &str = "NIFTY29DEC2624000PE";
const NIFTY_FUTURE: &str = "NIFTY29DEC26FUT";
const SHARE_FUTURE: &str = "RELIANCE29DEC26FUT";
const SHARE_CALL: &str = "RELIANCE29DEC26540CE";
const CRUDE: &str = "CRUDEOILM18JAN27FUT";

/// One trader on a Practice account of ₹10,00,000.
struct Trader {
    engine: Engine,
    world: Shared,
    bearer: String,
}

/// A trader at their desk on Monday 21 December 2026, 10:30.
fn trader() -> Trader {
    let (engine, world) = support::engine();
    world.with(|w| {
        w.now = Some(open_market());
        for (contract, lot_size, freeze) in [
            ("NFO:NIFTY29DEC2624000PE", 65, Some(1_800)),
            ("NFO:NIFTY29DEC26FUT", 65, Some(1_800)),
            ("NFO:RELIANCE29DEC26FUT", 500, Some(40_000)),
            ("NFO:RELIANCE29DEC26540CE", 500, Some(40_000)),
            ("MCX:CRUDEOILM18JAN27FUT", 10, None),
        ] {
            let terms = ContractTerms { lot_size, freeze };
            w.terms.insert(contract.to_owned(), terms);
        }
    });
    Trader {
        engine,
        world,
        bearer: practice_token(),
    }
}

impl Trader {
    fn now(&self) -> IstDateTime {
        self.world.with(|w| w.now).expect("now")
    }

    /// Minutes go by.
    fn wait(&self, minutes: i64) {
        let then = self.now().as_offset() + time::Duration::minutes(minutes);
        self.world
            .with(|w| w.now = Some(IstDateTime::from_offset(then)));
    }

    fn on(&self, day: Date, at: Time) {
        self.world.with(|w| w.now = Some(IstDateTime::new(day, at)));
    }

    fn margin(&self, each: &str) {
        self.world.with(|w| w.unit_margin = Some(d(each)));
    }

    fn price(&self, exchange: &str, symbol: &str, price: &str) {
        self.engine.on_tick(exchange, symbol, d(price), self.now());
    }

    fn ask(&self, path: &str, body: &Value) -> Response {
        self.world.with(|w| w.monotonic += Decimal::ONE);
        self.engine.handle(&post(path, Some(&self.bearer), body))
    }

    fn ok(&self, path: &str, body: &Value) -> Value {
        let answer = self.ask(path, body);
        assert!(answer.status.is_success(), "{body}: {:?}", answer.body);
        answer.body
    }

    /// An order at the market, filled at once.
    fn trade(&self, action: &str, at: (&str, &str, &str), quantity: i64) {
        let done = self.ok(PLACE, &order(action, at, quantity, "MARKET", "0"));
        assert_eq!(done["order_status"], "COMPLETE", "{done}");
    }

    /// An order at `price` or better, that waits when the market is away.
    fn limit(&self, action: &str, at: (&str, &str, &str), quantity: i64, price: &str) -> Value {
        self.ok(PLACE, &order(action, at, quantity, "LIMIT", price))
    }

    /// An order that sells or buys at the market once `trigger` is reached.
    fn stop(&self, action: &str, at: (&str, &str, &str), quantity: i64, trigger: &str) -> Value {
        let mut body = order(action, at, quantity, "SL-M", "0");
        body["trigger_price"] = json!(trigger);
        self.ok(PLACE, &body)
    }

    fn held(&self, symbol: &str) -> i64 {
        self.engine.with_state(|state| {
            let held = state.practice.book.positions.iter();
            held.filter(|p| p.symbol == symbol).map(|p| p.net_qty).sum()
        })
    }

    /// Nothing is held or blocked any more, every fill has its charges, and
    /// what was made or lost, before them.
    fn out(&self) -> Decimal {
        self.engine.with_state(|state| {
            let book = &state.practice.book;
            for position in &book.positions {
                assert_eq!(position.net_qty, 0, "{} is still held", position.symbol);
            }
            assert_eq!(book.capital.used_margin, Decimal::ZERO);
            assert!(!book.trades.is_empty());
            for trade in &book.trades {
                assert!(trade.charges.total() > Decimal::ZERO, "{}", trade.symbol);
            }
            book.positions.iter().map(|p| p.realised_pnl).sum()
        })
    }
}

/// `at` is the exchange, the symbol and the product.
fn order(
    action: &str,
    (exchange, symbol, product): (&str, &str, &str),
    quantity: i64,
    kind: &str,
    price: &str,
) -> Value {
    json!({
        "symbol": symbol, "exchange": exchange, "action": action, "quantity": quantity,
        "product": product, "order_type": kind, "price": price,
        "broker": "upstox", "account_id": "A1", "instrument": format!("{exchange}:1"),
    })
}

const INTRADAY: (&str, &str, &str) = ("NSE", "RELIANCE", "MIS");
const DELIVERY: (&str, &str, &str) = ("NSE", "RELIANCE", "CNC");

#[test]
fn kind_01_a_learner_buys_one_share_and_sells_it() {
    let learner = trader();
    learner.price("NSE", "RELIANCE", "500");
    learner.trade("BUY", INTRADAY, 1);
    learner.price("NSE", "RELIANCE", "510");
    learner.wait(3);
    learner.price("NSE", "RELIANCE", "510");
    learner.trade("SELL", INTRADAY, 1);
    assert!(learner.out() > d("8"), "ten rupees less the slippage");
}

#[test]
fn kind_02_a_scalper_rests_at_a_price_moves_it_and_is_out_in_minutes() {
    let scalper = trader();
    scalper.price("NSE", "RELIANCE", "500");
    let resting = scalper.limit("BUY", INTRADAY, 20, "499");
    assert_eq!(resting["order_status"], "PENDING");
    let mut moved = order("BUY", INTRADAY, 20, "LIMIT", "499.50");
    moved["order_id"] = resting["order_id"].clone();
    scalper.ok(MODIFY, &moved);
    scalper.price("NSE", "RELIANCE", "499.50");
    assert_eq!(scalper.held("RELIANCE"), 20);
    let target = scalper.limit("SELL", INTRADAY, 20, "501");
    assert_eq!(target["order_status"], "PENDING");
    scalper.price("NSE", "RELIANCE", "501");
    assert_eq!(scalper.out(), d("30"), "₹1.50 on 20 shares");
}

#[test]
fn kind_03_an_intraday_trader_sells_first_and_the_day_closes_what_is_left() {
    let intraday = trader();
    intraday.margin("100");
    intraday.price("NSE", "RELIANCE", "500");
    intraday.trade("SELL", INTRADAY, 10);
    intraday.stop("BUY", INTRADAY, 10, "505");
    intraday.on(date!(2026 - 12 - 21), time!(15:20));
    intraday.price("NSE", "RELIANCE", "490");
    assert_eq!(intraday.held("RELIANCE"), -10, "the stop was not reached");
    assert_eq!(intraday.engine.practice_square_off().closed.len(), 1);
    assert!(intraday.out() > d("80"));
}

#[test]
fn kind_04_an_option_buyer_rides_a_call_with_a_stop_under_it() {
    let buyer = trader();
    let call = ("NFO", NIFTY_CALL, "MIS");
    buyer.price("NFO", NIFTY_CALL, "118");
    buyer.limit("BUY", call, 65, "118");
    assert_eq!(buyer.held(NIFTY_CALL), 65);
    buyer.wait(3);
    let mut stop = order("SELL", call, 65, "SL", "99");
    stop["trigger_price"] = json!("100");
    buyer.ok(PLACE, &stop);
    buyer.price("NFO", NIFTY_CALL, "100");
    assert!(buyer.out() < Decimal::ZERO, "the stop took the loss");
}

#[test]
fn kind_05_an_option_seller_closes_both_legs_at_one_joint_stop() {
    let seller = trader();
    seller.margin("1500");
    for (symbol, price) in [(NIFTY_CALL, "118"), (NIFTY_PUT, "110")] {
        seller.price("NFO", symbol, price);
        seller.limit("SELL", ("NFO", symbol, "NRML"), 65, price);
        assert_eq!(seller.held(symbol), -65);
    }
    let leg = |symbol: &str| json!({"exchange": "NFO", "symbol": symbol, "product": "NRML"});
    let both = json!({
        "name": "Strangle", "legs": [leg(NIFTY_CALL), leg(NIFTY_PUT)],
        "loss": "2000", "profit": null,
    });
    assert_eq!(seller.ask(GROUPS, &both).status, StatusCode::CREATED);
    seller.wait(5);
    seller.price("NFO", NIFTY_PUT, "95");
    seller.price("NFO", NIFTY_CALL, "170");
    let lost = seller.out();
    assert!((d("-2600")..=d("-2000")).contains(&lost), "{lost}");
}

#[test]
fn kind_06_a_holder_writes_a_call_on_the_shares_they_keep() {
    let holder = trader();
    holder.price("NSE", "RELIANCE", "520");
    holder.trade("BUY", DELIVERY, 500);
    let call = ("NFO", SHARE_CALL, "NRML");
    holder.margin("150");
    holder.price("NFO", SHARE_CALL, "9");
    holder.limit("SELL", call, 500, "9");
    assert_eq!(holder.held(SHARE_CALL), -500);
    holder.wait(5);
    holder.price("NFO", SHARE_CALL, "3");
    holder.limit("BUY", call, 500, "3");
    assert_eq!(holder.held(SHARE_CALL), 0);
    assert_eq!(holder.held("RELIANCE"), 500, "the shares stay");
    holder.price("NSE", "RELIANCE", "520");
    holder.trade("SELL", DELIVERY, 500);
    holder.out();
}

#[test]
fn kind_07_an_overnight_trader_buys_today_and_sells_tomorrow() {
    let overnight = trader();
    overnight.on(date!(2026 - 12 - 21), time!(15:10));
    overnight.price("NSE", "RELIANCE", "500");
    overnight.trade("BUY", DELIVERY, 50);
    assert!(overnight.engine.practice_square_off().closed.is_empty());
    assert_eq!(overnight.held("RELIANCE"), 50, "delivery stays overnight");
    overnight.on(date!(2026 - 12 - 22), time!(9:20));
    overnight.price("NSE", "RELIANCE", "507");
    overnight.trade("SELL", DELIVERY, 50);
    assert!(overnight.out() > d("250"));
}

#[test]
fn kind_08_a_swing_trader_holds_for_days_with_a_target_waiting() {
    let swing = trader();
    swing.price("NSE", "RELIANCE", "500");
    swing.trade("BUY", DELIVERY, 100);
    swing.on(date!(2026 - 12 - 29), time!(10:00));
    swing.price("NSE", "RELIANCE", "530");
    let target = swing.limit("SELL", DELIVERY, 100, "540");
    assert_eq!(target["order_status"], "PENDING");
    swing.price("NSE", "RELIANCE", "540");
    assert!(swing.out() > d("3900"));
}

#[test]
fn kind_09_a_rebalancer_sells_one_share_to_buy_another() {
    let rules = trader();
    rules.price("NSE", "RELIANCE", "500");
    rules.trade("BUY", DELIVERY, 100);
    rules.on(date!(2027 - 01 - 04), time!(10:00));
    let into = ("NSE", "INFY", "CNC");
    for (symbol, price) in [("RELIANCE", "520"), ("INFY", "1300")] {
        rules.price("NSE", symbol, price);
    }
    rules.trade("SELL", DELIVERY, 40);
    rules.trade("BUY", into, 16);
    assert_eq!((rules.held("RELIANCE"), rules.held("INFY")), (60, 16));
    rules.trade("SELL", DELIVERY, 60);
    rules.trade("SELL", into, 16);
    rules.out();
}

/// Practice lends no money: the order goes to a stand-in broker in Live.
#[test]
fn kind_10_an_mtf_trader_buys_on_the_brokers_money_and_sells() {
    let (engine, world) = engine_sending();
    let bought = order("BUY", ("NSE", "RELIANCE", "MTF"), 10, "LIMIT", "2500");
    let answer = engine.handle(&post(PLACE, Some(&live_token()), &bought));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    world.with(|w| {
        w.monotonic += Decimal::ONE;
        let mut held = position("RELIANCE", "10");
        held.product = "MTF".to_owned();
        w.positions = vec![held];
    });
    let sold = order("SELL", ("NSE", "RELIANCE", "MTF"), 10, "LIMIT", "2500");
    let answer = engine.handle(&post(PLACE, Some(&live_token()), &sold));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let sent = world.with(|w| w.sent.clone());
    let products: Vec<_> = sent
        .iter()
        .map(|one| one.order.as_ref().expect("order").product.code())
        .collect();
    assert_eq!(products, ["MTF", "MTF"]);
}

#[test]
fn kind_11_a_futures_trader_carries_a_lot_on_margin() {
    let futures = trader();
    let future = ("NFO", NIFTY_FUTURE, "NRML");
    futures.margin("3000");
    futures.price("NFO", NIFTY_FUTURE, "24000");
    futures.trade("BUY", future, 65);
    let blocked = futures
        .engine
        .with_state(|state| state.practice.book.capital.used_margin);
    assert_eq!(blocked, d("195000"));
    futures.on(date!(2026 - 12 - 22), time!(10:00));
    futures.price("NFO", NIFTY_FUTURE, "24100");
    futures.trade("SELL", future, 65);
    assert!(futures.out() > Decimal::ZERO);
}

#[test]
fn kind_12_an_arbitrageur_opens_and_closes_two_legs_together() {
    let arbitrage = trader();
    arbitrage.margin("100");
    arbitrage.price("NSE", "RELIANCE", "500");
    arbitrage.price("NFO", SHARE_FUTURE, "504");
    let legs = |share: &str, future: &str| {
        json!({"legs": [
            order(share, DELIVERY, 500, "MARKET", "0"),
            order(future, ("NFO", SHARE_FUTURE, "NRML"), 500, "MARKET", "0"),
        ]})
    };
    arbitrage.ok(PAIR, &legs("BUY", "SELL"));
    assert_eq!(arbitrage.held("RELIANCE"), 500);
    assert_eq!(arbitrage.held(SHARE_FUTURE), -500);
    arbitrage.on(date!(2026 - 12 - 28), time!(15:00));
    arbitrage.price("NSE", "RELIANCE", "530");
    arbitrage.price("NFO", SHARE_FUTURE, "530");
    arbitrage.ok(PAIR, &legs("SELL", "BUY"));
    arbitrage.out();
}

#[test]
fn kind_13_a_results_trader_buys_both_sides_before_the_news() {
    let news = trader();
    for (symbol, price) in [(NIFTY_CALL, "118"), (NIFTY_PUT, "110")] {
        news.price("NFO", symbol, price);
        news.limit("BUY", ("NFO", symbol, "NRML"), 65, price);
    }
    news.on(date!(2026 - 12 - 22), time!(9:20));
    for (symbol, price) in [(NIFTY_CALL, "210"), (NIFTY_PUT, "60")] {
        news.price("NFO", symbol, price);
        news.limit("SELL", ("NFO", symbol, "NRML"), 65, price);
    }
    assert!(news.out() > d("2000"));
}

#[test]
fn kind_14_an_ipo_trader_buys_a_listing_that_is_for_delivery_only() {
    let listing = trader();
    listing.world.with(|w| {
        let only = Measures {
            delivery_only: true,
            ..Measures::default()
        };
        w.measures.insert("RELIANCE".to_owned(), only);
    });
    listing.price("NSE", "RELIANCE", "500");
    let refused = listing.ask(PLACE, &order("BUY", INTRADAY, 10, "MARKET", "0"));
    assert!(!refused.status.is_success(), "not for intraday");
    listing.trade("BUY", DELIVERY, 10);
    listing.on(date!(2026 - 12 - 23), time!(10:00));
    listing.price("NSE", "RELIANCE", "525");
    listing.trade("SELL", DELIVERY, 10);
    assert!(listing.out() > d("200"));
}

#[test]
fn kind_15_a_commodity_trader_sells_crude_in_the_evening() {
    let commodity = trader();
    let crude = ("MCX", CRUDE, "NRML");
    commodity.on(date!(2026 - 12 - 22), time!(21:00));
    commodity.price("MCX", CRUDE, "6000");
    commodity.trade("SELL", crude, 10);
    commodity.wait(30);
    commodity.price("MCX", CRUDE, "5900");
    commodity.trade("BUY", crude, 10);
    assert!(commodity.out() > d("800"));
}

#[test]
fn kind_16_an_algo_trades_by_itself_and_the_kill_switch_lets_it_only_close() {
    let algo = trader();
    algo.price("NSE", "RELIANCE", "500");
    let send = |action: &str| {
        algo.world.with(|w| w.monotonic += Decimal::ONE);
        let headers = [("X-FlintTrade-Mode", "practice")];
        let body = order(action, INTRADAY, 1, "MARKET", "0");
        let mut request = request(Method::POST, PLACE, None, &headers, &body);
        request.in_process = Some(InProcess::PracticeStrategy);
        algo.engine.handle(&request)
    };
    assert_eq!(send("BUY").status, StatusCode::OK);
    assert_eq!(algo.world.with(|w| w.proposals.len()), 1, "a model read it");
    latch(&algo.engine);
    assert!(!send("BUY").status.is_success(), "no new entry");
    let closed = send("SELL");
    assert_eq!(closed.status, StatusCode::OK, "{:?}", closed.body);
    algo.out();
}

#[test]
fn kind_17_a_crypto_trader_goes_short_on_leverage_on_a_sunday_night() {
    let crypto = trader();
    crypto.on(date!(2026 - 12 - 27), time!(21:29));
    let mark = |mark: &str| {
        let bitcoin = Perpetual {
            symbol: "BTCUSD".to_owned(),
            coins: d("0.001"),
            mark: d(mark),
            price_step: None,
            initial_pct: d("1"),
            maintenance_pct: d("0.5"),
            funding_pct: Some(d("0.01")),
            funding_every: 28_800,
        };
        crypto.world.with(|w| {
            w.feed_up = false;
            w.perpetuals.insert("BTCUSD".to_owned(), bitcoin);
        });
    };
    let perpetual = ("CRYPTO", "BTCUSD", "NRML");
    mark("100000");
    let mut sale = order("SELL", perpetual, 20, "MARKET", "0");
    sale["leverage"] = json!(10);
    crypto.ok(PLACE, &sale);
    assert_eq!(crypto.held("BTCUSD"), -20);
    crypto.wait(20);
    mark("98000");
    crypto.trade("BUY", perpetual, 20);
    assert!(
        crypto.out() > d("2000"),
        "2% of ₹1,70,000 less the slippage"
    );
}
