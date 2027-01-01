//! The live prices without a network: quotes in the engine's common price
//! model, a fake engine side and a fake clock for the thread, and one run
//! of the real engine reads against a fake engine on 127.0.0.1 that
//! streams the recorded `price_stream.sse`. Nothing here reaches beyond
//! this computer.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{Detail, InstrumentId};
use flinttrade_view::engine::{
    FeedState, FeedStatus, ListedDay, MarketState, PriceEvent, PriceInstruments, PriceQuote,
    PriceShare, PriceShares, StopReason, VaultAccounts,
};
use flinttrade_view::model::Feed as FeedWord;
use time::{Date, Month, Time};

use super::book::{
    IdBook, Shown,
    testing::{answer_for, crude_answer, engine_answer, later_answer},
};
use super::prices::{CLOSE_GRACE, LivePrices, PriceRefusal, STALE_AFTER, feed_word};
use super::source::{
    ACCOUNTS_STEP, Account, Accounts, CLOSED_AGAIN, CLOSED_STEP, Control, Ended, EngineFailure,
    EngineSide, Event, Incoming, Pilot, PriceStream, REFUSED_RETRY, STEADY, Stage, Wake,
    closed_wait, next_backoff, reopen_at, run, together,
};
use super::{PRICE_BROKERS, pick_account};
use crate::instrument::Instrument;
use crate::share::Share;
use crate::underlying::{Strike, Underlying};

/// A commodity's options are read against the future they turn into, not
/// against its nearest.
#[test]
fn a_commoditys_options_follow_the_future_they_turn_into() {
    let crude = Underlying::new("CRUDEOIL").expect("crude oil");
    let mut live = LivePrices::default();
    live.set_book(IdBook::from_engine(&crude_answer()));
    let near = "MCX:70";
    live.apply(
        &quote(near, "5900", at(10, 0, 0), "5850", true),
        at(10, 0, 0),
    );
    let last = |live: &LivePrices| live.options_follow(crude).map(|q| q.last);
    assert_eq!(last(&live), Some(d("5900")));
    live.apply(
        &quote("MCX:71", "6010", at(10, 0, 0), "5990", true),
        at(10, 0, 0),
    );
    assert_eq!(last(&live), Some(d("6010")));
    let future = live.live_quote(Instrument::future(crude)).map(|q| q.last);
    assert_eq!(future, Some(d("5900")));
}

/// NSE's close is not MCX's: a feed that carries a commodity goes on into
/// the night.
#[test]
fn the_evening_is_open_while_a_commodity_is_followed() {
    let word = |answer: &PriceInstruments, now| {
        let mut live = LivePrices::default();
        live.set_book(IdBook::from_engine(answer));
        live.set_stage(Stage::Streaming);
        let id = answer.future.instrument.as_str();
        live.apply(&quote(id, "5900", now, "5850", true), now);
        live.feed_word(now, false)
    };
    assert_eq!(word(&crude_answer(), at(20, 0, 0)), FeedWord::Live);
    assert_eq!(word(&engine_answer(), at(20, 0, 0)), FeedWord::Closed);
    // Sunday night is shut for both.
    assert_eq!(word(&crude_answer(), on(13, 20, 0, 0)), FeedWord::Closed);
}

/// The currency market closes at 17:00, after the shares and before MCX.
#[test]
fn a_followed_currency_is_open_until_five() {
    let mut dollar = crude_answer();
    dollar.underlying = "USDINR".into();
    let mut live = LivePrices::default();
    live.set_book(IdBook::from_engine(&dollar));
    live.set_stage(Stage::Streaming);
    let id = dollar.future.instrument.as_str();
    for (hour, word) in [(16, FeedWord::Live), (18, FeedWord::Closed)] {
        let now = at(hour, 0, 0);
        live.apply(&quote(id, "93.8625", now, "93.8575", true), now);
        assert_eq!(live.feed_word(now, false), word, "{hour}");
    }
}

const INDEX: &str = "NSE_INDEX:Nifty 50";
const FUTURE: &str = "NFO:49229";
const CALL_26000: &str = "NFO:50112";
const PUT_25950: &str = "NFO:50111";

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

/// Monday 14 December 2026 at `h:m:s` IST.
fn at(h: u8, m: u8, s: u8) -> IstDateTime {
    on(14, h, m, s)
}

fn on(day: u8, h: u8, m: u8, s: u8) -> IstDateTime {
    IstDateTime::new(
        Date::from_calendar_date(2026, Month::December, day).expect("day"),
        Time::from_hms(h, m, s).expect("time"),
    )
}

/// A quote as the engine streams it at `detail` `last`.
fn quote(id: &str, last: &str, traded: IstDateTime, prev: &str, snapshot: bool) -> PriceQuote {
    PriceQuote {
        instrument: id.to_owned(),
        detail: Some("last".to_owned()),
        snapshot,
        last_price: Some(d(last)),
        last_quantity: Some(75),
        last_traded_at: Some(traded),
        previous_close: Some(d(prev)),
        volume: None,
        open_interest: None,
        greeks: None,
        depth: Vec::new(),
    }
}

fn live() -> LivePrices {
    let mut live = LivePrices::default();
    live.set_book(IdBook::from_engine(&engine_answer()));
    live
}

fn snapshot(live: &mut LivePrices) {
    for q in [
        quote(INDEX, "26010.40", at(9, 59, 59), "25901.15", true),
        quote(FUTURE, "26102.35", at(9, 59, 58), "25990.00", true),
        quote(CALL_26000, "181.10", at(9, 59, 57), "166.05", true),
        // An instrument the desk did not ask for is ignored.
        quote("NFO:1", "1.00", at(9, 59, 57), "1.00", true),
        // So is one that does not read as an id.
        quote("not an id", "1.00", at(9, 59, 57), "1.00", true),
    ] {
        live.apply(&q, at(10, 0, 0));
    }
}

#[test]
fn a_snapshot_gives_exact_prices_and_previous_closes() {
    let mut live = live();
    assert!(!live.has_prices());
    snapshot(&mut live);
    assert!(live.has_prices());
    let future = live.live_quote(Instrument::NIFTY_FUT).expect("future");
    assert_eq!(future.last, d("26102.35"));
    assert_eq!(future.prev_close, Some(d("25990")));
    let call = live.quote(Instrument::nifty_call(26_000)).expect("call");
    assert_eq!(call.last, d("181.10"));
    assert_eq!(call.change(), Some(d("15.05")));
    assert_eq!(call.change_pct(), Some(d("9.06")));
    assert_eq!(
        live.spot(Underlying::NIFTY).expect("index").last,
        d("26010.40")
    );
    // No price yet for a strike nobody sent, and none for a test stock.
    assert_eq!(live.quote(Instrument::nifty_put(25_950)), None);
    assert_eq!(live.quote(Instrument::test_share(0)), None);
    // At the money: the listed strike nearest the future.
    assert_eq!(
        live.atm_strike(Underlying::NIFTY),
        Some(Strike::rupees(26_000))
    );
    // A snapshot only sets where the volume starts: no candle yet.
    let series = live.series(Instrument::NIFTY_FUT).expect("series");
    assert!(series.candles.is_empty());
    assert!((series.last - 26_102.35).abs() < 1e-9);
}

#[test]
fn a_quote_without_a_price_keeps_the_last_one() {
    let mut live = live();
    snapshot(&mut live);
    let mut quiet = quote(FUTURE, "0", at(10, 0, 1), "25990.00", false);
    quiet.last_price = None;
    quiet.previous_close = None;
    live.apply(&quiet, at(10, 0, 1));
    let future = live.live_quote(Instrument::NIFTY_FUT).expect("future");
    assert_eq!(future.last, d("26102.35"));
    assert_eq!(future.prev_close, Some(d("25990")));
}

