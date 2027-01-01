//! Overnight testing: the form that sets it up, and what its report says.
//!
//! The engine tests saved strategies on past prices while the markets are
//! closed. A version that passed is not in use: only the user puts one to
//! use, so nothing here offers to.

use flinttrade_core::Decimal;
use flinttrade_core::orders::brokerage;
use flinttrade_view::en_in;
use flinttrade_view::engine::{
    OvernightEnding, OvernightFinding, OvernightReport, OvernightSettings, TestRefusal,
};
use flinttrade_view::words::{overnight as w, upkeep};
use time::{Time, macros::time};

/// The most shares and strategies of one night.
pub const MOST_SHARES: usize = 20;
/// See [`MOST_SHARES`].
pub const MOST_STRATEGIES: usize = 10;
/// The run may not start before the shares' markets have closed.
const EARLIEST: Time = time!(16:00);
/// What a saved strategy's idea is named, before its number.
const SAVED: &str = "saved strategy ";
/// What comes before it where AI chose which of its trades to take.
const CHOSEN: &str = "chooser: ";

/// A share to test on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    /// FlintTrade's id: `NSE:INE154A01025`.
    pub instrument: String,
    /// Its code: `ITC`; its ISIN until that is known.
    pub symbol: String,
}

impl Chosen {
    /// The share `instrument`, whose code is not known yet.
    #[must_use]
    pub fn unnamed(instrument: &str) -> Self {
        Self {
            instrument: instrument.to_owned(),
            symbol: isin(instrument).to_owned(),
        }
    }
}

/// The ISIN in FlintTrade's id of a share.
#[must_use]
pub fn isin(instrument: &str) -> &str {
    instrument
        .split_once(':')
        .map_or(instrument, |(_, isin)| isin)
}

/// The brokers whose published charges can be counted: the engine's name,
/// and ours.
#[must_use]
pub fn brokers() -> Vec<(&'static str, &'static str)> {
    upkeep::BROKERS
        .into_iter()
        // It trades no shares.
        .filter(|(code, _)| *code != "delta")
        .filter(|(code, _)| brokerage::plans(code).is_ok_and(|plans| !plans.is_empty()))
        .collect()
}

/// What is filled in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    /// The strategies, by number.
    pub strategies: Vec<i64>,
    /// Whether the forecast is tested too.
    pub forecaster: bool,
    /// The shares.
    pub shares: Vec<Chosen>,
    /// The broker, by the engine's name.
    pub broker: Option<String>,
    /// The money, as written.
    pub money: String,
    /// The user's own part of a share's price in percent, as written.
    pub own: String,
    /// The time it starts, as written.
    pub start: String,
}

impl Form {
    /// The form over `settings`. A strategy no longer among `saved` is left
    /// out, as the engine would refuse it.
    #[must_use]
    pub fn over(settings: &OvernightSettings, saved: &[i64]) -> Self {
        Self {
            strategies: settings
                .strategies
                .iter()
                .copied()
                .filter(|id| saved.contains(id))
                .collect(),
            forecaster: settings.forecaster,
            shares: settings
                .shares
                .iter()
                .map(|id| Chosen::unnamed(id))
                .collect(),
            broker: settings.broker.clone(),
            money: en_in::number(settings.money, settings.money.normalize().scale()),
            own: settings.own_percent.to_string(),
            start: settings.start.clone(),
        }
    }

