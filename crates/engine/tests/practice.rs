//! The Practice place route over the Practice book: resting orders fill from
//! live ticks, market orders fill only at a fresh tick, the decision model
//! admits entries, and the MIS square-off prices every open MIS position.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::practice::PracticeStatus;
use flinttrade_engine::live::Verdict;
use http::StatusCode;
use serde_json::json;
use support::*;
use time::macros::{date, time};

fn order_status(engine: &flinttrade_engine::Engine, id: u64) -> PracticeStatus {
    engine.with_state(|state| state.practice.book.order(id).expect("order").status)
}

fn order_id(answer: &flinttrade_engine::Response) -> u64 {
    answer.body["order_id"]
        .as_str()
        .expect("order id")
        .parse()
        .expect("number")
}

#[test]
fn a_practice_limit_order_rests_and_fills_from_live_ticks() {
    let (engine, world) = engine();
    let mut body = limit_buy(2);
    body["price"] = json!("2490.50");
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["order_status"], "PENDING");
    let id = order_id(&answer);
    assert_eq!(world.with(|w| w.subscribed.clone()), ["NSE:RELIANCE"]);

    // A tick above the limit leaves it resting; one at the limit fills it.
    assert!(
        engine
            .on_tick("NSE", "RELIANCE", d("2495"), open_market())
            .is_empty()
    );
    assert_eq!(order_status(&engine, id), PracticeStatus::Pending);
    assert_eq!(
        engine.on_tick("NSE", "RELIANCE", d("2490.50"), open_market()),
        vec![id]
    );
    engine.with_state(|state| {
        let order = state.practice.book.order(id).expect("order");
        assert_eq!(order.status, PracticeStatus::Complete);
        assert_eq!(
            order.fill_price,
            Some(d("2490.50")),
            "at the limit, exactly"
        );
        let position = &state.practice.book.positions[0];
        assert_eq!(position.net_qty, 2);
    });
}

#[test]
fn a_practice_stop_order_triggers_then_fills_from_live_ticks() {
    let (engine, _world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let held = engine.handle(&post(PLACE, Some(&practice_token()), &market("BUY", 4)));
    assert_eq!(held.body["order_status"], "COMPLETE");

    let stop = json!({
        "symbol": "RELIANCE", "exchange": "NSE", "action": "SELL", "quantity": 4,
        "product": "MIS", "order_type": "SL-M", "trigger_price": "2450"
    });
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &stop));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let id = order_id(&answer);
    assert_eq!(order_status(&engine, id), PracticeStatus::Pending);
    assert!(
        engine
            .on_tick("NSE", "RELIANCE", d("2460"), open_market())
            .is_empty()
    );
    assert_eq!(
        engine.on_tick("NSE", "RELIANCE", d("2449.95"), open_market()),
        vec![id]
    );
    engine.with_state(|state| {
        assert_eq!(state.practice.book.positions[0].net_qty, 0);
        assert_eq!(
            state.practice.book.order(id).expect("order").fill_price,
            Some(d("2447.50")),
            "0.1% under the price that met it"
        );
    });
}

#[test]
fn an_order_with_no_prices_to_fill_from_is_refused_before_it_is_placed_or_counted() {
    let (engine, world) = engine();
    world.with(|w| w.feed_up = false);
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &limit_buy(1)));
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.code(), "practice_prices_unavailable");
    assert_eq!(
        answer.message(),
        "Not placed. Practice has no live prices for RELIANCE, so the order could not fill. Check that your broker is signed in, then try again."
    );
    assert_eq!(book_orders(&engine), 0);

    // Nothing was traded, so the wait between entries has not begun.
    world.with(|w| {
        w.feed_up = true;
        w.monotonic += Decimal::ONE;
    });
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &limit_buy(1)));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
}