#[test]
fn an_order_uses_only_a_fresh_streamed_price() {
    let mut live = live();
    snapshot(&mut live);
    let call = Instrument::nifty_call(26_000);
    // Not streaming yet: no price for an order, even with one on screen.
    assert_eq!(
        live.order_price(Instrument::NIFTY_FUT, at(10, 0, 1)),
        Err(PriceRefusal::NoPrice)
    );
    live.set_stage(Stage::Streaming);
    assert_eq!(
        live.order_price(Instrument::NIFTY_FUT, at(10, 0, 1)),
        Ok(d("26102.35"))
    );
    assert_eq!(live.order_price(call, at(10, 0, 30)), Ok(d("181.10")));
    // Thirty seconds is the most; a price from the desk's future is stale.
    assert_eq!(
        live.order_price(call, at(10, 0, 31)),
        Err(PriceRefusal::Stale)
    );
    assert_eq!(
        live.order_price(call, at(9, 59, 59)),
        Err(PriceRefusal::Stale)
    );
    // A quote without a price does not make an old price new.
    let mut quiet = quote(CALL_26000, "0", at(10, 0, 40), "166.05", false);
    quiet.last_price = None;
    live.apply(&quiet, at(10, 0, 40));
    assert_eq!(
        live.order_price(call, at(10, 0, 40)),
        Err(PriceRefusal::Stale)
    );
    // Listed but never priced, not listed, a test stock, no book.
    assert_eq!(
        live.order_price(Instrument::nifty_put(25_950), at(10, 0, 1)),
        Err(PriceRefusal::NoPrice)
    );
    assert_eq!(
        live.order_price(Instrument::nifty_call(30_000), at(10, 0, 1)),
        Err(PriceRefusal::NoContract)
    );
    assert_eq!(
        live.order_price(Instrument::test_share(0), at(10, 0, 1)),
        Err(PriceRefusal::NoContract)
    );
    assert_eq!(
        LivePrices::default().order_price(Instrument::NIFTY_FUT, at(10, 0, 1)),
        Err(PriceRefusal::NoContract)
    );
    // The feed stopping takes the price away at once.
    live.set_ended();
    assert_eq!(
        live.order_price(Instrument::NIFTY_FUT, at(10, 0, 1)),
        Err(PriceRefusal::NoPrice)
    );
}

#[test]
fn live_quotes_build_one_minute_candles_for_the_chart() {
    let mut live = live();
    let mut tick = |price: &str, when: IstDateTime| {
        live.apply(&quote(FUTURE, price, when, "25990.00", false), when);
    };
    tick("26100.05", at(10, 0, 5));
    tick("26110.00", at(10, 0, 30));
    tick("26095.50", at(10, 0, 59));
    tick("26101.00", at(10, 1, 2));
    let series = live.series(Instrument::NIFTY_FUT).expect("series");
    // The closed minute and the one being built.
    assert_eq!(series.candles.len(), 2);
    let first = series.candles[0];
    assert_eq!(first.time, at(10, 0, 0));
    assert!((first.open - 26_100.05).abs() < 1e-9);
    assert!((first.high - 26_110.0).abs() < 1e-9);
    assert!((first.low - 26_095.5).abs() < 1e-9);
    assert!((first.close - 26_095.5).abs() < 1e-9);
    assert_eq!(series.candles[1].time, at(10, 1, 0));
    assert_eq!(series.bar_seconds, 60);
    // The building minute closes on the clock as well.
    live.close_through(at(10, 2, 0));
    assert_eq!(
        live.series(Instrument::NIFTY_FUT)
            .expect("series")
            .candles
            .len(),
        2
    );
    // Prices before the open make no candle.
    let mut early = self::live();
    early.apply(
        &quote(FUTURE, "26000.00", at(9, 0, 0), "25990.00", false),
        at(9, 0, 0),
    );
    assert!(
        early
            .series(Instrument::NIFTY_FUT)
            .expect("series")
            .candles
            .is_empty()
    );
    assert_eq!(
        early.live_quote(Instrument::NIFTY_FUT).map(|q| q.last),
        Some(d("26000"))
    );
}

#[test]
fn another_instruments_quote_never_closes_this_ones_minute() {
    let mut live = live();
    live.apply(
        &quote(FUTURE, "26100.05", at(10, 0, 30), "25990.00", false),
        at(10, 0, 30),
    );
    // The call's next minute begins first...
    live.apply(
        &quote(CALL_26000, "181.10", at(10, 1, 0), "166.05", false),
        at(10, 1, 0),
    );
    // ...then the future's last trade of 10:00 arrives.
    live.apply(
        &quote(FUTURE, "26111.00", at(10, 0, 59), "25990.00", false),
        at(10, 1, 1),
    );
    live.apply(
        &quote(FUTURE, "26105.00", at(10, 1, 5), "25990.00", false),
        at(10, 1, 5),
    );
    let series = live.series(Instrument::NIFTY_FUT).expect("series");
    let times: Vec<IstDateTime> = series.candles.iter().map(|c| c.time).collect();
    assert_eq!(times, [at(10, 0, 0), at(10, 1, 0)], "one candle a minute");
    assert!((series.candles[0].close - 26_111.0).abs() < 1e-9);
    assert!((series.candles[0].high - 26_111.0).abs() < 1e-9);
}

#[test]
fn the_clock_closes_a_quiet_minute_after_a_grace_and_a_later_trade_joins_it() {
    let mut live = live();
    let tick = |live: &mut LivePrices, price: &str, traded: IstDateTime, arrived: IstDateTime| {
        live.apply(&quote(FUTURE, price, traded, "25990.00", false), arrived);
    };
    tick(&mut live, "26100.00", at(10, 0, 30), at(10, 0, 30));
    // Just past the minute: still open for a trade on its way.
    assert!(CLOSE_GRACE >= Duration::from_secs(2));
    live.close_through(at(10, 1, 1));
    tick(&mut live, "26120.00", at(10, 0, 59), at(10, 1, 1));
    // Well past it: closed. A trade of it that is later still joins it.
    live.close_through(at(10, 1, 30));
    tick(&mut live, "26090.00", at(10, 0, 58), at(10, 1, 31));
    let drawn = live.series(Instrument::NIFTY_FUT).expect("series");
    assert_eq!(drawn.candles.len(), 1);
    assert!((drawn.candles[0].high - 26_120.0).abs() < 1e-9);
    assert!((drawn.candles[0].low - 26_090.0).abs() < 1e-9);
    live.close_through(at(10, 2, 0));
    tick(&mut live, "26101.00", at(10, 2, 3), at(10, 2, 3));
    let drawn = live.series(Instrument::NIFTY_FUT).expect("series");
    let times: Vec<IstDateTime> = drawn.candles.iter().map(|c| c.time).collect();
    assert_eq!(times, [at(10, 0, 0), at(10, 2, 0)]);
    assert!((drawn.candles[0].low - 26_090.0).abs() < 1e-9);
    assert!((drawn.candles[0].open - 26_100.0).abs() < 1e-9);
}

#[test]
fn a_late_trade_from_earlier_in_the_minute_leaves_the_latest_trades_close() {
    let mut live = live();
    let tick = |live: &mut LivePrices, price: &str, traded: IstDateTime, arrived: IstDateTime| {
        live.apply(&quote(FUTURE, price, traded, "25990.00", false), arrived);
    };
    tick(&mut live, "26100.00", at(10, 0, 30), at(10, 0, 30));
    tick(&mut live, "26120.00", at(10, 0, 59), at(10, 0, 59));
    live.close_through(at(10, 1, 30));
    // A trade of 10:00:58 arrives after the clock closed the minute.
    tick(&mut live, "26090.00", at(10, 0, 58), at(10, 1, 31));
    let close = |live: &LivePrices| {
        let drawn = live.series(Instrument::NIFTY_FUT).expect("series");
        assert_eq!(drawn.candles.len(), 1);
        (drawn.candles[0].close, drawn.candles[0].low)
    };
    // Drawn joined while its late part is being built...
    let (last, low) = close(&live);
    assert!((last - 26_120.0).abs() < 1e-9, "close {last}");
    assert!((low - 26_090.0).abs() < 1e-9);
    // ...and once that part closes too.
    live.close_through(at(10, 2, 0));
    let (last, low) = close(&live);
    assert!((last - 26_120.0).abs() < 1e-9, "close {last}");
    assert!((low - 26_090.0).abs() < 1e-9);
    // A late trade at the latest trade's time or after does close it.
    tick(&mut live, "26115.00", at(10, 0, 59), at(10, 2, 1));
    live.close_through(at(10, 3, 0));
    let (last, _) = close(&live);
    assert!((last - 26_115.0).abs() < 1e-9, "close {last}");
    // The building minute's own close and open follow trade time too.
    tick(&mut live, "26130.00", at(10, 3, 40), at(10, 3, 40));
    tick(&mut live, "26125.00", at(10, 3, 20), at(10, 3, 41));
    let drawn = live.series(Instrument::NIFTY_FUT).expect("series");
    let building = drawn.candles.last().expect("building");
    assert_eq!(building.time, at(10, 3, 0));
    assert!((building.close - 26_130.0).abs() < 1e-9);
    assert!((building.open - 26_125.0).abs() < 1e-9);
}