    /// Takes strategy `id`, or takes it off.
    ///
    /// # Errors
    ///
    /// What to say when there is no room.
    pub fn strategy(&mut self, id: i64) -> Result<(), &'static str> {
        if let Some(at) = self.strategies.iter().position(|had| *had == id) {
            self.strategies.remove(at);
        } else if self.strategies.len() == MOST_STRATEGIES {
            return Err(w::MOST_STRATEGIES);
        } else {
            self.strategies.push(id);
        }
        Ok(())
    }

    /// Takes a share, or takes it off.
    ///
    /// # Errors
    ///
    /// What to say when there is no room.
    pub fn share(&mut self, share: Chosen) -> Result<(), &'static str> {
        let had = |had: &Chosen| had.instrument == share.instrument;
        if let Some(at) = self.shares.iter().position(had) {
            self.shares.remove(at);
        } else if self.shares.len() == MOST_SHARES {
            return Err(w::MOST_SHARES);
        } else {
            self.shares.push(share);
        }
        Ok(())
    }

    /// The settings that turn it on with what is filled in.
    ///
    /// # Errors
    ///
    /// What to say when something is missing or does not read.
    pub fn settings(&self) -> Result<OvernightSettings, &'static str> {
        if self.strategies.is_empty() && !self.forecaster {
            return Err(w::NEEDS_STRATEGY);
        }
        if self.shares.is_empty() {
            return Err(w::NEEDS_SHARE);
        }
        if self.broker.is_none() && !self.strategies.is_empty() {
            return Err(w::NEEDS_BROKER);
        }
        let money = self
            .money
            .replace([',', '\u{20b9}', ' '], "")
            .parse::<Decimal>()
            .ok()
            .filter(|money| *money > Decimal::ZERO)
            .ok_or(w::NEEDS_MONEY)?;
        let own_percent = self
            .own
            .trim()
            .trim_end_matches('%')
            .trim_end()
            .parse()
            .ok()
            .filter(|own| (20..=100).contains(own))
            .ok_or(w::NEEDS_OWN)?;
        let start = clock(&self.start)
            .filter(|start| *start >= EARLIEST)
            .ok_or(w::NEEDS_START)?;
        Ok(OvernightSettings {
            on: true,
            start: format!("{:02}:{:02}", start.hour(), start.minute()),
            shares: self.shares.iter().map(|s| s.instrument.clone()).collect(),
            strategies: self.strategies.clone(),
            forecaster: self.forecaster,
            broker: self.broker.clone(),
            money,
            own_percent,
        })
    }
}

fn clock(text: &str) -> Option<Time> {
    let (hour, minute) = text.trim().split_once(':')?;
    let part = |text: &str| {
        (matches!(text.len(), 1 | 2) && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    };
    Time::from_hms(part(hour)?, part(minute)?, 0).ok()
}

/// The number of the saved strategy an idea is, if it is one.
#[must_use]
pub fn strategy_of(idea: &str) -> Option<i64> {
    let idea = idea.strip_prefix(CHOSEN).unwrap_or(idea);
    idea.strip_prefix(SAVED)?.parse().ok()
}

/// What an idea is called on the page.
#[must_use]
pub fn name(report: &OvernightReport, idea: &str) -> String {
    if let Some(name) = report.names.get(idea) {
        return name.clone();
    }
    if idea.starts_with("forecaster") {
        return w::FORECAST.to_owned();
    }
    idea.to_owned()
}

/// A version in words. The engine names one `as saved (1a2b3c4d)` or by the
/// setting it changed, `days 25 (1a2b3c4d)`.
#[must_use]
pub fn version(name: &str) -> String {
    // A chooser's name ends in the id of the rules whose trades it chooses.
    if let Some((chooser, _)) = name.split_once(", for rules ") {
        return match chooser.split(", budget ").next() {
            Some("wide or calm days") => w::WIDE_OR_CALM.to_owned(),
            Some("Perpetual") => w::LEARNS_TRADES.to_owned(),
            _ => chooser.to_owned(),
        };
    }
    let short = name
        .strip_suffix(')')
        .and_then(|name| name.rsplit_once(" ("))
        .map_or(name, |(short, _)| short);
    if short == "as saved" {
        return w::AS_SAVED.to_owned();
    }
    // The forecasters go by how they are made and how long they train.
    match short.split(", budget ").next() {
        Some("Perpetual, averages") => return w::LEARNS_PAST.to_owned(),
        Some("Perpetual, averages and today") => return w::LEARNS_TODAY.to_owned(),
        _ => {}
    }
    match short.rsplit_once(' ') {
        // Only a version with its id is one of a strategy's settings.
        Some((setting, value)) if short.len() < name.len() => w::changed(setting, value),
        _ => short.to_owned(),
    }
}

/// How well one did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// It passed every check.
    Passed,
    /// It did not.
    Missed,
    /// It could not be tested.
    Broken,
}