#[test]
fn the_days_file_says_which_prices_an_order_is_filled_from() {
    let practice = practice_token();
    let place = |given: Option<&str>, listed: Option<&str>| {
        let (engine, world) = engine();
        if let Some(key) = listed {
            world.with(|w| w.keys.insert("NSE:RELIANCE".to_owned(), key.to_owned()));
        }
        let mut body = limit_buy(1);
        if let Some(given) = given {
            body["instrument"] = json!(given);
        }
        let answer = engine.handle(&post(PLACE, Some(&practice), &body));
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        world.with(|w| w.instruments.last().cloned()).flatten()
    };
    let share = Some("NSE_EQ|INE002A01018");
    // The web terminal and the API send no instrument.
    assert_eq!(place(None, share).as_deref(), Some("NSE:INE002A01018"));
    // Another contract's prices never fill this one.
    let other = Some("NSE:INE062A01020");
    assert_eq!(place(other, share).as_deref(), Some("NSE:INE002A01018"));
    assert_eq!(place(other, None).as_deref(), other);
    assert_eq!(place(None, None), None);
}

#[test]
fn a_position_saved_without_its_instrument_is_watched_by_the_days_file() {
    let dir = tempfile::tempdir().expect("dir");
    let (engine, world) = engine_trading(&saved_account(dir.path()));
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &limit_buy(1)));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let watched = || {
        world.with(|w| {
            w.subscribed.clear();
            w.instruments.clear();
        });
        engine.watch_practice();
        world.with(|w| w.instruments.clone())
    };
    assert_eq!(watched(), Vec::<Option<String>>::new(), "not known yet");
    world.with(|w| {
        w.keys
            .insert("NSE:RELIANCE".to_owned(), "NSE_EQ|INE002A01018".to_owned())
    });
    assert_eq!(watched(), [Some("NSE:INE002A01018".to_owned())]);
}

#[test]
fn a_practice_market_order_fills_only_at_a_fresh_tick_of_the_engines_own() {
    let (engine, world) = engine();
    let practice = practice_token();
    let mut body = market("BUY", 1);
    body["price"] = json!("1");

    // No tick: refused, whatever price the request carries.
    let answer = engine.handle(&post(PLACE, Some(&practice), &body));
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.message(),
        "No live price for RELIANCE. Market orders need a live price from a connected broker."
    );

    // A tick older than 30 seconds is stale.
    engine.on_tick(
        "NSE",
        "RELIANCE",
        d("2500"),
        flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(10:29:29)),
    );
    world.with(|w| w.monotonic += Decimal::ONE);
    assert_eq!(
        engine.handle(&post(PLACE, Some(&practice), &body)).status,
        StatusCode::BAD_REQUEST
    );

    // A fresh one sets the fill, not the request's price: 0.1% worse, on a
    // tick.
    engine.on_tick(
        "NSE",
        "RELIANCE",
        d("2501.25"),
        flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(10:29:30)),
    );
    world.with(|w| w.monotonic += Decimal::ONE);
    let filled = engine.handle(&post(PLACE, Some(&practice), &body));
    assert_eq!(filled.status, StatusCode::OK, "{:?}", filled.body);
    assert_eq!(filled.body["order_status"], "COMPLETE");
    assert_eq!(filled.body["price"], "2503.80");
    assert_eq!(filled.body["price_source"], "ltp");
}

#[test]
fn a_practice_market_exit_without_a_price_names_the_limit_exit() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let _ = engine.handle(&post(PLACE, Some(&practice_token()), &market("BUY", 2)));
    world.with(|w| {
        w.now = Some(flinttrade_core::ist::IstDateTime::new(
            date!(2026 - 12 - 21),
            time!(10:40),
        ));
        w.monotonic += Decimal::ONE;
    });
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &market("SELL", 2)));
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.code(), "practice_exit_no_live_price");
    assert_eq!(
        answer.message(),
        "No live price for RELIANCE. Use a limit exit."
    );
}

