//! The saved strategy.

use std::fmt;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, UnknownCode};
use flinttrade_core::instrument::InstrumentId;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// The word every strategy file starts with.
pub const FORMAT: &str = "flinttrade-strategy";
/// The version this build writes and reads.
pub const VERSION: u32 = 1;
/// The largest file read, in bytes.
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;

/// Something in a strategy that stops it from being used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    /// Where: a JSON pointer into the file (`/rules/2/action/if/when`), or
    /// `line 12` for code that could not be read.
    pub place: String,
    /// What is wrong, in plain words.
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.place, self.message)
    }
}

/// A strategy, whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrategyFile {
    /// Always [`FORMAT`].
    pub format: String,
    /// The file's version; this build reads only [`VERSION`].
    pub version: u32,
    /// The user's name for it.
    pub name: String,
    /// The user's comment on the whole strategy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// What it trades and on which candles.
    pub prices: Prices,
    /// Numbers and choices the user, or an optimiser, may change.
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// Values worked out from prices on every candle, in order.
    #[serde(default)]
    pub calculations: Vec<Calculation>,
    /// Values the rules keep from one candle to the next.
    #[serde(default)]
    pub remembered: Vec<Remembered>,
    /// Lists the rules keep from one candle to the next.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lists: Vec<List>,
    /// Exits and limits that apply to every entry.
    #[serde(default)]
    pub exits: Exits,
    /// How a test fills orders and starts indicators.
    #[serde(default)]
    pub test: TestRules,
    /// The user's comment on the rules as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules_comment: Option<String>,
    /// What to do when a candle finishes, in order.
    pub rules: Vec<Step>,
}

impl StrategyFile {
    /// An empty strategy called `name` on candles of `candle`.
    #[must_use]
    pub fn new(name: &str, candle: CandleSize) -> Self {
        Self {
            format: FORMAT.to_owned(),
            version: VERSION,
            name: name.to_owned(),
            comment: None,
            prices: Prices {
                candle,
                holding: Holding::Intraday,
                instrument: None,
            },
            settings: Vec::new(),
            calculations: Vec::new(),
            remembered: Vec::new(),
            lists: Vec::new(),
            exits: Exits::default(),
            test: TestRules::default(),
            rules_comment: None,
            rules: Vec::new(),
        }
    }

    /// The other instruments it reads the prices of, each once.
    #[must_use]
    pub fn others(&self) -> Vec<&SymbolRef> {
        let mut others = Vec::new();
        for larger in self.calculations.iter().filter_map(|c| c.larger.as_ref()) {
            if let Some(of) = &larger.of
                && !others.contains(&of)
            {
                others.push(of);
            }
        }
        others
    }

    /// Whether one of its rules can sell what it does not hold.
    #[must_use]
    pub fn can_sell_first(&self) -> bool {
        self.any_entry(|entry| entry.side == Side::Sell)
    }

    /// Whether it trades options that it chooses itself, and not its own
    /// instrument.
    #[must_use]
    pub fn picks_options(&self) -> bool {
        self.any_entry(|entry| entry.option.is_some())
    }

    fn any_entry(&self, is_it: fn(&Entry) -> bool) -> bool {
        fn any(steps: &[Step], is_it: fn(&Entry) -> bool) -> bool {
            steps.iter().any(|step| match &step.action {
                Action::Enter(entry) => is_it(entry),
                Action::If {
                    then,
                    otherwise_if,
                    otherwise,
                    ..
                } => {
                    any(then, is_it)
                        || otherwise_if.iter().any(|branch| any(&branch.then, is_it))
                        || any(otherwise, is_it)
                }
                Action::Repeat { body, .. } => any(body, is_it),
                _ => false,
            })
        }
        any(&self.rules, is_it)
    }

