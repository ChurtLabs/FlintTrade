use super::*;
use crate::live::book::{
    IdBook,
    testing::{answer_for, crude_answer, engine_answer},
};
use crate::live::source::Stage;
use crate::order_gate::{Account, Decision, Outcome, order_gate, set_kill_switch, ticket_for};
use crate::share::{Listed, Share};
use crate::underlying::Underlying;
use flinttrade_view::engine::{PriceLevel, PriceQuote, PriceShare, PriceShares};
use flinttrade_view::practice as practice_view;

fn d(text: &str) -> Decimal {
    Decimal::from_str(text).expect("decimal")
}

const CALL: Instrument = Instrument::nifty_call(26_000);
const PUT: Instrument = Instrument::nifty_put(25_950);

fn now() -> IstDateTime {
    let date = time::Date::from_calendar_date(2026, time::Month::December, 15).expect("date");
    let at = time::Time::from_hms(10, 20, 30).expect("time");
    IstDateTime::new(date, at)
}

fn later(seconds: i64) -> IstDateTime {
    IstDateTime::from_unix_millis(now().unix_millis() + seconds * 1000).expect("time")
}

/// The live market as the engine streams it: the recorded ids and lots, a
/// price for the future, the 26,000 call and the 25,950 put a second
/// before [`now`].
fn live() -> LivePrices {
    let mut live = LivePrices::default();
    live.set_book(IdBook::from_engine(&engine_answer()));
    live.set_stage(Stage::Streaming);
    let at = later(-1);
    for (id, last) in [
        ("NFO:49229", "26102.35"),
        ("NFO:50112", "181.10"),
        ("NFO:50111", "95.05"),
    ] {
        live.apply(
            &PriceQuote {
                instrument: id.to_owned(),
                detail: Some("last".to_owned()),
                snapshot: true,
                last_price: Some(d(last)),
                last_quantity: None,
                last_traded_at: Some(at),
                previous_close: None,
                volume: None,
                open_interest: None,
                greeks: None,
                depth: Vec::new(),
            },
            at,
        );
    }
    live
}

/// The engine confirms Practice with a broker connected, read two seconds
/// ago, or says why not.
fn engine_says(claim: Mode, brokers: u32) -> Result<(), Blocked> {
    let reading = practice_view::ModeReading {
        claim: Some(claim),
        live_unlocked: Some(false),
        clock: None,
        risk_notice: None,
        engine_kill_switch: Some(false),
        brokers_connected: Some(brokers),
        read_at: later(-2),
    };
    practice_view::check(true, Some(&reading), now())
}

fn confirmed() -> Result<(), Blocked> {
    engine_says(Mode::Practice, 1)
}

fn context<'a>(mode: Option<Mode>, live: &'a LivePrices, last: Option<&'a Entry>) -> Context<'a> {
    Context {
        mode,
        live_open: false,
        account: None,
        check: confirmed(),
        halt: None,
        held: None,
        live,
        now: now(),
        last,
    }
}

fn form(instrument: Instrument, side: Side, lots: &str) -> Form {
    Form {
        instrument,
        side,
        lots: lots.to_owned(),
        ..Form::default()
    }
}

fn view(form: &Form, mode: Option<Mode>) -> TicketView {
    let live = live();
    build(form, &context(mode, &live, None))
}

#[test]
fn an_option_at_the_market_goes_just_past_the_best_price() {
    let practice = Some(Mode::Practice);
    let mut f = form(CALL, Side::Buy, "1");
    assert!(f.set_order_type(Layout::Practice, 1));
    assert!(!f.set_order_type(Layout::Practice, 9));
    // With no bid or ask streamed, past the last price: ₹181.10 and 1%.
    let v = view(&f, practice);
    assert_eq!(
        (v.order_type, v.price.as_str()),
        (OrderType::Market, "182.95")
    );
    assert_eq!(v.price_note, w::LIMIT_PAST_BEST);
    // With them, past the ask for a buy and the bid for a sale.
    let mut market = live();
    let mut book = PriceQuote {
        instrument: "NFO:50112".to_owned(),
        detail: Some("greeks".to_owned()),
        snapshot: false,
        last_price: Some(d("181.10")),
        last_quantity: None,
        last_traded_at: Some(later(-1)),
        previous_close: None,
        volume: None,
        open_interest: None,
        greeks: None,
        depth: vec![PriceLevel {
            bid_price: Some(d("180.00")),
            bid_quantity: 65,
            ask_price: Some(d("183.00")),
            ask_quantity: 65,
        }],
    };
    market.apply(&book, later(-1));
    assert_eq!(build(&f, &context(practice, &market, None)).price, "184.85");
    f.side = Side::Sell;
    assert_eq!(build(&f, &context(practice, &market, None)).price, "178.20");
    // A book as old as a price an order may not use is not used either.
    let mut old = live();
    book.last_price = None;
    old.apply(&book, later(-31));
    assert_eq!(build(&f, &context(practice, &old, None)).price, "179.25");
    // It is for one order: another instrument or a sent order drops it.
    let asked = order(&f, practice, false, false).expect("order");
    assert!(asked.at_market);
    f.sent();
    assert!(!f.at_market);
    f.at_market = true;
    f.pick(Instrument::NIFTY_FUT);
    assert!(!f.at_market && !f.set_order_type(Layout::Practice, 0));
}

