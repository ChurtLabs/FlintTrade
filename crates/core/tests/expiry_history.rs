//! Past expiry days and settlement methods, checked against dates the
//! exchanges and brokers published.

use flinttrade_core::Decimal;
use flinttrade_core::orders::expiry_history::{
    Cycle, MinuteCandle, Settlement, expiry_weekday, final_settlement, index_settles_at_its_close,
    monthly_expiry, next_weekly_expiry, settlement_estimate,
};
use time::macros::date;
use time::{Date, Month, Time, Weekday};

fn monthly(underlying: &str, year: i32, month: Month) -> Option<Date> {
    monthly_expiry(underlying, "NFO", year, month, &[]).expect("table")
}

fn weekly(underlying: &str, on: Date) -> Option<Date> {
    next_weekly_expiry(underlying, "NFO", on, &[]).expect("table")
}

#[test]
fn monthly_expiries_match_the_published_dates() {
    for (underlying, year, month, expected) in [
        // Bank Nifty's own three moves.
        ("BANKNIFTY", 2023, Month::September, date!(2023 - 09 - 28)),
        ("BANKNIFTY", 2024, Month::February, date!(2024 - 02 - 29)),
        ("BANKNIFTY", 2024, Month::March, date!(2024 - 03 - 27)),
        ("BANKNIFTY", 2025, Month::January, date!(2025 - 01 - 30)),
        ("BANKNIFTY", 2025, Month::September, date!(2025 - 09 - 30)),
        ("FINNIFTY", 2024, Month::December, date!(2024 - 12 - 31)),
        ("MIDCPNIFTY", 2025, Month::January, date!(2025 - 01 - 30)),
        ("NIFTYNXT50", 2024, Month::November, date!(2024 - 11 - 29)),
        // The move to Monday that was announced for April 2025 never applied.
        ("NIFTY", 2025, Month::April, date!(2025 - 04 - 24)),
        ("NIFTY", 2025, Month::August, date!(2025 - 08 - 28)),
        ("NIFTY", 2026, Month::December, date!(2026 - 12 - 29)),
        ("RELIANCE", 2025, Month::August, date!(2025 - 08 - 28)),
        ("RELIANCE", 2026, Month::December, date!(2026 - 12 - 29)),
        ("SENSEX", 2025, Month::September, date!(2025 - 09 - 25)),
        ("BANKEX", 2024, Month::October, date!(2024 - 10 - 28)),
    ] {
        assert_eq!(
            monthly(underlying, year, month),
            Some(expected),
            "{underlying} {year}-{month}"
        );
    }
}

#[test]
fn weekly_expiries_match_the_published_dates() {
    for (underlying, on, expected) in [
        ("BANKNIFTY", date!(2023 - 08 - 28), date!(2023 - 08 - 31)),
        ("BANKNIFTY", date!(2023 - 09 - 01), date!(2023 - 09 - 06)),
        // The monthly contract, still on Thursday, is that week's contract.
        ("BANKNIFTY", date!(2023 - 09 - 25), date!(2023 - 09 - 28)),
        ("NIFTY", date!(2025 - 08 - 28), date!(2025 - 08 - 28)),
        ("NIFTY", date!(2025 - 08 - 29), date!(2025 - 09 - 02)),
        ("SENSEX", date!(2025 - 01 - 01), date!(2025 - 01 - 03)),
        ("SENSEX", date!(2025 - 01 - 04), date!(2025 - 01 - 07)),
        ("SENSEX", date!(2025 - 08 - 27), date!(2025 - 09 - 04)),
    ] {
        assert_eq!(weekly(underlying, on), Some(expected), "{underlying} {on}");
    }
}

#[test]
fn weekly_contracts_that_ended_have_no_later_expiry() {
    for (underlying, last) in [
        ("BANKNIFTY", date!(2024 - 11 - 13)),
        ("MIDCPNIFTY", date!(2024 - 11 - 18)),
        ("FINNIFTY", date!(2024 - 11 - 19)),
        ("SENSEX50", date!(2024 - 11 - 14)),
        ("BANKEX", date!(2024 - 11 - 18)),
    ] {
        assert_eq!(weekly(underlying, last), Some(last), "{underlying}");
        let after = last.next_day().expect("a day");
        assert_eq!(weekly(underlying, after), None, "{underlying}");
    }
    assert_eq!(weekly("RELIANCE", date!(2026 - 12 - 29)), None);
}

#[test]
fn a_holiday_moves_expiry_earlier() {
    let holidays = [date!(2025 - 10 - 02)];
    assert_eq!(
        next_weekly_expiry("SENSEX", "BFO", date!(2025 - 09 - 29), &holidays),
        Ok(Some(date!(2025 - 10 - 01)))
    );
    // Once the moved expiry has passed, the next week's is next.
    assert_eq!(
        next_weekly_expiry("SENSEX", "BFO", date!(2025 - 10 - 02), &holidays),
        Ok(Some(date!(2025 - 10 - 09)))
    );
}