#[test]
fn a_practice_option_takes_no_market_order() {
    let (engine, world) = engine();
    world.with(|w| w.session_open = false);
    engine.on_tick("NFO", "NIFTY29DEC2624500CE", d("120"), open_market());
    let body = json!({
        "symbol": "NIFTY29DEC2624500CE", "exchange": "NFO", "action": "BUY", "quantity": 65,
        "product": "MIS", "order_type": "MARKET", "lot_size": 65
    });
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
    assert_eq!(answer.code(), "order_rule_blocked");
    assert_eq!(
        answer.message(),
        "FlintTrade \u{b7} Market orders aren't accepted on options. Use a limit price."
    );
}

#[test]
fn practice_options_rest_as_limit_orders_and_fill_from_ticks() {
    let (engine, _world) = engine();
    let body = json!({
        "symbol": "NIFTY29DEC2624500CE", "exchange": "NFO", "action": "BUY", "quantity": 65,
        "product": "MIS", "order_type": "LIMIT", "price": "118.05", "lot_size": 65
    });
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["order_status"], "PENDING");
    let id = order_id(&answer);
    assert_eq!(
        engine.on_tick("NFO", "NIFTY29DEC2624500CE", d("118"), open_market()),
        vec![id]
    );
}

#[test]
fn a_limit_past_the_live_price_fills_at_once_at_the_market() {
    let mut body = json!({
        "symbol": "NIFTY29DEC2624500CE", "exchange": "NFO", "action": "BUY", "quantity": 65,
        "product": "MIS", "order_type": "LIMIT", "lot_size": 65
    });
    // 0.1% past ₹118, on the tick; never past the limit; resting below it.
    for (limit, status, filled) in [
        ("119.20", "COMPLETE", Some("118.15")),
        ("118.05", "COMPLETE", Some("118.05")),
        ("117.95", "PENDING", None),
    ] {
        let (engine, _world) = engine();
        engine.on_tick("NFO", "NIFTY29DEC2624500CE", d("118"), open_market());
        body["price"] = json!(limit);
        let answer = engine.handle(&post(PLACE, Some(&practice_token()), &body));
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        assert_eq!(answer.body["order_status"], status, "{limit}");
        let id = order_id(&answer);
        let price = engine.with_state(|s| s.practice.book.order(id).expect("order").fill_price);
        assert_eq!(price, filled.map(d), "{limit}");
    }
}

#[test]
fn a_practice_quantity_off_the_lot_or_over_the_freeze_is_refused() {
    let (engine, _world) = engine();
    let mut body = json!({
        "symbol": "NIFTY29DEC2624500CE", "exchange": "NFO", "action": "BUY", "quantity": 70,
        "product": "MIS", "order_type": "LIMIT", "price": "118", "lot_size": 65
    });
    let off_lot = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(off_lot.code(), "quantity_admission");
    assert_eq!(
        off_lot.message(),
        "Quantity must be a multiple of the lot size (65)."
    );
    body["quantity"] = json!(1_950);
    let over = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(over.code(), "quantity_admission");
    assert_eq!(
        over.message(),
        "Max 1,755 per order for NIFTY. Place smaller orders."
    );
}

#[test]
fn the_decision_model_admits_ai_practice_entries_and_exits_skip_it() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    assert_eq!(
        engine
            .handle(&post(PLACE, Some(&practice_token()), &market("BUY", 2)))
            .status,
        StatusCode::OK
    );
    world.with(|w| {
        w.decision = Some(Verdict {
            allow: false,
            reason: flinttrade_engine::live::DECISION_MODEL_DOWN.to_owned(),
            max_quantity: None,
            applied_quantity: 0,
        });
        w.monotonic += Decimal::ONE;
    });
    let mut entry = market("BUY", 1);
    entry["symbol"] = json!("TCS");
    engine.on_tick("NSE", "TCS", d("3500"), open_market());
    let refused = engine.handle(&in_process(post(PLACE, Some(&practice_token()), &entry)));
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.code(), "decision_model_denied");
    assert_eq!(
        refused.message(),
        "Not placed. Decision model is down. Start it from Status."
    );
    assert!(refused.body.get("limits").is_none());

    // Selling what is held is an exit the book proves: it still works.
    let exit = engine.handle(&post(PLACE, Some(&practice_token()), &market("SELL", 2)));
    assert_eq!(exit.status, StatusCode::OK, "{:?}", exit.body);

    // A clamp names the quantity and places nothing.
    world.with(|w| {
        w.decision = Some(Verdict {
            allow: true,
            reason: "size".to_owned(),
            max_quantity: Some(1),
            applied_quantity: 1,
        });
        w.monotonic += Decimal::ONE;
    });
    let mut bigger = market("BUY", 3);
    bigger["symbol"] = json!("TCS");
    let clamp = engine.handle(&in_process(post(PLACE, Some(&practice_token()), &bigger)));
    assert_eq!(clamp.status, StatusCode::CONFLICT);
    assert_eq!(clamp.code(), "decision_model_clamp");
    assert_eq!(
        clamp.message(),
        "Not placed. Decision model allows up to 1."
    );
}

