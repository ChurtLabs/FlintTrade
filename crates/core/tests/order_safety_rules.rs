//! One test per rule in `docs/ORDER_SAFETY.md` that the golden vectors prove
//! only among many cases: each states the rule in the doc's words and checks
//! it on a plain order. The parity table in `docs/ORDER_SAFETY_RUST.md`
//! names these tests. The vectors stay the proof that the Rust answers as
//! the Python does; these make each rule easy to find.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::daily::{self, State, StoredState};
use flinttrade_core::safety::intraday::IntradayBlockList;
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::mtm::{self, MtmLatches};
use flinttrade_core::safety::order::PriceGuard;
use flinttrade_core::safety::overtrading::{
    OvertradingGuard, OvertradingGuards, OvertradingRefusal,
};
use flinttrade_core::safety::rate::{OrderRateLimiter, cap_order_rate, order_venue};
use flinttrade_core::safety::{
    self, Layer, MarketContext, OrderCheckInputs, OrderFields, PositionFields, SafetyConfig,
};
use flinttrade_core::session::Calendar;
use std::str::FromStr;
use time::macros::{date, time};

fn d(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

/// Monday 21 December 2026, 10:30 IST: the cash market is open.
fn open_market() -> IstDateTime {
    IstDateTime::new(date!(2026 - 12 - 21), time!(10:30))
}

fn buy(quantity: &'static str, price: &'static str) -> OrderFields<'static> {
    OrderFields {
        exchange: "NSE",
        symbol: "RELIANCE",
        action: "BUY",
        product: "MIS",
        price_type: "LIMIT",
        quantity,
        price,
        trigger_price: None,
        quantity1: None,
        validity: None,
    }
}

fn position(symbol: &'static str, quantity: &'static str) -> PositionFields<'static> {
    PositionFields {
        symbol,
        exchange: "NSE",
        product: "MIS",
        quantity,
    }
}

/// A clean account: no positions, no margin in use, ₹1,00,000, flat P&L.
struct Account<'a> {
    calendar: Calendar,
    positions: Vec<PositionFields<'a>>,
    ltp: Option<Decimal>,
    used_margin: Decimal,
    daily_pnl: Option<Decimal>,
    daily_state: StoredState,
    net_delta: f64,
    net_vega: f64,
    at: IstDateTime,
}

impl Default for Account<'_> {
    fn default() -> Self {
        Self {
            calendar: Calendar::default(),
            positions: Vec::new(),
            ltp: Some(d("2500")),
            used_margin: Decimal::ZERO,
            daily_pnl: Some(Decimal::ZERO),
            daily_state: StoredState::Missing,
            net_delta: 0.0,
            net_vega: 0.0,
            at: open_market(),
        }
    }
}

impl Account<'_> {
    fn inputs(&self) -> OrderCheckInputs<'_> {
        OrderCheckInputs {
            selector: "upstox:A1",
            price_guard: PriceGuard::BadSide,
            ltp: self.ltp,
            positions: &self.positions,
            waiting: 0,
            used_margin: self.used_margin,
            total_balance: d("100000"),
            net_delta: self.net_delta,
            net_vega: self.net_vega,
            daily_pnl: self.daily_pnl,
            starting_capital: Some(d("100000")),
            daily_state: self.daily_state.clone(),
            daily_latch_faulted: false,
            market: MarketContext {
                calendar: &self.calendar,
                at: self.at,
                expiry_calendar: None,
                risk_increasing: true,
            },
        }
    }
}

/// The codes of the layers run, in order, `"pass"` for a pass.
fn check(account: &Account<'_>, order: &OrderFields<'_>, kill: &KillSwitch) -> Vec<String> {
    safety::check_order(&SafetyConfig::default(), kill, order, &account.inputs())
        .expect("readable order")
        .results
        .iter()
        .map(|result| {
            result.refusal.as_ref().map_or_else(
                || format!("{}:pass", result.layer.code()),
                |refusal| format!("{}:{}", result.layer.code(), refusal.code()),
            )
        })
        .collect()
}

fn first_refusal(account: &Account<'_>, order: &OrderFields<'_>) -> Option<&'static str> {
    safety::check_order(
        &SafetyConfig::default(),
        &KillSwitch::new(),
        order,
        &account.inputs(),
    )
    .expect("readable order")
    .results
    .iter()
    .find_map(|result| result.refusal.as_ref().map(safety::Refusal::code))
}

// ---------------------------------------------------------------------------
// Safety Layers: the order, and L5
// ---------------------------------------------------------------------------

#[test]
fn layers_run_l5_l4_l1_l2_l3_and_stop_at_the_first_refusal() {
    let account = Account::default();
    let layers: Vec<Layer> = safety::check_order(
        &SafetyConfig::default(),
        &KillSwitch::new(),
        &buy("10", "2500"),
        &account.inputs(),
    )
    .unwrap()
    .results
    .iter()
    .map(|result| result.layer)
    .collect();
    assert_eq!(
        layers,
        [
            Layer::KillSwitch,
            Layer::DailyPnl,
            Layer::Order,
            Layer::Position,
            Layer::Portfolio
        ]
    );

    // A refusal at L1 stops before L2 and L3.
    assert_eq!(
        check(&account, &buy("0", "2500"), &KillSwitch::new()),
        [
            "L5_KILL:pass",
            "L4_PNL:pass",
            "L1_ORDER:quantity_not_positive"
        ]
    );
}

