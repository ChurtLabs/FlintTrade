//! Importing a strategy from another platform, as the desk shows it: what
//! is asked, what became of every line, and what is saved.
//!
//! The conversion is [`flinttrade_strategy_import`]'s. The script is only
//! read, on this computer, and never run. Nothing here starts a strategy.
//!
//! For a platform with no reader the answer is a [`Draft`] to ask an AI for
//! ([`crate::draft_view`]). Nothing here sends it.

use flinttrade_core::Decimal;
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::{CandleSize, Problem};
use flinttrade_strategy_import::draft::DraftError;
pub use flinttrade_strategy_import::draft::{Draft, Source};
use flinttrade_strategy_import::files::FileError;
pub use flinttrade_strategy_import::files::{self, Found};
pub use flinttrade_strategy_import::{Import, Mark, Platform};
use flinttrade_strategy_import::{Options, Report};
use flinttrade_view::words::strategies as w;
use serde_json::json;

/// The longest script taken, which is the longest original the engine keeps.
pub const MOST_BYTES: usize = 4 * 1024 * 1024;

/// The platforms, as the screen lists them, with the short name each import
/// is saved under.
pub const PLATFORMS: [(Platform, &str, &str); 7] = [
    (Platform::Pine, "pine", w::PINE),
    (Platform::Python, "python", w::PYTHON),
    (Platform::AmiBroker, "amibroker", w::AMIBROKER),
    (Platform::Chartink, "chartink", w::CHARTINK),
    (Platform::OpenAlgoFlow, "openalgo_flow", w::OPENALGO_FLOW),
    (Platform::Tradetron, "tradetron", w::TRADETRON),
    (Platform::AlgoTest, "algotest", w::ALGOTEST),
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

/// What an AI can draft from, as the screen lists them.
pub const DRAFTED: [(Source, &str); 6] = [
    (Source::MetaTrader, w::META_TRADER),
    (Source::NinjaTrader, w::NINJA_TRADER),
    (Source::EasyLanguage, w::EASY_LANGUAGE),
    (Source::Excel, w::EXCEL),
    (Source::Other, w::OTHER),
    (Source::Words, w::OWN_WORDS),
];

/// Where a strategy comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A platform FlintTrade reads.
    Read(Platform),
    /// One an AI drafts from.
    Drafted(Source),
}

impl Origin {
    /// All of them, in the order the screen lists them.
    pub fn all() -> impl Iterator<Item = Self> {
        let read = PLATFORMS
            .iter()
            .map(|(platform, _, _)| Self::Read(*platform));
        read.chain(DRAFTED.iter().map(|(source, _)| Self::Drafted(*source)))
    }

    /// The short name an import is saved under.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Read(platform) => PLATFORMS
                .iter()
                .find(|(known, _, _)| *known == platform)
                .map_or("", |(_, code, _)| code),
            Self::Drafted(source) => source.code(),
        }
    }

    /// Its name.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Read(platform) => PLATFORMS
                .iter()
                .find(|(known, _, _)| *known == platform)
                .map_or("", |(_, _, name)| name),
            Self::Drafted(source) => DRAFTED
                .iter()
                .find(|(known, _)| *known == source)
                .map_or("", |(_, name)| name),
        }
    }

    /// The one with the short name `code`.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::all().find(|origin| origin.code() == code)
    }
}

/// A platform's name from the short name an import was saved under, saying
/// so when an AI drafted it; a name this desk does not know is shown as it
/// is.
#[must_use]
pub fn platform_name(code: &str) -> String {
    match Origin::from_code(code) {
        Some(origin @ Origin::Read(_)) => origin.words().to_owned(),
        Some(origin @ Origin::Drafted(_)) => w::drafted_from(origin.words()),
        None => code.to_owned(),
    }
}

/// What to say of a file that was not read.
#[must_use]
pub const fn file_words(error: FileError) -> &'static str {
    match error {
        FileError::Compiled => w::COMPILED,
        FileError::NoCode => w::NO_CODE,
        FileError::TooLarge => w::TOO_LONG,
        FileError::Unreadable => w::NOT_TEXT,
    }
}

