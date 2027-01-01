//! The ready strategies: well-known trading rules as strategy files, to
//! read, copy, change and test.
//!
//! Each says in its first lines how it works and when it loses, and has a few
//! versions fixed before any was tested. None is said to make money:
//! [`proof`](crate::proof) decides that, and a strategy that fails its checks
//! is shown with its loss, not left out.

use flinttrade_strategy::code;
use flinttrade_strategy::file::{SettingKind, SettingValue, StrategyFile};

use crate::playbooks::{Playbook, simple_rule};
use crate::proof::CheckKind;

mod results;

/// What starts the two parts of a ready strategy's comment.
const WORKS: &str = "How it works: ";
const LOSES: &str = "When it loses: ";

/// The settings that make one version, by name.
type Changes = &'static [(&'static str, f64)];

/// One ready strategy.
#[derive(Debug, Clone, Copy)]
pub struct Ready {
    /// Its name in the record of tries and in answers; it never changes.
    pub code: &'static str,
    text: &'static str,
    versions: &'static [Changes],
}

/// What the ready strategies were tested on.
#[derive(Debug, Clone, Copy)]
pub struct TestedOn {
    /// The first and last day of the later dates, as `2023-01-11`.
    pub from: &'static str,
    /// See `from`.
    pub to: &'static str,
    /// The NSE shares, chosen before the test.
    pub shares: &'static [&'static str],
    /// Rupees for each share.
    pub money_each: u32,
}

/// The test behind every [`Tested`]: earlier months chose the version, later
/// months were counted, with a broker's published charges and a worse price
/// on each fill. 2026 was not looked at.
pub const TESTED_ON: TestedOn = TestedOn {
    from: "2023-01-11",
    to: "2025-12-31",
    shares: &[
        "ASIANPAINT",
        "AXISBANK",
        "BAJFINANCE",
        "BHARTIARTL",
        "HCLTECH",
        "HDFCBANK",
        "HINDUNILVR",
        "ICICIBANK",
        "INFY",
        "ITC",
        "KOTAKBANK",
        "LT",
        "RELIANCE",
        "SBIN",
        "TCS",
    ],
    money_each: 100_000,
};

/// What came of testing one ready strategy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tested {
    /// The strategy's [`code`](Ready::code).
    pub code: &'static str,
    /// The [`mark`](Ready::mark) of the rules that were tested.
    pub rules: u64,
    /// Trades on the later dates.
    pub trades: u32,
    /// Rupees made or lost after every cost.
    pub net: i64,
    /// The same for the simple rule: holding the shares, or for a strategy
    /// that closes each day, buying each morning and selling that afternoon.
    pub simple: i64,
    /// Whether it did better than the simple rule by more than luck explains.
    pub beats_simple: bool,
    /// The part of a thousand random sets of entries that did better.
    pub random_did_better: f64,
    /// How likely luck alone explains it, before counting the other tries.
    pub luck: f64,
    /// The checks it failed; none when it passed.
    pub failed: &'static [CheckKind],
}

macro_rules! ready {
    ($code:literal, [$(&[$(($name:literal, $value:expr)),+]),+]) => {
        Ready {
            code: $code,
            text: include_str!(concat!("../playbooks/ready/", $code, ".txt")),
            versions: &[$(&[$(($name, $value)),+]),+],
        }
    };
}

