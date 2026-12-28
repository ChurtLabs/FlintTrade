//! Properties of `flinttrade_core::session` that hold for every venue and
//! instant, checked by sweeping minutes across late 2026 with a holiday
//! calendar like the scheduler's.

use time::macros::{date, time};
use time::{Date, Duration, Time};

use flinttrade_core::instrument::symbol::CommodityClass;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{
    Calendar, CashPhase, Contract, Instrument, OrderEntry, Reason, Underlying, Venue,
    admit_session, derivative_contract_close, is_market_open, session_decision, standard_hours,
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
    time!(09:05),
    time!(09:08),
    time!(09:10),
    time!(09:12),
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
    time!(23:55),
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
    // The weekday special sessions (20 Oct 2025, 29 Oct 2027) as well as
    // the eight weeks around Muhurat 2026 and the 7 Dec 2026 revision.
    let dates = days(date!(2026 - 10 - 26), 60)
        .chain([date!(2025 - 10 - 20), date!(2027 - 10 - 29)])
        .collect::<Vec<_>>();
    for &venue in VENUES {
        for &on in &dates {
            for minutes in 0..24 * 60 {
                let now = at(on, minutes, 0);
                // Pre-open entry (09:00–09:08) comes before the runner's
                // 09:15 open, and closing-auction entry (15:31–15:38) after
                // its 15:30 end, by design.
                let auction_or_pre_open = matches!(
                    admit_session(&calendar, venue, now, &Instrument::SEGMENT).order_entry,
                    OrderEntry::PreOpen | OrderEntry::AuctionEntry | OrderEntry::LimitOnly
                );
                if is_market_open(&calendar, venue, now, &Instrument::SEGMENT)
                    && !auction_or_pre_open
                {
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
                        pre_open: false,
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
                pre_open: false,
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

fn commodity(class: CommodityClass) -> Instrument<'static> {
    Instrument {
        contract: Contract::Listed {
            underlying: Underlying::Commodity(class),
            expiry: Some(date!(2027 - 03 - 19)),
        },
        ..Instrument::SEGMENT
    }
}

#[test]
fn nco_non_agri_contracts_trade_to_23_55_in_the_2026_winter() {
    let calendar = calendar();
    let non_agri = commodity(CommodityClass::NonAgri);
    let exit = Instrument {
        risk_increasing: false,
        ..non_agri
    };
    for on in [
        date!(2026 - 11 - 02),
        date!(2026 - 12 - 07),
        date!(2027 - 03 - 12),
    ] {
        let late = session_decision(
            &calendar,
            Venue::Nco,
            at(on, 23 * 60 + 54, 0),
            &non_agri,
            true,
        );
        assert_eq!(late.order_entry, OrderEntry::Open, "{on}");
        assert_eq!(late.order_close, Some(IstDateTime::new(on, time!(23:55))));
        assert_eq!(late.square_off, Some(IstDateTime::new(on, time!(23:40))));
        let closed = session_decision(
            &calendar,
            Venue::Nco,
            at(on, 23 * 60 + 55, 0),
            &non_agri,
            true,
        );
        assert_eq!(closed.order_entry, OrderEntry::Closed, "{on}");
        assert_eq!(
            calendar.market_session(Venue::Nco, on, &exit),
            Some((time!(09:00), time!(23:55)))
        );
        assert!(calendar.session_active(Venue::Nco, at(on, 23 * 60 + 50, 0), &exit));
        assert!(calendar.should_square_off(Venue::Nco, at(on, 23 * 60 + 40, 0), &exit));
        assert_eq!(
            derivative_contract_close(calendar.specials(), Venue::Nco, on, &non_agri, true),
            Some(time!(23:55))
        );
    }
    // Outside the circular's dates, for agri and unknown commodities, for the
    // segment as a whole, nothing changes.
    let unchanged = [
        (Venue::Nco, date!(2026 - 10 - 30), non_agri),
        (Venue::Nco, date!(2027 - 03 - 15), non_agri),
        (
            Venue::Nco,
            date!(2026 - 12 - 07),
            commodity(CommodityClass::Agri),
        ),
        (Venue::Nco, date!(2026 - 12 - 07), Instrument::SEGMENT),
        (
            Venue::Nco,
            date!(2026 - 12 - 07),
            Instrument {
                contract: Contract::Listed {
                    underlying: Underlying::Other,
                    expiry: None,
                },
                ..Instrument::SEGMENT
            },
        ),
    ];
    for (venue, on, instrument) in unchanged {
        let decision =
            session_decision(&calendar, venue, at(on, 17 * 60 + 30, 0), &instrument, true);
        assert_eq!(
            decision.order_entry,
            OrderEntry::Closed,
            "{on} {instrument:?}"
        );
        assert_eq!(
            decision.order_close,
            Some(IstDateTime::new(on, time!(17:00)))
        );
    }
}

/// MCX closes at 23:55 while US daylight saving is off, and the intraday
/// square-off comes before Upstox's (23:25 then, 23:00 otherwise).
#[test]
fn mcx_closes_with_the_us_clock_and_squares_off_before_the_broker() {
    let calendar = calendar();
    let agri = commodity(CommodityClass::Agri);
    let non_agri = commodity(CommodityClass::NonAgri);
    let unknown = Instrument {
        contract: Contract::Listed {
            underlying: Underlying::Other,
            expiry: None,
        },
        ..Instrument::SEGMENT
    };
    for (on, instrument, close, square_off) in [
        (date!(2026 - 10 - 30), non_agri, time!(23:30), time!(22:55)),
        (date!(2026 - 11 - 02), non_agri, time!(23:55), time!(23:20)),
        (
            date!(2027 - 03 - 12),
            Instrument::SEGMENT,
            time!(23:55),
            time!(23:20),
        ),
        (date!(2027 - 03 - 12), unknown, time!(23:55), time!(23:20)),
        (date!(2027 - 03 - 15), non_agri, time!(23:30), time!(22:55)),
        (
            date!(2027 - 03 - 15),
            Instrument::SEGMENT,
            time!(23:30),
            time!(22:55),
        ),
        // Cotton, in either season.
        (date!(2026 - 12 - 07), agri, time!(21:00), time!(20:25)),
        (date!(2027 - 03 - 15), agri, time!(21:00), time!(20:25)),
    ] {
        let minutes = u32::from(close.hour()) * 60 + u32::from(close.minute());
        let entry =
            |minute| session_decision(&calendar, Venue::Mcx, at(on, minute, 0), &instrument, true);
        assert_eq!(entry(minutes - 1).order_entry, OrderEntry::Open, "{on}");
        let closed = entry(minutes);
        assert_eq!(closed.order_entry, OrderEntry::Closed, "{on}");
        assert_eq!(closed.order_close, Some(IstDateTime::new(on, close)));
        assert_eq!(closed.square_off, Some(IstDateTime::new(on, square_off)));
        assert_eq!(
            calendar.market_session(Venue::Mcx, on, &instrument),
            Some((time!(09:00), close))
        );
        assert_eq!(
            derivative_contract_close(calendar.specials(), Venue::Mcx, on, &instrument, true),
            Some(close)
        );
    }
    for (on, close) in [
        (date!(2026 - 12 - 07), time!(23:55)),
        (date!(2027 - 03 - 15), time!(23:30)),
    ] {
        for venue in [Venue::Mcx, Venue::McxIndex] {
            assert_eq!(standard_hours(venue, on), Some((time!(09:00), close)));
        }
    }
}

#[test]
fn pre_open_admits_market_orders_until_09_05_and_limit_orders_until_09_08() {
    let calendar = calendar();
    let on = date!(2026 - 12 - 08);
    let future = Instrument {
        contract: Contract::Listed {
            underlying: Underlying::Index,
            expiry: Some(date!(2026 - 12 - 29)),
        },
        pre_open: true,
        ..Instrument::SEGMENT
    };
    let option = Instrument {
        pre_open: false,
        ..future
    };
    let cases = [
        (
            8 * 60 + 59,
            OrderEntry::Closed,
            Reason::BeforeOpen,
            CashPhase::Closed,
        ),
        (
            9 * 60,
            OrderEntry::PreOpen,
            Reason::PreOpen,
            CashPhase::PreOpen,
        ),
        (
            9 * 60 + 4,
            OrderEntry::PreOpen,
            Reason::PreOpen,
            CashPhase::PreOpen,
        ),
        (
            9 * 60 + 5,
            OrderEntry::LimitOnly,
            Reason::PreOpen,
            CashPhase::PreOpen,
        ),
        (
            9 * 60 + 7,
            OrderEntry::LimitOnly,
            Reason::PreOpen,
            CashPhase::PreOpen,
        ),
        (
            9 * 60 + 8,
            OrderEntry::Closed,
            Reason::PreOpenClosed,
            CashPhase::PreOpen,
        ),
        (
            9 * 60 + 10,
            OrderEntry::Closed,
            Reason::PreOpenClosed,
            CashPhase::PreOpenMatching,
        ),
        (
            9 * 60 + 12,
            OrderEntry::Closed,
            Reason::PreOpenClosed,
            CashPhase::PreOpenBuffer,
        ),
        (
            9 * 60 + 15,
            OrderEntry::Open,
            Reason::WithinHours,
            CashPhase::Continuous,
        ),
    ];
    for (minutes, entry, reason, phase) in cases {
        let now = at(on, minutes, 0);
        let cash = admit_session(&calendar, Venue::Nse, now, &Instrument::SEGMENT);
        assert_eq!(
            (cash.order_entry, cash.reason, cash.phase),
            (entry, reason, Some(phase)),
            "cash at {minutes}"
        );
        let fo = admit_session(&calendar, Venue::Nfo, now, &future);
        assert_eq!(
            (fo.order_entry, fo.reason),
            (entry, reason),
            "future at {minutes}"
        );
        assert_eq!(fo.phase, None);
        // Options (and anything the caller does not mark) wait for 09:15.
        let shut = admit_session(&calendar, Venue::Nfo, now, &option);
        assert_eq!(
            shut.order_entry.accepts_orders(),
            minutes >= 9 * 60 + 15,
            "option at {minutes}"
        );
    }
    assert!(OrderEntry::PreOpen.accepts_market_orders());
    assert!(OrderEntry::LimitOnly.accepts_orders());
    assert!(!OrderEntry::LimitOnly.accepts_market_orders());
    // Before 7 Sep 2026 the pre-open is not modelled: closed until 09:15.
    let earlier = admit_session(
        &calendar,
        Venue::Nse,
        at(date!(2026 - 09 - 04), 9 * 60 + 1, 0),
        &Instrument::SEGMENT,
    );
    assert_eq!(earlier.order_entry, OrderEntry::Closed);
}

#[test]
fn closing_auction_refuses_market_orders_from_15_36() {
    let calendar = calendar();
    let on = date!(2026 - 12 - 08);
    let cases = [
        (15 * 60 + 29, OrderEntry::Open, CashPhase::Continuous),
        (15 * 60 + 30, OrderEntry::Closed, CashPhase::CasReference),
        (15 * 60 + 31, OrderEntry::AuctionEntry, CashPhase::Cas),
        (15 * 60 + 35, OrderEntry::AuctionEntry, CashPhase::Cas),
        (15 * 60 + 36, OrderEntry::LimitOnly, CashPhase::Cas),
        (15 * 60 + 37, OrderEntry::LimitOnly, CashPhase::Cas),
        (15 * 60 + 38, OrderEntry::Closed, CashPhase::Cas),
        (15 * 60 + 40, OrderEntry::Closed, CashPhase::Matching),
    ];
    for (minutes, entry, phase) in cases {
        for seconds in [0, 59] {
            let decision = admit_session(
                &calendar,
                Venue::Nse,
                at(on, minutes, seconds),
                &Instrument::SEGMENT,
            );
            assert_eq!(
                (decision.order_entry, decision.phase),
                (entry, Some(phase)),
                "{minutes}:{seconds}"
            );
        }
    }
}

#[test]
fn the_runner_follows_admission_on_a_weekday_special_session() {
    let calendar = calendar();
    let on = date!(2027 - 10 - 29);
    for venue in [Venue::Nse, Venue::Nfo, Venue::Cds] {
        let exit = Instrument {
            risk_increasing: false,
            ..Instrument::SEGMENT
        };
        assert_eq!(
            calendar.market_session(venue, on, &exit),
            Some((time!(18:15), time!(19:15))),
            "{venue:?}"
        );
        for minutes in (9 * 60..20 * 60).step_by(5) {
            let now = at(on, minutes, 0);
            assert_eq!(
                calendar.session_active(venue, now, &exit),
                is_market_open(&calendar, venue, now, &Instrument::SEGMENT),
                "{venue:?} at {now:?}"
            );
        }
        assert!(calendar.session_active(venue, at(on, 19 * 60 + 15, 0), &exit));
        assert!(!calendar.should_square_off(venue, at(on, 18 * 60 + 30, 0), &exit));
    }
    assert!(calendar.should_square_off(
        Venue::Nse,
        at(on, 19 * 60, 0),
        &Instrument {
            risk_increasing: false,
            ..Instrument::SEGMENT
        }
    ));
}