/// A commodity's ticket counts lots in goods, can be carried forward, says
/// when it ends in goods, and never goes Live.
#[test]
fn a_practice_order_takes_the_users_own_limit() {
    let practice = Some(Mode::Practice);
    // An option goes at a limit already: typing one is enough.
    let mut call = form(CALL, Side::Buy, "1");
    assert!(call.set_limit("170.03"));
    let v = view(&call, practice);
    assert!(v.price_editable && v.problems.is_empty());
    assert_eq!((v.price.as_str(), v.gate_ready), ("170.03", true));
    assert!(v.price_note.starts_with(w::LIMIT_YOURS));
    assert_eq!(
        order(&call, practice, false, false).map(|o| o.limit),
        Ok(Some(d("170.03")))
    );
    // At the market, it is not used.
    assert!(call.set_order_type(Layout::Practice, 1));
    assert_eq!(
        order(&call, practice, false, false).map(|o| o.limit),
        Ok(None)
    );
    // A future goes at the market until LIMIT is picked, and then needs one.
    let mut future = form(Instrument::NIFTY_FUT, Side::Sell, "1");
    assert!(!view(&future, practice).price_editable);
    assert!(future.set_order_type(Layout::Practice, 1));
    let v = view(&future, practice);
    assert_eq!(v.order_type, OrderType::Limit);
    assert_eq!(
        (v.gate.as_str(), v.send_enabled),
        (w::PRICE_NOT_READ, false)
    );
    future.set_limit("26150");
    let sent = order(&future, practice, false, false).expect("an order");
    let ticket = order_gate::ticket_of(&live(), &sent, now()).expect("a ticket");
    assert_eq!((ticket.price, ticket.pricing), (d("26150"), Pricing::Limit));
    // A second press asks for the same limit, not for the market.
    future.sent();
    let v = view(&future, practice);
    assert_eq!(
        (v.order_type, v.price.as_str()),
        (OrderType::Limit, "26150")
    );
    assert_eq!(
        order(&future, practice, false, false).map(|o| (o.at_market, o.limit)),
        Ok((false, Some(d("26150"))))
    );
    // Another instrument starts afresh.
    assert!(future.pick(CALL) && future.pick(Instrument::NIFTY_FUT));
    assert_eq!(view(&future, practice).order_type, OrderType::Market);
}

/// A limit is the worst price the user takes, so it never moves past what
/// they typed.
#[test]
fn a_limit_moves_to_the_step_on_the_users_side() {
    let step = Some(d("0.1"));
    let read = |side| read_limit("24250.07", side, step).map(|p| p.to_string());
    assert_eq!(read(Side::Buy), Ok("24250.00".to_owned()));
    assert_eq!(read(Side::Sell), Ok("24250.10".to_owned()));
    // On a step already, it stays, and with no step known too.
    for side in [Side::Buy, Side::Sell] {
        assert_eq!(read_limit("24250.10", side, step), Ok(d("24250.1")));
        assert_eq!(read_limit("24250.07", side, None), Ok(d("24250.07")));
    }
    // The field shows it so once left, and the gate's ticket agrees.
    for (side, settled) in [(Side::Buy, "170.00"), (Side::Sell, "170.05")] {
        let mut call = form(CALL, side, "1");
        call.set_limit("170.03");
        let sent = order(&call, Some(Mode::Practice), false, false).expect("an order");
        let ticket = order_gate::ticket_of(&live(), &sent, now()).expect("a ticket");
        assert!(call.settle(Some(d("0.05"))));
        assert_eq!((call.limit.as_str(), ticket.price), (settled, d(settled)));
    }
}

#[test]
fn a_commodity_is_ordered_in_lots_of_its_goods() {
    let future = |code: &str| Instrument::future(Underlying::new(code).expect("commodity"));
    let mut market = live();
    let mut book = IdBook::from_engine(&engine_answer());
    book.take_contracts(&crude_answer());
    market.set_book(book);
    let mut f = form(future("CRUDEOIL"), Side::Buy, "2");
    assert!(f.set_product(1));
    let v = build(&f, &context(Some(Mode::Practice), &market, None));
    assert_eq!(v.product, Product::Nrml);
    let sent = order(&f, Some(Mode::Practice), false, false).expect("order");
    assert_eq!(sent.product, Product::Nrml);
    assert_eq!(v.contract, "CRUDEOIL18DEC26FUT · lot of 100 barrels");
    assert_eq!(v.units, "2 lots of 100 barrels");
    assert_eq!((v.band, v.delivery), (None, None));

    let gold = build(
        &form(future("GOLD"), Side::Buy, "1"),
        &context(Some(Mode::Practice), &market, None),
    );
    assert_eq!(gold.delivery, Some(w::BEFORE_DELIVERY));

    let mut open = context(Some(Mode::Live), &market, None);
    open.live_open = true;
    let real = build(&f, &open);
    assert!(!real.gate_ready);
    assert_eq!(real.gate, w::NO_LIVE_COMMODITY);
    // Another kind of instrument starts intraday again.
    f.pick(Instrument::Share(
        Share::new(Listed::Nse, "ITC").expect("share"),
    ));
    assert_eq!(f.product(), Product::Mis);
}

