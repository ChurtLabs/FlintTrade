//! Testing an option strategy of several legs, or the wheel, on the prices
//! of options that have expired: what is asked of the engine.
//!
//! The engine runs the test in the background, and nothing here reaches an
//! order.

use flinttrade_core::Decimal;
use flinttrade_view::engine::{PriceShare, TestRefusal, route::iso_date};
use flinttrade_view::journal::parse_day;
use flinttrade_view::words::{option_test as w, strategy_test as tw};
use serde_json::{Value, json};
use time::{Date, Time, macros::format_description};

/// The most days of one test.
const MOST_DAYS: i64 = 200;

/// The lengths of time offered, by how many days.
pub const SPANS: [(i64, &str); 3] = [(30, tw::MONTH), (91, tw::QUARTER), (182, w::HALF_YEAR)];

/// What is tested.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OptionTest {
    /// Several options at once.
    #[default]
    Legs,
    /// The wheel on one share.
    Wheel,
}

/// The strategies offered, in rows by what the price should do.
pub const SHAPES: [(&str, &[&str]); 4] = [
    (
        w::STAYS,
        &[
            "iron_condor",
            "iron_fly",
            "butterfly",
            "short_straddle",
            "short_strangle",
        ],
    ),
    (w::MOVES, &["long_straddle", "long_strangle"]),
    (
        w::RISES,
        &[
            "bull_call_spread",
            "bull_put_spread",
            "call_ratio_spread",
            "jade_lizard",
        ],
    ),
    (
        w::FALLS,
        &["bear_put_spread", "bear_call_spread", "put_ratio_spread"],
    ),
];

/// Whether a strategy uses the nearer distance, and the further one.
#[must_use]
pub fn distances(shape: &str) -> (bool, bool) {
    match shape {
        "short_straddle" | "long_straddle" => (false, false),
        "short_strangle" | "long_strangle" | "butterfly" => (true, false),
        "iron_fly" => (false, true),
        _ => (true, true),
    }
}

/// What the options are on, as the engine names it, and its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct On {
    /// `NFO:NIFTY`.
    pub code: String,
    /// `NIFTY`.
    pub symbol: String,
}

impl On {
    /// The indices offered without a search.
    #[must_use]
    pub fn indices() -> [Self; 3] {
        [("NFO", "NIFTY"), ("NFO", "BANKNIFTY"), ("BFO", "SENSEX")].map(|(venue, symbol)| Self {
            code: format!("{venue}:{symbol}"),
            symbol: symbol.to_owned(),
        })
    }

    /// A share's options.
    #[must_use]
    pub fn share(share: &PriceShare) -> Self {
        let venue = if share.exchange == "BSE" {
            "BFO"
        } else {
            "NFO"
        };
        Self {
            code: format!("{venue}:{}", share.symbol),
            symbol: share.symbol.clone(),
        }
    }

    /// Whether it is an index.
    #[must_use]
    pub fn is_index(&self) -> bool {
        Self::indices().contains(self)
    }

    /// Whether its options expire every week.
    #[must_use]
    pub fn is_weekly(&self) -> bool {
        matches!(self.symbol.as_str(), "NIFTY" | "SENSEX") && self.is_index()
    }
}

/// What the person filled in; the boxes as written.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "each is the box of its name")]
pub struct Asked {
    pub kind: OptionTest,
    pub on: Option<On>,
    pub shape: String,
    pub from: String,
    pub to: String,
    pub near: String,
    pub far: String,
    pub lots: String,
    /// The last expiry of the month, where there is one each week too.
    pub monthly: bool,
    pub days_left: String,
    pub enter: String,
    pub leave: String,
    /// Held to the expiry, whatever `leave` says.
    pub to_expiry: bool,
    pub stop: String,
    pub target: String,
    pub trail: String,
    pub slippage: String,
    /// The broker whose charges count, by the engine's name.
    pub broker: Option<String>,
    pub money: String,
    pub put_away: String,
    pub call_away: String,
    pub wheel_days: String,
    pub wheel_enter: String,
    pub least_premium: String,
    pub stop_times: String,
}

impl Default for Asked {
    fn default() -> Self {
        let text = str::to_owned;
        Self {
            kind: OptionTest::default(),
            on: On::indices().into_iter().next(),
            shape: text("iron_condor"),
            from: String::new(),
            to: String::new(),
            near: text("2"),
            far: text("4"),
            lots: text("1"),
            monthly: false,
            days_left: text("0"),
            enter: text("09:20"),
            leave: text("15:15"),
            to_expiry: false,
            stop: String::new(),
            target: String::new(),
            trail: String::new(),
            slippage: text("0.5"),
            broker: None,
            money: text("10,00,000"),
            put_away: text("5"),
            call_away: text("5"),
            wheel_days: text("7"),
            wheel_enter: text("09:30"),
            least_premium: text("0.5"),
            stop_times: String::new(),
        }
    }
}