#[test]
fn a_practice_entry_inside_the_cooldown_is_refused_by_the_books_guard() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let _ = engine.handle(&post(PLACE, Some(&practice_token()), &market("BUY", 1)));
    world.with(|w| w.monotonic += Decimal::ONE);
    let second = engine.handle(&post(PLACE, Some(&practice_token()), &market("BUY", 1)));
    assert_eq!(second.status, StatusCode::FORBIDDEN);
    assert_eq!(second.code(), "overtrading_cooldown");
    assert_eq!(
        second.message(),
        "Not placed. You last traded RELIANCE a moment ago. Wait 1 minute, or change the wait in Settings."
    );
}

#[test]
fn practice_modify_and_cancel_change_resting_orders() {
    let (engine, world) = engine();
    let placed = engine.handle(&post(PLACE, Some(&practice_token()), &limit_buy(1)));
    let id = order_id(&placed);
    world.with(|w| w.monotonic += Decimal::ONE);
    let modified = engine.handle(&post(
        MODIFY,
        Some(&practice_token()),
        &json!({"order_id": id.to_string(), "price": "2480", "pricetype": "LIMIT"}),
    ));
    assert_eq!(modified.status, StatusCode::OK, "{:?}", modified.body);
    assert_eq!(
        engine.with_state(|state| state.practice.book.order(id).expect("order").price),
        d("2480")
    );
    let disagree = engine.handle(&post(
        MODIFY,
        Some(&practice_token()),
        &json!({"order_id": id.to_string(), "order_type": "LIMIT", "pricetype": "SL"}),
    ));
    assert_eq!(disagree.message(), "order_type and pricetype must agree");
    let cancelled = engine.handle(&post(
        CANCEL,
        Some(&practice_token()),
        &json!({"order_id": id}),
    ));
    assert_eq!(cancelled.body["cancel_confirmed"], true);
    assert_eq!(order_status(&engine, id), PracticeStatus::Cancelled);
    let again = engine.handle(&post(
        CANCEL,
        Some(&practice_token()),
        &json!({"order_id": id}),
    ));
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
}