/// What the person gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    /// The script.
    pub source: String,
    /// The platform they picked; `None` works it out from the text.
    pub platform: Option<Origin>,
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
    /// It is longer than an AI is asked to draft.
    TooLongForAi,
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
            Self::TooLongForAi => w::TOO_LONG_FOR_AI,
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
    /// It is a script that places its own orders, to be tested as it is.
    AsItIs,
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
    /// The script as it was given, or as an AI was sent it.
    pub source: String,
    /// The platform it was read as.
    pub platform: Origin,
    /// Whether the text told us, and not the person.
    pub guessed: bool,
    /// The strategy; `None` when there is none.
    pub strategy: Option<StrategyFile>,
    /// What became of each line.
    pub report: Report,
}

/// What came of reading it.
#[derive(Debug, Clone)]
pub enum Answer {
    /// It is converted.
    Read(Box<Reading>),
    /// FlintTrade has no reader for it: an AI can draft it, once the person
    /// says so.
    AskAi(Box<Draft>),
}

/// Reads what the person gave.
///
/// # Errors
///
/// [`AskError`] says what is missing or wrong.
pub fn read(ask: &Ask) -> Result<Answer, AskError> {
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
    let origin = ask
        .platform
        .or_else(|| Platform::guess(&ask.source).map(Origin::Read))
        .or_else(|| Source::guess(&ask.source).map(Origin::Drafted))
        .ok_or(AskError::Platform)?;
    let platform = match origin {
        Origin::Read(platform) => platform,
        Origin::Drafted(source) => {
            let draft = Draft::new(&ask.source, source, &options);
            return match draft {
                Ok(draft) => Ok(Answer::AskAi(Box::new(draft))),
                Err(DraftError::Empty) => Err(AskError::Empty),
                Err(DraftError::TooLong) => Err(AskError::TooLongForAi),
            };
        }
    };
    let Import {
        strategy, report, ..
    } = platform.convert(&ask.source, &options);
    Ok(Answer::Read(Box::new(Reading {
        source: ask.source.clone(),
        platform: origin,
        guessed: ask.platform.is_none(),
        strategy,
        report,
    })))
}

impl Reading {
    /// What an AI made of `draft`. The script kept with it is the one the AI
    /// was sent, without its keys.
    #[must_use]
    pub fn drafted(draft: &Draft, import: Import) -> Self {
        Self {
            source: draft.text().to_owned(),
            platform: Origin::Drafted(draft.source()),
            guessed: false,
            strategy: import.strategy,
            report: import.report,
        }
    }

    /// How it came out.
    #[must_use]
    pub fn verdict(&self) -> Verdict {
        if self.report.runs_as_is {
            return Verdict::AsItIs;
        }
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
                let reasons: Vec<String> = line.reasons.iter().map(|r| w::sentence(r)).collect();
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
        let body = json!({
            "strategy": strategy,
            "origin": {
                "platform": self.platform.code(),
                "source": self.source,
                "report": self.report,
            },
        });
        Ok(Some(body.to_string().into_bytes()))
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

    /// What FlintTrade converts itself.
    fn converted(ask: &Ask) -> Result<Reading, AskError> {
        read(ask).map(|answer| match answer {
            Answer::Read(reading) => *reading,
            Answer::AskAi(_) => panic!("this one has a reader"),
        })
    }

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
        converted(&ask(&source)).expect("read")
    }

    #[test]
    fn a_script_that_places_its_own_orders_is_not_called_empty() {
        let reading = converted(&ask(
            "from openalgo import api\nclient = api(api_key='a key')\nclient.placeorder(symbol='ITC')\n",
        ))
        .expect("read");
        assert_eq!(reading.verdict(), Verdict::AsItIs);
        assert!(reading.groups().is_empty(), "no line is said to do nothing");
    }

    #[test]
    fn a_script_is_read_as_the_platform_its_text_shows() {
        let reading = converted(&ask(CROSS)).expect("read");
        assert_eq!(reading.platform, Origin::Read(Platform::Pine));
        assert!(reading.guessed);
        assert_eq!(reading.strategy.expect("a strategy").name, "EMA cross");
    }