    /// Reads a saved strategy and checks it.
    ///
    /// # Errors
    ///
    /// Every [`Problem`] found; a file that is not a strategy, or is from a
    /// newer FlintTrade, gives one.
    pub fn from_json(text: &str) -> Result<Self, Vec<Problem>> {
        let one = |message: String| {
            vec![Problem {
                place: "/".to_owned(),
                message,
            }]
        };
        if text.len() > MAX_FILE_BYTES {
            return Err(one("the file is larger than 4 MB".to_owned()));
        }
        // The version is read by itself first, so a newer file says so
        // instead of naming the first field this build does not know.
        #[derive(Deserialize)]
        struct Header {
            format: String,
            version: u32,
        }
        let header: Header = serde_json::from_str(text)
            .map_err(|error| one(format!("this is not a FlintTrade strategy: {error}")))?;
        if header.format != FORMAT {
            return Err(one("this is not a FlintTrade strategy".to_owned()));
        }
        if header.version != VERSION {
            return Err(one(format!(
                "this file is version {}, and this FlintTrade reads version {VERSION}",
                header.version
            )));
        }
        let file: Self = serde_json::from_str(text)
            .map_err(|error| one(format!("the file could not be read: {error}")))?;
        file.check()?;
        Ok(file)
    }

    /// The strategy as it is saved.
    ///
    /// # Errors
    ///
    /// Every [`Problem`] found: a strategy with one is never saved as JSON
    /// that could not be read back.
    pub fn to_json(&self) -> Result<String, Vec<Problem>> {
        self.check()?;
        serde_json::to_string_pretty(self).map_err(|error| {
            vec![Problem {
                place: "/".to_owned(),
                message: error.to_string(),
            }]
        })
    }

    /// Checks names, kinds of value, limits and everything the runner needs.
    ///
    /// # Errors
    ///
    /// Every [`Problem`] found.
    pub fn check(&self) -> Result<(), Vec<Problem>> {
        crate::program::Program::compile(self).map(|_| ())
    }

    /// The same strategy with one setting changed, as an optimiser does it.
    ///
    /// # Errors
    ///
    /// A [`Problem`] when there is no such setting or it refuses the value.
    pub fn with_setting(&self, name: &str, value: &SettingValue) -> Result<Self, Problem> {
        let mut changed = self.clone();
        let Some(index) = self.settings.iter().position(|s| s.name == name) else {
            return Err(Problem {
                place: "/settings".to_owned(),
                message: format!("there is no setting called {name}"),
            });
        };
        let setting = &mut changed.settings[index];
        let problem = |message: String| Problem {
            place: format!("/settings/{index}"),
            message,
        };
        match (&mut setting.kind, value) {
            (SettingKind::Whole { value, .. }, SettingValue::Whole(new)) => *value = *new,
            (SettingKind::Number { value, .. }, SettingValue::Number(new)) => *value = *new,
            (SettingKind::YesNo { value }, SettingValue::YesNo(new)) => *value = *new,
            (SettingKind::Choice { value, .. }, SettingValue::Choice(new)) => {
                value.clone_from(new);
            }
            (SettingKind::Clock { value }, SettingValue::Clock(new)) => *value = *new,
            _ => return Err(problem(format!("{name} is another kind of setting"))),
        }
        setting.kind.check().map_err(problem)?;
        Ok(changed)
    }
}

/// What a strategy trades and on which candles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prices {
    /// The candle the rules run on.
    pub candle: CandleSize,
    /// Whether a position may stay overnight; the charges differ.
    pub holding: Holding,
    /// The instrument it was written for, if any. The user picks one when
    /// starting it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<InstrumentRef>,
}

/// Whether positions are closed the same day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Holding {
    /// Closed the same day.
    Intraday,
    /// May stay open overnight.
    Overnight,
}

/// A candle's length: `5m`, `1d`, `1w` or `1mo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandleSize {
    /// 1 to 1,440 minutes.
    Minutes(u16),
    /// One trading day.
    Day,
    /// One trading week.
    Week,
    /// 1, 2, 3, 4, 6 or 12 months of the calendar, counted from January.
    Months(u8),
}

impl CandleSize {
    /// Reads `5m`, `1d`, `1w` or `1mo`.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "1d" => Some(Self::Day),
            "1w" => Some(Self::Week),
            _ if code.ends_with("mo") => [1, 2, 3, 4, 6, 12]
                .map(Self::Months)
                .into_iter()
                .find(|size| size.to_string() == code),
            _ => {
                let digits = code.strip_suffix('m')?;
                let minutes: u16 = digits.parse().ok()?;
                // "05m" and "+5m" would not be written back as they came.
                ((1..=1440).contains(&minutes) && digits == minutes.to_string())
                    .then_some(Self::Minutes(minutes))
            }
        }
    }
}