#[test]
fn a_late_trade_from_before_the_first_one_opens_the_minute() {
    let mut live = live();
    let tick = |live: &mut LivePrices, price: &str, traded: IstDateTime, arrived: IstDateTime| {
        live.apply(&quote(FUTURE, price, traded, "25990.00", false), arrived);
    };
    tick(&mut live, "26100.00", at(10, 0, 30), at(10, 0, 30));
    tick(&mut live, "26120.00", at(10, 0, 59), at(10, 0, 59));
    live.close_through(at(10, 1, 30));
    tick(&mut live, "26080.00", at(10, 0, 10), at(10, 1, 31));
    let open = |live: &LivePrices| {
        let drawn = live.series(Instrument::NIFTY_FUT).expect("series");
        assert_eq!(drawn.candles.len(), 1);
        (drawn.candles[0].open, drawn.candles[0].close)
    };
    let (first, last) = open(&live);
    assert!((first - 26_080.0).abs() < 1e-9, "open {first}");
    assert!((last - 26_120.0).abs() < 1e-9, "close {last}");
    live.close_through(at(10, 2, 0));
    let (first, last) = open(&live);
    assert!((first - 26_080.0).abs() < 1e-9, "open {first}");
    assert!((last - 26_120.0).abs() < 1e-9, "close {last}");
}

#[test]
fn a_rolled_future_or_expiry_drops_the_old_contracts_prices() {
    let mut live = live();
    snapshot(&mut live);
    for (price, minute) in [("26100.05", 1), ("26110.00", 2)] {
        live.apply(
            &quote(FUTURE, price, at(10, minute, 0), "25990.00", false),
            at(10, minute, 0),
        );
    }
    assert!(live.series(Instrument::NIFTY_FUT).is_some());
    // The next book: a new future, and the 26,000 call of a new expiry.
    let mut next = engine_answer();
    next.future.instrument = "NFO:60001".to_owned();
    for contract in &mut next.options.contracts {
        if contract.instrument == CALL_26000 {
            contract.instrument = "NFO:60002".to_owned();
        }
    }
    live.set_book(IdBook::from_engine(&next));
    assert_eq!(live.live_quote(Instrument::NIFTY_FUT), None);
    assert!(live.series(Instrument::NIFTY_FUT).is_none());
    assert_eq!(live.quote(Instrument::nifty_call(26_000)), None);
    // The index is the same contract: kept.
    assert_eq!(
        live.spot(Underlying::NIFTY).expect("index").last,
        d("26010.40")
    );
    // The new future's own quotes come in under the desk's future.
    live.apply(
        &quote("NFO:60001", "26300.00", at(10, 3, 0), "26200.00", false),
        at(10, 3, 0),
    );
    let series = live.series(Instrument::NIFTY_FUT).expect("series");
    assert_eq!(series.candles.len(), 1);
    assert_eq!(series.first_index, 0);
    assert!((series.last - 26_300.0).abs() < 1e-9);
}

#[test]
fn niftys_money_is_its_nearest_listed_strike_and_half_way_goes_up() {
    for (future, strike) in [
        ("26025.00", 26_000),
        ("25975.00", 26_000),
        ("25974.99", 25_950),
        ("26900.00", 26_000),
    ] {
        let mut live = live();
        live.apply(
            &quote(FUTURE, future, at(10, 0, 0), "25990.00", true),
            at(10, 0, 0),
        );
        assert_eq!(
            live.atm_strike(Underlying::NIFTY),
            Some(Strike::rupees(strike)),
            "{future}"
        );
    }
}

#[test]
fn another_underlyings_money_is_its_nearest_listed_strike() {
    let share = Underlying::new("ITC").expect("share");
    for (future, strike) in [("263.70", "262.50"), ("263.75", "265"), ("400.00", "265")] {
        let mut live = LivePrices::default();
        live.set_book(IdBook::from_engine(&answer_for(
            "ITC",
            "NSE:INE154A01025",
            70_000,
            &["262.5", "265"],
            1_600,
        )));
        live.apply(
            &quote("NFO:70000", future, at(10, 0, 0), "260.00", true),
            at(10, 0, 0),
        );
        let money = live.atm_strike(share).expect("a strike");
        assert_eq!(money.label(), strike, "{future}");
        // NIFTY has no price here, so no money strike.
        assert_eq!(live.atm_strike(Underlying::NIFTY), None);
    }
}

#[test]
fn a_new_days_book_drops_options_it_no_longer_lists() {
    let mut live = live();
    live.apply(
        &quote(FUTURE, "26102.35", at(9, 59, 58), "25990.00", true),
        at(10, 0, 0),
    );
    live.apply(
        &quote(PUT_25950, "40.00", at(9, 59, 57), "41.00", true),
        at(10, 0, 0),
    );
    let mut next = engine_answer();
    next.options.contracts.retain(|c| c.strike != "25950");
    live.set_book(IdBook::from_engine(&next));
    assert!(live.quote(Instrument::NIFTY_FUT).is_some());
    assert_eq!(live.quote(Instrument::nifty_put(25_950)), None);
}

#[test]
fn the_brokers_word_that_nfo_closed_shows_the_last_prices() {
    let mut live = live();
    snapshot(&mut live);
    live.set_stage(Stage::Streaming);
    assert_eq!(live.feed_word(at(10, 0, 5), true), FeedWord::Live);
    for (exchange, phase, word) in [
        ("NSE", "closed", FeedWord::Live),
        ("NFO", "closed", FeedWord::Closed),
        ("NFO", "open", FeedWord::Live),
        ("NFO", "closing_end", FeedWord::Closed),
    ] {
        live.set_market(&MarketState {
            exchange: exchange.to_owned(),
            phase: phase.to_owned(),
        });
        assert_eq!(
            live.feed_word(at(10, 0, 5), true),
            word,
            "{exchange} {phase}"
        );
    }
}

#[test]
fn the_top_bar_says_live_stale_last_or_none() {
    let now = at(10, 0, 0);
    let recent = Some(at(9, 59, 50));
    let old = Some(at(9, 58, 0));
    assert_eq!(
        feed_word(None, None, false, now, true),
        FeedWord::NotConnected
    );
    assert_eq!(
        feed_word(Some(Stage::Streaming), recent, true, now, true),
        FeedWord::Live
    );
    assert_eq!(
        feed_word(Some(Stage::Streaming), old, true, now, true),
        FeedWord::Stale
    );
    assert!(STALE_AFTER < Duration::from_secs(120));
    assert_eq!(
        feed_word(Some(Stage::Retrying), recent, true, now, true),
        FeedWord::Stale
    );
    assert_eq!(
        feed_word(Some(Stage::Connecting), None, false, now, true),
        FeedWord::NotConnected
    );
    // After the close the last prices stay, never read as stale.
    assert_eq!(
        feed_word(Some(Stage::Closed), old, true, at(16, 0, 0), false),
        FeedWord::Closed
    );
    assert_eq!(
        feed_word(Some(Stage::Streaming), old, true, at(16, 0, 0), false),
        FeedWord::Closed
    );
    // Stopped for a sign-in with prices kept: stale in the session.
    assert_eq!(feed_word(None, old, true, now, true), FeedWord::Stale);
    assert_eq!(
        feed_word(Some(Stage::OtherBrokerOnly), None, false, now, true),
        FeedWord::NotConnected
    );
}

fn accounts(json: serde_json::Value) -> VaultAccounts {
    serde_json::from_value(json).expect("accounts")
}