/// How a test ended: its mark, the short of it, and the rest.
#[must_use]
pub fn ending(
    ending: &OvernightEnding,
    share: impl Fn(&str) -> String,
) -> (Mark, String, Vec<String>) {
    match ending {
        OvernightEnding::Ready(finding) => (
            Mark::Passed,
            w::passed(finding.checks.len()),
            vec![w::waits(&version(&finding.version))],
        ),
        OvernightEnding::Failed(finding) if never_traded(finding) => (
            Mark::Missed,
            w::NEVER_TRADED.to_owned(),
            vec![w::NEVER_TRADED_DETAIL.to_owned()],
        ),
        OvernightEnding::Failed(finding) => {
            let missed: Vec<&str> = finding
                .checks
                .iter()
                .filter(|(_, passed)| !passed)
                .map(|(check, _)| check.as_str())
                .collect();
            let passed = finding.checks.len() - missed.len();
            let mut more = Vec::new();
            if !missed.is_empty() {
                more.push(w::missed(&missed));
            }
            more.extend(best(finding));
            (Mark::Missed, w::failed(passed, finding.checks.len()), more)
        }
        OvernightEnding::Broken(why) => (
            Mark::Broken,
            w::BROKEN.to_owned(),
            vec![w::broken(&broken(why, share))],
        ),
    }
}

/// Whether the strategy made no trade at all, which the engine tells by its
/// one check.
fn never_traded(finding: &OvernightFinding) -> bool {
    matches!(&finding.checks[..], [(check, false)] if check == "made a trade")
}

fn best(finding: &OvernightFinding) -> Option<String> {
    (!finding.version.is_empty()).then(|| w::best(&version(&finding.version)))
}

/// Why one could not be tested, with the share by its name.
fn broken(why: &str, share: impl Fn(&str) -> String) -> String {
    if let Some((id, code)) = why
        .strip_prefix("the prices of ")
        .and_then(|rest| rest.split_once(" were not read: "))
    {
        return w::no_prices(&share(id), Some(code));
    }
    if let Some(id) = why
        .strip_prefix("there are no prices of ")
        .and_then(|rest| rest.strip_suffix(" for these days"))
    {
        return w::no_prices(&share(id), None);
    }
    sentence(why)
}

/// The engine's words as a sentence.
fn sentence(words: &str) -> String {
    let words = words.trim();
    let mut letters = words.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    let end = if words.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    format!("{}{}{end}", first.unwrap_or_default(), letters.as_str())
}

/// Why a change was refused: the engine's own words where it has them.
#[must_use]
pub fn why(refusal: &TestRefusal) -> String {
    refusal
        .message
        .as_deref()
        .filter(|message| !message.trim().is_empty())
        .map_or_else(|| w::refused(&refusal.error).to_owned(), sentence)
}

