//! Practice selling: a short opened on the broker's margin, and what it
//! costs to hold, add to, cover and square off.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::{
    EntryRefusal, ModifyRequest, PlaceRequest, Placed, PracticeBook, PracticeConfig,
    PracticeStatus, Refusal,
};
use time::macros::datetime;

const CALL: &str = "NIFTY29DEC2624000CE";

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn now() -> IstDateTime {
    let at = datetime!(2026-12-21 10:00);
    IstDateTime::new(at.date(), at.time())
}

fn book() -> PracticeBook {
    PracticeBook::new(PracticeConfig::default()).expect("book")
}

fn limit(side: Side, quantity: i64, price: &str) -> PlaceRequest {
    PlaceRequest {
        order_type: OrderType::Limit,
        product: Product::Nrml,
        ..PlaceRequest::market(CALL, "NFO", side, quantity, d(price))
    }
}

fn sell(quantity: i64, price: &str, margin: &str) -> PlaceRequest {
    PlaceRequest {
        unit_margin: Some(d(margin)),
        fill_price: Some(d(price)),
        ..limit(Side::Sell, quantity, price)
    }
}

fn buy(quantity: i64, price: &str) -> PlaceRequest {
    PlaceRequest {
        fill_price: Some(d(price)),
        ..limit(Side::Buy, quantity, price)
    }
}

fn place(book: &mut PracticeBook, request: &PlaceRequest) -> Placed {
    book.place(request, now()).expect("placed")
}

fn held(book: &PracticeBook) -> (i64, Decimal, Option<Decimal>) {
    let position = book.position(CALL, "NFO", Product::Nrml).expect("position");
    (position.net_qty, position.avg_price, position.unit_margin)
}

#[test]
fn a_short_opens_on_the_brokers_margin() {
    let mut book = book();
    place(&mut book, &sell(65, "100", "2000"));
    assert_eq!(held(&book), (-65, d("100"), Some(d("2000"))));
    assert_eq!(book.capital.used_margin, d("130000"));
    assert_eq!(
        book.capital.current,
        d("1000000"),
        "a premium is not profit"
    );

    book.process_tick("NFO", CALL, d("110"), now());
    assert_eq!(
        book.position(CALL, "NFO", Product::Nrml)
            .expect("position")
            .unrealised_pnl,
        d("-650")
    );
}

#[test]
fn a_short_without_a_margin_or_beyond_the_capital_is_refused() {
    let mut book = book();
    let mut unknown = sell(65, "100", "1");
    unknown.unit_margin = None;
    assert!(matches!(
        book.place(&unknown, now()),
        Err(Refusal::InsufficientPosition { .. })
    ));
    let mut nothing = sell(65, "100", "1");
    nothing.unit_margin = Some(Decimal::ZERO);
    assert!(matches!(
        book.place(&nothing, now()),
        Err(Refusal::InsufficientPosition { .. })
    ));
    assert_eq!(
        book.place(&sell(65, "100", "15385"), now()),
        Err(Refusal::InsufficientCapital {
            need: d("1000025"),
            available: d("1000000"),
        })
    );
    assert!(book.orders.is_empty());
}

#[test]
fn shares_are_sold_first_only_within_the_day() {
    let mut book = book();
    for (product, units) in [
        (Product::Mis, 5),
        (Product::Cnc, 0),
        (Product::Nrml, 0),
        (Product::Mtf, 0),
    ] {
        let request = PlaceRequest {
            product,
            unit_margin: Some(d("100")),
            ..PlaceRequest::market("SBIN", "NSE", Side::Sell, 5, d("800"))
        };
        assert_eq!(book.margin_units(&request), units, "{product:?}");
        assert_eq!(
            book.place(&request, now()).is_ok(),
            units > 0,
            "{product:?}"
        );
    }
}