#[test]
fn the_mis_square_off_prices_every_open_mis_position_from_its_latest_tick() {
    let (engine, world) = engine();
    let practice = practice_token();
    for (symbol, price) in [("RELIANCE", "2500"), ("TCS", "3500"), ("INFY", "1500")] {
        engine.on_tick("NSE", symbol, d(price), open_market());
        let mut body = market("BUY", 2);
        body["symbol"] = json!(symbol);
        if symbol == "INFY" {
            body["product"] = json!("NRML");
        }
        world.with(|w| w.monotonic += Decimal::ONE);
        let answer = engine.handle(&post(PLACE, Some(&practice), &body));
        assert_eq!(answer.status, StatusCode::OK, "{symbol} {:?}", answer.body);
    }
    // No position has an exit resting. At 15:20 RELIANCE has a tick from
    // 100 seconds ago, TCS's latest is 10 minutes old.
    let square_off = flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(15:20));
    engine.on_tick(
        "NSE",
        "RELIANCE",
        d("2510"),
        flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(15:18:20)),
    );
    engine.on_tick(
        "NSE",
        "TCS",
        d("3490"),
        flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(15:10)),
    );
    world.with(|w| w.now = Some(square_off));
    let result = engine.practice_square_off();
    assert_eq!(result.closed.len(), 1);
    assert_eq!(result.needs_price, vec!["NSE:TCS".to_owned()]);
    engine.with_state(|state| {
        let book = &state.practice.book;
        let net = |symbol: &str| {
            book.positions
                .iter()
                .find(|p| p.symbol == symbol)
                .map(|p| p.net_qty)
        };
        assert_eq!(net("RELIANCE"), Some(0), "closed at its fresh tick");
        assert_eq!(net("TCS"), Some(2), "stale: stays open, tried again");
        assert_eq!(net("INFY"), Some(2), "NRML is never touched");
        let closing = book.order(result.closed[0]).expect("order");
        assert_eq!(closing.fill_price, Some(d("2507.45")));
    });

    // A fresh tick for TCS and the next check closes it too.
    engine.on_tick(
        "NSE",
        "TCS",
        d("3495"),
        flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(15:20)),
    );
    let next = engine.practice_square_off();
    assert_eq!(next.closed.len(), 1);
    assert!(next.needs_price.is_empty());
}

#[test]
fn the_decision_model_cannot_raise_a_quantity() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    world.with(|w| {
        w.decision = Some(Verdict {
            allow: true,
            reason: "room for more".to_owned(),
            max_quantity: Some(50),
            applied_quantity: 50,
        });
    });
    let order = in_process(post(PLACE, Some(&practice_token()), &market("BUY", 2)));
    let answer = engine.handle(&order);
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let id = order_id(&answer);
    assert_eq!(
        engine.with_state(|state| state.practice.book.order(id).expect("order").quantity),
        2,
        "the requested quantity, never the model's"
    );
}

/// The saved account's orders, as its own read shows them.
fn saved_orders(engine: &flinttrade_engine::Engine) -> Vec<serde_json::Value> {
    let answer = engine.handle(&request(
        http::Method::GET,
        "/v1/sandbox/orders",
        Some(&practice_token()),
        &[],
        &json!(null),
    ));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    answer.body["data"]["orders"]
        .as_array()
        .expect("orders")
        .clone()
}

#[test]
fn orders_on_the_saved_account_keep_their_ids_across_a_restart() {
    let dir = tempfile::tempdir().expect("dir");
    let path = saved_account(dir.path());
    let (engine, world) = engine_trading(&path);
    let practice = practice_token();
    let mut body = limit_buy(2);
    body["price"] = json!("1200.50");
    body["instrument"] = json!("NSE:2885");
    let answer = engine.handle(&post(PLACE, Some(&practice), &body));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let id = answer.body["order_id"].as_str().expect("id").to_owned();
    assert_eq!(id.len(), 36, "the account's id, not the book's number");
    let modified = engine.handle(&post(
        MODIFY,
        Some(&practice),
        &json!({"order_id": id, "price": "1201"}),
    ));
    assert_eq!(modified.status, StatusCode::OK, "{:?}", modified.body);
    assert_eq!(modified.body["order_id"], id.as_str());
    drop(engine);

    // A restart: the order rests, its prices are asked for again and it
    // fills from them.
    world.with(|w| w.subscribed.clear());
    let (engine, world) = engine_trading(&path);
    engine.watch_practice();
    assert_eq!(world.with(|w| w.subscribed.clone()), ["NSE:RELIANCE"]);
    assert_eq!(
        engine
            .on_tick("NSE", "RELIANCE", d("1200.90"), open_market())
            .len(),
        1
    );
    let orders = saved_orders(&engine);
    let order = orders
        .iter()
        .find(|order| order["order_id"] == id.as_str())
        .expect("order");
    assert_eq!(order["status"], "COMPLETE");
    assert_eq!(order["fill_price"], 1201.0);
    let gone = engine.handle(&post(CANCEL, Some(&practice), &json!({"order_id": id})));
    assert_eq!(gone.status, StatusCode::BAD_REQUEST);
    assert_eq!(gone.body["message"], "Order is not open.");
}