#[test]
fn the_primary_account_with_a_session_is_read() {
    let now = at(10, 0, 0);
    let later = now.unix_millis() / 1000 + 3_600;
    let earlier = now.unix_millis() / 1000 - 60;
    let read = pick_account(
        &accounts(serde_json::json!({"accounts": [
            {"adapter_id": "deltaexchange", "account_id": "D1", "has_session": true},
            {"adapter_id": "zerodha", "account_id": "Z1", "has_session": true},
            {"adapter_id": "upstox", "account_id": "U1", "has_session": true, "expires_at": later},
            {"adapter_id": "upstox", "account_id": "U2", "has_session": true, "is_primary": true,
             "expires_at": later},
        ]})),
        now,
    );
    assert_eq!(
        read,
        Accounts::Ready(Account {
            adapter: "upstox".to_owned(),
            account: "U2".to_owned(),
            session: Some(later.to_string()),
        })
    );
    // Signed out, past its end, or waiting for a fresh sign-in.
    for upstox in [
        serde_json::json!({"adapter_id": "upstox", "account_id": "U1", "has_session": false}),
        serde_json::json!({"adapter_id": "upstox", "account_id": "U1", "has_session": true,
                           "expires_at": earlier}),
        serde_json::json!({"adapter_id": "upstox", "account_id": "U1", "has_session": true,
                           "needs_relogin": true}),
    ] {
        assert_eq!(
            pick_account(&accounts(serde_json::json!({"accounts": [upstox]})), now),
            Accounts::SignedOut
        );
    }
    assert_eq!(
        pick_account(
            &accounts(serde_json::json!({"accounts": [
                {"adapter_id": "deltaexchange", "account_id": "D1", "has_session": true}
            ]})),
            now
        ),
        Accounts::OtherBrokerOnly
    );
    assert_eq!(
        pick_account(&accounts(serde_json::json!({"accounts": []})), now),
        Accounts::NoBroker
    );
}

#[test]
fn prices_come_from_whichever_broker_is_signed_in() {
    let picked = |all: serde_json::Value| {
        let read = accounts(serde_json::json!({ "accounts": all }));
        match pick_account(&read, at(10, 0, 0)) {
            Accounts::Ready(account) => account.adapter,
            other => panic!("an account, not {other:?}"),
        }
    };
    let row = |adapter: &str, session: bool, primary: bool| {
        serde_json::json!({"adapter_id": adapter, "account_id": "1", "has_session": session,
                           "is_primary": primary})
    };
    for adapter in PRICE_BROKERS {
        assert_eq!(
            picked(serde_json::json!([row(adapter, true, false)])),
            adapter
        );
    }
    // The user's own first account, before the others.
    let both = serde_json::json!([row("upstox", true, false), row("tradesmart", true, true)]);
    assert_eq!(picked(both), "tradesmart");
    // One that is signed out stops nothing while another is signed in.
    let one = serde_json::json!([row("upstox", false, true), row("zerodha", true, false)]);
    assert_eq!(picked(one), "zerodha");
}

#[test]
fn backoff_doubles_to_a_minute_and_closed_waits_reach_the_open() {
    let mut wait = None;
    let mut seen = Vec::new();
    for _ in 0..8 {
        let next = next_backoff(wait);
        seen.push(next.as_secs());
        wait = Some(next);
    }
    assert_eq!(seen, [1, 2, 4, 8, 16, 32, 60, 60]);
    // Ten minutes before the open: wait ten minutes.
    assert_eq!(
        closed_wait(at(9, 5, 0), at(9, 15, 0)),
        Duration::from_secs(10 * 60)
    );
    // Saturday night to Monday: at most half an hour at a time.
    assert_eq!(closed_wait(on(19, 22, 0, 0), on(21, 9, 15, 0)), CLOSED_STEP);
    // Past it already: a second.
    assert_eq!(
        closed_wait(at(9, 16, 0), at(9, 15, 0)),
        Duration::from_secs(1)
    );
    // The engine's next open, or a minute when it gave none or a past one.
    assert_eq!(reopen_at(at(16, 0, 0), Some(at(9, 15, 0))), at(16, 1, 0));
    assert_eq!(reopen_at(at(16, 0, 0), None), at(16, 1, 0));
    assert_eq!(
        reopen_at(at(16, 0, 0), Some(on(15, 9, 15, 0))),
        on(15, 9, 15, 0)
    );
    assert_eq!(CLOSED_AGAIN, Duration::from_secs(60));
}

// The thread, with fakes.

#[derive(Default)]
struct Calls {
    accounts: usize,
    instruments: usize,
    /// Each read of shares, by what it asked for.
    shares: Vec<Vec<String>>,
    /// How many reads of shares fail before one is answered.
    shares_fail: usize,
    /// Each read of contracts besides NIFTY's, by what it asked for.
    chains: Vec<String>,
    /// How many of those fail before one is answered.
    chains_fail: usize,
    /// Whether NIFTY's answer lists a later option expiry.
    lists_later: bool,
    /// The later expiries asked for.
    later: Vec<time::Date>,
    /// Each stream opened, by its ids.
    opened: Vec<Vec<String>>,
    /// Each stream opened, by its ids and their detail.
    detailed: Vec<Vec<(String, Detail)>>,
    /// Streams dropped (closed).
    closed: usize,
}

type Shared = Arc<Mutex<Calls>>;

type Script = Result<Vec<Incoming>, EngineFailure>;

struct FakeEngine {
    calls: Shared,
    accounts: VecDeque<Result<Accounts, EngineFailure>>,
    streams: VecDeque<Script>,
}

fn upstox(session: &str) -> Accounts {
    Accounts::Ready(Account {
        adapter: "upstox".to_owned(),
        account: "U1".to_owned(),
        session: Some(session.to_owned()),
    })
}

struct FakeStream {
    calls: Shared,
    incoming: VecDeque<Incoming>,
}

impl PriceStream for FakeStream {
    fn next(&mut self, _: Duration) -> Incoming {
        self.incoming.pop_front().unwrap_or(Incoming::Quiet)
    }
}

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.calls.lock().expect("calls").closed += 1;
    }
}

impl EngineSide for FakeEngine {
    type Stream = FakeStream;

    fn accounts(&mut self) -> Result<Accounts, EngineFailure> {
        self.calls.lock().expect("calls").accounts += 1;
        // The last answer repeats.
        if self.accounts.len() > 1 {
            self.accounts.pop_front().expect("answer")
        } else {
            self.accounts.front().cloned().expect("answer")
        }
    }

    fn instruments(
        &mut self,
        _: &Account,
        underlying: Underlying,
        expiry: Option<time::Date>,
    ) -> Result<PriceInstruments, EngineFailure> {
        let mut calls = self.calls.lock().expect("calls");
        if let Some(day) = expiry {
            calls.later.push(day);
            return Ok(later_answer());
        }
        if underlying == Underlying::NIFTY {
            calls.instruments += 1;
            if calls.lists_later {
                let near = engine_answer().options.expiry;
                let days = [near, later_answer().options.expiry].map(ListedDay);
                let mut answer = engine_answer();
                answer.options.expiries = days.to_vec();
                return Ok(answer);
            }
            return Ok(engine_answer());
        }
        calls.chains.push(underlying.as_str().to_owned());
        if calls.chains_fail > 0 {
            calls.chains_fail -= 1;
            return Err(EngineFailure::Failed);
        }
        Ok(answer_for(
            underlying.as_str(),
            "NSE_INDEX:Nifty Bank",
            60_000,
            &["55900", "56000"],
            30,
        ))
    }

    fn shares(&mut self, shares: &[Share]) -> Result<PriceShares, EngineFailure> {
        let mut calls = self.calls.lock().expect("calls");
        calls.shares.push(shares.iter().map(Share::key).collect());
        if calls.shares_fail > 0 {
            calls.shares_fail -= 1;
            return Err(EngineFailure::Failed);
        }
        Ok(PriceShares {
            shares: shares.iter().filter_map(listed_share).collect(),
        })
    }

    fn open(
        &mut self,
        _: &Account,
        instruments: &BTreeMap<InstrumentId, Detail>,
    ) -> Result<FakeStream, EngineFailure> {
        let mut calls = self.calls.lock().expect("calls");
        calls
            .opened
            .push(instruments.keys().map(ToString::to_string).collect());
        calls.detailed.push(
            instruments
                .iter()
                .map(|(id, detail)| (id.to_string(), *detail))
                .collect(),
        );
        drop(calls);
        let incoming = self
            .streams
            .pop_front()
            .unwrap_or(Err(EngineFailure::Failed))?;
        Ok(FakeStream {
            calls: self.calls.clone(),
            incoming: incoming.into(),
        })
    }
}

/// The clock moves a second each time the thread looks for orders, and by
/// the wait itself each time it waits. Orders arrive at given looks.
struct FakePilot {
    now: IstDateTime,
    looks: usize,
    orders: VecDeque<(usize, Control)>,
    waits: Vec<Duration>,
    max_waits: usize,
    events: Vec<Event>,
}