#[test]
fn a_latched_kill_switch_refuses_every_order_first() {
    let mut kill = KillSwitch::new();
    kill.activate("operator");
    // Even a strict reduction, and even with every other layer failing.
    let account = Account {
        positions: vec![position("RELIANCE", "10")],
        daily_pnl: Some(d("-50000")),
        ..Account::default()
    };
    let mut exit = buy("10", "2500");
    exit.action = "SELL";
    assert_eq!(
        check(&account, &exit, &kill),
        ["L5_KILL:kill_switch_active"]
    );
}

// ---------------------------------------------------------------------------
// L4 daily P&L
// ---------------------------------------------------------------------------

#[test]
fn l4_pauses_at_3_percent_and_hard_stops_at_15_percent_of_the_opening_capital() {
    let mut account = Account {
        daily_pnl: Some(d("-2999.99")),
        ..Account::default()
    };
    assert_eq!(first_refusal(&account, &buy("10", "2500")), None);
    account.daily_pnl = Some(d("-3000"));
    assert_eq!(
        first_refusal(&account, &buy("10", "2500")),
        Some("daily_loss_pause")
    );
    account.daily_pnl = Some(d("-15000"));
    assert_eq!(
        first_refusal(&account, &buy("10", "2500")),
        Some("daily_loss_hard_stop")
    );
    // The thresholds do not touch the kill switch: it is only read.
    let kill = KillSwitch::new();
    check(&account, &buy("10", "2500"), &kill);
    assert!(!kill.is_active());
}

#[test]
fn l4_latches_hold_until_a_manual_reset() {
    let mut account = Account {
        daily_state: StoredState::Present(State {
            opening_risk_capital: d("100000"),
            paused: true,
            killed: false,
        }),
        ..Account::default()
    };
    // The P&L has recovered; the pause still holds.
    assert_eq!(
        first_refusal(&account, &buy("10", "2500")),
        Some("daily_loss_pause_active")
    );
    let killed = State {
        opening_risk_capital: d("100000"),
        paused: false,
        killed: true,
    };
    account.daily_state = StoredState::Present(killed.clone());
    assert_eq!(
        first_refusal(&account, &buy("10", "2500")),
        Some("daily_loss_hard_stop_active")
    );
    // A manual reset clears both latches and keeps the frozen capital.
    let reset = daily::reset("upstox:A1", Some(&killed)).unwrap();
    assert!(!reset.paused && !reset.killed);
    assert_eq!(reset.opening_risk_capital, d("100000"));
    account.daily_state = StoredState::Present(reset);
    assert_eq!(first_refusal(&account, &buy("10", "2500")), None);
}

#[test]
fn l4_refuses_when_the_days_pnl_cannot_be_read() {
    let account = Account {
        daily_pnl: None,
        ..Account::default()
    };
    assert_eq!(
        first_refusal(&account, &buy("10", "2500")),
        Some("daily_pnl_unavailable")
    );
}

#[test]
fn l4_blocks_entries_on_a_losing_day_but_never_an_exit() {
    let latched = |killed| {
        StoredState::Present(State {
            opening_risk_capital: d("100000"),
            paused: true,
            killed,
        })
    };
    for (daily_pnl, daily_state) in [
        (Some(d("-3000")), StoredState::Missing),
        (Some(d("-15000")), StoredState::Missing),
        (Some(Decimal::ZERO), latched(false)),
        (Some(Decimal::ZERO), latched(true)),
        (None, StoredState::Missing),
    ] {
        let account = Account {
            daily_pnl,
            daily_state,
            positions: vec![position("RELIANCE", "100")],
            ..Account::default()
        };
        let mut exit = buy("100", "2500");
        exit.action = "SELL";
        assert_eq!(first_refusal(&account, &exit), None, "{daily_pnl:?}");
        assert!(first_refusal(&account, &buy("10", "2500")).is_some());
        // Selling more than is held would open a short.
        exit.quantity = "101";
        assert!(first_refusal(&account, &exit).is_some());
    }
}

// ---------------------------------------------------------------------------
// L1 order validation
// ---------------------------------------------------------------------------

#[test]
fn l1_refuses_an_index_segment_and_a_closed_market() {
    let account = Account::default();
    let mut order = buy("10", "2500");
    order.exchange = "NSE_INDEX";
    assert_eq!(
        first_refusal(&account, &order),
        Some("exchange_not_tradeable")
    );

    let early = Account {
        at: IstDateTime::new(date!(2026 - 12 - 21), time!(8:00)),
        ..Account::default()
    };
    assert_eq!(
        first_refusal(&early, &buy("10", "2500")),
        Some("market_closed")
    );
}

