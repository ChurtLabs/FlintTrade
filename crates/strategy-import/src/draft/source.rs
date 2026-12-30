//! The platforms an AI drafts from.

/// Where the original comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// MetaTrader 4 or 5.
    MetaTrader,
    /// NinjaTrader.
    NinjaTrader,
    /// TradeStation's EasyLanguage.
    EasyLanguage,
    /// The formulas of a workbook, as [`crate::files`] writes them.
    Excel,
    /// Code for any other platform.
    Other,
    /// The user's own words.
    Words,
}

/// Function names that send or change an order, in small letters. Those
/// after a dot are common words, so they only count as `trade.Buy(`.
const META_TRADER: &[&str] = &[
    "ordersend",
    "ordersendasync",
    "orderclose",
    "orderclosebyorder",
    "ordercloseby",
    "ordermodify",
    "orderdelete",
    "orderopen",
    "positionopen",
    "positionclose",
    "positioncloseby",
    "positionclosepartial",
    "positionmodify",
    ".buy",
    ".sell",
    ".buylimit",
    ".buystop",
    ".selllimit",
    ".sellstop",
];
const NINJA_TRADER: &[&str] = &[
    "enterlong",
    "enterlonglimit",
    "enterlongmit",
    "enterlongstoplimit",
    "enterlongstopmarket",
    "entershort",
    "entershortlimit",
    "entershortmit",
    "entershortstoplimit",
    "entershortstopmarket",
    "exitlong",
    "exitlonglimit",
    "exitlongmit",
    "exitlongstoplimit",
    "exitlongstopmarket",
    "exitshort",
    "exitshortlimit",
    "exitshortmit",
    "exitshortstoplimit",
    "exitshortstopmarket",
    "setstoploss",
    "setprofittarget",
    "settrailstop",
    "setparabolicstop",
    "submitorderunmanaged",
    "changeorder",
    "cancelorder",
    "atmstrategycreate",
    "atmstrategyclose",
];
const EASY_LANGUAGE: &[&str] = &[
    "buy",
    "sell",
    "sellshort",
    "buytocover",
    "setstoploss",
    "setprofittarget",
    "setbreakeven",
    "setdollartrailing",
    "setpercenttrailing",
    "setexitonclose",
];

impl Source {
    /// Its short name, which an import is saved under.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::MetaTrader => "metatrader",
            Self::NinjaTrader => "ninjatrader",
            Self::EasyLanguage => "easylanguage",
            Self::Excel => "excel",
            Self::Other => "other",
            Self::Words => "words",
        }
    }

    /// Its name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::MetaTrader => "MetaTrader",
            Self::NinjaTrader => "NinjaTrader",
            Self::EasyLanguage => "TradeStation EasyLanguage",
            Self::Excel => "Excel formulas",
            Self::Other => "another platform",
            Self::Words => "the user's own words",
        }
    }

    /// Works out the platform from the text; `None` when it can't tell. Ask
    /// [`Platform::guess`](crate::Platform::guess) first: what it knows needs
    /// no AI.
    #[must_use]
    pub fn guess(text: &str) -> Option<Self> {
        let lower = text.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
        if has(&[
            "ontick(",
            "oncalculate(",
            "<trade\\trade.mqh>",
            "ordersend(",
        ]) || (has(&["int start("]) && has(&["extern ", "input "]))
        {
            Some(Self::MetaTrader)
        } else if has(&["onbarupdate(", "ninjatrader."]) {
            Some(Self::NinjaTrader)
        } else if has(&[
            " next bar ",
            "this bar on close",
            "buy to cover",
            "sell short ",
        ]) && has(&["input", "variable", "vars:", "var:", " then"])
        {
            Some(Self::EasyLanguage)
        } else {
            None
        }
    }

    /// Whether `line` sends or changes an order.
    pub(super) fn orders(self, line: &str) -> bool {
        let names: &[&[&str]] = match self {
            Self::MetaTrader => &[META_TRADER],
            Self::NinjaTrader => &[NINJA_TRADER],
            Self::EasyLanguage => &[EASY_LANGUAGE],
            Self::Other => &[META_TRADER, NINJA_TRADER, EASY_LANGUAGE],
            Self::Excel | Self::Words => &[],
        };
        let line = line.split("//").next().unwrap_or_default().to_lowercase();
        let mut before = ' ';
        for word in line.split_inclusive(|c: char| !(c.is_alphanumeric() || c == '_')) {
            let name = word.trim_end_matches(|c: char| !(c.is_alphanumeric() || c == '_'));
            let is_order = names.iter().any(|names| {
                names.iter().any(|order| match order.strip_prefix('.') {
                    Some(order) => before == '.' && name == order,
                    None => name == *order,
                })
            });
            if is_order {
                return true;
            }
            before = word.chars().last().unwrap_or(' ');
        }
        false
    }

    /// Which lines of `text` are empty, only a comment or only brackets.
    pub(super) fn blank_lines(self, text: &str) -> Vec<bool> {
        let (open, close) = match self {
            Self::EasyLanguage => ("{", "}"),
            _ => ("/*", "*/"),
        };
        let is_code = !matches!(self, Self::Excel | Self::Words);
        let mut in_comment = false;
        text.lines()
            .map(|line| {
                let mut kept = String::new();
                let mut rest = line;
                loop {
                    if !is_code {
                        break;
                    }
                    if in_comment {
                        let Some(at) = rest.find(close) else {
                            rest = "";
                            break;
                        };
                        rest = &rest[at + close.len()..];
                        in_comment = false;
                    }
                    let note = rest.find("//").unwrap_or(rest.len());
                    let Some(at) = rest.find(open).filter(|at| *at < note) else {
                        rest = &rest[..note];
                        break;
                    };
                    kept.push_str(&rest[..at]);
                    rest = &rest[at + open.len()..];
                    in_comment = true;
                }
                kept.push_str(rest);
                !kept.contains(char::is_alphanumeric)
            })
            .collect()
    }
}
