//! Which platform a strategy came from.

use serde_json::Value;

use crate::{Import, Options};

/// A platform whose strategies are read here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// TradingView's Pine Script.
    Pine,
    /// Python: a script or a notebook.
    Python,
    /// A workflow from OpenAlgo Flow.
    OpenAlgoFlow,
    /// An AmiBroker formula.
    AmiBroker,
    /// A Chartink scan.
    Chartink,
    /// A strategy exported from Tradetron.
    Tradetron,
    /// A strategy of AlgoTest.
    AlgoTest,
}

impl Platform {
    /// Works out the platform from the text; `None` when it can't tell, so
    /// the user picks it. Comments don't count.
    #[must_use]
    pub fn guess(source: &str) -> Option<Self> {
        let code = crate::fence::code(source);
        let source = code.as_deref().unwrap_or(source);
        let source = source.trim_start_matches('\u{feff}').trim_start();
        if source.starts_with(['{', '[']) {
            return from_json(source);
        }
        if source
            .lines()
            .any(|line| line.trim_start().starts_with("//@version"))
        {
            return Some(Self::Pine);
        }
        let code = without_comments(source);
        if code.iter().any(|line| line.starts_with("def on_candle(")) {
            return None; // FlintTrade's own code view
        }
        let any = |test: fn(&str) -> bool| code.iter().any(|line| test(line));
        if any(is_python) {
            Some(Self::Python)
        } else if any(is_pine) {
            Some(Self::Pine)
        } else if any(is_formula) && !any(|line| line.starts_with("void ")) {
            Some(Self::AmiBroker)
        } else if any(is_scan) {
            Some(Self::Chartink)
        } else {
            None
        }
    }

    /// Converts `source` with this platform's reader.
    #[must_use]
    pub fn convert(self, source: &str, options: &Options) -> Import {
        match crate::fence::code(source) {
            Some(code) => crate::fence::restore(source, self.read(&code, options)),
            None => self.read(source, options),
        }
    }

    fn read(self, source: &str, options: &Options) -> Import {
        match self {
            Self::Pine => crate::pine::convert(source, options),
            Self::Python => crate::python::convert(source, options),
            Self::OpenAlgoFlow => crate::flow::convert(source, options),
            Self::AmiBroker => crate::amibroker::convert(source, options),
            Self::Chartink => crate::chartink::convert(source),
            Self::Tradetron => crate::tradetron::convert(source),
            Self::AlgoTest => crate::algotest::convert(source),
        }
    }
}

fn from_json(source: &str) -> Option<Platform> {
    let value: Value = serde_json::from_str(source).ok()?;
    if value.get("cells").is_some_and(Value::is_array) {
        Some(Platform::Python)
    } else if ["nodes", "edges"]
        .iter()
        .all(|part| value.get(part).is_some_and(Value::is_array))
    {
        Some(Platform::OpenAlgoFlow)
    } else if crate::tradetron::is_own(&value) {
        Some(Platform::Tradetron)
    } else if crate::algotest::is_own(&value) {
        Some(Platform::AlgoTest)
    } else {
        None
    }
}

/// The lines that hold code, without the space before them. A comment after
/// code on its line stays, since the tests below look at how a line starts.
fn without_comments(source: &str) -> Vec<&str> {
    let mut inside = false;
    let mut code = Vec::new();
    for line in source.lines() {
        let mut line = line.trim();
        if !inside && line.starts_with("/*") {
            inside = true;
        }
        if inside {
            let Some((_, after)) = line.split_once("*/") else {
                continue;
            };
            inside = false;
            line = after.trim_start();
        }
        if !line.is_empty() && !line.starts_with("//") && !line.starts_with('#') {
            code.push(line);
        }
    }
    code
}

/// An import, or the first line of a function or a class.
fn is_python(line: &str) -> bool {
    if let Some(what) = line.strip_prefix("import ") {
        // Pine's own imports name a user and a version: `someone/ta/7`.
        return !what.contains(['/', ';']);
    }
    if let Some(what) = line.strip_prefix("from ") {
        return what.contains(" import ");
    }
    (line.starts_with("def ") || line.starts_with("class ")) && line.ends_with(':')
}

/// The call that every Pine script has.
fn is_pine(line: &str) -> bool {
    ["strategy(", "indicator(", "study("]
        .iter()
        .any(|call| line.starts_with(call))
}

/// One of AmiBroker's own calls, or a value given to one of its signals.
fn is_formula(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    let own = [
        "_section_begin",
        "settradedelays",
        "setpositionsize",
        "applystop",
        "setoption",
    ];
    if own.iter().any(|call| line.starts_with(call)) {
        return true;
    }
    line.split_once('=').is_some_and(|(name, value)| {
        ["buy", "sell", "short", "cover"].contains(&name.trim()) && !value.starts_with('=')
    })
}

/// A scan's formula, which names its group of shares first, or a filter that
/// starts with a candle.
fn is_scan(line: &str) -> bool {
    let group = line
        .strip_prefix('(')
        .is_some_and(|rest| rest.trim_start().starts_with('{'));
    let line = line.to_ascii_lowercase();
    group
        || line.starts_with("stock passes")
        || line.starts_with("latest ")
        || line.starts_with("[0] ")
}