#[test]
fn l1_exchange_quantity_caps_are_the_documented_ones() {
    let limits = SafetyConfig::default().order_limits();
    for (exchange, cap) in [
        ("NSE", 50_000),
        ("BSE", 50_000),
        ("NFO", 5_000),
        ("BFO", 5_000),
        ("CDS", 10_000),
        ("BCD", 10_000),
        ("NCDEX", 5_000),
        ("NCO", 5_000),
        ("MCX", 1_000),
    ] {
        assert_eq!(limits.qty_limit(exchange), cap, "{exchange}");
    }

    let account = Account::default();
    assert_eq!(first_refusal(&account, &buy("50000", "2500")), None);
    assert_eq!(
        first_refusal(&account, &buy("50001", "2500")),
        Some("quantity_above_limit")
    );
}

#[test]
fn l1_holds_a_second_leg_to_the_same_cap() {
    let account = Account::default();
    let mut order = buy("10", "2500");
    order.quantity1 = Some("50001");
    assert_eq!(
        first_refusal(&account, &order),
        Some("second_leg_above_limit")
    );
    order.quantity1 = Some("0");
    assert_eq!(
        first_refusal(&account, &order),
        Some("second_leg_not_positive")
    );
}

#[test]
fn l1_takes_only_day_ioc_gtc_gtd_and_eos() {
    let account = Account::default();
    for validity in ["DAY", "IOC", "GTC", "GTD", "EOS"] {
        let mut order = buy("10", "2500");
        order.validity = Some(validity);
        assert_eq!(first_refusal(&account, &order), None, "{validity}");
    }
    let mut order = buy("10", "2500");
    order.validity = Some("FOK");
    assert_eq!(first_refusal(&account, &order), Some("validity_unknown"));
}

#[test]
fn l1_guards_a_limit_only_on_the_side_that_fills_badly() {
    let account = Account::default();
    // Exactly 5 % past the last price is allowed (exact ratio).
    assert_eq!(first_refusal(&account, &buy("10", "2625")), None);
    assert_eq!(
        first_refusal(&account, &buy("10", "2625.05")),
        Some("price_outside_band")
    );
    // A buy far below the market waits; it can't fill badly.
    assert_eq!(first_refusal(&account, &buy("10", "1000")), None);
    let mut sell = buy("10", "2375");
    sell.action = "SELL";
    assert_eq!(first_refusal(&account, &sell), None);
    sell.price = "2374.95";
    assert_eq!(first_refusal(&account, &sell), Some("price_outside_band"));
    sell.price = "4000";
    assert_eq!(first_refusal(&account, &sell), None);
}

#[test]
fn l1_lets_a_cheap_contract_price_2_rupees_past_the_last_price() {
    let account = Account {
        ltp: Some(d("10")),
        ..Account::default()
    };
    assert_eq!(first_refusal(&account, &buy("10", "12")), None);
    assert_eq!(
        first_refusal(&account, &buy("10", "12.05")),
        Some("price_outside_band")
    );
}

#[test]
fn l1_measures_a_stop_from_its_trigger_and_never_holds_back_a_protective_one() {
    let mut account = Account::default();
    // A sell stop 20 % below the market, its limit just past the trigger.
    let mut stop = buy("10", "1960");
    stop.action = "SELL";
    stop.price_type = "SL";
    stop.trigger_price = Some("2000");
    assert_eq!(first_refusal(&account, &stop), None);
    // 10 % past the trigger: too far for a stop that opens a position.
    stop.price = "1800";
    assert_eq!(first_refusal(&account, &stop), Some("price_outside_band"));
    // The same stop on a long it closes needs the room to fill.
    account.positions = vec![position("RELIANCE", "10")];
    assert_eq!(first_refusal(&account, &stop), None);
}

// ---------------------------------------------------------------------------
// L2 position limits and L3 Greeks
// ---------------------------------------------------------------------------

#[test]
fn l2_allows_five_open_positions_and_a_strict_reduction_past_them() {
    let account = Account {
        positions: vec![
            position("RELIANCE", "10"),
            position("TCS", "5"),
            position("INFY", "5"),
            position("HDFCBANK", "5"),
            position("ITC", "5"),
        ],
        ..Account::default()
    };
    assert_eq!(
        first_refusal(&account, &buy("10", "2500")),
        Some("positions_at_limit")
    );
    let mut exit = buy("10", "2500");
    exit.action = "SELL";
    assert_eq!(first_refusal(&account, &exit), None);
    // Selling past the long is not a strict reduction.
    let mut flip = buy("11", "2500");
    flip.action = "SELL";
    assert_eq!(first_refusal(&account, &flip), Some("positions_at_limit"));
}

#[test]
fn l2_refuses_at_60_percent_margin_in_use() {
    let mut account = Account {
        used_margin: d("59999.99"),
        ..Account::default()
    };
    assert_eq!(first_refusal(&account, &buy("10", "2500")), None);
    account.used_margin = d("60000");
    assert_eq!(
        first_refusal(&account, &buy("10", "2500")),
        Some("margin_at_limit")
    );
}

#[test]
fn l3_holds_net_delta_within_500_and_net_vega_within_10000() {
    let mut account = Account {
        net_delta: -500.0,
        ..Account::default()
    };
    account.net_vega = 10_000.0;
    assert_eq!(first_refusal(&account, &buy("10", "2500")), None);
    account.net_delta = 500.5;
    assert_eq!(
        first_refusal(&account, &buy("10", "2500")),
        Some("net_delta_above_limit")
    );
    account.net_delta = 0.0;
    account.net_vega = -10_000.5;
    assert_eq!(
        first_refusal(&account, &buy("10", "2500")),
        Some("net_vega_above_limit")
    );
}

