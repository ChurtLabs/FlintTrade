//! What the Learn area teaches: short lessons and the trading words.
//!
//! The text lives in `docs/learn`, where a person can read and correct it
//! without touching code. This crate builds it into the app, so Learn works
//! without the internet, and hands it out as data: which lessons suit which
//! kind of trader, in order, and what each word means. It draws nothing and
//! knows no screen.
//!
//! A lesson is Markdown under a few `name: value` lines between `---` marks:
//! `title`, `for` (`all`, or [`TraderKind`] codes), `minutes` and `checked`,
//! the day its facts were last checked.

use std::fmt;
use std::sync::OnceLock;

/// The kinds of trader a new user can pick. The codes are what lesson files
/// and saved settings hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TraderKind {
    /// New to trading.
    Learner,
    /// Holds for seconds or minutes.
    Scalper,
    /// Day trades shares.
    IntradayShares,
    /// Buys options.
    OptionBuyer,
    /// Sells options.
    OptionSeller,
    /// Holds shares and uses options on them.
    Holder,
    /// Holds for one night (BTST).
    Overnight,
    /// Holds shares for days or weeks.
    Swing,
    /// Follows a portfolio rule on fixed dates.
    Rebalancer,
    /// Buys shares with the broker's loan.
    Mtf,
    /// Trades futures.
    Futures,
    /// Trades the gap between two prices.
    Arbitrage,
    /// Trades results and news.
    ResultsNews,
    /// Follows IPOs and company events.
    IpoCorporateActions,
    /// Trades commodities or currency.
    CommodityCurrency,
    /// Writes or runs strategies.
    Algo,
    /// Trades crypto.
    Crypto,
}

impl TraderKind {
    /// Every kind, in the order the first-run choice lists them.
    pub const ALL: [Self; 17] = [
        Self::Learner,
        Self::Scalper,
        Self::IntradayShares,
        Self::OptionBuyer,
        Self::OptionSeller,
        Self::Holder,
        Self::Overnight,
        Self::Swing,
        Self::Rebalancer,
        Self::Mtf,
        Self::Futures,
        Self::Arbitrage,
        Self::ResultsNews,
        Self::IpoCorporateActions,
        Self::CommodityCurrency,
        Self::Algo,
        Self::Crypto,
    ];

    /// The stable code, such as `option-buyer`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Learner => "learner",
            Self::Scalper => "scalper",
            Self::IntradayShares => "intraday-shares",
            Self::OptionBuyer => "option-buyer",
            Self::OptionSeller => "option-seller",
            Self::Holder => "holder",
            Self::Overnight => "overnight",
            Self::Swing => "swing",
            Self::Rebalancer => "rebalancer",
            Self::Mtf => "mtf",
            Self::Futures => "futures",
            Self::Arbitrage => "arbitrage",
            Self::ResultsNews => "results-news",
            Self::IpoCorporateActions => "ipo-corporate-actions",
            Self::CommodityCurrency => "commodity-currency",
            Self::Algo => "algo",
            Self::Crypto => "crypto",
        }
    }

    /// The kind with this code.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }
}

/// One lesson.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lesson {
    /// The file's name without `.md`, such as `04-what-a-trade-costs`. It is
    /// what a client stores to remember a finished lesson.
    pub id: &'static str,
    /// The heading.
    pub title: &'static str,
    /// Who it is for. Empty means everyone.
    pub kinds: Vec<TraderKind>,
    /// How long it takes to read and try, in minutes.
    pub minutes: u8,
    /// The day its facts were last checked, as `YYYY-MM-DD`.
    pub checked: &'static str,
    /// The lesson as Markdown, without the task and the sources.
    pub body: &'static str,
    /// The task to do in Practice or on paper, as Markdown.
    pub task: &'static str,
    /// Where the facts come from, as a Markdown list. Empty if the lesson
    /// needs none.
    pub sources: &'static str,
}

impl Lesson {
    /// Whether everyone should read it.
    #[must_use]
    pub fn is_for_everyone(&self) -> bool {
        self.kinds.is_empty()
    }
}

/// One word and its meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word {
    /// The heading it stands under, such as `Orders`.
    pub group: &'static str,
    /// The word as the app writes it.
    pub word: &'static str,
    /// What it means, in one or two sentences.
    pub meaning: &'static str,
}

/// A lesson file that does not have the layout above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LessonError {
    /// The lesson's id.
    pub id: &'static str,
    /// What is wrong with it.
    pub problem: &'static str,
}

impl fmt::Display for LessonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "lesson {}: {}", self.id, self.problem)
    }
}

impl std::error::Error for LessonError {}

macro_rules! lesson {
    ($id:literal) => {
        (
            $id,
            include_str!(concat!("../../../docs/learn/lessons/", $id, ".md")),
        )
    };
}