impl fmt::Display for CandleSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Minutes(minutes) => write!(f, "{minutes}m"),
            Self::Day => f.write_str("1d"),
            Self::Week => f.write_str("1w"),
            Self::Months(months) => write!(f, "{months}mo"),
        }
    }
}

/// An instrument written as `NSE:2885`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstrumentRef(pub InstrumentId);

impl InstrumentRef {
    /// Reads `NSE:2885`.
    ///
    /// # Errors
    ///
    /// What is wrong with it, in plain words.
    pub fn from_code(code: &str) -> Result<Self, String> {
        let (exchange, token) = code
            .split_once(':')
            .ok_or_else(|| format!("{code} is not an instrument such as NSE:2885"))?;
        let exchange = Exchange::from_code(exchange).map_err(|e: UnknownCode| e.to_string())?;
        InstrumentId::new(exchange, token)
            .map(Self)
            .map_err(|error| error.to_string())
    }
}

impl fmt::Display for InstrumentRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.0.exchange().code(), self.0.token())
    }
}

/// Another instrument whose prices a strategy reads, by the name people
/// know it by: `NSE:RELIANCE` or `NSE_INDEX:NIFTY`.
///
/// A strategy travels between computers and platforms, where tokens differ,
/// so it holds no token. What runs the strategy finds the instrument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolRef {
    /// Where it trades.
    pub exchange: Exchange,
    /// Its name there.
    pub symbol: String,
}

impl SymbolRef {
    /// Reads `NSE:RELIANCE`.
    ///
    /// # Errors
    ///
    /// What is wrong with it, in plain words.
    pub fn from_code(code: &str) -> Result<Self, String> {
        let wrong = || format!("{code:?} is not an exchange and a symbol such as \"NSE:RELIANCE\"");
        let (exchange, symbol) = code.split_once(':').ok_or_else(wrong)?;
        let is_symbol = (1..=64).contains(&symbol.len())
            && symbol.trim() == symbol
            && !symbol.contains(|c: char| c.is_control() || matches!(c, ':' | '"' | '\\'));
        if !is_symbol {
            return Err(wrong());
        }
        Ok(Self {
            exchange: Exchange::from_code(exchange).map_err(|e: UnknownCode| e.to_string())?,
            symbol: symbol.to_owned(),
        })
    }
}

impl fmt::Display for SymbolRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.exchange.code(), self.symbol)
    }
}

/// A time of day in IST, to the minute: `15:15`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Clock(u16);

impl Clock {
    /// The time `minutes` after midnight, below 1,440.
    #[must_use]
    pub const fn from_minutes(minutes: u16) -> Option<Self> {
        if minutes < 1440 {
            Some(Self(minutes))
        } else {
            None
        }
    }

    /// Reads `HH:MM`, both digits always written.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        let bytes = code.as_bytes();
        if bytes.len() != 5 || bytes[2] != b':' {
            return None;
        }
        let digit = |index: usize| {
            let byte = bytes[index];
            byte.is_ascii_digit().then(|| u16::from(byte - b'0'))
        };
        let hour = digit(0)? * 10 + digit(1)?;
        let minute = digit(3)? * 10 + digit(4)?;
        (hour < 24 && minute < 60).then_some(Self(hour * 60 + minute))
    }

    /// Minutes since midnight.
    #[must_use]
    pub const fn minutes(self) -> u16 {
        self.0
    }
}

impl fmt::Display for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.0 / 60, self.0 % 60)
    }
}

/// Saves a type as the text it prints and reads it back with `from_code`.
macro_rules! saved_as_text {
    ($type:ty, $read:expr) => {
        impl Serialize for $type {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }
        impl<'de> Deserialize<'de> for $type {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                let read: fn(&str) -> Result<$type, String> = $read;
                read(&text).map_err(de::Error::custom)
            }
        }
    };
}

saved_as_text!(CandleSize, |text| CandleSize::from_code(text).ok_or_else(
    || format!("{text} is not a candle such as 15m, 1d, 1w or 1mo")
));
saved_as_text!(Clock, |text| Clock::from_code(text)
    .ok_or_else(|| format!("{text} is not a time such as 09:15")));