#[test]
fn practice_defaults_follow_the_instrument_type() {
    // A new ticket: the future, a buy of one lot.
    let fresh = Form::default();
    assert_eq!(fresh, form(Instrument::NIFTY_FUT, Side::Buy, "1"));
    assert_eq!(fresh.limit, "");

    // The future: intraday, MARKET at the live price.
    let future = view(&fresh, Some(Mode::Practice));
    assert_eq!(future.layout, Layout::Practice);
    assert_eq!(future.mode, "Practice");
    assert_eq!(future.product, Product::Mis);
    assert_eq!(future.products, [Product::Mis, Product::Nrml]);
    assert_eq!(future.order_types, [OrderType::Market, OrderType::Limit]);
    assert_eq!(future.order_type, OrderType::Market);
    assert_eq!(future.price, "26102.35");
    assert!(!future.price_editable);
    assert_eq!(future.price_note, w::MARKET_AT_LIVE);
    assert_eq!(future.contract, "NIFTY29DEC26FUT · lot of 65");
    assert_eq!(future.units, "1 lot · 65 units");
    assert_eq!(future.value, "₹16,96,652.75");
    assert_eq!(future.live_price, "₹26,102.35 at 10:20:29 IST");
    assert_eq!(future.band, None);
    assert!(future.problems.is_empty());
    assert!(future.gate_ready);
    assert_eq!(future.gate, w::READY);
    assert_eq!(future.send, "BUY in Practice");
    assert!(future.send_enabled);
    assert_eq!(future.outcome, None);

    // An option: intraday, a LIMIT at the live price, prefilled.
    let call = view(&form(CALL, Side::Buy, "2"), Some(Mode::Practice));
    assert_eq!(call.order_types, [OrderType::Limit, OrderType::Market]);
    assert_eq!(call.order_type, OrderType::Limit);
    assert_eq!(call.price, "181.10");
    assert!(call.price_editable);
    assert_eq!(call.price_note, w::LIMIT_AT_LIVE);
    assert_eq!((call.product, call.shares), (Product::Mis, false));
    assert_eq!(call.contract, "NIFTY22DEC2626000CE · lot of 65");
    assert_eq!(call.units, "2 lots · 130 units");
    assert_eq!(call.value, "₹23,543.00");
    assert!(call.gate_ready);
    let put = view(&form(PUT, Side::Sell, "3"), Some(Mode::Practice));
    assert_eq!(put.order_type, OrderType::Limit);
    assert_eq!(put.price, "95.05");
    assert_eq!(put.send, "SELL in Practice");

    // What the ticket shows is what the gate builds and sends.
    for (instrument, shown) in [(Instrument::NIFTY_FUT, &future), (CALL, &call)] {
        let lots = if instrument == CALL { 2 } else { 1 };
        let ticket = ticket_for(
            &live(),
            Intent::Trade {
                instrument,
                side: Side::Buy,
                lots,
            },
            now(),
        )
        .expect("ticket");
        assert_eq!(order_type_of(ticket.pricing), shown.order_type);
        assert_eq!(ticket.price.to_string(), shown.price);
        assert_eq!(practice_order_type(instrument), shown.order_type);
    }

    // With no mode it lays out as Practice, and the gate would refuse.
    let none = view(&fresh, None);
    assert_eq!(none.layout, Layout::NoMode);
    assert_eq!(none.mode, top_bar::NO_MODE);
    assert_eq!(none.order_types, [OrderType::Market, OrderType::Limit]);
    assert_eq!(none.send, "BUY");
    assert!(none.send_enabled);
    assert!(!none.gate_ready);
    assert_eq!(none.gate, w::NOT_READY_NO_MODE);
}

#[test]
fn live_is_shown_locked_and_sends_nothing() {
    const { assert!(!crate::LIVE_OPEN) };
    let live_prices = live();
    for instrument in [Instrument::NIFTY_FUT, CALL, PUT] {
        for side in [Side::Buy, Side::Sell] {
            for lots in ["1", "2", "5", "900", "x"] {
                let f = form(instrument, side, lots);
                assert_eq!(intent(&f, Some(Mode::Live), false), Err(Block::LiveLocked));
                assert_eq!(
                    order(&f, Some(Mode::Live), false, false),
                    Err(Block::LiveLocked)
                );
                // Even with the engine's word, a price in the band and no
                // halt, the Live ticket has no button to press.
                let mut cx = context(Some(Mode::Live), &live_prices, None);
                cx.check = Ok(());
                let v = build(&f, &cx);
                assert_eq!(v.layout, Layout::Live);
                assert_eq!(v.mode, "Live");
                assert!(!v.send_enabled, "{instrument:?} {side:?} {lots}");
                assert_eq!(v.send, w::LIVE_LOCKED);
                assert!(!v.gate_ready);
                assert_eq!(v.gate, w::LIVE_LOCKED_REASON);
                assert!(
                    v.gate
                        .starts_with("Live unlocks after the Rust order path passes its checks.")
                );
            }
        }
    }
    // Practice and no mode do make an order, for the gate to decide.
    let f = form(CALL, Side::Buy, "2");
    assert!(intent(&f, Some(Mode::Practice), false).is_ok());
    assert!(intent(&f, None, false).is_ok());
    // And the gate refuses a Live mode on its own as well.
    let o = order(&f, Some(Mode::Practice), false, false).expect("order");
    let mut account = Account::default();
    let decided = order_gate(
        &o,
        Some(Mode::Live),
        confirmed(),
        ticket_for(&live_prices, o.intent, now()),
        now(),
        &mut account,
    );
    assert_eq!(decided, Decision::Refused(Refusal::NoMode));
}