#[test]
fn the_saved_accounts_reads_need_a_signed_in_session() {
    let dir = tempfile::tempdir().expect("dir");
    let (engine, _) = engine_trading(&saved_account(dir.path()));
    let get = |bearer: Option<&str>| {
        engine
            .handle(&request(
                http::Method::GET,
                "/v1/sandbox/funds",
                bearer,
                &[],
                &json!(null),
            ))
            .status
    };
    assert_eq!(get(Some(&practice_token())), StatusCode::OK);
    assert_eq!(get(Some(&live_token())), StatusCode::OK);
    assert_eq!(get(None), StatusCode::UNAUTHORIZED);
    let other = token(&json!({"mode": "practice", "sub": "owner", "type": "remote"}));
    assert_eq!(get(Some(&other)), StatusCode::UNAUTHORIZED);
}

#[test]
fn an_account_that_cannot_be_used_refuses_orders_and_reads() {
    let dir = tempfile::tempdir().expect("dir");
    let (engine, world) = engine_trading(&dir.path().join("state.sqlite"));
    let practice = practice_token();
    for (path, body) in [
        (PLACE, limit_buy(1)),
        (CANCEL, json!({"order_id": "1"})),
        (CANCEL_ALL, json!({})),
    ] {
        let answer = engine.handle(&post(path, Some(&practice), &body));
        assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert_eq!(answer.code(), "practice_account_unavailable", "{path}");
    }
    assert!(world.with(|w| w.proposals.is_empty()));
    assert_eq!(book_orders(&engine), 0);
    let read = engine.handle(&request(
        http::Method::GET,
        "/v1/sandbox/status",
        Some(&practice),
        &[],
        &json!(null),
    ));
    assert_eq!(read.status, StatusCode::SERVICE_UNAVAILABLE);
}

#[test]
fn an_exit_whose_position_closed_meanwhile_is_not_placed_as_an_entry() {
    let dir = tempfile::tempdir().expect("dir");
    let path = saved_account(dir.path());
    let (engine, _) = engine_trading(&path);
    let now = open_market();
    engine.with_state(|state| {
        state.practice.sync(now).expect("sync");
        // Admitted as an exit of a position that is not there any more.
        let order =
            flinttrade_engine::live::OrderBody::read(limit_buy(1).as_object().expect("object"))
                .expect("order");
        let (_, world) = engine_trading(&path);
        let answer = state.practice.place(
            &flinttrade_engine::orders::Ready::new(order, true, false, None),
            flinttrade_core::orders::lots::Trader::User,
            &world,
            &world,
            now,
        );
        assert_eq!(answer.status, StatusCode::CONFLICT);
        assert_eq!(answer.code(), "practice_position_changed");
    });
}

#[test]
fn the_square_off_closes_a_saved_position_at_its_saved_mark() {
    let dir = tempfile::tempdir().expect("dir");
    let path = saved_account(dir.path());
    let (engine, world) = engine_trading(&path);
    let day = date!(2026 - 12 - 24);
    // The last mark in the file is a trade of 09:34; at 15:21 it is old.
    let due = flinttrade_core::ist::IstDateTime::new(day, time!(15:21));
    world.with(|w| w.now = Some(due));
    let waiting = engine.practice_square_off();
    assert!(waiting.closed.is_empty());
    assert_eq!(waiting.needs_price, ["NSE:SBIN"]);
    // The Python engine marks it from the open terminal's prices.
    rusqlite::Connection::open(&path)
        .expect("open")
        .execute(
            "INSERT INTO mtm (position_id, tick_ts, ltp, qty, unrealised)
             SELECT position_id, ?, 799.5, net_qty, 0 FROM positions WHERE symbol = 'SBIN'",
            [due.unix_millis() / 1000],
        )
        .expect("mark");
    assert_eq!(engine.practice_square_off().closed.len(), 1);
    assert_eq!(engine.practice_square_off().closed.len(), 0);
}