/// Every ready strategy: trends, momentum, returns to the average,
/// volatility, volume, candle shapes, then those that close the same day.
pub const READY: &[Ready] = &[
    ready!(
        "average_cross",
        [
            &[("fast", 10.0), ("slow", 30.0)],
            &[("fast", 20.0), ("slow", 50.0)],
            &[("fast", 50.0), ("slow", 200.0)]
        ]
    ),
    ready!(
        "ema_cross",
        [
            &[("fast", 9.0), ("slow", 21.0)],
            &[("fast", 12.0), ("slow", 50.0)],
            &[("fast", 20.0), ("slow", 100.0)]
        ]
    ),
    ready!(
        "triple_average",
        [
            &[("fast", 5.0), ("middle", 20.0), ("slow", 50.0)],
            &[("fast", 10.0), ("middle", 30.0), ("slow", 100.0)],
            &[("fast", 20.0), ("middle", 50.0), ("slow", 200.0)]
        ]
    ),
    ready!(
        "hull_turn",
        [&[("days", 16.0)], &[("days", 30.0)], &[("days", 60.0)]]
    ),
    ready!(
        "volume_average_cross",
        [&[("days", 20.0)], &[("days", 50.0)], &[("days", 100.0)]]
    ),
    ready!(
        "supertrend_follow",
        [&[("width", 2.0)], &[("width", 3.0)], &[("width", 4.0)]]
    ),
    ready!(
        "double_supertrend",
        [
            &[("close_width", 2.0), ("wide_width", 4.0)],
            &[("close_width", 3.0), ("wide_width", 5.0)]
        ]
    ),
    ready!(
        "supertrend_average",
        [&[("days", 20.0)], &[("days", 50.0)], &[("days", 100.0)]]
    ),
    ready!(
        "macd_cross",
        [
            &[("fast", 12.0), ("slow", 26.0)],
            &[("fast", 20.0), ("slow", 50.0)],
            &[("fast", 5.0), ("slow", 35.0)]
        ]
    ),
    ready!(
        "adx_trend",
        [
            &[("strength", 15.0)],
            &[("strength", 20.0)],
            &[("strength", 25.0)]
        ]
    ),
    ready!(
        "parabolic_sar",
        [&[("step", 0.01)], &[("step", 0.02)], &[("step", 0.03)]]
    ),
    ready!(
        "donchian_breakout",
        [
            &[("days_in", 20.0), ("days_out", 10.0)],
            &[("days_in", 55.0), ("days_out", 20.0)],
            &[("days_in", 100.0), ("days_out", 50.0)]
        ]
    ),
    ready!(
        "keltner_breakout",
        [&[("width", 1.0)], &[("width", 1.5)], &[("width", 2.0)]]
    ),
    ready!(
        "ichimoku_cloud",
        [
            &[("fast", 9.0), ("slow", 26.0)],
            &[("fast", 20.0), ("slow", 60.0)]
        ]
    ),
    ready!(
        "heikin_ashi_run",
        [&[("run", 2.0)], &[("run", 3.0)], &[("run", 5.0)]]
    ),
    ready!(
        "ema_cross_supertrend",
        [
            &[("fast", 5.0), ("slow", 20.0)],
            &[("fast", 10.0), ("slow", 30.0)],
            &[("fast", 20.0), ("slow", 50.0)]
        ]
    ),
    ready!(
        "rsi_strength",
        [
            &[("strong", 55.0)],
            &[("strong", 60.0)],
            &[("strong", 65.0)]
        ]
    ),
    ready!(
        "rate_of_change",
        [&[("days", 20.0)], &[("days", 60.0)], &[("days", 120.0)]]
    ),
    ready!(
        "cci_breakout",
        [&[("days", 20.0)], &[("days", 40.0)], &[("days", 60.0)]]
    ),
    ready!(
        "laguerre_rsi",
        [&[("smooth", 0.5)], &[("smooth", 0.7)], &[("smooth", 0.8)]]
    ),
    ready!(
        "elder_impulse",
        [&[("days", 13.0)], &[("days", 26.0)], &[("days", 50.0)]]
    ),
    ready!(
        "triple_screen",
        [
            &[("low_mark", 30.0)],
            &[("low_mark", 40.0)],
            &[("low_mark", 50.0)]
        ]
    ),
    ready!(
        "rsi_and_macd",
        [
            &[("low_mark", 35.0)],
            &[("low_mark", 40.0)],
            &[("low_mark", 45.0)]
        ]
    ),
    ready!(
        "rsi_divergence",
        [&[("days", 20.0)], &[("days", 40.0)], &[("days", 60.0)]]
    ),
    ready!(
        "macd_divergence",
        [&[("days", 20.0)], &[("days", 40.0)], &[("days", 60.0)]]
    ),
    ready!(
        "volume_divergence",
        [&[("days", 20.0)], &[("days", 40.0)], &[("days", 60.0)]]
    ),
    ready!(
        "bollinger_return",
        [&[("width", 1.5)], &[("width", 2.0)], &[("width", 2.5)]]
    ),
    ready!(
        "rsi_dip",
        [
            &[("low_mark", 10.0)],
            &[("low_mark", 20.0)],
            &[("low_mark", 30.0)]
        ]
    ),
    ready!(
        "rsi_return",
        [
            &[("low_mark", 30.0)],
            &[("low_mark", 35.0)],
            &[("low_mark", 40.0)]
        ]
    ),
    ready!(
        "stochastic_return",
        [&[("days", 9.0)], &[("days", 14.0)], &[("days", 21.0)]]
    ),
    ready!(
        "williams_return",
        [&[("days", 10.0)], &[("days", 14.0)], &[("days", 28.0)]]
    ),
    ready!(
        "keltner_return",
        [&[("width", 1.5)], &[("width", 2.0)], &[("width", 2.5)]]
    ),
    ready!(
        "envelope_return",
        [
            &[("percent", 3.0)],
            &[("percent", 4.0)],
            &[("percent", 6.0)]
        ]
    ),
    ready!(
        "range_breakout",
        [&[("size", 0.75)], &[("size", 1.0)], &[("size", 1.5)]]
    ),
    ready!(
        "squeeze_breakout",
        [&[("quiet", 10.0)], &[("quiet", 20.0)], &[("quiet", 30.0)]]
    ),
    ready!(
        "wide_day",
        [&[("size", 1.5)], &[("size", 2.0)], &[("size", 2.5)]]
    ),
    ready!(
        "tightening_breakout",
        [&[("days", 5.0)], &[("days", 10.0)], &[("days", 15.0)]]
    ),
    ready!(
        "calm_trend",
        [&[("most", 38.0)], &[("most", 45.0)], &[("most", 50.0)]]
    ),
    ready!(
        "volume_breakout",
        [&[("busy", 1.5)], &[("busy", 2.0)], &[("busy", 3.0)]]
    ),
    ready!(
        "volume_trend",
        [&[("days", 20.0)], &[("days", 40.0)], &[("days", 60.0)]]
    ),
    ready!(
        "engulfing_candle",
        [&[("hold", 3.0)], &[("hold", 5.0)], &[("hold", 10.0)]]
    ),
    ready!(
        "hammer_candle",
        [&[("hold", 3.0)], &[("hold", 5.0)], &[("hold", 10.0)]]
    ),
    ready!(
        "doji_candle",
        [&[("hold", 3.0)], &[("hold", 5.0)], &[("hold", 10.0)]]
    ),
    ready!(
        "morning_star",
        [&[("hold", 3.0)], &[("hold", 5.0)], &[("hold", 10.0)]]
    ),
    ready!(
        "three_soldiers",
        [&[("hold", 3.0)], &[("hold", 5.0)], &[("hold", 10.0)]]
    ),
    ready!(
        "first_candle",
        [&[("target", 0.0)], &[("target", 1.0)], &[("target", 2.0)]]
    ),
    ready!(
        "opening_range_atr",
        [&[("reward", 2.0)], &[("reward", 4.0)], &[("reward", 8.0)]]
    ),
    ready!(
        "gap_fill",
        [&[("gap", 0.5)], &[("gap", 1.0)], &[("gap", 2.0)]]
    ),
    ready!(
        "vwap_cross",
        [
            &[("distance", 0.1)],
            &[("distance", 0.3)],
            &[("distance", 0.5)]
        ]
    ),
    ready!(
        "vwap_bounce",
        [&[("busy", 1.25)], &[("busy", 1.5)], &[("busy", 2.0)]]
    ),
    ready!(
        "vwap_return",
        [
            &[("percent", 0.75)],
            &[("percent", 1.0)],
            &[("percent", 1.5)]
        ]
    ),
    ready!(
        "pivot_return",
        [
            &[("stop_part", 0.5)],
            &[("stop_part", 1.0)],
            &[("stop_part", 1.5)]
        ]
    ),
    ready!(
        "yesterday_breakout",
        [
            &[("stop_ranges", 3.0)],
            &[("stop_ranges", 5.0)],
            &[("stop_ranges", 8.0)]
        ]
    ),
    ready!(
        "larger_trend_rsi",
        [
            &[("strong", 55.0)],
            &[("strong", 60.0)],
            &[("strong", 65.0)]
        ]
    ),
    ready!(
        "three_supertrends",
        [&[("width", 2.0)], &[("width", 3.0)], &[("width", 4.0)]]
    ),
    ready!("burst", [&[("run", 3.0)], &[("run", 4.0)], &[("run", 5.0)]]),
];

