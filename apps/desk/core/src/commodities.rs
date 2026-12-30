//! What the Commodities and the Currency widget work out: the market's hours
//! today, what a lot is
//! worth now, and how long a future can still be held.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::engine::{
    CommodityFuture, CommoditySession, ListedCommodity, PriceCommodities,
};
use time::{Date, Time, macros::format_description};

/// Where the market's day stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hours {
    /// The engine does not know, or its answer was for another day.
    Unknown,
    /// It does not trade today.
    Shut,
    /// It opens then.
    Opens(Time),
    /// It trades until then.
    Until(Time),
    /// It closed then.
    Closed(Time),
}

/// How long a future can still be held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    /// Until that day, or that one is today.
    Until(Date),
    /// Its last day is over: only its delivery days are left.
    Over,
}

fn hour(text: Option<&String>) -> Option<Time> {
    Time::parse(text?, format_description!("[hour]:[minute]")).ok()
}

/// The market's day at `now`, from the engine's answer.
#[must_use]
pub fn hours(answer: &PriceCommodities, now: IstDateTime) -> Hours {
    let Some(CommoditySession { opens, closes }) = answer
        .session
        .as_ref()
        .filter(|_| answer.day.0 == now.date())
    else {
        return Hours::Unknown;
    };
    if opens.is_none() && closes.is_none() {
        return Hours::Shut;
    }
    let (Some(opens), Some(closes)) = (hour(opens.as_ref()), hour(closes.as_ref())) else {
        return Hours::Unknown;
    };
    let at = now.time();
    if at < opens {
        Hours::Opens(opens)
    } else if at < closes {
        Hours::Until(closes)
    } else {
        Hours::Closed(closes)
    }
}

/// How long a future whose last day is `last` can be held, on `today`.
#[must_use]
pub fn left(last: Date, today: Date) -> Left {
    if today > last {
        Left::Over
    } else {
        Left::Until(last)
    }
}

/// The future the desk trades as `one`'s: the nearest that can still be
/// held, as the engine picks it, else the nearest.
#[must_use]
pub fn front(one: &ListedCommodity, today: Date) -> Option<&CommodityFuture> {
    let mut futures = one.futures.iter();
    futures
        .find(|future| future.last_day.0 >= today)
        .or(one.futures.first())
}

/// What one lot is worth at `price`.
#[must_use]
pub fn lot_value(one: &ListedCommodity, price: Decimal) -> Option<Decimal> {
    price.checked_mul(Decimal::from(one.price_units))
}

/// About what a broker blocks for one lot's future at `price`; `None` when
/// the engine gives no figure.
#[must_use]
pub fn lot_margin(one: &ListedCommodity, price: Decimal) -> Option<Decimal> {
    (one.margin_pct > 0)
        .then(|| lot_value(one, price)?.checked_mul(Decimal::new(i64::from(one.margin_pct), 2)))
        .flatten()
}

#[cfg(test)]
mod tests {
    use flinttrade_view::engine::ListedDay;
    use time::macros::{date, time};

    use super::*;

    fn answer(opens: Option<&str>, closes: Option<&str>) -> PriceCommodities {
        PriceCommodities {
            day: ListedDay(date!(2026 - 12 - 30)),
            session: Some(CommoditySession {
                opens: opens.map(Into::into),
                closes: closes.map(Into::into),
            }),
            commodities: Vec::new(),
        }
    }

    #[test]
    fn the_evening_session_runs_into_the_night() {
        let whole = answer(Some("09:00"), Some("23:55"));
        let at = |time| hours(&whole, IstDateTime::new(date!(2026 - 12 - 30), time));
        assert_eq!(at(time!(8:59)), Hours::Opens(time!(9:00)));
        assert_eq!(at(time!(16:00)), Hours::Until(time!(23:55)));
        assert_eq!(at(time!(23:55)), Hours::Closed(time!(23:55)));
        // Kept past midnight, the answer says nothing of the new day.
        let next = IstDateTime::new(date!(2026 - 12 - 31), time!(9:30));
        assert_eq!(hours(&whole, next), Hours::Unknown);
    }

    #[test]
    fn a_holiday_and_an_unknown_day_are_told_apart() {
        let now = IstDateTime::new(date!(2026 - 12 - 30), time!(10:00));
        assert_eq!(hours(&answer(None, None), now), Hours::Shut);
        let mut unknown = answer(None, None);
        unknown.session = None;
        assert_eq!(hours(&unknown, now), Hours::Unknown);
        assert_eq!(
            hours(&answer(Some("nine"), Some("23:55")), now),
            Hours::Unknown
        );
    }

    #[test]
    fn a_future_in_its_delivery_days_gives_way_to_the_next() {
        let future = |instrument: &str, last_day| CommodityFuture {
            instrument: instrument.into(),
            expiry: ListedDay(last_day),
            last_day: ListedDay(last_day),
        };
        let mut gold = ListedCommodity {
            code: "GOLD".into(),
            name: "Gold".into(),
            lot: "1 kg".into(),
            per: "10 grams".into(),
            price_units: 100,
            margin_pct: 35,
            delivers: true,
            futures: vec![
                future("MCX:1", date!(2026 - 12 - 28)),
                future("MCX:2", date!(2027 - 01 - 29)),
            ],
            options: None,
        };
        let shown = |gold: &ListedCommodity, today| {
            front(gold, today).map(|future| future.instrument.clone())
        };
        assert_eq!(
            shown(&gold, date!(2026 - 12 - 28)).as_deref(),
            Some("MCX:1")
        );
        assert_eq!(
            shown(&gold, date!(2026 - 12 - 29)).as_deref(),
            Some("MCX:2")
        );
        gold.futures.truncate(1);
        assert_eq!(
            shown(&gold, date!(2026 - 12 - 29)).as_deref(),
            Some("MCX:1")
        );
        assert_eq!(
            lot_value(&gold, Decimal::from(140_000)),
            Some(Decimal::from(14_000_000))
        );
    }

    #[test]
    fn a_future_is_held_through_its_last_day() {
        let last = date!(2026 - 12 - 28);
        assert_eq!(left(last, last), Left::Until(last));
        assert_eq!(left(last, date!(2026 - 12 - 29)), Left::Over);
    }
}