impl FakePilot {
    fn new(now: IstDateTime) -> Self {
        Self {
            now,
            looks: 0,
            orders: VecDeque::new(),
            waits: Vec::new(),
            max_waits: 6,
            events: Vec::new(),
        }
    }

    fn stop_at(mut self, look: usize) -> Self {
        self.orders.push_back((look, Control::Stop));
        self
    }

    fn advance(&mut self, by: Duration) {
        self.now = IstDateTime::from_offset(
            self.now.as_offset() + time::Duration::seconds(by.as_secs().cast_signed()),
        );
    }

    fn stages(&self) -> Vec<Stage> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Stage(stage) => Some(*stage),
                _ => None,
            })
            .collect()
    }

    fn quotes(&self) -> usize {
        self.events
            .iter()
            .filter(|e| matches!(e, Event::Quote(..)))
            .count()
    }

    fn ended(&self) -> Vec<Ended> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Ended(why) => Some(*why),
                _ => None,
            })
            .collect()
    }
}

impl Pilot for FakePilot {
    fn now(&self) -> IstDateTime {
        self.now
    }

    fn wait(&mut self, wait: Duration) -> Wake {
        self.waits.push(wait);
        self.advance(wait);
        if self.waits.len() > self.max_waits {
            return Wake::Gone;
        }
        Wake::Timeout
    }

    fn poll(&mut self) -> Option<Control> {
        self.looks += 1;
        self.advance(Duration::from_secs(1));
        match self.orders.front() {
            Some((look, _)) if *look <= self.looks => self.orders.pop_front().map(|(_, c)| c),
            _ => None,
        }
    }

    fn emit(&mut self, event: Event) {
        self.events.push(event);
    }
}

fn status(state: FeedState, reason: Option<StopReason>) -> Incoming {
    Incoming::event(PriceEvent::Status(FeedStatus {
        state,
        reason,
        attempt: None,
        next_open: None,
    }))
}

fn connected() -> Incoming {
    status(FeedState::Connected, None)
}

fn stopped(reason: StopReason) -> Incoming {
    status(FeedState::Stopped, Some(reason))
}

#[test]
fn a_burst_goes_together_but_no_price_is_skipped() {
    let priced = |id: &str, last: &str| {
        let traded = at(10, 0, 0);
        Event::Quote(quote(id, last, traded, "100", false), traded)
    };
    let mut waiting = VecDeque::from([
        priced(CALL_26000, "2"),
        priced(FUTURE, "3"),
        Event::Stage(Stage::Streaming),
        priced(FUTURE, "4"),
    ]);
    let mut sizes = Vec::new();
    let mut held = Some(priced(FUTURE, "1"));
    while let Some(first) = held.take().or_else(|| waiting.pop_front()) {
        let (batch, rest) = together(first, || waiting.pop_front());
        sizes.push(batch.len());
        held = rest;
    }
    // The future's second price, the stage and its third each start anew.
    assert_eq!(sizes, [2, 1, 1, 1]);
}

fn priced() -> Incoming {
    Incoming::event(PriceEvent::Quote(quote(
        FUTURE,
        "26102.35",
        at(9, 59, 58),
        "25990.00",
        true,
    )))
}

fn feed(
    accounts: Vec<Result<Accounts, EngineFailure>>,
    streams: Vec<Script>,
) -> (Shared, FakeEngine) {
    let calls: Shared = Arc::default();
    let engine = FakeEngine {
        calls: calls.clone(),
        accounts: accounts.into(),
        streams: streams.into(),
    };
    (calls, engine)
}

/// The share as the engine names it. DUNE is not listed.
fn listed_share(share: &Share) -> Option<PriceShare> {
    let symbol = share.symbol.as_str();
    (symbol != "DUNE").then(|| PriceShare {
        exchange: share.exchange.code().to_owned(),
        symbol: symbol.to_owned(),
        company: format!("{symbol} Limited"),
        instrument: format!("{}:{symbol}-ID", share.exchange.code()),
        price_step: None,
        band: None,
        surveillance: None,
    })
}

/// The last book the thread told the desk.
fn last_book(pilot: &FakePilot) -> &IdBook {
    pilot
        .events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Book(book) => Some(book),
            _ => None,
        })
        .expect("a book")
}

#[test]
fn shares_are_named_before_the_stream_opens_and_each_is_asked_for_once() {
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![connected()]), Ok(vec![connected()])],
    );
    let (amber, dune) = (Instrument::test_share(0), Instrument::test_share(3));
    let more: Shown = [
        Instrument::NIFTY_FUT,
        amber,
        dune,
        Instrument::test_share(4),
    ]
    .into_iter()
    .collect();
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(9);
    pilot.orders.push_front((4, Control::Watch(more)));
    let first: Shown = [Instrument::NIFTY_FUT, amber, dune].into_iter().collect();
    run(engine, first, &mut pilot);
    let calls = calls.lock().expect("calls");
    // DUNE is not listed: it is not asked for again, and has no price.
    assert_eq!(
        calls.shares,
        [vec!["NSE:AMBER", "NSE:DUNE"], vec!["NSE:EGRET"]]
    );
    assert_eq!(calls.opened.len(), 2);
    assert!(calls.opened[0].contains(&"NSE:AMBER-ID".to_owned()));
    assert!(calls.opened[1].contains(&"NSE:EGRET-ID".to_owned()));
    let book = last_book(&pilot);
    assert_eq!(
        book.company(amber.as_share().expect("share")),
        Some("AMBER Limited")
    );
    assert_eq!(book.id(dune), None);
    assert_eq!(calls.instruments, 1);
}

fn bank_future() -> Instrument {
    Instrument::future(Underlying::new("BANKNIFTY").expect("index"))
}

#[test]
fn another_underlyings_contracts_are_read_once_before_the_stream_opens() {
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![connected(), priced()])],
    );
    let shown: Shown = [Instrument::NIFTY_FUT, bank_future()].into_iter().collect();
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(20);
    run(engine, shown, &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!((calls.instruments, calls.chains.len()), (1, 1));
    for id in ["NFO:60000", "NSE_INDEX:Nifty Bank", FUTURE] {
        assert!(calls.opened[0].contains(&id.to_owned()), "{id}");
    }
    let underlying = bank_future().written_on().expect("future");
    assert!(last_book(&pilot).chain(underlying).is_some());
}

#[test]
fn a_later_expirys_options_are_read_once_when_shown_and_listed() {
    let later = later_answer().options.expiry;
    let option = |day| {
        let strike = Strike::rupees(26_000);
        Instrument::option_on(Underlying::NIFTY, OptionKind::Call, strike, day)
    };
    let unlisted = later.next_day();
    for (lists, asked) in [(true, vec![later]), (false, Vec::new())] {
        let (calls, engine) = feed(
            vec![Ok(upstox("s1"))],
            vec![Ok(vec![connected(), priced()])],
        );
        calls.lock().expect("calls").lists_later = lists;
        let shown: Shown = [option(Some(later)), option(unlisted)]
            .into_iter()
            .collect();
        let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(20);
        run(engine, shown, &mut pilot);
        let calls = calls.lock().expect("calls");
        assert_eq!(calls.later, asked);
        assert_eq!(calls.opened[0].contains(&"NFO:49230".to_owned()), lists);
        assert_eq!(last_book(&pilot).id(option(Some(later))).is_some(), lists);
    }
}

#[test]
fn contracts_the_engine_cannot_read_leave_the_other_prices_running() {
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![connected(), priced()]), Ok(vec![connected()])],
    );
    calls.lock().expect("calls").chains_fail = 1;
    let shown: Shown = [Instrument::NIFTY_FUT, bank_future()].into_iter().collect();
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(70);
    run(engine, shown, &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(pilot.quotes(), 1);
    // Asked again a minute later, then the stream opens with them.
    assert_eq!(calls.chains, ["BANKNIFTY"; 2]);
    assert!(!calls.opened[0].contains(&"NFO:60000".to_owned()));
    assert!(calls.opened[1].contains(&"NFO:60000".to_owned()));
    assert!(pilot.ended().is_empty());
}

