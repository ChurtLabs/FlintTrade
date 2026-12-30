//! Importing a strategy from another platform, as the desk shows it: what
//! is asked, what became of every line, and what is saved.
//!
//! The conversion is [`flinttrade_strategy_import`]'s. The script is only
//! read, on this computer, and never run. Nothing here starts a strategy.

use flinttrade_core::Decimal;
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::{CandleSize, Problem};
pub use flinttrade_strategy_import::{Import, Mark, Platform};
use flinttrade_strategy_import::{Options, Report};
use flinttrade_view::words::strategies as w;
use serde_json::json;

/// The longest script taken, which is the longest original the engine keeps.
pub const MOST_BYTES: usize = 4 * 1024 * 1024;

/// The platforms, as the screen lists them, with the short name each import
/// is saved under.
pub const PLATFORMS: [(Platform, &str, &str); 5] = [
    (Platform::Pine, "pine", w::PINE),
    (Platform::Python, "python", w::PYTHON),
    (Platform::AmiBroker, "amibroker", w::AMIBROKER),
    (Platform::Chartink, "chartink", w::CHARTINK),
    (Platform::OpenAlgoFlow, "openalgo_flow", w::OPENALGO_FLOW),
];

/// The candles offered.
pub const CANDLES: [CandleSize; 7] = [
    CandleSize::Minutes(1),
    CandleSize::Minutes(3),
    CandleSize::Minutes(5),
    CandleSize::Minutes(15),
    CandleSize::Minutes(30),
    CandleSize::Minutes(60),
    CandleSize::Day,
];

/// A platform's name from the short name an import was saved under; a name
/// this desk does not know is shown as it is.
#[must_use]
pub fn platform_name(code: &str) -> &str {
    PLATFORMS
        .iter()
        .find(|(_, known, _)| *known == code)
        .map_or(code, |(_, _, name)| name)
}

/// What the person gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    /// The script.
    pub source: String,
    /// The platform they picked; `None` works it out from the text.
    pub platform: Option<Platform>,
    /// The candle it traded on, for a script that does not say.
    pub candle: CandleSize,
    /// The price step as typed; empty for none.
    pub step: String,
}

/// Why nothing was converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskError {
    /// There is no script.
    Empty,
    /// It is longer than [`MOST_BYTES`].
    TooLong,
    /// The platform can't be told from the text.
    Platform,
    /// The price step is not a number above zero.
    Step,
}

impl AskError {
    /// What to do about it.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Empty => w::NO_SCRIPT,
            Self::TooLong => w::TOO_LONG,
            Self::Platform => w::PICK_PLATFORM,
            Self::Step => w::BAD_STEP,
        }
    }
}

/// How the whole import came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The text holds no strategy.
    None,
    /// This many lines that affect orders could not be converted.
    Blocked(usize),
    /// Everything that affects orders was converted, this many lines with a
    /// difference.
    Changed(usize),
    /// Everything that affects orders does the same here.
    Same,
}

/// Lines next to each other with the same mark and the same reasons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The first, from 1.
    pub first: usize,
    /// The last.
    pub last: usize,
    /// The first line's text, without the space around it.
    pub source: String,
    /// Why, in plain words.
    pub reasons: Vec<String>,
}

/// The lines with one mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// The mark.
    pub mark: Mark,
    /// How many lines have it.
    pub count: usize,
    /// Those lines, in order.
    pub entries: Vec<Entry>,
}

/// An import, ready to show and to save.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// The script as it was given.
    pub source: String,
    /// The platform it was read as.
    pub platform: Platform,
    /// Whether the text told us, and not the person.
    pub guessed: bool,
    /// The strategy; `None` when there is none.
    pub strategy: Option<StrategyFile>,
    /// What became of each line.
    pub report: Report,
}

/// Reads what the person gave.
///
/// # Errors
///
/// [`AskError`] says what is missing or wrong.
pub fn read(ask: &Ask) -> Result<Reading, AskError> {
    if ask.source.trim().is_empty() {
        return Err(AskError::Empty);
    }
    if ask.source.len() > MOST_BYTES {
        return Err(AskError::TooLong);
    }
    let options = Options {
        candle: ask.candle,
        tick: step(&ask.step)?,
    };
    let platform = ask
        .platform
        .or_else(|| Platform::guess(&ask.source))
        .ok_or(AskError::Platform)?;
    let Import {
        strategy, report, ..
    } = platform.convert(&ask.source, &options);
    Ok(Reading {
        source: ask.source.clone(),
        platform,
        guessed: ask.platform.is_none(),
        strategy,
        report,
    })
}