#[test]
fn shares_for_delivery_are_never_sold_short() {
    let mut book = book();
    let request = PlaceRequest {
        product: Product::Cnc,
        unit_margin: Some(d("100")),
        ..PlaceRequest::market("SBIN", "NSE", Side::Sell, 10, d("800"))
    };
    assert!(matches!(
        book.place(&request, now()),
        Err(Refusal::InsufficientPosition { .. })
    ));
    let intraday = PlaceRequest {
        product: Product::Mis,
        ..request
    };
    place(&mut book, &intraday);
    assert_eq!(book.capital.used_margin, d("1000"));
}

#[test]
fn only_the_part_past_the_long_needs_a_margin() {
    let mut book = book();
    place(&mut book, &buy(65, "100"));
    assert_eq!(book.margin_units(&sell(130, "120", "2000")), 65);
    assert_eq!(book.margin_units(&sell(65, "120", "2000")), 0);
    assert_eq!(book.margin_units(&buy(65, "120")), 0);
    place(&mut book, &sell(130, "120", "2000"));
    assert_eq!(held(&book), (-65, d("120"), Some(d("2000"))));
    assert_eq!(book.capital.current, d("1001300"));
    assert_eq!(book.capital.used_margin, d("130000"));
}

#[test]
fn adding_to_a_short_averages_its_price_and_margin() {
    let mut book = book();
    place(&mut book, &sell(65, "100", "2000"));
    place(&mut book, &sell(65, "140", "2200"));
    assert_eq!(held(&book), (-130, d("120"), Some(d("2100"))));
    assert_eq!(book.capital.used_margin, d("273000"));
}

#[test]
fn covering_frees_the_margin_and_realises() {
    let mut book = book();
    place(&mut book, &sell(130, "100", "2000"));
    // A resting buy that only covers blocks nothing more.
    let resting = place(&mut book, &limit(Side::Buy, 65, "80"));
    assert_eq!(resting.status, PracticeStatus::Pending);
    assert_eq!(book.capital.used_margin, d("260000"));
    book.process_tick("NFO", CALL, d("79"), now());
    assert_eq!(held(&book), (-65, d("100"), Some(d("2000"))));
    assert_eq!(book.capital.current, d("1001300"));
    assert_eq!(book.capital.used_margin, d("130000"));
    place(&mut book, &buy(65, "90"));
    assert_eq!(held(&book), (0, d("100"), None));
    assert_eq!(book.capital.used_margin, Decimal::ZERO);

    // Opened again, at the new price alone.
    place(&mut book, &sell(65, "50", "1800"));
    assert_eq!(held(&book), (-65, d("50"), Some(d("1800"))));
}

#[test]
fn a_cover_goes_through_with_no_capital_left() {
    let mut book = book();
    place(&mut book, &sell(65, "100", "15384"));
    place(&mut book, &buy(65, "900"));
    assert_eq!(held(&book).0, 0);
    assert_eq!(book.capital.current, d("948000"));
}

#[test]
fn a_resting_short_holds_its_margin_until_it_fills() {
    let mut book = book();
    let mut request = sell(65, "120", "2000");
    request.fill_price = None;
    let order = place(&mut book, &request).order_id;
    assert_eq!(book.capital.used_margin, d("130000"));
    let more = ModifyRequest {
        quantity: Some(130),
        ..ModifyRequest::default()
    };
    book.modify(order, &more, now()).expect("modified");
    assert_eq!(book.capital.used_margin, d("260000"));
    let too_many = ModifyRequest {
        quantity: Some(65 * 10),
        ..ModifyRequest::default()
    };
    assert_eq!(
        book.modify(order, &too_many, now()),
        Err(Refusal::ModifiedOrderExceedsCapital)
    );
    assert_eq!(book.process_tick("NFO", CALL, d("121"), now()), [order]);
    assert_eq!(held(&book), (-130, d("120"), Some(d("2000"))));
}