fn upstox() -> crate::live_account::LiveAccount {
    crate::live_account::LiveAccount {
        id: crate::engine::client::AccountId {
            adapter: "upstox".to_owned(),
            account: "AB12CD".to_owned(),
        },
        name: "Upstox ••••12CD".to_owned(),
        whole: false,
        tried: true,
    }
}

#[test]
fn once_live_is_open_the_ticket_sends_a_limit_to_the_picked_account() {
    let (live_prices, to) = (live(), upstox());
    let open = |f: &Form, account| {
        let mut cx = context(Some(Mode::Live), &live_prices, None);
        cx.live_open = true;
        cx.account = account;
        cx.check = Ok(());
        build(f, &cx)
    };
    for instrument in [Instrument::NIFTY_FUT, CALL] {
        let v = open(&form(instrument, Side::Buy, "2"), Some(&to));
        assert!(v.send_enabled && v.gate_ready, "{v:?}");
        assert_eq!(v.send, "BUY in Live");
        assert_eq!(v.gate, w::READY_LIVE);
        assert_eq!(v.live.0, "Live");
        assert!(v.live.1.contains("Upstox ••••12CD") && v.live.1.contains("real money"));
    }
    // With no account the gate refuses it and says so.
    let v = open(&form(CALL, Side::Buy, "2"), None);
    assert!(!v.gate_ready);
    assert_eq!(v.gate, live_words::NO_ACCOUNT);
    // A limit that does not read sends nothing.
    let mut f = form(CALL, Side::Buy, "2");
    f.limit = "12x".to_owned();
    assert_eq!(
        order(&f, Some(Mode::Live), true, false),
        Err(Block::Limit(PriceProblem::NotRead))
    );
    assert!(!open(&f, Some(&to)).send_enabled);
    // One that does goes with the order.
    f.limit = "180.02".to_owned();
    let limit = |mode, open| order(&f, Some(mode), open, false).expect("order").limit;
    assert_eq!(limit(Mode::Live, true), Some(d("180.02")));
    assert_eq!(limit(Mode::Practice, true), Some(d("180.02")));
    // It stays for the next press.
    f.sent();
    assert_eq!(f.limit, "180.02");
}

#[test]
fn a_live_order_takes_a_stop_or_a_target_or_both_where_the_broker_does() {
    let live_prices = live();
    let whole = crate::live_account::LiveAccount {
        whole: true,
        ..upstox()
    };
    let shown = |f: &Form, account| {
        let mut cx = context(Some(Mode::Live), &live_prices, None);
        cx.live_open = true;
        cx.account = Some(account);
        cx.check = Ok(());
        build(f, &cx)
    };
    let one = upstox();
    let mut f = form(CALL, Side::Buy, "1");
    // Nothing typed: the fields say what may go with it.
    let exits = |v: &TicketView| v.exits.clone().expect("exits");
    assert_eq!(exits(&shown(&f, &one)).note, w::EXITS_EITHER);
    assert_eq!(exits(&shown(&f, &one)).trail, None);
    assert_eq!(exits(&shown(&f, &whole)).note, w::EXITS_WHOLE);
    assert!(exits(&shown(&f, &whole)).trail.is_some());
    // One goes at any broker.
    assert!(f.set_exit(ExitField::Stop, "170.02") && !f.set_exit(ExitField::Stop, "170.02"));
    let v = shown(&f, &one);
    assert!(v.send_enabled && v.gate_ready, "{v:?}");
    assert_eq!(exits(&v).note, w::EXITS_ONE);
    let sent = order(&f, Some(Mode::Live), true, false).expect("order");
    assert_eq!(sent.exits.stop, Some(d("170.02")));
    // Both, only where the broker takes them.
    f.set_exit(ExitField::Target, "200");
    let v = shown(&f, &one);
    assert!(!v.send_enabled);
    assert!(v.problems.contains(&w::EXIT_ONE_ONLY.to_owned()));
    let v = shown(&f, &whole);
    assert!(v.send_enabled && v.gate_ready, "{v:?}");
    assert_eq!(exits(&v).note, w::EXITS_BOTH);
    f.set_exit(ExitField::Trail, "2");
    assert_eq!(exits(&shown(&f, &whole)).note, w::EXITS_TRAIL);
    // On the wrong side of the price it says so before it is sent.
    f.set_exit(ExitField::Stop, "190");
    let v = shown(&f, &whole);
    assert!(!v.gate_ready);
    assert_eq!(v.gate, w::STOP_BELOW);
    // One that does not read sends nothing.
    f.set_exit(ExitField::Stop, "17x");
    assert_eq!(
        order(&f, Some(Mode::Live), true, true),
        Err(Block::Exits(ExitProblem::NotRead))
    );
    // Practice takes both, and no step: FlintTrade watches them itself.
    assert_eq!(
        order(&f, Some(Mode::Practice), true, false),
        Err(Block::Exits(ExitProblem::NotRead))
    );
    f.set_exit(ExitField::Stop, "170");
    let practice = exits(&view(&f, Some(Mode::Practice)));
    assert_eq!((practice.trail, practice.note), (None, w::EXITS_WATCHED));
    let sent = order(&f, Some(Mode::Practice), true, false).expect("order");
    assert_eq!(sent.exits.stop, Some(d("170")));
    assert_eq!(sent.exits.target, Some(d("200")));
    assert_eq!(sent.exits.trail, None);
    // They go with this order only.
    f.set_exit(ExitField::Stop, "170.02");
    assert!(f.settle(Some(d("0.05"))));
    assert_eq!(f.stop, "170.00");
    f.sent();
    assert!(f.stop.is_empty() && f.target.is_empty() && f.trail.is_empty());
}

