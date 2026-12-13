//! Properties of `flinttrade_core::session` that hold for every venue and
//! instant, checked by sweeping minutes across late 2026 with a holiday
//! calendar like the scheduler's.

use time::macros::{date, time};
use time::{Date, Duration, Time};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{
    Calendar, Contract, Instrument, OrderEntry, Underlying, Venue, admit_session,
    derivative_contract_close, is_market_open, special_session,
};

/// Venues with sessions (quote-only segments and Delta have none to sweep).
const VENUES: &[Venue] = &[
    Venue::Nse,
    Venue::Bse,
    Venue::Nfo,
    Venue::Bfo,
    Venue::Cds,
    Venue::Bcd,
    Venue::Mcx,
    Venue::Ncdex,
    Venue::Nco,
];

fn calendar() -> Calendar {
    let mut calendar = Calendar::default();
    calendar.close_all(date!(2026 - 10 - 02));
    for venue in [
        Venue::Nse,
        Venue::Bse,
        Venue::Nfo,
        Venue::Bfo,
        Venue::Cds,
        Venue::Bcd,
    ] {
        calendar.close(date!(2026 - 12 - 25), venue);
    }
    calendar.open_session(
        date!(2026 - 12 - 25),
        Venue::Mcx,
        time!(17:00),
        time!(23:55),
        &[],
    );
    calendar.add_holiday(date!(2026 - 11 - 24));
    calendar
}

fn days(from: Date, count: i64) -> impl Iterator<Item = Date> {
    (0..count).map(move |offset| from + Duration::days(offset))
}

fn at(on: Date, minutes: u32, seconds: u8) -> IstDateTime {
    let hour = u8::try_from(minutes / 60).unwrap();
    let minute = u8::try_from(minutes % 60).unwrap();
    IstDateTime::new(on, Time::from_hms(hour, minute, seconds).unwrap())
}

fn after(at: IstDateTime, by: Duration) -> IstDateTime {
    IstDateTime::from_offset(at.as_offset() + by)
}

#[test]
fn next_open_and_close_are_after_the_instant_and_stay_put_until_reached() {
    let calendar = calendar();
    for &venue in VENUES {
        let mut previous: Option<(IstDateTime, Option<IstDateTime>, Option<IstDateTime>)> = None;
        for on in days(date!(2026 - 10 - 26), 60) {
            for minutes in (0..24 * 60).step_by(29) {
                let now = at(on, minutes, 0);
                let open = calendar.next_open(venue, now, &Instrument::SEGMENT);
                let close = calendar.next_close(venue, now, &Instrument::SEGMENT);
                let open = open.expect("a session within 30 days");
                let close = close.expect("a close within 30 days");
                assert!(open > now, "{venue:?} next_open {open:?} not after {now:?}");
                assert!(
                    close > now,
                    "{venue:?} next_close {close:?} not after {now:?}"
                );
                if let Some((then, then_open, then_close)) = previous {
                    if then_open.is_some_and(|o| o > now) {
                        assert_eq!(
                            Some(open),
                            then_open,
                            "{venue:?} next_open moved between {then:?} and {now:?}"
                        );
                    }
                    if then_close.is_some_and(|c| c > now) {
                        assert_eq!(
                            Some(close),
                            then_close,
                            "{venue:?} next_close moved between {then:?} and {now:?}"
                        );
                    }
                }
                previous = Some((now, Some(open), Some(close)));
            }
        }
    }
}

/// Every minute at which any venue's admission answer may change.
const BOUNDARIES: &[Time] = &[
    time!(00:00),
    time!(09:00),
    time!(09:15),
    time!(10:00),
    time!(14:20),
    time!(15:15),
    time!(15:20),
    time!(15:30),
    time!(15:31),
    time!(15:35),
    time!(15:36),
    time!(15:38),
    time!(15:40),
    time!(15:41),
    time!(15:45),
    time!(15:50),
    time!(16:00),
    time!(17:00),
    time!(18:15),
    time!(19:16),
    time!(23:30),
];

#[test]
fn admission_is_constant_between_published_boundaries() {
    let calendar = calendar();
    for &venue in VENUES {
        for on in days(date!(2026 - 10 - 26), 60) {
            let mut last = None;
            for minutes in 0..24 * 60 {
                let decision =
                    admit_session(&calendar, venue, at(on, minutes, 0), &Instrument::SEGMENT);
                let state = (decision.order_entry, decision.reason, decision.phase);
                if let Some(previous) = last
                    && previous != state
                {
                    let clock = at(on, minutes, 0).time();
                    assert!(
                        BOUNDARIES.contains(&clock),
                        "{venue:?} on {on} changed at {clock} from {previous:?} to {state:?}"
                    );
                }
                last = Some(state);
                // Within a minute only an inclusive special close can change
                // the answer, and only straight after the whole minute.
                let late =
                    admit_session(&calendar, venue, at(on, minutes, 59), &Instrument::SEGMENT);
                let early =
                    admit_session(&calendar, venue, at(on, minutes, 1), &Instrument::SEGMENT);
                assert_eq!(
                    late, early,
                    "{venue:?} on {on} changed inside minute {minutes}"
                );
            }
        }
    }
}