/// How many passed, did not pass and were not tested in a night.
#[must_use]
pub fn count(report: &OvernightReport) -> (usize, usize, usize) {
    let mut counts = (0, 0, report.left.len());
    for tested in &report.tested {
        match tested.ending {
            OvernightEnding::Ready(_) => counts.0 += 1,
            OvernightEnding::Failed(_) => counts.1 += 1,
            OvernightEnding::Broken(_) => counts.2 += 1,
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> OvernightSettings {
        serde_json::from_str(
            r#"{"on":false,"start":"18:00","shares":["NSE:INE154A01025"],"strategies":[3,9],
                "forecaster":false,"broker":"zerodha","money":"100000"}"#,
        )
        .expect("reads")
    }

    #[::core::prelude::v1::test]
    fn a_filled_form_turns_it_on_and_drops_a_removed_strategy() {
        let form = Form::over(&settings(), &[3, 4]);
        assert_eq!(form.shares[0].symbol, "INE154A01025");
        assert_eq!(form.money, "1,00,000");
        let sent = form.settings().expect("complete");
        assert_eq!(
            serde_json::json!(sent),
            serde_json::json!({
                "on": true, "start": "18:00", "shares": ["NSE:INE154A01025"],
                "strategies": [3], "forecaster": false, "broker": "zerodha",
                "money": "100000", "own_percent": 100,
            })
        );
    }

    #[::core::prelude::v1::test]
    fn what_is_missing_is_said_before_anything_is_sent() {
        let full = || Form::over(&settings(), &[3]);
        let told = |change: fn(&mut Form)| {
            let mut form = full();
            change(&mut form);
            form.settings().map(|s| (s.start, s.money.to_string()))
        };
        assert_eq!(told(|f| f.strategies.clear()), Err(w::NEEDS_STRATEGY));
        assert_eq!(told(|f| f.shares.clear()), Err(w::NEEDS_SHARE));
        assert_eq!(told(|f| f.broker = None), Err(w::NEEDS_BROKER));
        for money in ["", "0", "-5", "lots"] {
            let form = Form {
                money: money.into(),
                ..full()
            };
            assert_eq!(form.settings(), Err(w::NEEDS_MONEY), "{money}");
        }
        for own in ["", "19", "101", "-25", "half"] {
            let form = Form {
                own: own.into(),
                ..full()
            };
            assert_eq!(form.settings(), Err(w::NEEDS_OWN), "{own}");
        }
        let quarter = Form {
            own: " 25 %".into(),
            ..full()
        };
        assert_eq!(quarter.settings().map(|s| s.own_percent), Ok(25));
        for start in ["", "15:59", "24:00", "6 pm", "18:0x", "+18:00"] {
            let form = Form {
                start: start.into(),
                ..full()
            };
            assert_eq!(form.settings(), Err(w::NEEDS_START), "{start}");
        }
        assert_eq!(
            told(|f| {
                f.start = " 19:5".into();
                f.money = "₹ 2,50,000".into();
            }),
            Ok(("19:05".to_owned(), "250000".to_owned()))
        );
        // The forecast pays no charges, so it needs no broker.
        assert!(
            told(|f| {
                f.strategies.clear();
                f.forecaster = true;
                f.broker = None;
            })
            .is_ok()
        );
    }

    #[::core::prelude::v1::test]
    fn a_second_press_takes_one_off_and_the_most_is_kept() {
        let mut form = Form::over(&settings(), &[3]);
        form.strategy(3).expect("off");
        assert!(form.strategies.is_empty());
        for id in 0..10 {
            form.strategy(id).expect("room");
        }
        assert_eq!(form.strategy(10), Err(w::MOST_STRATEGIES));
        form.share(Chosen::unnamed("NSE:INE154A01025"))
            .expect("off");
        assert!(form.shares.is_empty());
        for n in 0..20 {
            form.share(Chosen::unnamed(&format!("NSE:{n}")))
                .expect("room");
        }
        assert_eq!(form.share(Chosen::unnamed("NSE:x")), Err(w::MOST_SHARES));
    }

    #[::core::prelude::v1::test]
    fn every_broker_offered_has_a_published_price() {
        let codes: Vec<&str> = brokers().iter().map(|(code, _)| *code).collect();
        assert!(codes.contains(&"upstox") && codes.contains(&"zerodha"));
        assert!(!codes.contains(&"delta"));
    }

    #[test]
    fn a_forecaster_is_named_by_what_it_learns_from() {
        assert_eq!(version("Perpetual, averages, budget 0.5"), w::LEARNS_PAST);
        assert_eq!(
            version("Perpetual, averages and today, budget 0.5"),
            w::LEARNS_TODAY
        );
        assert_eq!(version("fast days 25 (99887766)"), "fast days set to 25");
    }

    #[::core::prelude::v1::test]
    fn a_chooser_is_named_without_the_id_of_its_rules() {
        assert_eq!(
            version("wide or calm days, for rules 7e2dc083"),
            w::WIDE_OR_CALM
        );
        assert_eq!(
            version("Perpetual, budget 0.5, for rules 7e2dc083"),
            w::LEARNS_TRADES
        );
        assert_eq!(version("another way, for rules 7e2dc083"), "another way");
    }

    #[::core::prelude::v1::test]
    fn a_strategy_that_never_traded_is_told_so() {
        let ended = |checks: &[(&str, bool)]| {
            let checks = checks.iter().map(|(check, on)| ((*check).to_owned(), *on));
            let finding = OvernightFinding {
                version: "as saved (1a2b3c4d)".into(),
                checks: checks.collect(),
            };
            ending(&OvernightEnding::Failed(finding), str::to_owned)
        };
        assert_eq!(
            ended(&[("made a trade", false)]),
            (
                Mark::Missed,
                w::NEVER_TRADED.to_owned(),
                vec![w::NEVER_TRADED_DETAIL.to_owned()]
            )
        );
        let few = ended(&[("had enough trades", false), ("made a trade", true)]);
        assert_eq!(few.1, w::failed(1, 2));
    }

    fn report() -> OvernightReport {
        serde_json::from_str(
            r#"{"basis":"x","sealed_from":"2026-04-01","names":{"saved strategy 3":"My trend"},
            "began":"2026-12-17T18:00:00+05:30","updated":"2026-12-17T19:00:00+05:30",
            "finished":true,"tested":[
              {"idea":"saved strategy 3","versions":["as saved (1a2b3c4d)","fast days 25 (99887766)"],
               "ending":{"ready":{"version":"fast days 25 (99887766)","checks":[["had enough trades",true],["made money after costs",true]]}}},
              {"idea":"saved strategy 4","versions":[],
               "ending":{"failed":{"version":"as saved (1a2b3c4d)","checks":[["had enough trades",true],["made money after costs",false]]}}},
              {"idea":"forecaster: your shares, range to the close","versions":[],
               "ending":{"broken":"the prices of NSE:INE154A01025 were not read: history_sign_in_needed"}}],
            "left":[["saved strategy 5","week_full"]]}"#,
        )
        .expect("reads")
    }

    #[::core::prelude::v1::test]
    fn a_report_says_who_passed_and_that_it_is_not_in_use() {
        let report = report();
        let share = |id: &str| {
            assert_eq!(id, "NSE:INE154A01025");
            "ITC".to_owned()
        };
        let told: Vec<_> = report
            .tested
            .iter()
            .map(|t| ending(&t.ending, share))
            .collect();
        assert_eq!((told[0].0, &told[0].1), (Mark::Passed, &w::passed(2)));
        assert_eq!(told[0].2, [w::waits("fast days set to 25")]);
        assert!(told[0].2[0].contains("not in use"));
        assert_eq!((told[1].0, &told[1].1), (Mark::Missed, &w::failed(1, 2)));
        assert_eq!(
            told[1].2,
            [w::missed(&["made money after costs"]), w::best(w::AS_SAVED)]
        );
        assert!(told[1].2[0].contains("no profit after costs"));
        assert_eq!(told[2].0, Mark::Broken);
        assert!(told[2].2[0].contains("ITC") && told[2].2[0].contains("Sign in to Upstox"));
        assert_eq!(count(&report), (1, 1, 2));
        assert_eq!(name(&report, &report.tested[0].idea), "My trend");
        assert_eq!(name(&report, &report.tested[2].idea), w::FORECAST);
        assert_eq!(strategy_of(&report.tested[0].idea), Some(3));
        assert_eq!(strategy_of(&report.tested[2].idea), None);
        assert_eq!(strategy_of("chooser: saved strategy 7"), Some(7));
    }

    #[::core::prelude::v1::test]
    fn other_reasons_are_the_engines_own_as_a_sentence() {
        let same = |id: &str| id.to_owned();
        assert_eq!(
            broken("there are no prices of NSE:X for these days", same),
            w::no_prices("NSE:X", None)
        );
        assert_eq!(
            broken("weekly candles can't be tested overnight", same),
            "Weekly candles can't be tested overnight."
        );
        let refusal: TestRefusal = serde_json::from_str(
            r#"{"error":"overnight_invalid","message":"Something is chosen twice."}"#,
        )
        .expect("reads");
        assert_eq!(why(&refusal), "Something is chosen twice.");
        let refusal: TestRefusal =
            serde_json::from_str(r#"{"error":"not_running"}"#).expect("reads");
        assert_eq!(why(&refusal), w::refused("not_running"));
    }
}
