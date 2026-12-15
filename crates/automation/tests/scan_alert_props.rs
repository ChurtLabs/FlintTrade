//! Property tests for scan alerts: which matches are new after the cooldown,
//! when an alert is due, the definition's round trip and the notification's
//! text.

use proptest::prelude::*;
use serde_json::json;

use flinttrade_automation::scan_alert::{
    self, AlertSpec, MAX_SHOWN, MatchLine, Notified, is_due, new_matches,
};
use flinttrade_core::ist::IstDateTime;

const MINUTE: i64 = 60_000;
const UNIVERSES: &[&str] = &["nifty50", "niftybank", "nifty200", "all_fno"];
const SYMBOLS: &[&str] = &[
    "RELIANCE",
    "TCS",
    "INFY",
    "SBIN",
    "M&M",
    "BAJAJ-AUTO",
    "ITC",
];

fn symbol() -> impl Strategy<Value = &'static str> {
    prop::sample::select(SYMBOLS)
}

/// A moment in 2026, in milliseconds.
fn moment() -> impl Strategy<Value = i64> {
    1_767_225_600_000_i64..1_798_761_600_000
}

proptest! {
    #[test]
    fn new_matches_are_ordered_distinct_and_from_the_run(
        matched in prop::collection::vec(symbol(), 0..20),
        previous in prop::collection::vec((symbol(), -3000_i64..3000), 0..20),
        cooldown in 1_u32..1441,
        now in moment(),
    ) {
        let previous: Vec<Notified<'_>> = previous
            .iter()
            .map(|(s, back)| Notified { symbol: s, at_ms: now - back * MINUTE })
            .collect();
        let fresh = new_matches(&matched, &previous, cooldown, now);
        prop_assert!(fresh.windows(2).all(|w| w[0] < w[1]));
        let mut names: Vec<&str> = fresh.iter().map(|&i| matched[i]).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        prop_assert_eq!(names.len(), count);
        for &i in &fresh {
            // Each symbol at its first position only.
            prop_assert!(!matched[..i].contains(&matched[i]));
        }
        // A symbol that never notified is always new.
        for (i, s) in matched.iter().enumerate() {
            let first = !matched[..i].contains(s);
            if first && previous.iter().all(|p| p.symbol != *s) {
                prop_assert!(fresh.contains(&i));
            }
        }
    }

    #[test]
    fn a_symbol_is_new_exactly_when_its_last_notice_is_a_cooldown_old(
        back_ms in -10_000_000_i64..200_000_000,
        cooldown in 1_u32..1441,
        now in moment(),
    ) {
        let previous = [Notified { symbol: "TCS", at_ms: now - back_ms }];
        let fresh = !new_matches(&["TCS"], &previous, cooldown, now).is_empty();
        prop_assert_eq!(fresh, back_ms >= i64::from(cooldown) * MINUTE);
    }

    #[test]
    fn notifying_quietens_the_symbols_until_the_cooldown_passes(
        matched in prop::collection::vec(symbol(), 1..20),
        cooldown in 1_u32..1441,
        now in moment(),
        later in 0_i64..3000,
    ) {
        let fresh = new_matches(&matched, &[], cooldown, now);
        let recorded: Vec<Notified<'_>> = fresh
            .iter()
            .map(|&i| Notified { symbol: matched[i], at_ms: now })
            .collect();
        let then = now + later * MINUTE;
        let again = new_matches(&matched, &recorded, cooldown, then);
        if later < i64::from(cooldown) {
            prop_assert!(again.is_empty());
        } else {
            prop_assert_eq!(again, fresh);
        }
    }

    #[test]
    fn a_longer_cooldown_never_notifies_more(
        matched in prop::collection::vec(symbol(), 0..20),
        previous in prop::collection::vec((symbol(), 0_i64..3000), 0..20),
        short in 1_u32..720,
        extra in 0_u32..720,
        now in moment(),
    ) {
        let previous: Vec<Notified<'_>> = previous
            .iter()
            .map(|(s, back)| Notified { symbol: s, at_ms: now - back * MINUTE })
            .collect();
        let loose = new_matches(&matched, &previous, short, now);
        let strict = new_matches(&matched, &previous, short + extra, now);
        prop_assert!(strict.iter().all(|i| loose.contains(i)));
    }

    #[test]
    fn an_alert_runs_once_in_each_window(
        every in 5_u32..61,
        start in moment(),
        ticks in 1_usize..400,
    ) {
        // The job ticks once a minute, a few seconds either side; the alert
        // runs on the first tick of each window and on no other.
        let mut last: Option<i64> = None;
        let mut runs = Vec::new();
        for tick in 0..ticks {
            let tick = i64::try_from(tick).unwrap();
            let jitter = (tick * 7_919) % 9_000;
            let now = (start / MINUTE + tick) * MINUTE + jitter;
            if is_due(every, last, now) {
                runs.push(now / MINUTE);
                last = Some(now);
            }
        }
        prop_assert!(runs.windows(2).all(|w| w[1] - w[0] == i64::from(every)));
        let expected = (ticks - 1) / usize::try_from(every).unwrap() + 1;
        prop_assert_eq!(runs.len(), expected);
    }

    #[test]
    fn a_valid_definition_reads_back_unchanged(
        name in "[A-Za-z][A-Za-z0-9 ]{0,40}",
        threshold in -1000.0_f64..1000.0,
        symbols in prop::collection::vec(symbol(), 1..7),
        every in 5_u32..61,
        cooldown in 1_u32..1441,
        bse in any::<bool>(),
    ) {
        let body = json!({
            "name": name,
            "conditions": [
                {"indicator": "rsi", "operator": "above", "value": threshold, "params": {"period": 14}},
                {"indicator": "near_support", "operator": "below", "value": [22400, 1.5]},
            ],
            "universe": "custom",
            "symbols": symbols,
            "exchange": if bse { "BSE" } else { "NSE" },
            "every_minutes": every,
            "cooldown_minutes": cooldown,
        });
        let spec = scan_alert::validate(&body, UNIVERSES).expect("valid").spec;
        prop_assert_eq!(spec.name.as_str(), name.trim());
        let text = serde_json::to_string(&spec).expect("json");
        let back: AlertSpec = serde_json::from_str(&text).expect("read back");
        prop_assert_eq!(&back, &spec);
        let again = scan_alert::validate(&serde_json::from_str(&text).expect("value"), UNIVERSES)
            .expect("still valid")
            .spec;
        prop_assert_eq!(again, spec);
    }

    #[test]
    fn the_body_names_each_shown_match_and_counts_the_rest(
        picks in prop::collection::vec((symbol(), 1.0_f64..500_000.0, -20.0_f64..20.0), 1..15),
        millis in moment(),
    ) {
        let lines: Vec<MatchLine<'_>> = picks
            .iter()
            .map(|(s, ltp, change)| MatchLine { symbol: s, ltp: *ltp, change_pct: *change })
            .collect();
        let at = IstDateTime::from_unix_millis(millis).expect("in range");
        let text = scan_alert::body(&lines, at);
        prop_assert!(!text.contains('\n') && !text.contains('\t'));
        let when = format!("{:02}:{:02} IST", at.time().hour(), at.time().minute());
        prop_assert!(text.contains(&when), "{}", text);
        prop_assert_eq!(text.matches('₹').count(), lines.len().min(MAX_SHOWN));
        if lines.len() > MAX_SHOWN {
            let more = format!(" and {} more.", lines.len() - MAX_SHOWN);
            prop_assert!(text.ends_with(&more), "{}", text);
        }
    }
}