#[test]
fn an_open_market_is_always_inside_the_runner_session() {
    let calendar = calendar();
    for &venue in VENUES {
        for on in days(date!(2026 - 10 - 26), 60) {
            // A special session on a weekday is outside the scheduler's
            // window today (see the Known-failures register).
            if special_session(calendar.specials(), on, Some(venue)).is_some()
                && on.weekday().number_from_monday() <= 5
            {
                continue;
            }
            for minutes in 0..24 * 60 {
                let now = at(on, minutes, 0);
                // Closing-auction entry (15:31–15:38) admits cash orders after
                // the runner's 15:30 session end, by design.
                let auction = admit_session(&calendar, venue, now, &Instrument::SEGMENT)
                    .order_entry
                    == OrderEntry::AuctionEntry;
                if is_market_open(&calendar, venue, now, &Instrument::SEGMENT) && !auction {
                    let exit = Instrument {
                        risk_increasing: false,
                        ..Instrument::SEGMENT
                    };
                    assert!(
                        calendar.session_active(venue, now, &exit),
                        "{venue:?} open but not active at {now:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn time_to_square_off_counts_down_by_the_clock() {
    let calendar = calendar();
    for &venue in VENUES {
        for on in days(date!(2026 - 11 - 30), 14) {
            for minutes in (0..24 * 60).step_by(7) {
                let now = at(on, minutes, 0);
                let later = after(now, Duration::minutes(1));
                let (Some(left), Some(left_later)) = (
                    calendar.time_to_square_off(venue, now, None, Contract::Segment),
                    calendar.time_to_square_off(venue, later, None, Contract::Segment),
                ) else {
                    continue;
                };
                assert_eq!(
                    left_later,
                    (left - Duration::minutes(1)).max(Duration::ZERO),
                    "{venue:?} at {now:?}"
                );
                assert_eq!(
                    left.is_zero(),
                    calendar.should_square_off(venue, now, &Instrument::SEGMENT),
                    "{venue:?} at {now:?}"
                );
            }
        }
    }
}

fn contracts(on: Date) -> Vec<Contract> {
    let mut all = vec![Contract::Segment, Contract::Unreadable];
    for underlying in [Underlying::Equity, Underlying::Index, Underlying::Other] {
        all.push(Contract::Listed {
            underlying,
            expiry: None,
        });
        for offset in [-1, 0, 1, 7] {
            all.push(Contract::Listed {
                underlying,
                expiry: Some(on + Duration::days(offset)),
            });
        }
    }
    all
}

#[test]
fn an_exit_is_never_shut_earlier_than_a_new_order() {
    let calendar = calendar();
    for on in days(date!(2026 - 07 - 27), 180) {
        for venue in [Venue::Nfo, Venue::Bfo] {
            for contract in contracts(on) {
                for listed in [None, Some(&[on][..]), Some(&[][..])] {
                    let new_order = Instrument {
                        symbol: None,
                        contract,
                        expiry_calendar: listed,
                        risk_increasing: true,
                    };
                    let exit = Instrument {
                        risk_increasing: false,
                        ..new_order
                    };
                    let specials = calendar.specials();
                    let entry_close =
                        derivative_contract_close(specials, venue, on, &new_order, true);
                    let exit_close = derivative_contract_close(specials, venue, on, &exit, true);
                    if let Some(entry_close) = entry_close {
                        assert!(
                            exit_close.is_some_and(|c| c >= entry_close),
                            "{venue:?} {on} {contract:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn index_contracts_close_early_only_on_their_expiry_day_from_7_dec_2026() {
    let calendar = calendar();
    for on in days(date!(2026 - 12 - 07), 60) {
        for offset in [-1, 0, 1, 7] {
            let expiry = on + Duration::days(offset);
            let index = Instrument {
                symbol: None,
                contract: Contract::Listed {
                    underlying: Underlying::Index,
                    expiry: Some(expiry),
                },
                expiry_calendar: Some(&[expiry]),
                risk_increasing: true,
            };
            let stock = Instrument {
                contract: Contract::Listed {
                    underlying: Underlying::Equity,
                    expiry: Some(expiry),
                },
                ..index
            };
            let close = |instrument: &Instrument<'_>| {
                derivative_contract_close(calendar.specials(), Venue::Nfo, on, instrument, true)
            };
            let expected_index = match offset {
                -1 => None,
                0 => Some(time!(15:30)),
                _ => Some(time!(15:45)),
            };
            assert_eq!(
                close(&index),
                expected_index,
                "index expiring {expiry} on {on}"
            );
            let expected_stock = (offset >= 0).then_some(time!(15:45));
            assert_eq!(
                close(&stock),
                expected_stock,
                "stock expiring {expiry} on {on}"
            );
        }
    }
}
