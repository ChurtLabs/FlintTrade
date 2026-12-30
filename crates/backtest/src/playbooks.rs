//! Example playbooks: one tested set of trading rules each, as a strategy
//! file with the versions to try and the simple rule to beat.
//!
//! They are open examples to read, change and test. None of them is said to
//! make money: [`proof`](crate::proof) decides that, on the user's own data,
//! and a playbook that fails its checks is not to be traded.

use flinttrade_strategy::code;
use flinttrade_strategy::file::{CandleSize, Clock, Holding, SettingValue, StrategyFile};

/// One idea for trading, ready to test.
#[derive(Debug, Clone, PartialEq)]
pub struct Playbook {
    /// Its name in the record of tries.
    pub name: &'static str,
    /// Every version to try, by name. They are fixed here so that none is
    /// added after a look at the results.
    pub versions: Vec<(String, StrategyFile)>,
    /// The simple rule it must beat.
    pub simple: StrategyFile,
}

/// The opening range breakout on five-minute candles of the NSE cash market:
/// three lengths of the range, each held for the day or with a target.
///
/// # Panics
///
/// Never: its files are part of the program and a test reads them.
#[must_use]
pub fn opening_range() -> Playbook {
    let file = built_in(include_str!("../playbooks/opening_range.txt"));
    let mut versions = Vec::new();
    for end in ["09:30", "09:45", "10:15"] {
        for target in [0, 2] {
            let mut name = format!("until {end}");
            if target > 0 {
                name.push_str(&format!(", target {target} ranges"));
            }
            let end = Clock::from_code(end).expect("a time of day");
            let version = file
                .with_setting("range_end", &SettingValue::Clock(end))
                .and_then(|file| file.with_setting("target_ranges", &SettingValue::Whole(target)))
                .expect("a setting of the file");
            versions.push((name, version));
        }
    }
    Playbook {
        name: "opening range breakout",
        versions,
        simple: built_in(include_str!("../playbooks/hold_the_day.txt")),
    }
}

/// Trend following on daily prices, held overnight, on five-minute candles of
/// the NSE cash market: three lengths of the average.
///
/// # Panics
///
/// Never: its files are part of the program and a test reads them.
#[must_use]
pub fn daily_trend() -> Playbook {
    let file = built_in(include_str!("../playbooks/daily_trend.txt"));
    let versions = [20, 50, 100]
        .map(|days| {
            let version = file
                .with_setting("days", &SettingValue::Whole(days))
                .expect("a setting of the file");
            (format!("{days} days"), version)
        })
        .into();
    Playbook {
        name: "daily trend",
        versions,
        simple: built_in(include_str!("../playbooks/buy_and_hold.txt")),
    }
}

/// The simple rule that any strategy on candles of `candle` must beat: buy the
/// first candle of the day and hold until the square-off, or for one that
/// stays overnight, buy once and keep it.
///
/// # Panics
///
/// Never: its files are part of the program and a test reads them.
#[must_use]
pub fn simple_rule(holding: Holding, candle: CandleSize) -> StrategyFile {
    let mut file = built_in(match holding {
        Holding::Intraday => include_str!("../playbooks/hold_the_day.txt"),
        Holding::Overnight => include_str!("../playbooks/buy_and_hold.txt"),
    });
    file.prices.candle = candle;
    // The first candle may be longer than the entry time of the file allows.
    file.exits.last_entry = None;
    file
}

fn built_in(text: &str) -> StrategyFile {
    code::read(text).expect("a built-in playbook reads")
}