#[test]
fn shares_the_engine_cannot_name_leave_the_other_prices_running() {
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![connected(), priced()]), Ok(vec![connected()])],
    );
    calls.lock().expect("calls").shares_fail = 1;
    let shown: Shown = [Instrument::NIFTY_FUT, Instrument::test_share(0)]
        .into_iter()
        .collect();
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(70);
    run(engine, shown, &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(pilot.quotes(), 1);
    // Asked again a minute later, then the stream opens with the share.
    assert_eq!(calls.shares.len(), 2);
    assert_eq!(calls.opened.len(), 2);
    assert!(!calls.opened[0].contains(&"NSE:AMBER-ID".to_owned()));
    assert!(calls.opened[1].contains(&"NSE:AMBER-ID".to_owned()));
    assert!(pilot.ended().is_empty());
}

#[test]
fn a_share_keeps_its_price_when_another_is_named() {
    let mut live = live();
    let (amber, egret) = (Instrument::test_share(0), Instrument::test_share(4));
    let mut book = live.book().expect("a book").clone();
    let named = |instrument: Instrument| PriceShares {
        shares: vec![listed_share(&instrument.as_share().expect("share")).expect("listed")],
    };
    book.take_shares(&named(amber));
    live.set_book(book.clone());
    live.apply(
        &quote("NSE:AMBER-ID", "1240.55", at(10, 0, 0), "1230.00", true),
        at(10, 0, 0),
    );
    book.take_shares(&named(egret));
    live.set_book(book);
    let price = live.quote(amber).expect("a price");
    assert_eq!(price.last_text(), "1,240.55");
    assert_eq!(price.change_text(), "+10.55");
    assert_eq!(live.quote(egret), None);
}

fn watching() -> Shown {
    [Instrument::NIFTY_FUT, Instrument::nifty_call(26_000)]
        .into_iter()
        .collect()
}

#[test]
fn it_opens_the_stream_reads_quotes_and_closes_when_practice_ends() {
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![
            status(FeedState::Connecting, None),
            connected(),
            priced(),
            Incoming::event(PriceEvent::Market(MarketState {
                exchange: "NFO".to_owned(),
                phase: "open".to_owned(),
            })),
            Incoming::event(PriceEvent::Unknown),
        ])],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(7);
    run(engine, watching(), &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(calls.instruments, 1);
    // One stream for the index, the future and the call, by FlintTrade's
    // ids.
    assert_eq!(calls.opened.len(), 1);
    let mut opened = calls.opened[0].clone();
    opened.sort();
    assert_eq!(opened, [FUTURE, CALL_26000, INDEX]);
    assert_eq!(calls.closed, 1);
    assert!(matches!(pilot.events[0], Event::Book(_)));
    assert_eq!(
        pilot.stages(),
        [Stage::Connecting, Stage::Connecting, Stage::Streaming]
    );
    assert_eq!(pilot.quotes(), 1);
    assert!(
        pilot
            .events
            .iter()
            .any(|e| matches!(e, Event::Market(m) if m.phase == "open"))
    );
    assert!(pilot.ended().is_empty());
    assert!(pilot.waits.is_empty());
}

#[test]
fn a_dropped_stream_is_opened_again_after_a_backoff() {
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![
            Ok(vec![connected(), priced(), Incoming::Closed]),
            Ok(vec![Incoming::Failed]),
            Err(EngineFailure::Failed),
            Ok(vec![connected()]),
        ],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(12);
    run(engine, watching(), &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(calls.opened.len(), 4);
    // The instruments are read once for the day, not per stream.
    assert_eq!(calls.instruments, 1);
    // One second, then two, then four.
    assert_eq!(
        pilot.waits,
        [
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(4)
        ]
    );
    assert_eq!(pilot.stages().last(), Some(&Stage::Streaming));
    assert!(pilot.ended().is_empty());
}

#[test]
fn a_stream_that_drops_soon_after_connecting_keeps_doubling_the_backoff() {
    let brief = || Ok(vec![connected(), priced(), Incoming::Closed]);
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![brief(), brief(), brief(), brief()],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0));
    pilot.max_waits = 4;
    run(engine, watching(), &mut pilot);
    assert!(calls.lock().expect("calls").opened.len() >= 4);
    assert_eq!(
        pilot.waits[..4],
        [1, 2, 4, 8].map(Duration::from_secs),
        "connected and a quote are not enough to start again from a second"
    );

    // A stream that stayed up starts the backoff again from one second.
    let mut steady = vec![connected()];
    steady.extend((0..STEADY.as_secs() + 5).map(|_| Incoming::Quiet));
    steady.push(Incoming::Closed);
    let (_, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![
            Ok(vec![Incoming::Closed]),
            Ok(vec![Incoming::Failed]),
            Ok(steady),
        ],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0));
    pilot.max_waits = 3;
    run(engine, watching(), &mut pilot);
    assert_eq!(pilot.waits[..3], [1, 2, 1].map(Duration::from_secs));
}

#[test]
fn the_engine_reconnecting_to_the_broker_reads_as_retrying_without_a_new_stream() {
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![
            connected(),
            status(FeedState::Reconnecting, None),
            connected(),
        ])],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(6);
    run(engine, watching(), &mut pilot);
    assert_eq!(calls.lock().expect("calls").opened.len(), 1);
    assert_eq!(
        pilot.stages(),
        [
            Stage::Connecting,
            Stage::Streaming,
            Stage::Retrying,
            Stage::Streaming
        ]
    );
}

#[test]
fn sign_in_needed_stops_until_the_account_has_a_new_session() {
    // The engine says Upstox refused the sign-in: no second stream while
    // the account's session is the same.
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![connected(), stopped(StopReason::SignInNeeded)])],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0));
    run(engine, watching(), &mut pilot);
    {
        let calls = calls.lock().expect("calls");
        assert_eq!(calls.opened.len(), 1);
        assert_eq!(calls.closed, 1);
        assert!(calls.accounts > 2, "it keeps looking at the accounts");
    }
    assert_eq!(pilot.ended(), [Ended::SignInAgain]);
    assert!(pilot.waits.iter().all(|w| *w == ACCOUNTS_STEP));

    // After a new sign-in the account's session changes and it opens again.
    let (calls, engine) = feed(
        vec![Ok(upstox("s1")), Ok(upstox("s1")), Ok(upstox("s2"))],
        vec![
            Ok(vec![stopped(StopReason::SignInNeeded)]),
            Ok(vec![connected()]),
        ],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(8);
    run(engine, watching(), &mut pilot);
    assert_eq!(calls.lock().expect("calls").opened.len(), 2);
    assert_eq!(pilot.ended(), [Ended::SignInAgain]);
    assert_eq!(pilot.stages().last(), Some(&Stage::Streaming));
}

#[test]
fn a_refused_session_is_looked_at_again_quietly_when_its_details_stay_the_same() {
    // A new sign-in that left the account's details as they were: the
    // stream is opened again every so often, and the desk is told to sign
    // in again only once.
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![
            Ok(vec![connected(), stopped(StopReason::SignInNeeded)]),
            Ok(vec![stopped(StopReason::SignInNeeded)]),
            Ok(vec![
                status(FeedState::Connecting, None),
                connected(),
                priced(),
            ]),
        ],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0));
    let steps = usize::try_from(REFUSED_RETRY.as_secs() / ACCOUNTS_STEP.as_secs()).expect("steps");
    pilot.max_waits = 3 * steps;
    pilot.orders.push_back((2 * steps + 60, Control::Stop));
    run(engine, watching(), &mut pilot);
    assert_eq!(calls.lock().expect("calls").opened.len(), 3);
    assert_eq!(pilot.ended(), [Ended::SignInAgain]);
    assert_eq!(pilot.quotes(), 1);
    // No word of connecting from the desk's own looks: only the engine's.
    assert_eq!(
        pilot.stages(),
        [
            Stage::Connecting,
            Stage::Streaming,
            Stage::Connecting,
            Stage::Streaming
        ]
    );
    assert!(pilot.waits.iter().all(|w| *w == ACCOUNTS_STEP));
    assert!(pilot.waits.len() >= 2 * steps - 2, "{}", pilot.waits.len());
}