/// The files, in reading order.
const FILES: &[(&str, &str)] = &[
    lesson!("01-what-you-are-buying"),
    lesson!("02-the-trading-day"),
    lesson!("03-order-types"),
    lesson!("04-what-a-trade-costs"),
    lesson!("05-how-much-to-risk"),
    lesson!("06-stops-and-gaps"),
    lesson!("07-delivery-intraday-and-overnight"),
    lesson!("08-practise-honestly"),
    lesson!("09-cash-pledge-and-margin"),
    lesson!("10-rules-for-orders-from-an-app"),
    lesson!("11-intraday-shares"),
    lesson!("12-scalping"),
    lesson!("13-futures"),
    lesson!("14-buying-options"),
    lesson!("15-the-greeks"),
    lesson!("16-selling-options"),
    lesson!("17-expiry-and-settlement"),
    lesson!("18-options-on-shares-you-hold"),
    lesson!("19-buy-today-sell-tomorrow"),
    lesson!("20-swing-trading"),
    lesson!("21-rebalancing"),
    lesson!("22-margin-trading-facility"),
    lesson!("23-trading-the-gap-between-two-prices"),
    lesson!("24-results-and-news"),
    lesson!("25-ipos-and-company-events"),
    lesson!("26-commodities"),
    lesson!("27-currency"),
    lesson!("28-testing-a-strategy"),
    lesson!("29-crypto-futures"),
];

const WORDS: &str = include_str!("../../../docs/learn/words.md");

const TASK: &str = "\n## Try it\n";
const SOURCES: &str = "\n## Sources\n";

fn parse(id: &'static str, text: &'static str) -> Result<Lesson, LessonError> {
    let wrong = |problem| LessonError { id, problem };
    let (head, rest) = text
        .strip_prefix("---\n")
        .and_then(|text| text.split_once("\n---\n"))
        .ok_or_else(|| wrong("it does not start with its details between --- marks"))?;
    let field = |name: &str| {
        head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key == name && !value.trim().is_empty()).then(|| value.trim())
        })
    };
    let kinds = match field("for").ok_or_else(|| wrong("`for` is missing"))? {
        "all" => Vec::new(),
        codes => codes
            .split(',')
            .map(|code| TraderKind::from_code(code.trim()))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| wrong("`for` names a kind of trader that does not exist"))?,
    };
    let (body, rest) = rest
        .split_once(TASK)
        .ok_or_else(|| wrong("it has no `Try it` section"))?;
    let (task, sources) = rest.split_once(SOURCES).unwrap_or((rest, ""));
    Ok(Lesson {
        id,
        title: field("title").ok_or_else(|| wrong("`title` is missing"))?,
        kinds,
        minutes: field("minutes")
            .and_then(|minutes| minutes.parse().ok())
            .ok_or_else(|| wrong("`minutes` is not a whole number"))?,
        checked: field("checked").ok_or_else(|| wrong("`checked` is missing"))?,
        body: body.trim(),
        task: task.trim(),
        sources: sources.trim(),
    })
}

/// Every lesson, in reading order.
///
/// # Errors
///
/// [`LessonError`] if a file built into the app is not laid out as a lesson.
/// The tests read every file, so a release cannot hold one.
pub fn lessons() -> Result<&'static [Lesson], LessonError> {
    static LESSONS: OnceLock<Result<Vec<Lesson>, LessonError>> = OnceLock::new();
    LESSONS
        .get_or_init(|| FILES.iter().map(|&(id, text)| parse(id, text)).collect())
        .as_deref()
        .map_err(Clone::clone)
}

/// The lessons for one kind of trader: the ones for everyone and the ones
/// that name the kind, in reading order.
///
/// # Errors
///
/// As [`lessons`].
pub fn lessons_for(kind: TraderKind) -> Result<Vec<&'static Lesson>, LessonError> {
    Ok(lessons()?
        .iter()
        .filter(|lesson| lesson.is_for_everyone() || lesson.kinds.contains(&kind))
        .collect())
}

/// Every word the app explains, group by group.
#[must_use]
pub fn words() -> &'static [Word] {
    static PARSED: OnceLock<Vec<Word>> = OnceLock::new();
    PARSED.get_or_init(|| {
        let mut group = "";
        let mut words = Vec::new();
        for line in WORDS.lines() {
            if let Some(name) = line.strip_prefix("## ") {
                group = name.trim();
            } else if let Some((word, meaning)) = line
                .strip_prefix("| ")
                .and_then(|row| row.strip_suffix(" |"))
                .and_then(|row| row.split_once(" | "))
                && word != "Word"
            {
                words.push(Word {
                    group,
                    word,
                    meaning,
                });
            }
        }
        words
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "---\ntitle: T\nfor: algo, crypto\nminutes: 3\nchecked: 2026-12-28\n---\n\nBody\n\n## Try it\n\nTask\n";

    #[test]
    fn a_lesson_splits_into_its_parts() {
        let lesson = parse("x", GOOD).unwrap();
        assert_eq!(lesson.kinds, [TraderKind::Algo, TraderKind::Crypto]);
        assert_eq!((lesson.title, lesson.minutes), ("T", 3));
        assert_eq!(
            (lesson.body, lesson.task, lesson.sources),
            ("Body", "Task", "")
        );
        assert!(!lesson.is_for_everyone());
    }

    #[test]
    fn a_badly_laid_out_lesson_says_what_is_wrong() {
        for (from, to, part) in [
            ("---\ntitle", "title", "---"),
            ("title: T", "title:", "title"),
            ("crypto", "nobody", "kind of trader"),
            ("minutes: 3", "minutes: few", "minutes"),
            ("checked: 2026-12-28\n", "", "checked"),
            ("## Try it", "## Later", "Try it"),
        ] {
            let text = GOOD.replacen(from, to, 1);
            assert_ne!(text, GOOD);
            let error = parse("x", Box::leak(text.into_boxed_str())).unwrap_err();
            assert!(error.to_string().contains(part), "{error}");
        }
    }
}