    #[test]
    fn a_picked_platform_wins_over_the_text() {
        let picked = Ask {
            platform: Some(Origin::Read(Platform::Python)),
            ..ask(CROSS)
        };
        let reading = converted(&picked).expect("read");
        assert_eq!(reading.platform, Origin::Read(Platform::Python));
        assert!(!reading.guessed);
        assert_eq!(reading.verdict(), Verdict::None);
    }

    #[test]
    fn what_is_missing_is_named() {
        assert_eq!(converted(&ask(" \n\t")).unwrap_err(), AskError::Empty);
        assert_eq!(
            converted(&ask("hello there")).unwrap_err(),
            AskError::Platform
        );
        let long = "a".repeat(MOST_BYTES + 1);
        assert_eq!(converted(&ask(&long)).unwrap_err(), AskError::TooLong);
        for typed in ["x", "0", "-0.05"] {
            let bad = Ask {
                step: typed.to_owned(),
                ..ask(CROSS)
            };
            assert_eq!(converted(&bad).unwrap_err(), AskError::Step, "{typed}");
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
        let reading = converted(&ask(CROSS)).expect("read");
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
        assert_eq!(w::sentence("it counts in ticks"), "It counts in ticks");
        assert_eq!(
            w::sentence("strategy.risk has no match"),
            "strategy.risk has no match"
        );
        assert_eq!(w::sentence("ta_x() differs"), "ta_x() differs");
        assert_eq!(w::sentence(""), "");
    }

    #[test]
    fn a_clean_import_says_so() {
        assert_eq!(
            converted(&ask(CROSS)).expect("read").verdict(),
            Verdict::Same,
            "{:?}",
            converted(&ask(CROSS)).expect("read").report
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
            platform: Some(Origin::Read(Platform::Python)),
            ..ask(CROSS)
        };
        assert_eq!(converted(&none).expect("read").save_as("x"), Ok(None));
    }

    #[test]
    fn platforms_are_named_from_their_saved_short_names() {
        assert_eq!(platform_name("pine"), w::PINE);
        assert_eq!(platform_name("something_new"), "something_new");
    }

    const METATRADER: &str =
        include_str!("../../../../crates/strategy-import/tests/draft/cross.mq5");

    #[test]
    fn a_platform_without_a_reader_is_a_draft_to_ask_for() {
        for platform in [None, Some(Origin::Drafted(Source::MetaTrader))] {
            let given = Ask {
                platform,
                ..ask(METATRADER)
            };
            let Ok(Answer::AskAi(draft)) = read(&given) else {
                panic!("a draft");
            };
            assert_eq!(draft.source(), Source::MetaTrader);
            assert_eq!(draft.hidden(), [8]);
        }
        let long = Ask {
            platform: Some(Origin::Drafted(Source::Words)),
            ..ask(&"Buy. ".repeat(50_000))
        };
        assert_eq!(read(&long).unwrap_err(), AskError::TooLongForAi);
    }

    #[test]
    fn a_draft_keeps_the_script_without_its_keys() {
        let Ok(Answer::AskAi(draft)) = read(&ask(METATRADER)) else {
            panic!("a draft");
        };
        let Answer::Read(pine) = read(&ask(CROSS)).expect("read") else {
            panic!("a reading");
        };
        let import = Import {
            strategy: pine.strategy,
            report: Report {
                is_draft: true,
                ..pine.report
            },
            start_money: None,
        };
        let reading = Reading::drafted(&draft, import);
        assert_eq!(reading.source, draft.text());
        assert_ne!(reading.source, METATRADER);
        let body = reading.save_as("Mine").expect("no mistake").expect("one");
        let body: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(body["origin"]["platform"], "metatrader");
        assert_eq!(body["origin"]["report"]["is_draft"], true);
        assert_eq!(platform_name("metatrader"), "MetaTrader, draft by an AI");
    }

    #[test]
    fn every_origin_has_its_own_short_name() {
        for origin in Origin::all() {
            assert!(!origin.words().is_empty());
            assert_eq!(Origin::from_code(origin.code()), Some(origin));
        }
    }
}