#[test]
fn an_account_whose_session_ended_by_the_clock_reads_signed_out() {
    // The engine writes the end with a fraction of a second.
    let now = at(10, 0, 0);
    let unix = now.unix_millis() / 1000;
    let ended =
        serde_json::Number::from_f64(f64::from(u32::try_from(unix - 60).expect("secs")) + 0.25)
            .expect("number");
    let later =
        serde_json::Number::from_f64(f64::from(u32::try_from(unix + 3_600).expect("secs")) + 0.25)
            .expect("number");
    let read = |at: serde_json::Number| {
        pick_account(
            &accounts(serde_json::json!({"accounts": [
                {"adapter_id": "upstox", "account_id": "U1", "has_session": true, "expires_at": at}
            ]})),
            now,
        )
    };
    assert_eq!(read(ended), Accounts::SignedOut);
    assert!(matches!(read(later), Accounts::Ready(_)));
}

#[test]
fn a_signed_out_account_says_so_once_and_opens_nothing() {
    let (calls, engine) = feed(vec![Ok(Accounts::SignedOut)], vec![]);
    let mut pilot = FakePilot::new(at(10, 0, 0));
    run(engine, watching(), &mut pilot);
    assert_eq!(pilot.ended(), [Ended::SignInAgain]);
    let calls = calls.lock().expect("calls");
    assert!(calls.opened.is_empty() && calls.instruments == 0);
}

#[test]
fn market_closed_keeps_the_prices_and_waits_for_the_next_open() {
    // Monday at four: the engine says closed until Tuesday's open.
    let tuesday_open = on(15, 9, 15, 0);
    let closed = Incoming::event(PriceEvent::Status(FeedStatus {
        state: FeedState::Stopped,
        reason: Some(StopReason::MarketClosed),
        attempt: None,
        next_open: Some(tuesday_open),
    }));
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![priced(), closed]), Ok(vec![connected()])],
    );
    let mut pilot = FakePilot::new(at(16, 0, 0)).stop_at(60);
    pilot.max_waits = 40;
    run(engine, watching(), &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(calls.opened.len(), 2, "one stream, then one at the open");
    assert_eq!(calls.accounts, 2);
    // No stream between the close and the open; every wait at most half
    // an hour; the second stream opens at the open, not before.
    assert!(pilot.waits.iter().all(|w| *w <= CLOSED_STEP));
    let waited: u64 = pilot.waits.iter().map(Duration::as_secs).sum();
    assert!(waited >= 17 * 3600, "{waited}");
    assert!(pilot.now >= tuesday_open);
    assert!(pilot.stages().contains(&Stage::Closed));
    assert_eq!(pilot.quotes(), 1);
    assert!(pilot.ended().is_empty());
}

#[test]
fn session_ended_ends_the_thread_and_unavailable_backs_off() {
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![
            Ok(vec![stopped(StopReason::Unavailable)]),
            Ok(vec![stopped(StopReason::Unknown)]),
            Ok(vec![connected(), stopped(StopReason::SessionEnded)]),
        ],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0));
    run(engine, watching(), &mut pilot);
    assert_eq!(calls.lock().expect("calls").opened.len(), 3);
    assert_eq!(
        pilot.waits,
        [Duration::from_secs(1), Duration::from_secs(2)]
    );
    assert_eq!(pilot.ended(), [Ended::EngineGone]);
}

#[test]
fn an_engine_that_refuses_or_goes_away_ends_the_thread() {
    let (calls, engine) = feed(vec![Err(EngineFailure::Gone)], vec![]);
    let mut pilot = FakePilot::new(at(10, 0, 0));
    run(engine, watching(), &mut pilot);
    assert_eq!(pilot.ended(), [Ended::EngineGone]);
    assert_eq!(calls.lock().expect("calls").accounts, 1);

    let (_, engine) = feed(vec![Ok(upstox("s1"))], vec![Err(EngineFailure::NotAllowed)]);
    let mut pilot = FakePilot::new(at(10, 0, 0));
    run(engine, watching(), &mut pilot);
    assert_eq!(pilot.ended(), [Ended::NotAllowed]);
}

#[test]
fn another_broker_only_says_prices_come_from_upstox() {
    let (calls, engine) = feed(vec![Ok(Accounts::OtherBrokerOnly)], vec![]);
    let mut pilot = FakePilot::new(at(10, 0, 0));
    run(engine, watching(), &mut pilot);
    assert!(pilot.stages().iter().all(|s| *s == Stage::OtherBrokerOnly));
    assert!(pilot.waits.iter().all(|w| *w == ACCOUNTS_STEP));
    assert!(calls.lock().expect("calls").opened.is_empty());
}

#[test]
fn a_stop_while_waiting_ends_at_once() {
    let (_calls, engine) = feed(vec![Ok(upstox("s1"))], vec![]);
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(1);
    run(engine, watching(), &mut pilot);
    assert!(pilot.events.is_empty());
}

#[test]
fn showing_other_instruments_opens_the_stream_again_for_them() {
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![connected()]), Ok(vec![connected()])],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(8);
    // A test stock has no id: nothing to open again for.
    let stock: Shown = watching()
        .all
        .into_iter()
        .chain([Instrument::test_share(1)])
        .collect();
    let more: Shown = watching()
        .all
        .into_iter()
        .chain([Instrument::nifty_put(25_950)])
        .collect();
    pilot.orders.push_front((5, Control::Watch(more)));
    pilot.orders.push_front((3, Control::Watch(stock)));
    run(engine, watching(), &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(calls.opened.len(), 2);
    assert!(calls.opened[1].contains(&PUT_25950.to_owned()));
    assert!(!calls.opened[0].contains(&PUT_25950.to_owned()));
    // At once, with no backoff.
    assert!(pilot.waits.is_empty());
    assert_eq!(calls.closed, 2);
}

#[test]
fn a_chain_opening_on_shown_strikes_asks_for_their_greeks() {
    let (calls, engine) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![connected()]), Ok(vec![connected()])],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(6);
    // The same instruments, the call now on a chain: the stream is opened
    // again for its Greeks.
    let mut chained = watching();
    chained.greeks.insert(Instrument::nifty_call(26_000));
    pilot.orders.push_front((3, Control::Watch(chained)));
    run(engine, watching(), &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(calls.opened.len(), 2);
    assert_eq!(calls.opened[0], calls.opened[1]);
    let call_at = |n: usize| {
        calls.detailed[n]
            .iter()
            .find(|(id, _)| id == CALL_26000)
            .map(|(_, d)| *d)
    };
    assert_eq!(call_at(0), Some(Detail::Last));
    assert_eq!(call_at(1), Some(Detail::Greeks));
    // Nothing else is raised.
    assert_eq!(
        calls.detailed[1]
            .iter()
            .filter(|(_, d)| *d != Detail::Last)
            .count(),
        1
    );
    assert!(pilot.waits.is_empty());
}

// The real engine reads against a fake engine on 127.0.0.1.

mod over_loopback {
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use super::{FakePilot, Stage, at, watching};
    use crate::engine::Reader;
    use crate::engine::client::{Client, Session};
    use crate::engine::http::{Address, Limits};
    use crate::instrument::Instrument;
    use crate::live::EngineReads;
    use crate::live::source::{Ended, Event, run};