/// A limit sale of [`NIFTY_CALL`] at ₹118, as the desk sends it.
fn call_sell(quantity: i64) -> serde_json::Value {
    let mut body = call_buy(quantity);
    body["action"] = json!("SELL");
    body["instrument"] = json!("NFO:50110");
    body
}

#[test]
fn a_practice_sale_opens_a_short_on_the_brokers_margin() {
    let (engine, world) = engine();
    world.with(|w| w.unit_margin = Some(d("1500.00001")));
    let mut sale = call_sell(65);
    sale["note"] = json!("selling premium into the range");
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &sale));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let asked = world.with(|w| w.margin_asks.clone());
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].instrument, "NFO:50110");
    assert_eq!((asked[0].units, asked[0].price), (65, Some(d("118"))));
    engine.on_tick("NFO", NIFTY_CALL, d("119"), open_market());
    engine.with_state(|state| {
        let book = &state.practice.book;
        assert_eq!(book.positions[0].net_qty, -65);
        assert_eq!(
            book.positions[0].unit_margin,
            Some(d("1500.0001")),
            "rounded up"
        );
        assert_eq!(book.capital.used_margin, d("97500.0065"));
    });

    // Covering asks for nothing and is an exit.
    world.with(|w| w.monotonic += Decimal::ONE);
    let mut cover = call_buy(65);
    cover["price"] = json!("120");
    cover["note"] = json!("taking the profit");
    let covered = engine.handle(&post(PLACE, Some(&practice_token()), &cover));
    assert_eq!(covered.status, StatusCode::OK, "{:?}", covered.body);
    assert_eq!(
        world.with(|w| (w.margin_asks.len(), w.proposals.len())),
        (1, 1)
    );
}

#[test]
fn a_practice_future_is_bought_on_the_brokers_margin_when_it_can_be_read() {
    const FUTURE: &str = "NIFTY29DEC26FUT";
    let (engine, world) = engine();
    world.with(|w| {
        let terms = w.terms[&format!("NFO:{NIFTY_CALL}")];
        w.terms.insert(format!("NFO:{FUTURE}"), terms);
        w.unit_margin = Some(d("3000"));
    });
    let mut buy = call_buy(65);
    buy["symbol"] = json!(FUTURE);
    buy["instrument"] = json!("NFO:50111");
    buy["product"] = json!("NRML");
    buy["price"] = json!("24000");
    let placed = engine.handle(&post(PLACE, Some(&practice_token()), &buy));
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    let asked = world.with(|w| w.margin_asks.clone());
    assert_eq!((asked[0].side, asked[0].units), (Side::Buy, 65));
    engine.with_state(|state| {
        assert_eq!(state.practice.book.capital.used_margin, d("195000"));
    });

    // Not readable: the whole contract value, more than the account has.
    world.with(|w| {
        w.unit_margin = None;
        w.monotonic += Decimal::ONE;
        w.now = Some(flinttrade_core::ist::IstDateTime::from_offset(
            open_market().as_offset() + time::Duration::minutes(2),
        ));
    });
    let refused = engine.handle(&post(PLACE, Some(&practice_token()), &buy));
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.code(), "margin_at_limit");
}

#[test]
fn a_market_order_asks_the_broker_for_the_margin_at_the_market() {
    let (engine, world) = engine();
    world.with(|w| w.unit_margin = Some(d("1500")));
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let mut sale = market("SELL", 1);
    sale["instrument"] = json!("NSE:2885");
    sale["price"] = json!("2400");
    let sold = engine.handle(&post(PLACE, Some(&practice_token()), &sale));
    assert_eq!(sold.status, StatusCode::OK, "{:?}", sold.body);
    let asked = world.with(|w| w.margin_asks.clone());
    assert_eq!((asked.len(), asked[0].price), (1, None));
}