saved_as_text!(InstrumentRef, InstrumentRef::from_code);
saved_as_text!(SymbolRef, SymbolRef::from_code);

/// A value the user may change without editing the rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    /// Its name in the rules.
    pub name: String,
    /// The words shown beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The user's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Its value and what it may be changed to.
    pub kind: SettingKind,
}

/// A setting's value and what it may be changed to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SettingKind {
    /// A whole number.
    Whole {
        /// The value.
        value: i64,
        /// The lowest it may be.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<i64>,
        /// The highest it may be.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<i64>,
        /// The step an optimiser takes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<i64>,
    },
    /// Any number.
    Number {
        /// The value.
        value: f64,
        /// The lowest it may be.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        /// The highest it may be.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
        /// The step an optimiser takes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f64>,
    },
    /// On or off.
    YesNo {
        /// The value.
        value: bool,
    },
    /// One of a few words.
    Choice {
        /// The value.
        value: String,
        /// Every word it may be.
        options: Vec<String>,
    },
    /// A time of day.
    Clock {
        /// The value.
        value: Clock,
    },
}

/// The largest whole number a setting holds; every one up to here is exact
/// as a double.
const MAX_WHOLE: i64 = 1 << 53;

impl SettingKind {
    /// What is wrong with the value or its bounds, if anything.
    pub(crate) fn check(&self) -> Result<(), String> {
        fn within<T: PartialOrd + fmt::Display + Copy>(
            value: T,
            min: Option<T>,
            max: Option<T>,
            step: Option<T>,
            zero: T,
        ) -> Result<(), String> {
            if let (Some(min), Some(max)) = (min, max)
                && min > max
            {
                return Err(format!("its lowest value {min} is above its highest {max}"));
            }
            if min.is_some_and(|min| value < min) {
                return Err(format!("{value} is below its lowest value"));
            }
            if max.is_some_and(|max| value > max) {
                return Err(format!("{value} is above its highest value"));
            }
            if step.is_some_and(|step| step <= zero) {
                return Err("its step must be above zero".to_owned());
            }
            Ok(())
        }
        match self {
            Self::Whole {
                value,
                min,
                max,
                step,
            } => {
                if [Some(*value), *min, *max, *step]
                    .into_iter()
                    .flatten()
                    .any(|n| !(-MAX_WHOLE..=MAX_WHOLE).contains(&n))
                {
                    return Err("the number is too large".to_owned());
                }
                within(*value, *min, *max, *step, 0)
            }
            Self::Number {
                value,
                min,
                max,
                step,
            } => {
                if [Some(*value), *min, *max, *step]
                    .into_iter()
                    .flatten()
                    .any(|n| !n.is_finite())
                {
                    return Err("the number must be finite".to_owned());
                }
                within(*value, *min, *max, *step, 0.0)
            }
            Self::Choice { value, options } => {
                if !options.contains(value) {
                    return Err(format!("{value} is not one of its choices"));
                }
                if options.iter().any(|o| Clock::from_code(o).is_some()) {
                    return Err("a choice can't look like a time; use a time setting".to_owned());
                }
                Ok(())
            }
            Self::YesNo { .. } | Self::Clock { .. } => Ok(()),
        }
    }
}

/// A new value for a setting.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingValue {
    /// For [`SettingKind::Whole`].
    Whole(i64),
    /// For [`SettingKind::Number`].
    Number(f64),
    /// For [`SettingKind::YesNo`].
    YesNo(bool),
    /// For [`SettingKind::Choice`].
    Choice(String),
    /// For [`SettingKind::Clock`].
    Clock(Clock),
}

/// A named value worked out from prices on every candle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calculation {
    /// Its name.
    pub name: String,
    /// The user's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Works it out on larger candles than the strategy's own, or on another
    /// instrument's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub larger: Option<Larger>,
    /// How it is worked out: from prices, settings and calculations above.
    /// On those, only from calculations on the same candles.
    pub value: Expr,
}