#[test]
fn a_resting_exit_whose_long_was_closed_is_rejected_not_turned_short() {
    let mut book = book();
    place(&mut book, &buy(65, "100"));
    let exit = place(&mut book, &limit(Side::Sell, 65, "120")).order_id;
    book.positions[0].net_qty = 0;
    assert!(book.process_tick("NFO", CALL, d("121"), now()).is_empty());
    assert_eq!(
        book.order(exit).expect("order").status,
        PracticeStatus::Rejected
    );
}

#[test]
fn a_market_or_triggered_order_slips_against_the_trader() {
    let mut book = book();
    book.slippage = d("0.001");
    let stop = PlaceRequest {
        order_type: OrderType::StopMarket,
        trigger_price: d("810"),
        product: Product::Mis,
        ..PlaceRequest::market("SBIN", "NSE", Side::Buy, 10, Decimal::ZERO)
    };
    let id = place(&mut book, &stop).order_id;
    book.process_tick("NSE", "SBIN", d("812"), now());
    assert_eq!(book.order(id).expect("order").fill_price, Some(d("812.85")));
}

#[test]
fn a_future_bought_blocks_the_brokers_margin() {
    const FUTURE: &str = "NIFTY26DECFUT";
    let mut book = book();
    let request = |side, quantity, margin: Option<&str>| PlaceRequest {
        product: Product::Nrml,
        unit_margin: margin.map(d),
        ..PlaceRequest::market(FUTURE, "NFO", side, quantity, d("24000"))
    };
    let buy = request(Side::Buy, 65, Some("3000"));
    assert_eq!(book.margin_units(&buy), 65);
    place(&mut book, &buy);
    assert_eq!(book.capital.used_margin, d("195000"));
    place(&mut book, &request(Side::Buy, 65, Some("3200")));
    let margin = |book: &PracticeBook| {
        book.position(FUTURE, "NFO", Product::Nrml)
            .expect("position")
            .unit_margin
    };
    assert_eq!(margin(&book), Some(d("3100")));
    place(&mut book, &request(Side::Sell, 65, None));
    assert_eq!(margin(&book), Some(d("3100")));
    assert_eq!(book.capital.used_margin, d("201500"));

    // Crossing flat starts again on the sale's own margin.
    place(&mut book, &request(Side::Sell, 130, Some("3300")));
    assert_eq!(margin(&book), Some(d("3300")));

    // Without the broker's figure the policy's margin is blocked: all of it.
    assert!(matches!(
        self::book().place(&request(Side::Buy, 65, None), now()),
        Err(Refusal::InsufficientCapital { .. })
    ));
    // Options and shares bought block their price, whatever is sent.
    let option = PlaceRequest {
        unit_margin: Some(d("1")),
        ..self::buy(65, "100")
    };
    let mut other = self::book();
    assert_eq!(other.margin_units(&option), 0);
    place(&mut other, &option);
    assert_eq!(other.capital.used_margin, d("6500"));
}

#[test]
fn a_position_with_mixed_margins_blocks_each_units_own() {
    let future = |margin: Option<&str>| PlaceRequest {
        unit_margin: margin.map(d),
        product: Product::Nrml,
        ..PlaceRequest::market("NIFTY29DEC26FUT", "NFO", Side::Buy, 65, d("24000"))
    };
    for (first, second) in [(Some("3000"), None), (None, Some("3000"))] {
        let mut book = PracticeBook::new(PracticeConfig::with_capital(d("3000000"))).expect("book");
        place(&mut book, &future(first));
        place(&mut book, &future(second));
        // 65 x 3,000 from the broker, 65 x 24,000 without it.
        assert_eq!(book.capital.used_margin, d("1755000"));
    }
}