    fn vectors() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../crates/view/tests/vectors/engine")
    }

    /// The fake engine: answers the accounts, the instruments and the
    /// stream by path, as many times as asked, until finished.
    struct FakeEngine {
        address: Address,
        seen: Arc<Mutex<Vec<String>>>,
        done: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    fn read_head(stream: &mut TcpStream) -> String {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let mut raw = Vec::new();
        let mut chunk = [0_u8; 1024];
        while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => raw.extend_from_slice(&chunk[..n]),
            }
        }
        String::from_utf8_lossy(&raw).into_owned()
    }

    fn sized(stream: &mut TcpStream, body: &str) {
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
    }

    /// The recorded stream, chunked in pieces that split events and lines,
    /// with the keep-alive comment between events, then ended.
    fn streamed(stream: &mut TcpStream) {
        let sse = std::fs::read_to_string(vectors().join("price_stream.sse")).expect("sse");
        let mut body = String::from(": keep-alive\n\n");
        body.push_str(&sse.replace("\n\n", "\n\n: keep-alive\n\n"));
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nTransfer-Encoding: chunked\r\n\r\n",
        );
        for piece in body.as_bytes().chunks(29) {
            let _ = stream.write_all(format!("{:x}\r\n", piece.len()).as_bytes());
            let _ = stream.write_all(piece);
            let _ = stream.write_all(b"\r\n");
            let _ = stream.flush();
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = stream.write_all(b"0\r\n\r\n");
    }

    impl FakeEngine {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            listener.set_nonblocking(true).expect("nonblocking");
            let address =
                Address::from_socket(listener.local_addr().expect("addr")).expect("loopback");
            let seen = Arc::new(Mutex::new(Vec::new()));
            let done = Arc::new(AtomicBool::new(false));
            let thread = {
                let seen = Arc::clone(&seen);
                let done = Arc::clone(&done);
                std::thread::spawn(move || {
                    let instruments: serde_json::Value = serde_json::from_str(
                        &std::fs::read_to_string(vectors().join("price_instruments.json"))
                            .expect("vector"),
                    )
                    .expect("json");
                    let instruments = instruments["body"].to_string();
                    let later = at(10, 0, 0).unix_millis() / 1000 + 86_400 * 365 * 10;
                    let accounts = serde_json::json!({"status": "ok", "data": {"accounts": [
                        {"adapter_id": "upstox", "account_id": "U1", "has_session": true,
                         "expires_at": later}
                    ]}})
                    .to_string();
                    while !done.load(Ordering::SeqCst) {
                        let Ok((mut stream, _)) = listener.accept() else {
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        };
                        stream.set_nonblocking(false).expect("blocking");
                        let head = read_head(&mut stream);
                        seen.lock().expect("seen").push(head.clone());
                        let path = head.split(' ').nth(1).unwrap_or_default();
                        if path.starts_with("/api/v1/prices/stream?") {
                            streamed(&mut stream);
                        } else if path.starts_with("/api/v1/prices/instruments?") {
                            sized(&mut stream, &instruments);
                        } else if path == "/api/v1/native/accounts" {
                            sized(&mut stream, &accounts);
                        } else {
                            let _ = stream
                                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                        }
                    }
                })
            };
            Self {
                address,
                seen,
                done,
                thread: Some(thread),
            }
        }

        fn finish(mut self) -> Vec<String> {
            self.done.store(true, Ordering::SeqCst);
            if let Some(thread) = self.thread.take() {
                thread.join().expect("fake engine");
            }
            self.seen.lock().expect("seen").clone()
        }
    }

    #[test]
    fn the_recorded_stream_reaches_the_desk_and_its_sign_in_stop_is_honoured() {
        let fake = FakeEngine::start();
        let reader = Reader {
            client: Client::with_limits(
                fake.address,
                Limits {
                    connect: Duration::from_millis(500),
                    total: Duration::from_secs(5),
                    body: 64 * 1024,
                },
            ),
            session: Arc::new(Session::for_tests("recorded-session")),
            generation: 1,
        };
        let mut pilot = FakePilot::new(at(10, 0, 0));
        // The fake clock only says which day it is; the stream is real.
        pilot.max_waits = 1;
        // The call is on a chain: it is asked for with its Greeks.
        let mut shown = watching();
        shown.greeks.insert(Instrument::nifty_call(26_000));
        run(EngineReads { reader }, shown, &mut pilot);
        let seen = fake.finish();

        // The events, in order, as the recorded stream sent them.
        assert!(matches!(pilot.events[0], Event::Book(_)));
        assert_eq!(
            pilot.stages(),
            [
                Stage::Connecting,
                Stage::Connecting,
                Stage::Streaming,
                Stage::Retrying
            ]
        );
        let quotes: Vec<(String, bool, Option<String>)> = pilot
            .events
            .iter()
            .filter_map(|e| match e {
                Event::Quote(q, _) => Some((
                    q.instrument.clone(),
                    q.snapshot,
                    q.last_price.map(|p| p.to_string()),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            quotes,
            [
                ("NFO:35000".to_owned(), true, Some("245.35".to_owned())),
                ("NFO:35000".to_owned(), false, Some("246.00".to_owned())),
            ]
        );
        assert!(
            pilot
                .events
                .iter()
                .any(|e| matches!(e, Event::Market(m) if m.exchange == "NFO" && m.phase == "open"))
        );
        // The stream ended with sign_in_needed: said once, and nothing more
        // opened for the same session.
        assert_eq!(pilot.ended(), [Ended::SignInAgain]);

        // What the desk asked: the accounts, the instruments, the stream,
        // and the accounts again after the wait. Every request carries the
        // desk's session as the engine link does; the stream asks for
        // server-sent events.
        let paths: Vec<&str> = seen
            .iter()
            .map(|head| head.split(' ').nth(1).unwrap_or_default())
            .collect();
        assert_eq!(paths[0], "/api/v1/native/accounts");
        assert_eq!(
            paths[1],
            "/api/v1/prices/instruments?account=upstox%2FU1&underlying=NIFTY"
        );
        assert!(
            paths[2].starts_with("/api/v1/prices/stream?account=upstox%2FU1&instruments="),
            "{}",
            paths[2]
        );
        assert!(
            paths[2].ends_with("&detail=last&greeks=NFO%3A50112"),
            "{}",
            paths[2]
        );
        for id in ["NFO%3A49229", "NFO%3A50112", "NSE_INDEX%3ANifty%2050"] {
            assert!(paths[2].contains(id), "{id} in {}", paths[2]);
        }
        assert!(seen[2].contains("\r\nAccept: text/event-stream\r\n"));
        assert!(
            seen.iter()
                .all(|head| head.contains("\r\nAuthorization: Bearer recorded-session\r\n"))
        );
        assert_eq!(
            paths
                .iter()
                .filter(|p| p.starts_with("/api/v1/prices/stream"))
                .count(),
            1
        );
    }
}

#[test]
fn a_chart_carries_on_from_the_past_candles_the_engine_kept() {
    use super::history::Length;
    use crate::candles::{Candle, DAY_SECONDS};

    let candle = |time, close: f64| Candle {
        time,
        open: 100.0,
        high: close + 1.0,
        low: 99.0,
        close,
        volume: 10,
    };
    let day = |day| {
        let date = at(10, 0, 0).date().replace_day(day).expect("day");
        IstDateTime::new(date, time::Time::MIDNIGHT)
    };
    let mut live = live();
    let id: InstrumentId = FUTURE.parse().expect("id");
    for (minute, price) in [(1, "26000"), (2, "26010"), (4, "26020")] {
        live.apply(
            &quote(FUTURE, price, at(10, minute, 30), "25990.00", false),
            at(10, minute, 30),
        );
    }
    let today = at(10, 0, 0).date().day();
    let closes = |live: &LivePrices| {
        let series = live.series(Instrument::NIFTY_FUT).expect("series");
        let of = |c: &Candle| (c.time.time().minute(), c.close as i64);
        series.candles.iter().map(of).collect::<Vec<_>>()
    };
    // The engine's minutes fill the ones missed and win where both have one.
    live.take_past(
        &id,
        Length::Minute,
        vec![
            candle(at(10, 0, 0), 25_980.0),
            candle(at(10, 1, 0), 26_005.0),
        ],
    );
    let joined = [(0, 25_980), (1, 26_005), (2, 26_010), (4, 26_020)];
    assert_eq!(closes(&live), joined);
    // Read again: the later answer takes the place of the same times.
    live.take_past(
        &id,
        Length::Minute,
        vec![
            candle(at(10, 1, 0), 26_006.0),
            candle(at(10, 2, 0), 26_011.0),
            candle(at(10, 3, 0), 26_015.0),
        ],
    );
    let whole = [
        (0, 25_980),
        (1, 26_006),
        (2, 26_011),
        (3, 26_015),
        (4, 26_020),
    ];
    assert_eq!(closes(&live), whole);
    // An empty answer, or one for an instrument no longer named, does
    // nothing.
    live.take_past(&id, Length::Minute, Vec::new());
    let other: InstrumentId = "NFO:1".parse().expect("id");
    live.take_past(&other, Length::Minute, vec![candle(at(9, 30, 0), 1.0)]);
    assert_eq!(closes(&live), whole);
    // Today's daily candle is made from its minutes.
    live.take_past(
        &id,
        Length::Day,
        vec![
            candle(day(today - 2), 25_800.0),
            candle(day(today - 1), 25_900.0),
        ],
    );
    let days = live.day_series(Instrument::NIFTY_FUT).expect("days");
    assert_eq!((days.candles.len(), days.bar_seconds), (3, DAY_SECONDS));
    let now = days.candles[2];
    assert_eq!((now.time, now.close as i64), (day(today), 26_020));
    assert!((now.low - 99.0).abs() < 1e-9 && now.high > 26_019.0);
}