#[test]
fn l3_blocks_entries_past_the_greeks_limits_but_never_an_exit() {
    for (net_delta, net_vega) in [(500.5, 0.0), (0.0, -10_000.5)] {
        let account = Account {
            net_delta,
            net_vega,
            positions: vec![position("RELIANCE", "100")],
            ..Account::default()
        };
        let mut exit = buy("100", "2500");
        exit.action = "SELL";
        assert_eq!(first_refusal(&account, &exit), None);
        assert!(first_refusal(&account, &buy("10", "2500")).is_some());
        // Selling more than is held would open a short.
        exit.quantity = "101";
        assert!(first_refusal(&account, &exit).is_some());
    }
}

// ---------------------------------------------------------------------------
// Overtrading guard
// ---------------------------------------------------------------------------

fn at(seconds: i64) -> IstDateTime {
    IstDateTime::from_offset(open_market().as_offset() + time::Duration::seconds(seconds))
}

#[test]
fn overtrading_defaults_are_the_documented_ones() {
    let config = *OvertradingGuard::default().config();
    assert_eq!(config.max_consecutive_losses, 3);
    assert_eq!(config.loss_pause_seconds, 300);
    assert_eq!(config.cooldown_seconds, 60);
    assert_eq!(config.daily_trade_limit_per_symbol, 10);
    assert_eq!(config.max_hold_hours, d("6"));
}

#[test]
fn overtrading_checks_the_pause_then_the_cooldown_then_the_daily_count() {
    let mut guard = OvertradingGuard::default();
    // Ten entries a cooldown apart, then the eleventh is the daily limit.
    for n in 0..10 {
        assert_eq!(guard.admit("RELIANCE", at(n * 60)), Ok(()), "entry {n}");
    }
    assert_eq!(
        guard.admit("RELIANCE", at(600)),
        Err(OvertradingRefusal::DailyLimit { limit: 10 })
    );
    // Inside the cooldown the cooldown answers before the count.
    assert_eq!(
        guard
            .admit("RELIANCE", at(570))
            .map_err(OvertradingRefusal::code),
        Err("overtrading_cooldown")
    );
    // Three losses pause every symbol for 300 seconds, ahead of the rest.
    for _ in 0..3 {
        guard.record_trade_result(d("-1"), at(570));
    }
    assert_eq!(
        guard
            .admit("RELIANCE", at(600))
            .map_err(OvertradingRefusal::code),
        Err("overtrading_paused")
    );
    assert_eq!(
        guard
            .admit("TCS", at(869))
            .map_err(OvertradingRefusal::code),
        Err("overtrading_paused")
    );
    // A trade that does not lose ends the streak but not the pause.
    guard.record_trade_result(Decimal::ZERO, at(600));
    assert_eq!(guard.consecutive_losses(), 0);
    assert!(guard.is_paused(at(869)));
    assert_eq!(guard.admit("TCS", at(870)), Ok(()));
}

#[test]
fn overtrading_counts_again_on_each_ist_date_and_zero_is_no_limit() {
    let mut guard = OvertradingGuard::default();
    for n in 0..10 {
        guard.admit("RELIANCE", at(n * 60)).unwrap();
    }
    let tomorrow = IstDateTime::new(date!(2026 - 12 - 22), time!(10:30));
    assert_eq!(guard.admit("RELIANCE", tomorrow), Ok(()));

    let mut config = *OvertradingGuard::default().config();
    config.daily_trade_limit_per_symbol = 0;
    let mut unlimited = OvertradingGuard::new(config);
    for n in 0..50 {
        assert_eq!(unlimited.admit("RELIANCE", at(n * 60)), Ok(()), "entry {n}");
    }
}

#[test]
fn overtrading_hold_warning_never_refuses() {
    let mut guard = OvertradingGuard::default();
    let opened = at(0);
    assert!(guard.check_hold(opened, at(6 * 3600)).is_none());
    assert!(guard.check_hold(opened, at(6 * 3600 + 1)).is_some());
    assert_eq!(guard.admit("RELIANCE", at(6 * 3600 + 1)), Ok(()));
}