/// Which other candles a [`Calculation`] is worked out on.
///
/// Larger candles are built from the strategy's own. Their hours count from
/// the market's opening time, a day is one session, and a week runs from
/// Monday to Friday (a session on a weekend belongs to the week after it), or
/// to Sunday in a market that never closes. A month ends with its last
/// weekday. A larger candle is finished when
/// its time is up. Where the close is not certain, it is finished when the
/// next one begins, so a value may come one candle late but never early.
///
/// Another instrument's candles are its own. At each of the strategy's
/// candles, those that were over by then count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Larger {
    /// Its size.
    pub candle: CandleSize,
    /// Another instrument, in the place of the one the strategy trades. Its
    /// candles may be as small as the strategy's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<SymbolRef>,
    /// False for the last larger candle that has finished, true for the one
    /// before the candle the strategy is in. They differ only from the close
    /// of a larger candle until the next one begins.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub previous: bool,
}

/// A named value the rules set and keep from candle to candle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remembered {
    /// Its name.
    pub name: String,
    /// The user's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Its value before the first candle: a number, a setting or missing.
    pub start: Expr,
}

/// A list of values the rules fill and keep from candle to candle. It is
/// empty before the first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    /// Its name.
    pub name: String,
    /// The user's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// What each of its values is.
    pub of: Item,
}

/// Exits and limits for every entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exits {
    /// The user's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Used by an entry that has no exits of its own.
    #[serde(default, skip_serializing_if = "Protection::is_empty")]
    pub protection: Protection,
    /// Close everything and cancel waiting orders at this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub square_off: Option<Clock>,
    /// No new entry after this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_entry: Option<Clock>,
    /// The most entries in one day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries_per_day: Option<u32>,
    /// Once the strategy's money has fallen this far from its highest of the
    /// day, close everything and take no more entries that day. A day starts
    /// from what the last one ended with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_loss: Option<Loss>,
    /// Once the strategy's money has fallen this far from its highest, close
    /// everything and take no more entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawdown: Option<Loss>,
    /// Once this many orders have filled in one day, close everything and
    /// take no more entries that day. An entry that turns a position round is
    /// one order, and closing at a limit counts too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orders_per_day: Option<Expr>,
    /// Once this many days in a row have ended with less money than the day
    /// before, close everything and take no more entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub losing_days: Option<Expr>,
    /// The most entries open at once in one direction.
    pub open_entries: u32,
}

impl Default for Exits {
    fn default() -> Self {
        Self {
            comment: None,
            protection: Protection::default(),
            square_off: None,
            last_entry: None,
            entries_per_day: None,
            day_loss: None,
            drawdown: None,
            orders_per_day: None,
            losing_days: None,
            open_entries: 1,
        }
    }
}

/// How a test fills orders and starts indicators.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestRules {
    /// The user's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// When a market order fills.
    pub fill: FillTime,
    /// Which way the price is taken to move inside a candle.
    pub path: PricePath,
    /// How an EMA starts.
    pub ema_start: EmaStart,
    /// The instrument's price step on the platform it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick: Option<Decimal>,
    /// How many price steps worse a market order and a stop fill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slippage: Option<u32>,
    /// When the size of an entry that waits for its price is settled.
    #[serde(default, skip_serializing_if = "Reversal::is_usual")]
    pub reversal: Reversal,
}

impl Default for TestRules {
    fn default() -> Self {
        Self {
            comment: None,
            fill: FillTime::NextOpen,
            path: PricePath::WorstFirst,
            ema_start: EmaStart::Average,
            tick: None,
            slippage: None,
            reversal: Reversal::WhenFilled,
        }
    }
}