#[test]
fn a_practice_sale_is_not_opened_short_when_the_margin_cannot_be_read() {
    let (engine, world) = engine();
    let refused = engine.handle(&post(PLACE, Some(&practice_token()), &call_sell(65)));
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.code(), "practice_margin_unavailable");
    assert_eq!(
        refused.message(),
        "Not placed. Upstox's margin for selling this first could not be read. Check that Upstox is signed in, then try again."
    );
    assert!(
        world.with(|w| w.proposals.is_empty()),
        "the model is not asked"
    );

    // Without the contract's id there is nothing to ask the broker about.
    world.with(|w| {
        w.unit_margin = Some(d("1500"));
        w.margin_asks.clear();
        w.monotonic += Decimal::ONE;
    });
    let mut unnamed = call_sell(65);
    unnamed.as_object_mut().expect("body").remove("instrument");
    let refused = engine.handle(&post(PLACE, Some(&practice_token()), &unnamed));
    assert_eq!(refused.code(), "practice_margin_unavailable");
    assert!(world.with(|w| w.margin_asks.is_empty()));
    assert_eq!(book_orders(&engine), 0);
}

#[test]
fn shares_not_held_are_not_sold_for_delivery_in_practice() {
    let (engine, world) = engine();
    world.with(|w| w.unit_margin = Some(d("500")));
    let mut body = limit_buy(1);
    body["action"] = json!("SELL");
    body["product"] = json!("CNC");
    body["instrument"] = json!("NSE:2885");
    let refused = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.message(),
        "Not placed. This sells more than you hold. Shares can be sold first only as an intraday order."
    );
    assert!(world.with(|w| w.margin_asks.is_empty()));
}

#[test]
fn a_practice_market_order_asks_for_a_price_and_waits_for_it() {
    let (engine, world) = engine();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while world.with(|w| w.subscribed.is_empty()) {
                std::thread::yield_now();
            }
            engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
        });
        let answer = engine.handle(&post(PLACE, Some(&practice_token()), &market("BUY", 1)));
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        assert_eq!(answer.body["price"], "2502.50");
    });
    assert_eq!(world.with(|w| w.subscribed.clone()), ["NSE:RELIANCE"]);
}

#[test]
fn a_limit_on_a_contract_not_watched_yet_waits_for_the_price_it_already_meets() {
    let (engine, world) = engine();
    let mut body = call_buy(65);
    body["instrument"] = json!("NFO:50110");
    body["price"] = json!("119.20");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while world.with(|w| w.subscribed.is_empty()) {
                std::thread::yield_now();
            }
            engine.on_tick("NFO", NIFTY_CALL, d("118"), open_market());
        });
        let answer = engine.handle(&post(PLACE, Some(&practice_token()), &body));
        assert_eq!(answer.body["order_status"], "COMPLETE", "{:?}", answer.body);
        assert_eq!(answer.body["price"], "118.15");
    });
}

#[test]
fn a_limit_out_of_hours_rests_without_waiting_for_a_price() {
    let (engine, world) = engine();
    let mut body = call_buy(65);
    body["instrument"] = json!("NFO:50110");
    world.with(|w| w.session_open = false);
    let asked = std::time::Instant::now();
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(answer.body["order_status"], "PENDING", "{:?}", answer.body);
    assert!(asked.elapsed() < flinttrade_engine::practice::FIRST_PRICE_WAIT);
}

#[test]
fn a_size_change_on_the_saved_account_is_checked_like_a_new_order() {
    let dir = tempfile::tempdir().expect("dir");
    let (engine, world) = engine_trading(&saved_account(dir.path()));
    let practice = practice_token();
    let mut body = call_buy(65);
    body["instrument"] = json!("NFO:50110");
    let placed = engine.handle(&post(PLACE, Some(&practice), &body));
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    world.with(|w| w.monotonic += Decimal::ONE);
    let modified = engine.handle(&post(
        MODIFY,
        Some(&practice),
        &json!({"order_id": placed.body["order_id"], "quantity": 70}),
    ));
    assert_eq!(modified.code(), "quantity_admission", "{:?}", modified.body);
}