#[test]
fn dates_and_contracts_nobody_has_looked_up_are_unknown() {
    assert_eq!(monthly("FINNIFTY", 2021, Month::March), None);
    assert_eq!(
        monthly_expiry("RELIANCE", "BFO", 2024, Month::March, &[]),
        Ok(None)
    );
    assert_eq!(
        monthly_expiry("CRUDEOIL", "MCX", 2026, Month::December, &[]),
        Ok(None)
    );
    assert_eq!(
        expiry_weekday("NIFTY", "NFO", Cycle::Weekly, date!(2018 - 01 - 01)),
        Ok(None)
    );
    assert_eq!(
        expiry_weekday("NIFTY", "NFO", Cycle::Weekly, date!(2024 - 01 - 01)),
        Ok(Some(Weekday::Thursday))
    );
}

#[test]
fn the_settlement_method_follows_the_date() {
    for (on, expected) in [
        (date!(2024 - 01 - 25), Settlement::LastHalfHour),
        (date!(2026 - 08 - 02), Settlement::LastHalfHour),
        (date!(2026 - 08 - 03), Settlement::ClosingAuction),
        (date!(2026 - 12 - 06), Settlement::ClosingAuction),
        (date!(2026 - 12 - 07), Settlement::LastHalfHour),
        (date!(2026 - 12 - 29), Settlement::LastHalfHour),
    ] {
        assert_eq!(final_settlement(on), Ok(expected), "{on}");
    }
}

/// The last half hour, one candle a minute, `price(minute)` and `volume(minute)`.
fn half_hour(price: impl Fn(u8) -> i64, volume: impl Fn(u8) -> i64) -> Vec<MinuteCandle> {
    (0..30)
        .map(|minute| MinuteCandle {
            start: Time::from_hms(15, minute, 0).unwrap(),
            high: Decimal::from(price(minute) + 2),
            low: Decimal::from(price(minute) - 2),
            close: Decimal::from(price(minute)),
            volume: Decimal::from(volume(minute)),
        })
        .collect()
}

const BEFORE_THE_AUCTION: Date = date!(2026 - 07 - 28);

#[test]
fn a_share_settles_near_the_volume_average_of_the_last_half_hour() {
    // 100 for the first minute on 900 shares, then 110 on 100 shares in all.
    let candles = half_hour(
        |minute| if minute == 0 { 100 } else { 110 },
        |minute| match minute {
            0 => 900,
            1 => 100,
            _ => 0,
        },
    );
    assert_eq!(
        settlement_estimate(BEFORE_THE_AUCTION, &candles),
        Ok(Some(Decimal::from(101)))
    );
}

#[test]
fn an_index_has_no_volume_and_settles_near_the_plain_average() {
    let candles = half_hour(|minute| if minute < 15 { 100 } else { 110 }, |_| 0);
    assert_eq!(
        settlement_estimate(BEFORE_THE_AUCTION, &candles),
        Ok(Some(Decimal::from(105)))
    );
}

#[test]
fn minutes_outside_the_half_hour_do_not_count() {
    let mut candles = half_hour(|_| 100, |_| 10);
    for (hour, minute) in [(14, 59), (15, 30)] {
        candles.push(MinuteCandle {
            start: Time::from_hms(hour, minute, 0).unwrap(),
            high: Decimal::from(500),
            low: Decimal::from(500),
            close: Decimal::from(500),
            volume: Decimal::from(1000),
        });
    }
    assert_eq!(
        settlement_estimate(BEFORE_THE_AUCTION, &candles),
        Ok(Some(Decimal::from(100)))
    );
}

#[test]
fn a_missing_or_doubled_minute_gives_no_level() {
    let mut candles = half_hour(|_| 100, |_| 10);
    let last = candles.pop().unwrap();
    assert_eq!(settlement_estimate(BEFORE_THE_AUCTION, &candles), Ok(None));
    candles.extend([last, last]);
    assert_eq!(settlement_estimate(BEFORE_THE_AUCTION, &candles), Ok(None));
}

#[test]
fn an_impossible_candle_gives_no_level() {
    for spoil in [
        (|candle: &mut MinuteCandle| candle.low = Decimal::from(0)) as fn(&mut MinuteCandle),
        |candle| candle.high = Decimal::from(1),
        |candle| candle.close = Decimal::from(500),
        |candle| candle.volume = Decimal::from(-1),
    ] {
        let mut candles = half_hour(|_| 100, |_| 10);
        spoil(&mut candles[7]);
        assert_eq!(settlement_estimate(BEFORE_THE_AUCTION, &candles), Ok(None));
    }
}

#[test]
fn candles_cannot_stand_in_for_a_closing_auction() {
    let candles = half_hour(|_| 100, |_| 10);
    assert_eq!(
        settlement_estimate(date!(2026 - 08 - 25), &candles),
        Ok(None)
    );
}

#[test]
fn an_index_settled_at_its_close_until_the_close_became_an_auction_price() {
    // Checked against the exchanges' files: Sensex settled at its close on
    // 26 November 2026, and 129 points above it on 10 December.
    assert!(index_settles_at_its_close(date!(2026 - 11 - 26)));
    assert!(!index_settles_at_its_close(date!(2026 - 12 - 10)));
}