#[test]
fn an_exit_order_never_opens_a_position() {
    let exit = |trigger: &str, price: &str| PlaceRequest {
        order_type: OrderType::StopLimit,
        trigger_price: d(trigger),
        exit_only: true,
        ..limit(Side::Buy, 65, price)
    };
    let mut book = book();
    place(&mut book, &sell(65, "100", "2000"));
    let stop = place(&mut book, &exit("150", "152"));
    place(&mut book, &buy(65, "90"));
    book.process_tick("NFO", CALL, d("151"), now());
    assert_eq!(held(&book).0, 0);
    assert_eq!(
        book.order(stop.order_id).expect("order").status,
        PracticeStatus::Cancelled
    );

    // One that is larger than what is left closes only that.
    place(&mut book, &sell(65, "100", "2000"));
    let stop = place(&mut book, &exit("150", "152"));
    place(&mut book, &buy(40, "90"));
    book.process_tick("NFO", CALL, d("151"), now());
    assert_eq!(held(&book).0, 0);
    let order = book.order(stop.order_id).expect("order");
    assert_eq!(
        (order.status, order.filled_qty),
        (PracticeStatus::Complete, 25)
    );
}

#[test]
fn an_exit_needs_no_margin_while_another_exit_rests() {
    let mut book = PracticeBook::new(PracticeConfig::with_capital(d("150000"))).expect("book");
    place(&mut book, &sell(65, "100", "2300"));
    let stop = PlaceRequest {
        order_type: OrderType::StopLimit,
        trigger_price: d("150"),
        exit_only: true,
        ..limit(Side::Buy, 65, "152")
    };
    let stop = place(&mut book, &stop);
    assert_eq!(book.capital.used_margin, d("149500"));
    let mut now_out = buy(65, "90");
    now_out.exit_only = true;
    place(&mut book, &now_out);
    assert_eq!(held(&book).0, 0);

    // Nor does moving one ask for margin.
    let request = ModifyRequest {
        price: Some(d("155")),
        ..ModifyRequest::default()
    };
    assert_eq!(book.modify(stop.order_id, &request, now()), Ok(()));
    let grown = ModifyRequest {
        quantity: Some(130),
        ..request
    };
    assert_eq!(
        book.modify(stop.order_id, &grown, now()),
        Err(Refusal::ModifiedQuantityExceedsPosition)
    );
}

#[test]
fn an_account_below_zero_can_be_topped_up() {
    let mut book = PracticeBook::new(PracticeConfig::with_capital(d("150000"))).expect("book");
    place(&mut book, &sell(65, "100", "2000"));
    place(&mut book, &buy(65, "3000"));
    assert_eq!(book.capital.current, d("-38500"));
    assert_eq!(book.adjust_capital(d("10000")), Ok(d("-28500")));
    assert!(book.adjust_capital(d("-1")).is_err());
}

#[test]
fn a_cheap_share_slips_by_paise() {
    let mut book = book();
    book.slippage = d("0.001");
    for (price, filled) in [("12.31", "12.33"), ("249", "249.25"), ("400", "400.4")] {
        let request = PlaceRequest::market("IDEA", "NSE", Side::Buy, 1, d(price));
        assert_eq!(place(&mut book, &request).price, d(filled), "{price}");
    }
}

#[test]
fn a_commodity_or_currency_slips_onto_a_price_it_trades_at() {
    let mut book = book();
    book.slippage = d("0.001");
    for (symbol, exchange, side, units, price, filled) in [
        ("CRUDEOIL19JAN27FUT", "MCX", Side::Buy, 100, "5843", "5849"),
        ("CRUDEOIL19JAN27FUT", "MCX", Side::Sell, 100, "5843", "5837"),
        (
            "USDINR27JAN27FUT",
            "CDS",
            Side::Buy,
            1000,
            "94.345",
            "94.355",
        ),
        (
            "USDINR27JAN27FUT",
            "CDS",
            Side::Sell,
            1000,
            "94.345",
            "94.335",
        ),
    ] {
        let request = PlaceRequest::market(symbol, exchange, side, units, d(price));
        let order = place(&mut book, &request);
        assert_eq!(order.price, d(filled), "{symbol} {side:?}");
    }
    let option = |ltp| book.crossing_fill("CDS", "USDINR27JAN2794CE", Side::Buy, d("0.6"), d(ltp));
    assert_eq!(option("0.59"), Some(d("0.5925")));
}