#[test]
fn shares_sold_from_delivery_take_no_stop() {
    let share = Instrument::Share(Share::new(Listed::Nse, "ITC").expect("share"));
    let share = Form {
        delivery: true,
        stop: "500".to_owned(),
        ..form(share, Side::Sell, "1")
    };
    assert!(!share.takes_exits());
    assert_eq!(share.exits(true), Ok(Exits::default()));
}

#[test]
fn the_live_layout_is_a_limit_within_the_band_and_never_market() {
    for instrument in [Instrument::NIFTY_FUT, CALL, PUT] {
        let v = view(&form(instrument, Side::Buy, "1"), Some(Mode::Live));
        assert_eq!(v.order_types, vec![OrderType::Limit], "{instrument:?}");
        assert_eq!(v.order_type, OrderType::Limit);
        assert!(v.price_editable);
        assert!(v.price_note.starts_with(w::LIVE_LIMIT));
        let all = format!("{v:?}");
        assert!(!all.contains("MARKET") && !all.contains("Market"), "{all}");
        assert_eq!(
            order_types(Layout::Live, instrument),
            vec![OrderType::Limit]
        );
    }
    // An option: prefilled at the live price, inside NSE's band (40% or
    // ₹20, whichever is wider, around the live price).
    let call = view(&form(CALL, Side::Buy, "2"), Some(Mode::Live));
    assert_eq!(call.price, "181.10");
    assert_eq!(call.band.as_deref(), Some("₹108.66 to ₹253.54"));
    assert!(call.problems.is_empty(), "{:?}", call.problems);
    assert_eq!(call.value, "₹23,543.00");
    assert_eq!(
        band(CALL, d("181.10"), now()),
        Some((d("108.66"), d("253.54")))
    );
    // A limit outside it is said, and still nothing can be sent.
    let mut outside = form(CALL, Side::Buy, "2");
    outside.set_limit("300");
    let v = view(&outside, Some(Mode::Live));
    assert_eq!(v.price, "300");
    assert!(v.problems.contains(&w::OUTSIDE_BAND.to_owned()));
    assert!(!v.send_enabled);
    // NSE refuses only a buy above the range or a sell below it.
    for (side, limit, refused) in [
        (Side::Buy, "300", true),
        (Side::Buy, "90", false),
        (Side::Sell, "300", false),
        (Side::Sell, "90", true),
    ] {
        let mut typed = form(CALL, side, "2");
        typed.set_limit(limit);
        let v = view(&typed, Some(Mode::Live));
        assert_eq!(
            v.problems.contains(&w::OUTSIDE_BAND.to_owned()),
            refused,
            "{side:?} at {limit}"
        );
    }
    // The future: 2% or 200 points, whichever is wider.
    let future = view(&Form::default(), Some(Mode::Live));
    assert_eq!(future.band.as_deref(), Some("₹25,580.30 to ₹26,624.40"));
    assert!(future.problems.is_empty(), "{:?}", future.problems);
    assert_eq!(
        band(Instrument::NIFTY_FUT, d("26102.35"), now()),
        Some((d("25580.30"), d("26624.40")))
    );
    // Practice offers both, the usual one first.
    for layout in [Layout::NoMode, Layout::Practice] {
        assert_eq!(
            order_types(layout, CALL),
            [OrderType::Limit, OrderType::Market]
        );
        assert_eq!(
            order_types(layout, Instrument::NIFTY_FUT),
            [OrderType::Market, OrderType::Limit]
        );
    }
}