/// Gives a plain enum its saved words, for JSON and the code view alike.
macro_rules! worded {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $word:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name { $($(#[$vmeta])* #[serde(rename = $word)] $variant),+ }

        impl $name {
            /// Every value, in order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The word it is saved as.
            #[must_use]
            pub const fn code(self) -> &'static str {
                match self { $(Self::$variant => $word),+ }
            }

            /// Reads a saved word.
            #[must_use]
            pub fn from_code(code: &str) -> Option<Self> {
                match code { $($word => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}

worded! {
    /// When a market order fills in a test.
    FillTime {
        /// At the next candle's open.
        NextOpen => "next_open",
        /// At the close of the candle that asked for it. Only for matching a
        /// platform that tests this way: nobody can trade at that price.
        SameClose => "same_close",
    }
}

worded! {
    /// Which way the price is taken to move inside a candle.
    PricePath {
        /// The side that hurts the open position first.
        WorstFirst => "worst_first",
        /// The high or low nearer the open first, as TradingView does it.
        NearestFirst => "nearest_first",
    }
}

worded! {
    /// How an EMA starts.
    EmaStart {
        /// From the average of its first values.
        Average => "average",
        /// From the first value.
        FirstValue => "first_value",
    }
}

worded! {
    /// When an entry that waits for its price counts what it has to turn
    /// round. A market order always does as it fills.
    Reversal {
        /// As it fills: it closes what is held the other way, then opens its
        /// own size.
        WhenFilled => "when_filled",
        /// As it is placed, as TradingView does: the order is for its own size
        /// and what is held the other way then, whatever is held when it
        /// fills. So too is the room for another entry.
        WhenPlaced => "when_placed",
    }
}

#[allow(clippy::derivable_impls)] // the macro takes no default
impl Default for Reversal {
    fn default() -> Self {
        Self::WhenFilled
    }
}

impl Reversal {
    #[allow(clippy::trivially_copy_pass_by_ref)] // as serde asks
    fn is_usual(&self) -> bool {
        *self == Self::WhenFilled
    }
}

worded! {
    /// The direction of an entry.
    Side {
        /// Buy: open or add to a long position.
        Buy => "buy",
        /// Sell: open or add to a short position.
        Sell => "sell",
    }
}

worded! {
    /// What a list holds.
    Item {
        /// Numbers.
        Number => "number",
        /// Answers, yes or no.
        YesNo => "yes_no",
        /// Words.
        Word => "word",
        /// Times of day.
        Time => "time",
    }
}

worded! {
    /// Arithmetic on two numbers.
    MathOp {
        /// Addition.
        Add => "+",
        /// Subtraction.
        Subtract => "-",
        /// Multiplication.
        Multiply => "*",
        /// Division; by zero gives a missing value.
        Divide => "/",
        /// The remainder, with the divisor's sign as in Python.
        Remainder => "%",
    }
}

worded! {
    /// Comparing two values; false when either is missing.
    CompareOp {
        /// Above.
        Above => ">",
        /// At or above.
        AtLeast => ">=",
        /// Below.
        Below => "<",
        /// At or below.
        AtMost => "<=",
        /// Equal.
        Equal => "==",
        /// Not equal.
        NotEqual => "!=",
    }
}

/// A value worked out on a candle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Expr {
    /// A number.
    Number(f64),
    /// Yes or no.
    Truth(bool),
    /// A word, for comparing with a choice setting.
    Text(String),
    /// A time of day.
    Clock(Clock),
    /// No value.
    Missing,
    /// A setting, calculation, remembered value or built-in word.
    Name(String),
    /// A value as it was some candles ago.
    Past {
        /// The value.
        of: Box<Expr>,
        /// How many candles ago.
        back: Box<Expr>,
    },
    /// Turns yes into no.
    Not(Box<Expr>),
    /// Turns a number's sign.
    Minus(Box<Expr>),
    /// Arithmetic.
    Math {
        /// The operation.
        op: MathOp,
        /// The left number.
        left: Box<Expr>,
        /// The right number.
        right: Box<Expr>,
    },
    /// A comparison.
    Compare {
        /// The comparison.
        op: CompareOp,
        /// The left value.
        left: Box<Expr>,
        /// The right value.
        right: Box<Expr>,
    },
    /// Yes when every one is yes. At least two.
    All(Vec<Expr>),
    /// Yes when any one is yes. At least two.
    Any(Vec<Expr>),
    /// One of two values.
    Choose {
        /// The question.
        when: Box<Expr>,
        /// The value when it is yes.
        then: Box<Expr>,
        /// The value when it is no or missing.
        otherwise: Box<Expr>,
    },
    /// A built-in calculation, such as `ema(close, 9)`.
    Call {
        /// Its name.
        name: String,
        /// Its inputs in order; optional ones at the end may be left out.
        inputs: Vec<Expr>,
    },
}

/// One line or block of the rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// The user's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// What it does.
    pub action: Action,
}

impl From<Action> for Step {
    fn from(action: Action) -> Self {
        Self {
            comment: None,
            action,
        }
    }
}

/// What a step does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Gives a remembered value a new value, or names a value for the rest
    /// of this candle.
    Set {
        /// The name.
        name: String,
        /// The value.
        value: Expr,
    },
    /// Changes a list.
    Change {
        /// The list's name.
        list: String,
        /// What to do with it.
        how: Change,
    },
    /// Does one of several things.
    If {
        /// The question.
        when: Expr,
        /// What to do when it is yes.
        #[serde(rename = "do")]
        then: Vec<Step>,
        /// Further questions, asked in order when it is not.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        otherwise_if: Vec<Branch>,
        /// What to do when no question is yes.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        otherwise: Vec<Step>,
    },
    /// Repeats for each whole number from `from` up to, but not including,
    /// `to`.
    Repeat {
        /// The number's name.
        counter: String,
        /// The first number.
        from: Expr,
        /// The number to stop before.
        to: Expr,
        /// What to repeat.
        #[serde(rename = "do")]
        body: Vec<Step>,
    },
    /// Leaves the innermost repeat.
    Leave,
    /// Asks to open or add to a position. An open position in the other
    /// direction is closed first, when this order fills.
    Enter(Box<Entry>),
    /// Sets the stop, target or trailing stop of open and waiting entries.
    Protect {
        /// Only the entry with this id; every entry when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// The exit's own name, so that an entry can have several. A new one
        /// replaces the one of the same name, or the one without a name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// How much of the entry it closes; what the exits named before it
        /// leave when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<Part>,
        /// The new exits, in place of the old.
        protection: Protection,
    },
    /// Asks to close at market.
    Close {
        /// Only the entry with this id; the whole position when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// How much of each entry to close; all of it when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<Part>,
    },
    /// Cancels waiting entries.
    Cancel {
        /// Only the entry with this id; every one when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// A line of an imported strategy that could not be converted. The file
    /// can be saved and edited, but it never runs while one is left.
    NotConverted {
        /// The line as it was.
        source: String,
        /// Why, in plain words.
        reason: String,
    },
    /// A comment at the end of a block, with no step to belong to.
    Note(String),
}

/// What to do with a list. Places count from 0, and below zero from the
/// end, so -1 is the last. A place the list does not have changes nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    /// Puts a value at the end.
    Add(Expr),
    /// Puts a value before the one at a place, or at the end.
    Insert {
        /// The place.
        at: Expr,
        /// The value.
        value: Expr,
    },
    /// Puts a value in the place of another.
    Replace {
        /// The place.
        at: Expr,
        /// The value.
        value: Expr,
    },
    /// Takes the value at a place out.
    Remove(Expr),
    /// Empties it.
    Clear,
    /// Makes it hold one value so many times and nothing else.
    Fill {
        /// How many times.
        times: Expr,
        /// The value.
        value: Expr,
    },
    /// Makes it hold part of a list, or all of it, and nothing else.
    Copy {
        /// The other list's name.
        of: String,
        /// The first place.
        from: Expr,
        /// The place to stop before; its end when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<Expr>,
    },
    /// Puts its values in order, missing ones last.
    Sort {
        /// The largest first.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        down: bool,
    },
    /// Turns it round.
    Reverse,
}

impl Change {
    /// The values it works out.
    #[must_use]
    pub fn values(&self) -> Vec<&Expr> {
        match self {
            Self::Add(value) | Self::Remove(value) => vec![value],
            Self::Insert { at, value } | Self::Replace { at, value } => vec![at, value],
            Self::Fill { times, value } => vec![times, value],
            Self::Copy { from, to, .. } => std::iter::once(from).chain(to).collect(),
            Self::Clear | Self::Sort { .. } | Self::Reverse => Vec::new(),
        }
    }
}

/// A further question of an [`Action::If`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Branch {
    /// The user's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// The question.
    pub when: Expr,
    /// What to do when it is yes.
    #[serde(rename = "do")]
    pub then: Vec<Step>,
}

/// An order to open or add to a position. Market unless it has a limit or a
/// trigger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Buy or sell.
    pub side: Side,
    /// How much.
    pub size: Size,
    /// The worst price to accept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<Expr>,
    /// The price that sets the order off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<Expr>,
    /// Its name, to protect, close or cancel it by. `buy` or `sell` when
    /// left out. A new order replaces a waiting one of the same name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// When one entry of a group fills, the others still waiting are
    /// cancelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The option to trade, chosen when the rules ask for it. Its limit,
    /// trigger and exits are then the option's own prices. The strategy's
    /// instrument itself when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<OptionPick>,
    /// Its exits; the strategy's own when left out.
    #[serde(default, skip_serializing_if = "Protection::is_empty")]
    pub protection: Protection,
}

/// An option on the strategy's instrument, by how far its strike is from the
/// price and how far its expiry is from the day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptionPick {
    /// A call or a put.
    pub right: Right,
    /// How many strikes out of the money, from the one nearest to the price;
    /// below zero is in the money.
    pub strikes: Expr,
    /// Which expiry.
    pub expiry: Expiry,
}