impl Reading {
    /// How it came out.
    #[must_use]
    pub fn verdict(&self) -> Verdict {
        if self.strategy.is_none() || !self.report.is_strategy {
            return Verdict::None;
        }
        match (
            self.report.count(Mark::NotConverted),
            self.report.count(Mark::Changed),
        ) {
            (0, 0) => Verdict::Same,
            (0, changed) => Verdict::Changed(changed),
            (blocked, _) => Verdict::Blocked(blocked),
        }
    }

    /// Its lines by mark: what blocks starting first, then what changed,
    /// what was left out and what does the same. Marks without a line, and
    /// empty lines, are not listed.
    #[must_use]
    pub fn groups(&self) -> Vec<Group> {
        [
            Mark::NotConverted,
            Mark::Changed,
            Mark::LeftOut,
            Mark::Converted,
        ]
        .into_iter()
        .filter_map(|mark| {
            let mut entries: Vec<Entry> = Vec::new();
            let mut count = 0;
            for line in self.report.lines.iter().filter(|line| line.mark == mark) {
                count += 1;
                let reasons: Vec<String> = line.reasons.iter().map(|r| sentence(r)).collect();
                match entries.last_mut() {
                    Some(entry) if entry.last + 1 == line.number && entry.reasons == reasons => {
                        entry.last = line.number;
                    }
                    _ => entries.push(Entry {
                        first: line.number,
                        last: line.number,
                        source: line.source.trim().to_owned(),
                        reasons,
                    }),
                }
            }
            (count > 0).then_some(Group {
                mark,
                count,
                entries,
            })
        })
        .collect()
    }

    /// The body that saves it as `name`, with the script and the report on
    /// it. `None` when there is no strategy to save.
    ///
    /// # Errors
    ///
    /// Every [`Problem`] that keeps the strategy from being saved.
    pub fn save_as(&self, name: &str) -> Result<Option<Vec<u8>>, Vec<Problem>> {
        let Some(strategy) = &self.strategy else {
            return Ok(None);
        };
        let mut strategy = strategy.clone();
        name.trim().clone_into(&mut strategy.name);
        strategy.check()?;
        let platform = PLATFORMS
            .iter()
            .find(|(platform, _, _)| *platform == self.platform)
            .map(|(_, code, _)| code);
        let body = json!({
            "strategy": strategy,
            "origin": {
                "platform": platform,
                "source": self.source,
                "report": self.report,
            },
        });
        Ok(Some(body.to_string().into_bytes()))
    }
}

/// A reason with a capital first, unless it starts with a name from the
/// script.
fn sentence(reason: &str) -> String {
    let first = reason.split_whitespace().next().unwrap_or_default();
    let mut letters = reason.chars();
    match letters.next() {
        Some(letter) if !first.contains(['.', '_', '(', '`']) => {
            letter.to_uppercase().chain(letters).collect()
        }
        _ => reason.to_owned(),
    }
}