impl Ready {
    /// The one called `code`.
    #[must_use]
    pub fn find(code: &str) -> Option<&'static Self> {
        READY.iter().find(|ready| ready.code == code)
    }

    /// Its text in the code view, comments included.
    #[must_use]
    pub const fn text(&self) -> &'static str {
        self.text
    }

    /// What came of its test, a loss included.
    ///
    /// # Panics
    ///
    /// Never: a test reads the result of each.
    #[must_use]
    pub fn tested(&self) -> &'static Tested {
        let mut results = results::RESULTS.iter();
        let found = results.find(|tested| tested.code == self.code);
        found.expect("each ready strategy has a result")
    }

    /// A number made from its text (FNV-1a), to notice a change of its rules
    /// after the test.
    #[must_use]
    pub fn mark(&self) -> u64 {
        self.text.bytes().fold(0xcbf2_9ce4_8422_2325, |mark, byte| {
            (mark ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// The strategy as it is copied to the user's own.
    ///
    /// # Panics
    ///
    /// Never: the files are part of the program and a test reads them.
    #[must_use]
    pub fn file(&self) -> StrategyFile {
        code::read(self.text).expect("a ready strategy reads")
    }

    /// How it works, in a few plain sentences.
    #[must_use]
    pub fn works(&self) -> String {
        self.said(WORKS)
    }

    /// When it loses, in a plain sentence.
    #[must_use]
    pub fn loses(&self) -> String {
        self.said(LOSES)
    }

    /// The comment lines from `start` to the next part.
    fn said(&self, start: &str) -> String {
        let mut words = Vec::new();
        let mut inside = false;
        for line in self.text.lines().map_while(|line| line.strip_prefix("# ")) {
            let part = line.strip_prefix(start);
            if part.is_some() || line.starts_with(WORKS) || line.starts_with(LOSES) {
                inside = part.is_some();
            }
            if inside {
                words.push(part.unwrap_or(line));
            }
        }
        words.join(" ")
    }

    /// Its versions and the simple rule to beat, ready to test.
    ///
    /// # Panics
    ///
    /// Never: the settings are part of the program and a test makes them.
    #[must_use]
    pub fn playbook(&self) -> Playbook {
        let file = self.file();
        let versions = self
            .versions
            .iter()
            .map(|changes| version(&file, changes))
            .collect();
        Playbook {
            name: self.code,
            versions,
            simple: simple_rule(file.prices.holding, file.prices.candle),
        }
    }
}

/// One version and its name, such as `fast 20, slow 50`.
fn version(file: &StrategyFile, changes: Changes) -> (String, StrategyFile) {
    let mut changed = file.clone();
    let mut names = Vec::new();
    for &(name, value) in changes {
        let setting = file.settings.iter().find(|setting| setting.name == name);
        let setting = setting.expect("a setting of the file");
        let value = match setting.kind {
            #[expect(clippy::cast_possible_truncation, reason = "small whole numbers")]
            SettingKind::Whole { .. } => SettingValue::Whole(value as i64),
            _ => SettingValue::Number(value),
        };
        changed = changed
            .with_setting(name, &value)
            .expect("a value the setting takes");
        names.push(format!("{} {}", name.replace('_', " "), shown(&value)));
    }
    (names.join(", "), changed)
}

fn shown(value: &SettingValue) -> String {
    match value {
        SettingValue::Whole(value) => value.to_string(),
        SettingValue::Number(value) => value.to_string(),
        _ => String::new(),
    }
}