#[test]
fn a_stop_larger_than_what_an_exit_left_still_closes_the_rest() {
    let mut book = book();
    place(&mut book, &buy(65, "100"));
    let stop = PlaceRequest {
        order_type: OrderType::StopLimit,
        trigger_price: d("80"),
        ..limit(Side::Sell, 65, "80")
    };
    let stop = place(&mut book, &stop);
    let mut part = sell(40, "110", "0");
    part.unit_margin = None;
    part.exit_only = true;
    place(&mut book, &part);
    assert_eq!(held(&book).0, 25);
    book.process_tick("NFO", CALL, d("80"), now());
    assert_eq!(held(&book).0, 0);
    let order = book.order(stop.order_id).expect("order");
    assert_eq!(
        (order.status, order.filled_qty),
        (PracticeStatus::Complete, 25)
    );
}

#[test]
fn a_pair_is_placed_whole_or_not_at_all() {
    let mut book = PracticeBook::new(PracticeConfig::with_capital(d("600000"))).expect("book");
    let share = PlaceRequest {
        product: Product::Cnc,
        ..PlaceRequest::market("RELIANCE", "NSE", Side::Buy, 500, d("1000"))
    };
    let future = |unit_margin| PlaceRequest {
        product: Product::Nrml,
        unit_margin: Some(d(unit_margin)),
        ..PlaceRequest::market("RELIANCE29DEC26FUT", "NFO", Side::Sell, 500, d("1008"))
    };
    let before = book.clone();
    // The shares fit alone; the future's margin beside them does not.
    let refused = book.place_pair([&share, &future("300")], now());
    assert!(
        matches!(
            refused,
            Err((1, EntryRefusal::Book(Refusal::InsufficientCapital { .. })))
        ),
        "{refused:?}"
    );
    assert_eq!(book.positions, before.positions);
    assert_eq!(book.orders, before.orders);
    assert_eq!(book.capital, before.capital);
    assert!(
        book.place_pair([&share, &future("100")], now()).is_err(),
        "the refused one was an entry, so the next one waits"
    );
    let later = datetime!(2026-12-21 10:02);
    let later = IstDateTime::new(later.date(), later.time());
    let placed = book
        .place_pair([&share, &future("100")], later)
        .expect("both");
    assert_eq!(placed.map(|one| one.status), [PracticeStatus::Complete; 2]);
    let net: Vec<i64> = book.positions.iter().map(|held| held.net_qty).collect();
    assert_eq!(net, [500, -500]);
}

#[test]
fn a_stop_that_is_set_off_fills_at_the_market_not_at_its_far_limit() {
    let stop = |side, trigger: &str, price: &str| PlaceRequest {
        order_type: OrderType::StopLimit,
        trigger_price: d(trigger),
        ..limit(side, 65, price)
    };
    let fill = |book: &PracticeBook, id| book.order(id).expect("order").fill_price;

    // A sell whose limit lies well below its trigger.
    let mut book = book();
    place(&mut book, &buy(65, "120"));
    let out = place(&mut book, &stop(Side::Sell, "100", "80"));
    book.process_tick("NFO", CALL, d("99"), now());
    assert_eq!(fill(&book, out.order_id), Some(d("99")));

    // Never past the limit: a jump over it leaves the order resting, and it
    // then fills at the limit.
    place(&mut book, &buy(65, "120"));
    let out = place(&mut book, &stop(Side::Sell, "100", "95"));
    book.process_tick("NFO", CALL, d("90"), now());
    assert_eq!(fill(&book, out.order_id), None);
    book.process_tick("NFO", CALL, d("96"), now());
    assert_eq!(fill(&book, out.order_id), Some(d("95")));

    // The fill loses the slippage, as a market order does.
    let mut book = self::book();
    book.slippage = d("0.01");
    let into = place(&mut book, &stop(Side::Buy, "100", "120"));
    book.process_tick("NFO", CALL, d("100"), now());
    assert_eq!(fill(&book, into.order_id), Some(d("101")));
}
