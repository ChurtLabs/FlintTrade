//! Properties of the cron triggers and the gate, over generated expressions
//! and instants.

use proptest::prelude::*;
use time::{Date, Duration, Month, Time};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::schedule::{CronField, CronTrigger, gate, next_gated_fire, parse_standard};
use flinttrade_core::session::Calendar;

fn number_expr(min: u32, max: u32) -> impl Strategy<Value = String> {
    let span = max - min;
    prop_oneof![
        Just("*".to_owned()),
        (1..=span.max(1)).prop_map(|step| format!("*/{step}")),
        (min..=max).prop_map(|value| value.to_string()),
        (min..=max, min..=max).prop_map(|(a, b)| format!("{}-{}", a.min(b), a.max(b))),
        (min..=max, min..=max, 1..=4_u32).prop_filter_map("step fits", move |(a, b, step)| {
            let (first, last) = (a.min(b), a.max(b));
            (step <= last - first).then(|| format!("{first}-{last}/{step}"))
        }),
    ]
}

fn day_expr() -> impl Strategy<Value = String> {
    prop_oneof![
        number_expr(1, 31),
        Just("last".to_owned()),
        (0..6_usize, 0..7_usize).prop_map(|(option, day)| {
            let options = ["1st", "2nd", "3rd", "4th", "5th", "last"];
            let days = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
            format!("{} {}", options[option], days[day])
        }),
    ]
}

fn weekday_expr() -> impl Strategy<Value = String> {
    prop_oneof![
        number_expr(0, 6),
        Just("mon-fri".to_owned()),
        Just("sat,sun".to_owned()),
        Just("tue".to_owned()),
    ]
}

prop_compose! {
    fn trigger()(
        minute in proptest::option::of(number_expr(0, 59)),
        hour in proptest::option::of(number_expr(0, 23)),
        day in proptest::option::of(day_expr()),
        weekday in proptest::option::of(weekday_expr()),
        month in proptest::option::of(number_expr(1, 12)),
    ) -> CronTrigger {
        let given: Vec<(CronField, &str)> = [
            (CronField::Minute, minute.as_deref()),
            (CronField::Hour, hour.as_deref()),
            (CronField::Day, day.as_deref()),
            (CronField::DayOfWeek, weekday.as_deref()),
            (CronField::Month, month.as_deref()),
        ]
        .into_iter()
        .filter_map(|(field, text)| text.map(|text| (field, text)))
        .collect();
        CronTrigger::new(&given).expect("generated expressions are valid")
    }
}

prop_compose! {
    fn instant()(days in 0..1500_i64, seconds in 0..86_400_i64, micros in 0..1_000_000_i64) -> IstDateTime {
        let start = Date::from_calendar_date(2026, Month::January, 1).expect("date");
        let date = start.checked_add(Duration::days(days)).expect("date");
        let time = Time::MIDNIGHT + Duration::seconds(seconds) + Duration::microseconds(micros);
        IstDateTime::new(date, time)
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// After a fire, the next is strictly later; from "now", it is no
    /// earlier; and a fire time is its own next fire.
    #[test]
    fn next_fire_moves_forward(trigger in trigger(), now in instant()) {
        if let Some(fire) = trigger.next_fire(None, now) {
            prop_assert!(fire >= now);
            prop_assert_eq!(trigger.next_fire(None, fire), Some(fire));
            if let Some(next) = trigger.next_fire(Some(fire), fire) {
                prop_assert!(next > fire);
            }
            if let Some(later) = trigger.next_fire(Some(fire), now.max(fire)) {
                prop_assert!(later > fire);
            }
        }
    }

    /// Reading a trigger's own expressions back gives the same trigger.
    #[test]
    fn parsing_is_idempotent(trigger in trigger()) {
        let given = trigger.given();
        let borrowed: Vec<(CronField, &str)> =
            given.iter().map(|(field, text)| (*field, text.as_str())).collect();
        let again = CronTrigger::new(&borrowed).expect("its own expressions read");
        prop_assert_eq!(again.expression(), trigger.expression());
        prop_assert_eq!(again, trigger);
    }

    /// A gated fire always lands where the gate lets it through, and never
    /// before "now".
    #[test]
    fn gated_fires_land_in_a_session(
        expr in prop_oneof![
            Just("30 9 * * 1-5"), Just("*/15 * * * *"), Just("0 * * * *"),
            Just("45 15 * * *"), Just("0 18 * * *"), Just("5 23 * * *"),
        ],
        exchange in prop_oneof![
            Just("NSE"), Just("NFO"), Just("MCX"), Just("CDS"), Just("BSE"), Just("DELTA"),
        ],
        now in instant(),
    ) {
        let parts = parse_standard(expr).expect("expr");
        let borrowed: Vec<(CronField, &str)> =
            parts.iter().map(|(field, text)| (*field, text.as_str())).collect();
        let trigger = CronTrigger::new(&borrowed).expect("trigger");
        let calendar = Calendar::default();
        if let Some(fire) = next_gated_fire(&trigger, &calendar, exchange, None, now, 2000) {
            prop_assert!(fire >= now);
            prop_assert!(gate(&calendar, exchange, None, fire).is_ok());
        }
    }
}