#[test]
fn overtrading_runs_after_the_five_layers_on_new_entries_only() {
    let config = SafetyConfig::default();
    let kill = KillSwitch::new();
    let mut account = Account::default();
    let mut guard = OvertradingGuard::default();

    // An allowed entry counts at once: the next one is in its cooldown.
    let entry = safety::check_entry(
        &config,
        &kill,
        &buy("10", "2500"),
        &account.inputs(),
        &mut guard,
    )
    .unwrap();
    assert!(entry.passed());
    let again = safety::check_entry(
        &config,
        &kill,
        &buy("10", "2500"),
        &account.inputs(),
        &mut guard,
    )
    .unwrap();
    assert!(again.layers.passed());
    assert_eq!(
        again.overtrading.map(OvertradingRefusal::code),
        Some("overtrading_cooldown")
    );

    // An order a layer refuses is not counted.
    let mut fresh = OvertradingGuard::default();
    let refused = safety::check_entry(
        &config,
        &kill,
        &buy("10", "2700"),
        &account.inputs(),
        &mut fresh,
    )
    .unwrap();
    assert!(!refused.layers.passed());
    assert_eq!(refused.overtrading, None);
    assert_eq!(fresh, OvertradingGuard::default());

    // An exit is never checked or counted, even in a pause.
    account.positions = vec![position("RELIANCE", "10")];
    let mut paused = OvertradingGuard::default();
    for _ in 0..3 {
        paused.record_trade_result(d("-1"), at(0));
    }
    let mut exit = buy("10", "2500");
    exit.action = "SELL";
    let before = paused.clone();
    let checked =
        safety::check_entry(&config, &kill, &exit, &account.inputs(), &mut paused).unwrap();
    assert!(checked.passed());
    assert_eq!(paused, before);
    // A flip through flat is an entry.
    let mut flip = buy("11", "2500");
    flip.action = "SELL";
    let checked =
        safety::check_entry(&config, &kill, &flip, &account.inputs(), &mut paused).unwrap();
    assert_eq!(
        checked.overtrading.map(OvertradingRefusal::code),
        Some("overtrading_paused")
    );
}