/// A box that has to hold a whole number.
fn whole(text: &str) -> Result<u32, &'static str> {
    text.trim().parse().map_err(|_| w::NEEDS_WHOLE)
}

/// A box that may be empty or hold a percentage.
fn percent(text: &str) -> Result<Option<Decimal>, &'static str> {
    let text = text.trim().trim_end_matches('%').trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<Decimal>()
        .ok()
        .filter(|value| !value.is_sign_negative())
        .map(Some)
        .ok_or(w::NEEDS_PERCENT)
}

fn clock(text: &str) -> Result<Time, &'static str> {
    Time::parse(text.trim(), format_description!("[hour]:[minute]")).map_err(|_| w::NEEDS_TIME)
}

fn put(body: &mut Value, name: &str, value: Option<Decimal>) {
    if let Some(value) = value {
        body[name] = json!(value);
    }
}

impl Asked {
    /// Takes what the options are on.
    pub fn trade(&mut self, on: On) {
        self.on = Some(on);
    }

    /// The request that starts the test, on `today`.
    ///
    /// # Errors
    ///
    /// What to say when something is missing or does not read.
    pub fn body(&self, today: Date) -> Result<Vec<u8>, &'static str> {
        let on = self.on.as_ref().ok_or(w::NEEDS_ON)?;
        let (from, to) = parse_day(&self.from)
            .zip(parse_day(&self.to))
            .filter(|(from, to)| from <= to)
            .ok_or(tw::NEEDS_DAYS)?;
        if to >= today || (to - from).whole_days() >= MOST_DAYS {
            return Err(w::TOO_LONG);
        }
        let mut body = match self.kind {
            OptionTest::Legs => self.legs(on)?,
            OptionTest::Wheel => self.wheel(on)?,
        };
        body["from"] = json!(iso_date(from));
        body["to"] = json!(iso_date(to));
        put(&mut body, "slippage_percent", percent(&self.slippage)?);
        if let Some(broker) = &self.broker {
            body["broker"] = json!(broker);
        }
        Ok(body.to_string().into_bytes())
    }

    fn legs(&self, on: &On) -> Result<Value, &'static str> {
        let mut body = json!({
            "underlying": on.code,
            "shape": self.shape,
            "lots": whole(&self.lots)?.max(1),
            "expiry": if self.monthly || !on.is_weekly() { "monthly" } else { "weekly" },
            "days_left": whole(&self.days_left)?,
        });
        let enter = clock(&self.enter)?;
        body["enter"] = json!(self.enter.trim());
        body["leave"] = if self.to_expiry {
            json!("expiry")
        } else if clock(&self.leave)? > enter {
            json!(self.leave.trim())
        } else {
            return Err(w::NEEDS_LATER);
        };
        let (near, far) = distances(&self.shape);
        let near = near.then(|| whole(&self.near)).transpose()?;
        let far = far.then(|| whole(&self.far)).transpose()?;
        if far.is_some_and(|far| far <= near.unwrap_or(0)) {
            return Err(w::NEEDS_FURTHER);
        }
        // The engine looks at both, whichever the strategy uses.
        let (near, far) = match (near, far) {
            (None, Some(far)) => (0, far),
            (near, far) => {
                let near = near.unwrap_or(2);
                (near, far.unwrap_or(near + 2))
            }
        };
        body["near"] = json!({ "strikes": near });
        body["far"] = json!({ "strikes": far });
        put(&mut body, "stop_percent", percent(&self.stop)?);
        put(&mut body, "target_percent", percent(&self.target)?);
        put(&mut body, "trail_percent", percent(&self.trail)?);
        Ok(body)
    }

    fn wheel(&self, on: &On) -> Result<Value, &'static str> {
        if on.is_index() {
            return Err(w::NEEDS_SHARE);
        }
        let money = crate::strategy_test::money(&self.money)
            .ok()
            .flatten()
            .ok_or(w::NEEDS_MONEY)?;
        clock(&self.wheel_enter)?;
        let mut body = json!({
            "share": on.code,
            "money": money,
            "days_left": whole(&self.wheel_days)?,
            "enter": self.wheel_enter.trim(),
        });
        put(&mut body, "put_percent", percent(&self.put_away)?);
        put(&mut body, "call_percent", percent(&self.call_away)?);
        put(
            &mut body,
            "least_premium_percent",
            percent(&self.least_premium)?,
        );
        put(&mut body, "stop_times", percent(&self.stop_times)?);
        Ok(body)
    }
}

