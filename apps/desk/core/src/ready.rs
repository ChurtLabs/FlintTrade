//! The ready strategies on the desk: what a copy of one is saved as, which
//! are listed, and whether a saved strategy is one that failed its test.

use flinttrade_core::Decimal;
use flinttrade_strategy::{StrategyFile, code};
use flinttrade_view::en_in;
use flinttrade_view::ready::{Ready, ReadyStrategies};
use flinttrade_view::words::ready as w;

/// Which of them are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kept {
    /// Every one.
    #[default]
    All,
    /// Those held for days.
    Days,
    /// Those closed the same day.
    SameDay,
}

impl Kept {
    /// Each, with its words.
    pub const EVERY: [(Self, &str); 3] = [
        (Self::All, w::ALL),
        (Self::Days, w::FOR_DAYS),
        (Self::SameDay, w::SAME_DAY),
    ];
}

/// Those to list, in the engine's order, which says nothing of how they did.
#[must_use]
pub fn listed(all: &ReadyStrategies, kept: Kept, hide_failed: bool) -> Vec<&Ready> {
    all.strategies
        .iter()
        .filter(|ready| match kept {
            Kept::All => true,
            Kept::Days => !ready.closes_each_day,
            Kept::SameDay => ready.closes_each_day,
        })
        .filter(|ready| ready.result.passed || !hide_failed)
        .collect()
}

/// A ready strategy as a strategy file; none when this desk can't read its
/// rules.
#[must_use]
pub fn file(ready: &Ready) -> Option<StrategyFile> {
    code::read(&ready.text).ok()
}

/// Its rules as they are typed, without the lines at the top that only say
/// how it works: the page says that itself.
#[must_use]
pub fn rules(ready: &Ready) -> &str {
    let mut rest = ready.text.trim();
    while rest.starts_with('#') {
        rest = rest
            .split_once('\n')
            .map_or("", |(_, rest)| rest)
            .trim_start();
    }
    rest
}

/// `words` with its first letter a capital.
#[must_use]
pub fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// Rupees with their sign, and nothing after the point.
#[must_use]
pub fn rupees(value: i64) -> String {
    en_in::rupees(Decimal::from(value), 0)
}

/// What to say before `saved` is started, when it is a ready strategy that
/// failed its test or began as one.
#[must_use]
pub fn before_start(all: &ReadyStrategies, saved: &StrategyFile) -> Option<String> {
    let same = |ready: &&Ready| {
        file(ready).is_some_and(|mut file| {
            file.name.clone_from(&saved.name);
            file == *saved
        })
    };
    let known = all.strategies.iter().find(same);
    if let Some(ready) = known {
        return (!ready.result.passed)
            .then(|| w::starting_failed(&rupees(ready.result.net), &rupees(ready.result.simple)));
    }
    all.strategies
        .iter()
        .find(|ready| ready.name == saved.name && !ready.result.passed)
        .map(|ready| w::starting_changed(&ready.name))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const TEXT: &str = r#"strategy("RSI dip", candle="1d", holding="overnight")

days = setting(3, min=2, max=14, step=1, label="Days measured")

strength = rsi(close, days)

def on_candle():
    if position == 0 and strength < 20:
        buy(equity_percent=95)
    elif position > 0 and strength > 60:
        close_position()
"#;

    fn ready() -> ReadyStrategies {
        serde_json::from_value(serde_json::json!({
            "tested_on": {"from": "2023-01-11", "to": "2025-12-31", "shares": ["ITC"], "money_each": 100_000},
            "strategies": [
                {"code": "rsi_dip", "name": "RSI dip", "works": "A dip.", "loses": "A fall.",
                 "candle": "1d", "closes_each_day": false, "text": TEXT,
                 "result": {"passed": false, "failed": ["random_entries"], "trades": 180,
                            "net": 329_820, "simple": 508_879, "beats_simple": false,
                            "random_did_better": 0.994}},
                {"code": "gap", "name": "Gap", "works": "", "loses": "", "candle": "5m",
                 "closes_each_day": true, "text": "not a strategy",
                 "result": {"passed": true, "failed": [], "trades": 1, "net": 1, "simple": 0,
                            "beats_simple": true, "random_did_better": 0.0}}
            ]
        }))
        .expect("reads")
    }

    fn codes(kept: Kept, hide: bool) -> Vec<String> {
        let all = ready();
        listed(&all, kept, hide)
            .into_iter()
            .map(|r| r.code.clone())
            .collect()
    }

    #[::core::prelude::v1::test]
    fn the_failed_ones_are_listed_until_they_are_hidden() {
        assert_eq!(codes(Kept::All, false), ["rsi_dip", "gap"]);
        assert_eq!(codes(Kept::All, true), ["gap"]);
        assert_eq!(codes(Kept::Days, false), ["rsi_dip"]);
        assert!(codes(Kept::Days, true).is_empty());
        assert_eq!(codes(Kept::SameDay, false), ["gap"]);
    }

    #[::core::prelude::v1::test]
    fn a_start_says_what_became_of_the_ready_strategy_it_is() {
        let all = ready();
        let mut saved = file(&all.strategies[0]).expect("reads");
        let said = before_start(&all, &saved).expect("it failed");
        assert!(
            said.contains("₹3,29,820") && said.contains("₹5,08,879"),
            "{said}"
        );
        // The same rules under another name.
        saved.name = "Mine".to_owned();
        assert!(before_start(&all, &saved).is_some());
        // Changed, it is only said where it came from.
        saved.prices.candle = flinttrade_strategy::file::CandleSize::Minutes(5);
        assert_eq!(before_start(&all, &saved), None);
        saved.name = "RSI dip".to_owned();
        assert_eq!(
            before_start(&all, &saved),
            Some(w::starting_changed("RSI dip"))
        );
    }

    #[::core::prelude::v1::test]
    fn the_rules_start_where_the_strategy_does() {
        let mut first = ready().strategies.swap_remove(0);
        first.text = format!("# How it works: a dip.\n# Twice.\n\n{TEXT}");
        assert_eq!(rules(&first), TEXT.trim());
        first.text = "# only this".to_owned();
        assert_eq!(rules(&first), "");
        assert_eq!(sentence("three averages. Up"), "Three averages. Up");
        assert_eq!(sentence(""), "");
    }

    #[::core::prelude::v1::test]
    fn rules_this_desk_cannot_read_make_no_copy() {
        assert!(file(&ready().strategies[1]).is_none());
    }
}