#[test]
fn prices_snap_to_the_tick_and_lots_to_the_gates_limits() {
    for (typed, snapped) in [
        ("181.12", "181.10"),
        ("181.13", "181.15"),
        ("181.125", "181.15"),
        ("181.1", "181.10"),
        (" 95 ", "95.00"),
        ("₹1,234.567", "1234.55"),
        ("0.03", "0.05"),
    ] {
        assert_eq!(
            read_price(typed, Some(d("0.05"))).map(|p| p.to_string()),
            Ok(snapped.to_owned()),
            "{typed}"
        );
    }
    // The contract's own step is the one used, and with none a price stays
    // as typed.
    let on = |step| read_price("26102.37", step).map(|p| p.to_string());
    assert_eq!(on(Some(d("0.10"))), Ok("26102.40".to_owned()));
    assert_eq!(on(Some(d("1"))).map(|p| d(&p)), Ok(d("26102")));
    assert_eq!(on(None), Ok("26102.37".to_owned()));
    for (typed, why) in [
        ("0", PriceProblem::NotPositive),
        ("-5", PriceProblem::NotPositive),
        ("0.02", PriceProblem::NotPositive),
        ("", PriceProblem::NotRead),
        ("abc", PriceProblem::NotRead),
        ("1e5", PriceProblem::NotRead),
        ("1.2.3", PriceProblem::NotRead),
    ] {
        assert_eq!(read_price(typed, Some(d("0.05"))), Err(why), "{typed}");
    }

    // Lots past the most are held to 5 and said so; none read as one.
    let mut f = form(CALL, Side::Buy, "900");
    let v = view(&f, Some(Mode::Practice));
    assert_eq!(v.units, "5 lots · 325 units");
    assert_eq!(v.lots_note.as_deref(), Some(w::LOTS_HELD_HIGH));
    assert_eq!(v.lots, "900");
    assert!(matches!(
        intent(&f, Some(Mode::Practice), false),
        Ok(Intent::Trade { lots: 5, .. })
    ));
    assert!(f.settle(Some(d("0.05"))));
    assert_eq!(f.lots, "5");
    assert!(!f.step_lots(1));
    assert_eq!(f.lots, "5");
    f.set_lots("0");
    let v = view(&f, Some(Mode::Practice));
    assert_eq!(v.units, "1 lot · 65 units");
    assert_eq!(v.lots_note.as_deref(), Some(w::LOTS_HELD_LOW));
    f.settle(Some(d("0.05")));
    assert_eq!(f.lots, "1");
    assert!(!f.step_lots(-1));
    assert!(f.step_lots(1));
    assert_eq!(f.lots, "2");
    // Lots that do not read stop the button and stay as typed.
    f.set_lots("2.5");
    let v = view(&f, Some(Mode::Practice));
    assert_eq!(v.problems, vec![w::LOTS_NOT_READ.to_owned()]);
    assert!(!v.send_enabled);
    assert_eq!(intent(&f, Some(Mode::Practice), false), Err(Block::Lots));
    assert!(!f.settle(Some(d("0.05"))));
    assert_eq!(f.lots, "2.5");
    assert!(f.step_lots(1));
    assert_eq!(f.lots, "2");
    // A long paste is cut short.
    f.set_lots(&"9".repeat(200));
    assert_eq!(f.lots.len(), 24);

    // A Live limit off the tick shows what it goes as, and is valued at it.
    let mut f = form(CALL, Side::Buy, "2");
    f.set_limit("181.12");
    let v = view(&f, Some(Mode::Live));
    assert_eq!(v.price, "181.12");
    assert!(
        v.price_note.ends_with(&w::snapped("₹181.10", "₹0.05")),
        "{}",
        v.price_note
    );
    assert_eq!(v.value, "₹23,543.00");
    assert!(f.settle(Some(d("0.05"))));
    assert_eq!(f.limit, "181.10");
    let v = view(&f, Some(Mode::Live));
    assert_eq!(v.price_note, w::LIVE_LIMIT);
    // A limit that does not read is said.
    f.set_limit("abc");
    let v = view(&f, Some(Mode::Live));
    assert!(v.problems.contains(&w::PRICE_NOT_READ.to_owned()));
    assert_eq!(v.value, desk::NO_VALUE);
    // Picking another instrument drops the typed limit.
    assert!(f.pick(PUT));
    assert_eq!(f.limit, "");
    assert!(!f.pick(PUT));
}

#[test]
fn the_note_goes_with_the_order_and_belongs_to_its_instrument() {
    let mut f = form(CALL, Side::Buy, "1");
    assert!(f.set_note("Breakout on volume."));
    assert!(!f.set_note("Breakout on volume."));
    let sent = order(&f, Some(Mode::Practice), false, false).expect("order");
    assert_eq!(sent.note, "Breakout on volume.");
    let shown = view(&f, Some(Mode::Practice));
    assert_eq!(shown.note, "Breakout on volume.");
    // A note is why this order is placed: it is never saved with the
    // layout, and another instrument starts with none.
    assert!(!f.to_saved().to_string().contains("Breakout"));
    let before = f.note_reset;
    assert!(f.pick(PUT));
    assert_eq!(f.note, "");
    assert_ne!(f.note_reset, before, "the field empties");
    // Once sent, the next order starts with none.
    f.set_note("Mean reversion.");
    let before = f.note_reset;
    f.sent();
    assert_eq!(f.note, "");
    assert_ne!(f.note_reset, before, "the field empties");
}