/// Why a test was refused or failed, a line each: ours first, then what the
/// engine added.
#[must_use]
pub fn why(refusal: &TestRefusal) -> Vec<String> {
    let mut lines = vec![w::failed(&refusal.error).to_owned()];
    lines.extend(refusal.message.clone());
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    const TODAY: Date = date!(2027 - 01 - 01);

    fn asked() -> Asked {
        Asked {
            from: "2026-10-01".into(),
            to: "2026-12-31".into(),
            ..Asked::default()
        }
    }

    fn sent(asked: &Asked) -> Value {
        serde_json::from_slice(&asked.body(TODAY).expect("a body")).expect("JSON")
    }

    fn share() -> On {
        On {
            code: "NFO:ITC".into(),
            symbol: "ITC".into(),
        }
    }

    #[::core::prelude::v1::test]
    fn a_condor_is_asked_for_as_the_engine_reads_it() {
        let mut ask = asked();
        ask.stop = "30%".into();
        ask.broker = Some("upstox".into());
        assert_eq!(
            sent(&ask),
            json!({
                "underlying": "NFO:NIFTY", "from": "2026-10-01", "to": "2026-12-31",
                "shape": "iron_condor", "near": {"strikes": 2}, "far": {"strikes": 4},
                "lots": 1, "expiry": "weekly", "days_left": 0, "enter": "09:20",
                "leave": "15:15", "stop_percent": "30", "slippage_percent": "0.5",
                "broker": "upstox",
            })
        );
        ask.to_expiry = true;
        ask.leave = "nonsense".into();
        assert_eq!(sent(&ask)["leave"], "expiry");
    }

    #[::core::prelude::v1::test]
    fn only_the_boxes_a_strategy_uses_are_read() {
        let mut ask = asked();
        ask.shape = "short_straddle".into();
        ask.near = "x".into();
        ask.far = "x".into();
        assert_eq!(sent(&ask)["far"]["strikes"], 4);
        ask.shape = "short_strangle".into();
        assert_eq!(ask.body(TODAY), Err(w::NEEDS_WHOLE));
        ask.near = "9".into();
        assert_eq!(sent(&ask)["far"]["strikes"], 11);
        ask.shape = "iron_fly".into();
        ask.far = "3".into();
        assert_eq!(sent(&ask)["near"]["strikes"], 0);
        ask.shape = "iron_condor".into();
        assert_eq!(ask.body(TODAY), Err(w::NEEDS_FURTHER));
    }

    #[::core::prelude::v1::test]
    fn only_nifty_and_sensex_have_a_weekly_expiry() {
        let weekly = |on: On| {
            let mut ask = asked();
            ask.trade(on);
            sent(&ask)["expiry"] == "weekly"
        };
        let [nifty, bank, sensex] = On::indices();
        assert!(weekly(nifty) && weekly(sensex));
        assert!(!weekly(bank) && !weekly(share()));
    }

    #[::core::prelude::v1::test]
    fn what_does_not_read_is_said_before_anything_is_sent() {
        for (change, said) in [
            ((|a| a.on = None) as fn(&mut Asked), w::NEEDS_ON),
            (|a| a.to = "2027-01-01".into(), w::TOO_LONG),
            (|a| a.from = "2026-03-01".into(), w::TOO_LONG),
            (|a| a.from = "soon".into(), tw::NEEDS_DAYS),
            (|a| a.enter = "nine".into(), w::NEEDS_TIME),
            (|a| a.leave = "09:20".into(), w::NEEDS_LATER),
            (|a| a.target = "-4".into(), w::NEEDS_PERCENT),
            (|a| a.lots = "1.5".into(), w::NEEDS_WHOLE),
            (|a| a.kind = OptionTest::Wheel, w::NEEDS_SHARE),
        ] {
            let mut ask = asked();
            change(&mut ask);
            assert_eq!(ask.body(TODAY), Err(said));
        }
    }

    #[::core::prelude::v1::test]
    fn the_wheel_sends_its_own_boxes_alone() {
        let mut ask = asked();
        ask.kind = OptionTest::Wheel;
        ask.trade(share());
        assert_eq!(
            sent(&ask),
            json!({
                "share": "NFO:ITC", "from": "2026-10-01", "to": "2026-12-31",
                "money": "1000000", "put_percent": "5", "call_percent": "5", "days_left": 7,
                "enter": "09:30", "least_premium_percent": "0.5", "slippage_percent": "0.5",
            })
        );
        ask.money = String::new();
        assert_eq!(ask.body(TODAY), Err(w::NEEDS_MONEY));
    }

    #[::core::prelude::v1::test]
    fn every_strategy_offered_is_one_the_engine_knows_and_is_told_apart() {
        let offered: Vec<&str> = SHAPES.iter().flat_map(|(_, row)| *row).copied().collect();
        assert_eq!(offered.len(), 14);
        for (i, shape) in offered.iter().enumerate() {
            assert!(!offered[i + 1..].contains(shape));
            assert_ne!(w::shape(shape), w::shape(""), "{shape}");
            assert_ne!(w::shape_detail(shape), w::shape_detail(""), "{shape}");
        }
    }
}