/// The price step as typed; `None` for an empty box.
fn step(typed: &str) -> Result<Option<Decimal>, AskError> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(None);
    }
    Decimal::from_str_exact(typed)
        .ok()
        .filter(|step| *step > Decimal::ZERO)
        .map(Some)
        .ok_or(AskError::Step)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CROSS: &str =
        include_str!("../../../../crates/strategy-import/tests/pine/ema_cross.pine");

    fn ask(source: &str) -> Ask {
        Ask {
            source: source.to_owned(),
            platform: None,
            candle: CandleSize::Minutes(15),
            step: String::new(),
        }
    }

    /// The cross with a line that affects orders and has no counterpart.
    fn blocked() -> Reading {
        let source = format!("{CROSS}strategy.risk.max_position_size(3)\n");
        read(&ask(&source)).expect("read")
    }

    #[test]
    fn a_script_is_read_as_the_platform_its_text_shows() {
        let reading = read(&ask(CROSS)).expect("read");
        assert_eq!(reading.platform, Platform::Pine);
        assert!(reading.guessed);
        assert_eq!(reading.strategy.expect("a strategy").name, "EMA cross");
    }

    #[test]
    fn a_picked_platform_wins_over_the_text() {
        let picked = Ask {
            platform: Some(Platform::Python),
            ..ask(CROSS)
        };
        let reading = read(&picked).expect("read");
        assert_eq!(reading.platform, Platform::Python);
        assert!(!reading.guessed);
        assert_eq!(reading.verdict(), Verdict::None);
    }

    #[test]
    fn what_is_missing_is_named() {
        assert_eq!(read(&ask(" \n\t")).unwrap_err(), AskError::Empty);
        assert_eq!(read(&ask("hello there")).unwrap_err(), AskError::Platform);
        let long = "a".repeat(MOST_BYTES + 1);
        assert_eq!(read(&ask(&long)).unwrap_err(), AskError::TooLong);
        for typed in ["x", "0", "-0.05"] {
            let bad = Ask {
                step: typed.to_owned(),
                ..ask(CROSS)
            };
            assert_eq!(read(&bad).unwrap_err(), AskError::Step, "{typed}");
        }
        assert_eq!(step(" 0.05 "), Ok(Some(Decimal::new(5, 2))));
        assert_eq!(step("  "), Ok(None));
    }

    #[test]
    fn what_blocks_starting_comes_first_and_the_converted_last() {
        let reading = blocked();
        assert_eq!(reading.verdict(), Verdict::Blocked(1));
        let groups = reading.groups();
        assert_eq!(groups[0].mark, Mark::NotConverted);
        assert_eq!(groups[0].count, 1);
        assert_eq!(
            groups[0].entries[0].source,
            "strategy.risk.max_position_size(3)"
        );
        assert!(!groups[0].entries[0].reasons.is_empty());
        assert_eq!(groups.last().expect("groups").mark, Mark::Converted);
        assert!(groups.iter().all(|g| g.mark != Mark::Blank));
    }

    #[test]
    fn neighbouring_lines_with_the_same_outcome_are_one_entry() {
        let reading = read(&ask(CROSS)).expect("read");
        let groups = reading.groups();
        let converted = groups
            .iter()
            .find(|g| g.mark == Mark::Converted)
            .expect("converted lines");
        let listed: usize = converted.entries.iter().map(|e| e.last - e.first + 1).sum();
        assert_eq!(listed, converted.count);
        assert!(converted.entries.len() < converted.count);
    }

    #[test]
    fn a_reason_reads_as_a_sentence_unless_it_starts_with_code() {
        assert_eq!(sentence("it counts in ticks"), "It counts in ticks");
        assert_eq!(
            sentence("strategy.risk has no match"),
            "strategy.risk has no match"
        );
        assert_eq!(sentence("ta_x() differs"), "ta_x() differs");
        assert_eq!(sentence(""), "");
    }

    #[test]
    fn a_clean_import_says_so() {
        assert_eq!(
            read(&ask(CROSS)).expect("read").verdict(),
            Verdict::Same,
            "{:?}",
            read(&ask(CROSS)).expect("read").report
        );
    }

    #[test]
    fn it_is_saved_under_the_name_given_with_its_script_and_report() {
        let body = blocked().save_as("  My cross ").expect("no mistake");
        let body: serde_json::Value =
            serde_json::from_slice(&body.expect("a strategy")).expect("json");
        assert_eq!(body["strategy"]["name"], "My cross");
        assert_eq!(body["origin"]["platform"], "pine");
        let source = body["origin"]["source"].as_str().expect("source");
        assert!(source.starts_with(CROSS));
        assert!(body["origin"]["report"]["lines"].is_array());
        // The engine reads the strategy as it reads a saved file.
        assert!(StrategyFile::from_json(&body["strategy"].to_string()).is_ok());
    }

    #[test]
    fn a_name_the_file_refuses_is_a_mistake_and_no_strategy_saves_nothing() {
        assert!(blocked().save_as("   ").is_err());
        let none = Ask {
            platform: Some(Platform::Python),
            ..ask(CROSS)
        };
        assert_eq!(read(&none).expect("read").save_as("x"), Ok(None));
    }

    #[test]
    fn platforms_are_named_from_their_saved_short_names() {
        assert_eq!(platform_name("pine"), w::PINE);
        assert_eq!(platform_name("something_new"), "something_new");
    }
}