#[test]
fn a_refusal_is_shown_with_the_journals_heading() {
    let live_prices = live();
    // No mode: the gate refuses, and the ticket says so before and after.
    let f = Form::default();
    let before = view(&f, None);
    assert_eq!(before.gate, w::NOT_READY_NO_MODE);
    let mut account = Account::default();
    let o = order(&f, None, false, false).expect("order");
    let decided = order_gate(
        &o,
        None,
        confirmed(),
        ticket_for(&live_prices, o.intent, now()),
        now(),
        &mut account,
    );
    assert_eq!(decided, Decision::Refused(Refusal::NoMode));
    let last = account.journal().last();
    let after = build(&f, &context(None, &live_prices, last));
    let line = after.outcome.expect("outcome");
    assert_eq!(line.heading, desk::REFUSED);
    assert_eq!(line.heading, "Refused");
    assert_eq!(line.detail, desk::REFUSED_NO_MODE);
    assert_eq!(line.tone, Tone::Refused);
    assert_eq!(line.what, "BUY 1 lot NIFTY FUT at 10:20:30 IST");

    // Practice with no broker: the engine's reason, before and after.
    let mut cx = context(Some(Mode::Practice), &live_prices, None);
    cx.check = engine_says(Mode::Practice, 0);
    let v = build(&f, &cx);
    assert_eq!(v.gate, practice_view::Blocked::NoBroker.words());
    assert!(v.send_enabled, "the gate decides, and journals its refusal");
    let o = order(&f, Some(Mode::Practice), false, false).expect("order");
    order_gate(
        &o,
        Some(Mode::Practice),
        cx.check,
        ticket_for(&live_prices, o.intent, now()),
        now(),
        &mut account,
    );
    let line = outcome_line(account.journal().last().expect("line"));
    assert_eq!(line.heading, "Refused");
    assert_eq!(line.detail, practice_view::Blocked::NoBroker.words());

    // The kill switch, and a stale price, are said before sending.
    let mut cx = context(Some(Mode::Practice), &live_prices, None);
    cx.halt = Some(Halt::KillSwitch);
    assert_eq!(build(&f, &cx).gate, desk::REFUSED_KILL_SWITCH);
    // One that only closes what is open still goes.
    let shown = order(&f, Some(Mode::Practice), false, false).expect("order");
    let ticket = ticket_for(&live_prices, shown.intent, now()).expect("priced");
    let units = i64::try_from(ticket.quantity()).expect("units");
    let mut held: PracticePositions = serde_json::from_value(serde_json::json!({
        "positions": [{
            "symbol": ticket.symbol, "exchange": ticket.exchange, "product": "MIS",
            "net_qty": units, "avg_price": "1", "realised_pnl": "0", "unrealised_pnl": "0",
            "updated_at": "2026-12-15T04:50:00Z",
        }],
    }))
    .expect("positions");
    held.positions[0].net_qty = match ticket.side {
        Side::Buy => -units,
        Side::Sell => units,
    };
    cx.held = Some(&held);
    assert_eq!(build(&f, &cx).gate, w::READY);
    let mut less = held.clone();
    less.positions[0].net_qty /= 2;
    cx.held = Some(&less);
    assert_eq!(build(&f, &cx).gate, desk::REFUSED_KILL_SWITCH);
    let mut cx = context(Some(Mode::Practice), &live_prices, None);
    cx.now = later(31);
    let stale = build(&f, &cx);
    assert_eq!(stale.gate, w::PRICE_STALE);
    assert_eq!(stale.live_price, w::PRICE_STALE);

    // Sent, then the engine's answer: the journal's headings.
    let o = order(
        &form(CALL, Side::Sell, "2"),
        Some(Mode::Practice),
        false,
        false,
    )
    .expect("order");
    let Decision::Send { id, .. } = order_gate(
        &o,
        Some(Mode::Practice),
        confirmed(),
        ticket_for(&live_prices, o.intent, now()),
        now(),
        &mut account,
    ) else {
        panic!("sent");
    };
    let sent = outcome_line(account.journal().last().expect("line"));
    assert_eq!(
        (sent.heading, sent.tone),
        (practice_words::OUTCOME_SENT, Tone::Open)
    );
    assert_eq!(sent.what, "SELL 2 lots NIFTY 26,000 CE at 10:20:30 IST");
    account.answer(
        id,
        Outcome::Filled {
            order_id: "SB-1".to_owned(),
            warning: String::new(),
        },
        now(),
    );
    let filled = outcome_line(account.journal().last().expect("line"));
    assert_eq!(
        (filled.heading, filled.tone),
        (practice_words::OUTCOME_FILLED, Tone::Filled)
    );
    for (outcome, heading) in [
        (
            Outcome::Resting {
                order_id: "SB-2".to_owned(),
                warning: String::new(),
            },
            "Resting",
        ),
        (Outcome::Unknown, "Not known"),
        (Outcome::EngineRefused("No.".to_owned()), "Refused"),
    ] {
        assert_eq!(orders_view::outcome_word(&outcome), heading);
    }
}