/// A call or a put.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Right {
    /// The right to buy.
    Call,
    /// The right to sell.
    Put,
}

impl Right {
    /// How the code writes it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Call => "call",
            Self::Put => "put",
        }
    }
}

/// An expiry, counted from the day. An option can still be chosen on the day
/// it expires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Expiry {
    /// The nearest of all. It is a monthly one where there are no others.
    Week,
    /// The one after the nearest.
    NextWeek,
    /// The nearest that is the last of its month.
    Month,
    /// The last of the month after that.
    NextMonth,
}

impl Expiry {
    /// All of them.
    pub const ALL: [Self; 4] = [Self::Week, Self::NextWeek, Self::Month, Self::NextMonth];

    /// How the code writes it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Week => "week",
            Self::NextWeek => "next_week",
            Self::Month => "month",
            Self::NextMonth => "next_month",
        }
    }

    /// Reads what the code writes.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|expiry| expiry.code() == code)
    }

    /// The one it is on `day`, out of all known `expiries` in any order.
    #[must_use]
    pub fn on(self, day: time::Date, expiries: &[time::Date]) -> Option<time::Date> {
        let mut ahead: Vec<_> = expiries.iter().copied().filter(|e| *e >= day).collect();
        ahead.sort_unstable();
        ahead.dedup();
        let of_month = |date: &time::Date| (date.year(), u8::from(date.month()));
        let monthly = || {
            let last = |index: &usize| {
                let next = ahead.get(index + 1);
                next.is_none_or(|next| of_month(next) != of_month(&ahead[*index]))
            };
            (0..ahead.len()).filter(last).map(|index| ahead[index])
        };
        match self {
            Self::Week => ahead.first().copied(),
            Self::NextWeek => ahead.get(1).copied(),
            Self::Month => monthly().next(),
            Self::NextMonth => monthly().nth(1),
        }
    }
}