#[test]
fn overtrading_keeps_one_guard_per_account_selector() {
    let config = SafetyConfig::default();
    let kill = KillSwitch::new();
    let account = Account::default();
    let mut guards = OvertradingGuards::default();

    let first = safety::check_account_entry(
        &config,
        &kill,
        &buy("10", "2500"),
        &account.inputs(),
        &mut guards,
        "upstox:A1",
        flinttrade_core::orders::lots::Trader::Ai,
    )
    .unwrap();
    assert!(first.passed());
    // The same account is in its cooldown ...
    let again = safety::check_account_entry(
        &config,
        &kill,
        &buy("10", "2500"),
        &account.inputs(),
        &mut guards,
        "upstox:A1",
        flinttrade_core::orders::lots::Trader::Ai,
    )
    .unwrap();
    assert_eq!(
        again.overtrading.map(OvertradingRefusal::code),
        Some("overtrading_cooldown")
    );
    // ... another account is not.
    let other = safety::check_account_entry(
        &config,
        &kill,
        &buy("10", "2500"),
        &account.inputs(),
        &mut guards,
        "upstox:A2",
        flinttrade_core::orders::lots::Trader::Ai,
    )
    .unwrap();
    assert!(other.passed());

    // A loss streak on one account pauses that account only.
    for _ in 0..3 {
        guards.record_trade_result("upstox:A2", d("-1"), open_market());
    }
    assert!(guards.get("upstox:A2").unwrap().is_paused(open_market()));
    assert!(!guards.get("upstox:A1").unwrap().is_paused(open_market()));

    // A selector that is not one canonical account has no guard: the entry
    // is refused and nothing is sent.
    for selector in ["", "upstox", " upstox:A1", "upstox: A1", ":A1"] {
        let refused = safety::check_account_entry(
            &config,
            &kill,
            &buy("10", "2500"),
            &account.inputs(),
            &mut guards,
            selector,
            flinttrade_core::orders::lots::Trader::Ai,
        )
        .unwrap();
        assert_eq!(
            refused.overtrading.map(OvertradingRefusal::code),
            Some("overtrading_unavailable"),
            "{selector:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Overtrading in Practice
// ---------------------------------------------------------------------------

#[test]
fn practice_runs_the_same_guard_one_per_book_on_entries_only() {
    use flinttrade_core::codes::{Product, Side};
    use flinttrade_core::practice::{EntryRefusal, PlaceRequest, PracticeBook, PracticeConfig};

    let now = open_market();
    let mut book = PracticeBook::new(PracticeConfig::default()).unwrap();
    let mut other = PracticeBook::new(PracticeConfig::default()).unwrap();
    let entry = PlaceRequest::market("RELIANCE", "NSE", Side::Buy, 10, d("2500"));

    book.place_entry(&entry, now).unwrap();
    // The same book refuses the next entry in its cooldown, with the code.
    let refused = book.place_entry(&entry, now).unwrap_err();
    assert_eq!(refused.code(), "overtrading_cooldown");
    assert!(matches!(refused, EntryRefusal::Overtrading(_)));
    assert_eq!(book.orders.len(), 1, "a refused entry is not placed");
    // Another book has its own guard.
    other.place_entry(&entry, now).unwrap();

    // An exit is never checked, even in the cooldown and a pause.
    for _ in 0..3 {
        book.overtrading.record_trade_result(d("-1"), now);
    }
    let sell = PlaceRequest::market("RELIANCE", "NSE", Side::Sell, 4, d("2500"));
    assert!(book.is_exit(&sell));
    book.place_entry(&sell, now).unwrap();
    let mut ticket = PlaceRequest::market("RELIANCE", "NSE", Side::Sell, 6, d("2500"));
    ticket.exit_only = true;
    assert!(book.is_exit(&ticket));

    // An entry the book refuses stays counted: nothing is given back.
    let mut fresh = PracticeBook::new(PracticeConfig::default()).unwrap();
    let mut no_price = PlaceRequest::market("TCS", "NSE", Side::Buy, 1, Decimal::ZERO);
    no_price.product = Product::Mis;
    assert!(matches!(
        fresh.place_entry(&no_price, now),
        Err(EntryRefusal::Book(_))
    ));
    let priced = PlaceRequest::market("TCS", "NSE", Side::Buy, 1, d("3500"));
    assert_eq!(
        fresh.place_entry(&priced, now).unwrap_err().code(),
        "overtrading_cooldown"
    );
}

#[test]
fn practice_exits_are_proved_by_the_book_and_a_flip_is_an_entry() {
    use flinttrade_core::codes::{OrderType, Side};
    use flinttrade_core::practice::{PlaceRequest, PracticeBook, PracticeConfig};

    let now = open_market();
    let mut book = PracticeBook::new(PracticeConfig::default()).unwrap();
    book.place(
        &PlaceRequest::market("RELIANCE", "NSE", Side::Buy, 10, d("2500")),
        now,
    )
    .unwrap();
    // Within the position: an exit.
    let sell = |quantity| PlaceRequest::market("RELIANCE", "NSE", Side::Sell, quantity, d("2500"));
    assert!(book.is_exit(&sell(10)));
    // Past it: a flip through flat is an entry.
    assert!(!book.is_exit(&sell(11)));
    // A buy adds to the position: an entry.
    assert!(!book.is_exit(&PlaceRequest::market(
        "RELIANCE",
        "NSE",
        Side::Buy,
        1,
        d("2500")
    )));
    // Units already resting to close it are taken off first.
    let mut resting = sell(6);
    resting.order_type = OrderType::Limit;
    resting.price = d("2600");
    book.place(&resting, now).unwrap();
    assert!(book.is_exit(&sell(4)));
    assert!(!book.is_exit(&sell(5)));
    // Another contract or product is not an exit.
    assert!(!book.is_exit(&PlaceRequest::market(
        "TCS",
        "NSE",
        Side::Sell,
        1,
        d("3500")
    )));
}

#[test]
fn practice_fills_that_close_quantity_feed_the_loss_streak() {
    use flinttrade_core::codes::Side;
    use flinttrade_core::practice::{PlaceRequest, PracticeBook, PracticeConfig};

    let now = open_market();
    let mut book = PracticeBook::new(PracticeConfig::default()).unwrap();
    // Three losing round trips pause every symbol.
    for (losses, symbol) in (0..).zip(["RELIANCE", "TCS", "INFY"]) {
        book.place(
            &PlaceRequest::market(symbol, "NSE", Side::Buy, 10, d("100")),
            now,
        )
        .unwrap();
        assert_eq!(
            book.overtrading.consecutive_losses(),
            losses,
            "an opening fill feeds nothing"
        );
        book.place(
            &PlaceRequest::market(symbol, "NSE", Side::Sell, 10, d("99")),
            now,
        )
        .unwrap();
    }
    assert_eq!(book.overtrading.consecutive_losses(), 3);
    assert!(book.overtrading.is_paused(now));
    let refused = book
        .admit_entry(
            &PlaceRequest::market("SBIN", "NSE", Side::Buy, 1, d("800")),
            now,
        )
        .unwrap_err();
    assert_eq!(refused.code(), "overtrading_paused");

    // A closing fill that does not lose ends the streak (the pause runs on).
    book.place(
        &PlaceRequest::market("SBIN", "NSE", Side::Buy, 10, d("100")),
        now,
    )
    .unwrap();
    book.place(
        &PlaceRequest::market("SBIN", "NSE", Side::Sell, 5, d("100")),
        now,
    )
    .unwrap();
    assert_eq!(book.overtrading.consecutive_losses(), 0);
    assert!(book.overtrading.is_paused(now));

    // The square-off's closing fills feed it too.
    let mut marks = std::collections::BTreeMap::new();
    marks.insert("NSE:SBIN".to_owned(), d("90"));
    book.square_off_all(&marks, now).unwrap();
    assert_eq!(book.overtrading.consecutive_losses(), 1);
}

// ---------------------------------------------------------------------------
// MTM circuit breaker and the intraday block list
// ---------------------------------------------------------------------------

#[test]
fn the_mtm_breaker_latches_at_a_50000_loss_and_admits_only_emergency_writes() {
    let limit = mtm::DEFAULT_DAILY_LOSS_LIMIT;
    assert_eq!(limit, d("-50000"));
    assert!(!mtm::breached(d("-49999.99"), limit));
    assert!(mtm::breached(d("-50000"), limit));

    let mut latches = MtmLatches::new();
    latches.latch("upstox:A1", Some(date!(2026 - 12 - 21)));
    assert_eq!(
        latches
            .admit_write("upstox:A1", false)
            .map_err(|refusal| refusal.code()),
        Err("mtm_breaker_active")
    );
    assert_eq!(latches.admit_write("upstox:A1", true), Ok(()));
    assert_eq!(latches.admit_write("upstox:A2", false), Ok(()));
    // The latch holds for the trading day: a roll-over is due only at a
    // later session with nothing running.
    assert!(!latches.roll_over_due("upstox:A1", date!(2026 - 12 - 21), false));
    assert!(!latches.roll_over_due("upstox:A1", date!(2026 - 12 - 22), true));
    assert!(latches.roll_over_due("upstox:A1", date!(2026 - 12 - 22), false));
}

#[test]
fn the_intraday_block_list_is_empty_by_default_and_refuses_only_mis() {
    let empty = IntradayBlockList::new(Vec::<&str>::new());
    assert!(empty.is_empty());
    assert_eq!(empty.check("RELIANCE", "MIS"), Ok(()));

    let list = IntradayBlockList::new(["reliance"]);
    assert_eq!(
        list.check("RELIANCE", "mis")
            .map_err(|refusal| refusal.code()),
        Err("intraday_blocked")
    );
    assert_eq!(list.check("RELIANCE", "NRML"), Ok(()));
    assert_eq!(list.check("RELIANCE", "CNC"), Ok(()));
}

#[test]
fn the_kill_switch_admits_only_emergency_reductions_while_latched() {
    use flinttrade_core::safety::kill::JournalAnswer;
    let mut kill = KillSwitch::new();
    assert_eq!(kill.admit_write(false, JournalAnswer::NotBound), Ok(()));
    kill.activate("operator");
    assert_eq!(
        kill.admit_write(false, JournalAnswer::NotBound)
            .map_err(|refusal| refusal.code()),
        Err("kill_switch_active")
    );
    assert_eq!(kill.admit_write(true, JournalAnswer::NotBound), Ok(()));
    // A durable Layer 5 episode in the journal latches a cleared switch.
    let mut restored = KillSwitch::new();
    assert_eq!(
        restored
            .admit_write(false, JournalAnswer::Blocking { l5: true })
            .map_err(|refusal| refusal.code()),
        Err("kill_switch_active")
    );
    // An unreadable journal refuses an ordinary write.
    assert_eq!(
        KillSwitch::new()
            .admit_write(false, JournalAnswer::Unavailable)
            .map_err(|refusal| refusal.code()),
        Err("emergency_journal_unavailable")
    );
}

// ---------------------------------------------------------------------------
// Rate limits
// ---------------------------------------------------------------------------

#[test]
fn orders_are_capped_at_10_a_second_per_broker_per_exchange() {
    let mut rate = OrderRateLimiter::new(Vec::<(String, Option<Decimal>)>::new());
    let now = d("100");
    for n in 0..10 {
        assert_eq!(rate.admit("upstox", Some("NSE"), now), Ok(()), "write {n}");
    }
    assert_eq!(
        rate.admit("upstox", Some("NSE"), now)
            .map_err(|refusal| refusal.code()),
        Err("order_rate_exceeded")
    );
    // NFO and CDS count as NSE; BSE and MCX have their own budgets; another
    // broker has its own.
    assert!(rate.admit("upstox", Some("NFO"), now).is_err());
    assert!(rate.admit("upstox", Some("CDS"), now).is_err());
    assert_eq!(rate.admit("upstox", Some("BFO"), now), Ok(()));
    assert_eq!(rate.admit("upstox", Some("MCX"), now), Ok(()));
    assert_eq!(rate.admit("dhan", Some("NSE"), now), Ok(()));
    // A second later the budget is back.
    assert_eq!(rate.admit("upstox", Some("NSE"), d("101")), Ok(()));
}

#[test]
fn the_venues_and_the_unknown_exchange_rule() {
    assert_eq!(order_venue(Some("NFO")).as_deref(), Some("NSE"));
    assert_eq!(order_venue(Some("CDS")).as_deref(), Some("NSE"));
    assert_eq!(order_venue(Some("BFO")).as_deref(), Some("BSE"));
    assert_eq!(order_venue(Some("BCD")).as_deref(), Some("BSE"));
    assert_eq!(order_venue(Some("MCX")).as_deref(), Some("MCX"));
    assert_eq!(order_venue(None), None);

    // A write with no exchange spends from both the NSE and the BSE budget.
    let mut rate = OrderRateLimiter::new(Vec::<(String, Option<Decimal>)>::new());
    let now = d("100");
    for _ in 0..10 {
        rate.admit("upstox", None, now).unwrap();
    }
    assert!(rate.admit("upstox", Some("NSE"), now).is_err());
    assert!(rate.admit("upstox", Some("BSE"), now).is_err());
}

#[test]
fn the_order_cap_can_be_lowered_but_never_raised_or_switched_off() {
    assert_eq!(cap_order_rate(d("5")), d("5"));
    assert_eq!(cap_order_rate(d("10")), d("10"));
    assert_eq!(cap_order_rate(d("11")), d("10"));
    assert_eq!(cap_order_rate(Decimal::ZERO), d("10"));
    assert_eq!(cap_order_rate(d("-1")), d("10"));

    let mut rate = OrderRateLimiter::new([("upstox", Some(d("2")))]);
    let now = d("100");
    rate.admit("upstox", Some("NSE"), now).unwrap();
    rate.admit("upstox", Some("NSE"), now).unwrap();
    assert!(rate.admit("upstox", Some("NSE"), now).is_err());
}

// ---------------------------------------------------------------------------
// Practice square-off
// ---------------------------------------------------------------------------

#[test]
fn practice_squares_off_only_open_mis_positions_once_their_time_has_come() {
    use flinttrade_core::codes::{Product, Side};
    use flinttrade_core::practice::{PlaceRequest, PracticeBook, PracticeConfig};

    let config = PracticeConfig::default();
    let mut book = PracticeBook::new(config.clone()).unwrap();
    let morning = open_market();
    book.place(
        &PlaceRequest::market("RELIANCE", "NSE", Side::Buy, 10, d("2500")),
        morning,
    )
    .unwrap();
    let mut carried = PlaceRequest::market("TCS", "NSE", Side::Buy, 5, d("3500"));
    carried.product = Product::Nrml;
    book.place(&carried, morning).unwrap();

    assert!(book.intraday_due(morning).is_empty());
    let due = book.intraday_due(IstDateTime::new(date!(2026 - 12 - 21), config.square_off));
    let symbols: Vec<&str> = due.iter().map(|p| p.symbol.as_str()).collect();
    assert_eq!(symbols, ["RELIANCE"]);
    // MCX keeps its own, later time.
    assert!(config.mcx_square_off > config.square_off);
    assert!(!config.square_off_due(
        "MCX",
        IstDateTime::new(date!(2026 - 12 - 21), config.square_off)
    ));
}

#[test]
fn practice_square_off_needs_a_tick_no_older_than_120_seconds() {
    use flinttrade_core::codes::{OrderType, Product, Side};
    use flinttrade_core::practice::{
        PlaceRequest, PracticeBook, PracticeConfig, PracticeStatus, SQUARE_OFF_MARK_MAX_AGE_SECONDS,
    };
    use std::collections::BTreeMap;

    assert_eq!(SQUARE_OFF_MARK_MAX_AGE_SECONDS, 120);
    let config = PracticeConfig::default();
    let mut book = PracticeBook::new(config.clone()).unwrap();
    let morning = open_market();
    for symbol in ["RELIANCE", "TCS", "INFY"] {
        book.place(
            &PlaceRequest::market(symbol, "NSE", Side::Buy, 10, d("100")),
            morning,
        )
        .unwrap();
    }
    let mut carried = PlaceRequest::market("SBIN", "NSE", Side::Buy, 5, d("800"));
    carried.product = Product::Nrml;
    book.place(&carried, morning).unwrap();
    let mut resting = PlaceRequest::market("RELIANCE", "NSE", Side::Buy, 1, d("90"));
    resting.order_type = OrderType::Limit;
    let resting_id = book.place(&resting, morning).unwrap().order_id;

    let due = IstDateTime::new(date!(2026 - 12 - 21), config.square_off);
    let ago =
        |seconds: i64| IstDateTime::from_offset(due.as_offset() - time::Duration::seconds(seconds));
    let mut marks = BTreeMap::new();
    // Fresh at exactly 120 seconds.
    marks.insert("NSE:RELIANCE".to_owned(), (d("101"), ago(120)));
    // Stale at 121 seconds.
    marks.insert("NSE:TCS".to_owned(), (d("101"), ago(121)));
    // INFY has no tick at all; SBIN is NRML and never touched.
    marks.insert("NSE:SBIN".to_owned(), (d("801"), ago(1)));

    // Before the time, nothing happens.
    let early = book.square_off_intraday(&marks, |_, _| Some(true), morning);
    assert!(early.closed.is_empty() && early.needs_price.is_empty());

    let first = book.square_off_intraday(&marks, |_, _| Some(true), due);
    assert_eq!(first.closed.len(), 1, "the fresh position closes");
    assert_eq!(first.needs_price, ["NSE:INFY", "NSE:TCS"]);
    assert_eq!(first.cancelled, [resting_id]);
    let net = |book: &PracticeBook, symbol: &str, product| {
        book.position(symbol, "NSE", product).unwrap().net_qty
    };
    assert_eq!(net(&book, "RELIANCE", Product::Mis), 0);
    assert_eq!(
        net(&book, "TCS", Product::Mis),
        10,
        "a stale tick leaves it open"
    );
    assert_eq!(net(&book, "INFY", Product::Mis), 10);
    assert_eq!(net(&book, "SBIN", Product::Nrml), 5);
    assert_eq!(
        book.order(resting_id).unwrap().status,
        PracticeStatus::Cancelled
    );

    // A tick from the future is not fresh either.
    marks.insert(
        "NSE:TCS".to_owned(),
        (
            d("101"),
            IstDateTime::from_offset(due.as_offset() + time::Duration::seconds(5)),
        ),
    );
    let ahead = book.square_off_intraday(&marks, |_, _| Some(true), due);
    assert!(ahead.closed.is_empty());

    // The next check tries again and closes what now has a fresh tick.
    marks.insert("NSE:TCS".to_owned(), (d("101"), due));
    let second = book.square_off_intraday(&marks, |_, _| Some(true), due);
    assert_eq!(second.closed.len(), 1);
    assert_eq!(second.needs_price, ["NSE:INFY"]);
    assert_eq!(net(&book, "TCS", Product::Mis), 0);

    // An exchange that is not trading today, or whose calendar cannot be
    // read, is skipped and nothing closes.
    marks.insert("NSE:INFY".to_owned(), (d("101"), due));
    for answer in [Some(false), None] {
        let skipped = book.square_off_intraday(&marks, |_, _| answer, due);
        assert_eq!(skipped.skipped, ["NSE"]);
        assert!(skipped.closed.is_empty());
    }
    assert_eq!(net(&book, "INFY", Product::Mis), 10);
}