#[test]
fn the_ticket_shows_the_gates_own_decision() {
    let live_prices = live();
    for mode in [None, Some(Mode::Practice), Some(Mode::Live)] {
        for check in [confirmed(), engine_says(Mode::Live, 1)] {
            for halt in [None, Some(Halt::KillSwitch)] {
                for instrument in [Instrument::NIFTY_FUT, CALL, Instrument::nifty_call(30_000)] {
                    let f = form(instrument, Side::Buy, "3");
                    let Ok(o) = order(&f, mode, false, false) else {
                        assert_eq!(mode, Some(Mode::Live));
                        continue;
                    };
                    let mut account = Account::default();
                    if halt.is_some() {
                        set_kill_switch(&mut account, true);
                    }
                    let decided = order_gate(
                        &o,
                        mode,
                        check,
                        ticket_for(&live_prices, o.intent, now()),
                        now(),
                        &mut account,
                    );
                    let mut cx = context(mode, &live_prices, None);
                    cx.check = check;
                    cx.halt = halt;
                    let v = build(&f, &cx);
                    match decided {
                        Decision::Send { .. } => assert!(v.gate_ready),
                        Decision::Refused(why) => {
                            assert!(!v.gate_ready);
                            assert_eq!(v.gate, ready_words(why));
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn the_ticket_offers_the_future_and_the_money_and_saves_its_form() {
    let v = view(&Form::default(), Some(Mode::Practice));
    let labels: Vec<&str> = v.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["FUT", "ATM CE", "ATM PE"]);
    assert_eq!(v.choices[1].instrument, Instrument::nifty_call(26_000));
    assert!(v.choices[0].chosen && !v.choices[1].chosen);
    let v = view(&form(CALL, Side::Buy, "1"), Some(Mode::Practice));
    assert!(v.choices[1].chosen);
    assert_eq!(v.instrument, "NIFTY 26,000 CE");
    // A contract the engine has not named.
    let v = view(
        &form(Instrument::nifty_call(30_000), Side::Buy, "1"),
        Some(Mode::Practice),
    );
    assert_eq!(v.contract, w::CONTRACT_NOT_NAMED);
    assert_eq!(v.live_price, w::PRICE_NO_CONTRACT);
    assert_eq!(v.units, "1 lot · \u{2014} units");
    assert_eq!(v.value, desk::NO_VALUE);
    assert_eq!(v.price, "");

    let mut f = form(PUT, Side::Sell, "5");
    f.set_limit("99");
    let saved = f.to_saved();
    let back = Form::saved(Some(&saved));
    assert_eq!(back, form(PUT, Side::Sell, "5"));
    assert_eq!(Form::saved(None), Form::default());
    let junk = serde_json::json!({ "instrument": 3, "side": "up", "lots": 9_999 });
    assert_eq!(
        Form::saved(Some(&junk)),
        form(Instrument::NIFTY_FUT, Side::Buy, "5")
    );
}

/// [`live`] with ITC's share, future and options named and priced.
fn with_itc() -> LivePrices {
    let mut book = IdBook::from_engine(&engine_answer());
    let mut answer = answer_for("ITC", "NSE:INE154A01025", 70_000, &["400", "402.5"], 1_600);
    for contract in &mut answer.options.contracts {
        contract.price_step = Some("0.05".to_owned());
    }
    book.take_contracts(&answer);
    book.take_shares(&PriceShares {
        shares: vec![PriceShare {
            exchange: "NSE".to_owned(),
            symbol: "ITC".to_owned(),
            company: "ITC Limited".to_owned(),
            instrument: "NSE:INE154A01025".to_owned(),
            price_step: Some("0.05".to_owned()),
            band: None,
            surveillance: None,
        }],
    });
    let mut live = LivePrices::default();
    let future = book
        .id(Instrument::future(Underlying::new("ITC").expect("share")))
        .expect("a future")
        .to_string();
    live.set_book(book);
    live.set_stage(Stage::Streaming);
    for (id, last) in [("NSE:INE154A01025", "401.35"), (future.as_str(), "402.10")] {
        live.apply(
            &PriceQuote {
                instrument: id.to_owned(),
                detail: Some("last".to_owned()),
                snapshot: true,
                last_price: Some(d(last)),
                last_quantity: None,
                last_traded_at: Some(later(-1)),
                previous_close: None,
                volume: None,
                open_interest: None,
                greeks: None,
                depth: Vec::new(),
            },
            later(-1),
        );
    }
    live
}

#[test]
fn a_share_is_ordered_in_shares_intraday_or_for_delivery() {
    let live = with_itc();
    let share = Instrument::Share(Share::new(Listed::Nse, "ITC").expect("share"));
    let mut f = form(CALL, Side::Buy, "4");
    assert!(f.pick(share));
    assert_eq!(f.lots, "1", "lots are not shares");
    f.set_lots("40");
    let practice = Some(Mode::Practice);
    let v = build(&f, &context(practice, &live, None));
    assert!(v.shares);
    assert_eq!(v.contract, "ITC on NSE · ITC Limited");
    assert_eq!(v.units, "40 shares");
    assert_eq!(v.value, "₹16,054.00");
    assert_eq!(v.order_types, [OrderType::Market, OrderType::Limit]);
    assert_eq!(v.price, "401.35");
    assert_eq!(v.products, [Product::Mis, Product::Cnc]);
    assert_eq!(v.product, Product::Mis);
    assert_eq!(v.band, None);
    assert!(v.gate_ready, "{}", v.gate);
    let labels: Vec<&str> = v.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["ITC", "FUT", "ATM CE", "ATM PE"]);
    // Delivery goes with the order, is kept with the layout, and leaves with
    // the share.
    assert!(f.set_product(1));
    assert!(!f.set_product(1) && !f.set_product(9));
    assert_eq!(
        order(&f, practice, false, false).expect("order").product,
        Product::Cnc
    );
    let back = Form::saved(Some(&f.to_saved()));
    assert_eq!((back.product(), back.lots.as_str()), (Product::Cnc, "40"));
    // No limit on what one order may cost, only on how many shares.
    f.set_lots("60000");
    let v = build(&f, &context(practice, &live, None));
    assert_eq!(v.lots_note.as_deref(), Some(w::SHARES_HELD_HIGH));
    assert_eq!(v.units, "50,000 shares");
    f.set_lots("50000");
    let v = build(&f, &context(practice, &live, None));
    assert_eq!((v.lots_note, v.gate_ready), (None, true));
    // Its option, at the listed strike nearest the money, in lots again.
    assert!(f.pick(v.choices[2].instrument));
    assert_eq!((f.lots.as_str(), f.product()), ("1", Product::Mis));
    let v = build(&f, &context(practice, &live, None));
    assert_eq!(v.instrument, "ITC 402.50 CE");
    assert_eq!(v.units, "1 lot · 1,600 units");
    assert!(!v.shares);
}

#[test]
fn an_option_with_no_price_step_goes_at_a_limit_but_not_at_the_market() {
    let mut answer = engine_answer();
    for contract in &mut answer.options.contracts {
        contract.price_step = None;
    }
    let mut live = live();
    live.set_book(IdBook::from_engine(&answer));
    let mut f = form(CALL, Side::Buy, "1");
    let v = build(&f, &context(Some(Mode::Practice), &live, None));
    assert_eq!((v.price.as_str(), v.gate_ready), ("181.10", true));
    assert!(f.set_order_type(Layout::Practice, 1));
    let v = build(&f, &context(Some(Mode::Practice), &live, None));
    assert_eq!((v.gate.as_str(), v.gate_ready), (w::PRICE_NO_STEP, false));
}
