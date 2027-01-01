//! When a live feed is worth holding open: the market hours of the
//! instruments it carries.
//!
//! A feed connection is held only while at least one of its instruments'
//! venues is in session, so nothing reconnects overnight, at the weekend or
//! between a special session's hours. The hours are
//! [`flinttrade_core::session::market_hours`]: a special session's on its
//! day (Muhurat, a Saturday session), the venue's ordinary hours on a
//! weekday otherwise, none at the weekend. Exchange holidays are not in this
//! table; on one the broker's own market status says the market is closed.

use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{SpecialSession, Venue, market_hours, special_session};
use time::{Date, Duration, Weekday};

/// How far ahead the next open is looked for, in days.
const LOOK_AHEAD_DAYS: i64 = 10;

/// Whether a feed should be open now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// At least one venue is in session, until `closes` (the latest close
    /// among the venues in session now).
    Open {
        /// When the last venue in session closes.
        closes: IstDateTime,
    },
    /// No venue is in session.
    Closed {
        /// The next open among the venues, within ten days; `None` when
        /// none is known.
        opens: Option<IstDateTime>,
    },
}

/// The venue's session on `on`, as instants.
fn session(
    specials: &[SpecialSession],
    venue: Venue,
    on: Date,
) -> Option<(IstDateTime, IstDateTime)> {
    let weekend = matches!(on.weekday(), Weekday::Saturday | Weekday::Sunday);
    if weekend && special_session(specials, on, Some(venue)).is_none() {
        return None;
    }
    let (open, close) = market_hours(specials, venue, on)?;
    Some((IstDateTime::new(on, open), IstDateTime::new(on, close)))
}

/// Whether any of `exchanges` is in session at `now`, and when that
/// changes. Crypto never closes, so with it the window is open, and looked at
/// again a day on. Another exchange with no session venue is left out; with
/// none left, the window is closed with no next open.
#[must_use]
pub fn window(
    specials: &[SpecialSession],
    exchanges: impl IntoIterator<Item = Exchange>,
    now: IstDateTime,
) -> Window {
    let exchanges: Vec<Exchange> = exchanges.into_iter().collect();
    if exchanges.contains(&Exchange::Crypto) {
        let closes = IstDateTime::from_offset(now.as_offset() + Duration::days(1));
        return Window::Open { closes };
    }
    let mut venues: Vec<Venue> = exchanges
        .into_iter()
        .filter_map(|exchange| Venue::from_code(exchange.code()).ok())
        .collect();
    venues.sort();
    venues.dedup();

    let today = now.date();
    let closes = venues
        .iter()
        .filter_map(|venue| session(specials, *venue, today))
        .filter(|(open, close)| *open <= now && now < *close)
        .map(|(_, close)| close)
        .max();
    if let Some(closes) = closes {
        return Window::Open { closes };
    }
    let opens = (0..=LOOK_AHEAD_DAYS)
        .filter_map(|offset| today.checked_add(Duration::days(offset)))
        .flat_map(|day| {
            venues
                .iter()
                .filter_map(move |venue| session(specials, *venue, day))
        })
        .map(|(open, _)| open)
        .filter(|open| *open > now)
        .min();
    Window::Closed { opens }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_core::session::{FNO_OPEN, builtin_special_sessions, fno_segment_close};
    use time::macros::{date, time};

    fn at(day: Date, clock: time::Time) -> IstDateTime {
        IstDateTime::new(day, clock)
    }

    #[test]
    fn open_inside_the_session_until_its_close() {
        let specials = builtin_special_sessions();
        let friday = date!(2026 - 12 - 18);
        let close = fno_segment_close(friday);
        assert_eq!(
            window(&specials, [Exchange::Nfo], at(friday, FNO_OPEN)),
            Window::Open {
                closes: at(friday, close)
            }
        );
        // The later close of two venues keeps the feed open.
        assert_eq!(
            window(
                &specials,
                [Exchange::NseIndex, Exchange::Nfo],
                at(friday, time!(15:35))
            ),
            Window::Open {
                closes: at(friday, close)
            }
        );
    }

    #[test]
    fn closed_overnight_and_at_the_weekend_with_the_next_open() {
        let specials = builtin_special_sessions();
        let friday = date!(2026 - 12 - 18);
        let monday = date!(2026 - 12 - 21);
        let evening = at(friday, fno_segment_close(friday));
        assert_eq!(
            window(&specials, [Exchange::Nfo], evening),
            Window::Closed {
                opens: Some(at(monday, FNO_OPEN))
            }
        );
        let saturday = at(date!(2026 - 12 - 19), time!(11:00));
        assert_eq!(
            window(&specials, [Exchange::Nfo, Exchange::NseIndex], saturday),
            Window::Closed {
                opens: Some(at(monday, FNO_OPEN))
            }
        );
        let early = at(monday, time!(08:00));
        assert_eq!(
            window(&specials, [Exchange::Nfo], early),
            Window::Closed {
                opens: Some(at(monday, FNO_OPEN))
            }
        );
    }

    #[test]
    fn nothing_with_session_hours_is_closed_with_no_next_open() {
        let now = at(date!(2026 - 12 - 18), time!(11:00));
        assert_eq!(
            window(&builtin_special_sessions(), [], now),
            Window::Closed { opens: None }
        );
    }

    #[test]
    fn a_special_session_opens_its_own_day() {
        // 8 Nov 2026, a Sunday: F&O's Muhurat session in the afternoon.
        let specials = builtin_special_sessions();
        let day = date!(2026 - 11 - 08);
        assert!(matches!(
            window(&specials, [Exchange::Nfo], at(day, time!(11:00))),
            Window::Closed { opens: Some(open) } if open.date() == day
        ));
        assert!(matches!(
            window(&specials, [Exchange::Nfo], at(day, time!(14:30))),
            Window::Open { .. }
        ));
    }

    #[test]
    fn crypto_is_open_at_every_hour() {
        let specials = builtin_special_sessions();
        let sunday = at(date!(2026 - 12 - 20), time!(03:00));
        for exchanges in [
            vec![Exchange::Crypto],
            vec![Exchange::Nfo, Exchange::Crypto],
        ] {
            assert!(matches!(
                window(&specials, exchanges, sunday),
                Window::Open { closes } if closes > sunday
            ));
        }
    }
}