/// How much to trade.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    /// Lots.
    Lots(Expr),
    /// Shares, contracts' units or coins.
    Units(Expr),
    /// As many whole lots as this many rupees buy.
    Money(Expr),
    /// As many whole lots as this percentage of the account buys.
    EquityPercent(Expr),
}

/// How much of an entry to close. Always whole lots, rounded down.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// This percentage: of what the entry filled for an exit, of what is
    /// still open for a close.
    Percent(Expr),
    /// Units.
    Units(Expr),
    /// Lots.
    Lots(Expr),
    /// Units in all, from the oldest entry on. Only for a close.
    TotalUnits(Expr),
}

/// The exits attached to an entry.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Protection {
    /// Where to stop a loss.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<Level>,
    /// Where to take a profit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Level>,
    /// A stop that follows the best price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trail: Option<Trail>,
}

impl Protection {
    /// Whether there are no exits at all.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.stop.is_none() && self.target.is_none() && self.trail.is_none()
    }
}

/// How much of the strategy's money may be lost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Loss {
    /// This many rupees.
    Money(Expr),
    /// This percentage of its highest.
    Percent(Expr),
}

/// Where an exit sits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// This many rupees from the entry price.
    Points(Expr),
    /// This percentage of the entry price from it.
    Percent(Expr),
    /// At this price.
    Price(Expr),
}

/// A stop that follows the best price since the entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trail {
    /// How far behind the best price: points or percent.
    pub by: Level,
    /// The profit or price it starts at; from the entry when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Level>,
}
