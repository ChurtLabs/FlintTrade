//! Names: the old spellings of Pine's words, and names FlintTrade accepts.

use flinttrade_strategy::words;

/// The words of `ta.` that had no prefix before version 5.
const TA: &[&str] = &[
    "alma",
    "atr",
    "barssince",
    "bb",
    "bbw",
    "cci",
    "change",
    "cmo",
    "cog",
    "correlation",
    "cross",
    "crossover",
    "crossunder",
    "cum",
    "dev",
    "dmi",
    "ema",
    "falling",
    "highest",
    "highestbars",
    "hma",
    "kc",
    "kcw",
    "linreg",
    "lowest",
    "lowestbars",
    "macd",
    "median",
    "mfi",
    "mode",
    "mom",
    "obv",
    "percentile_linear_interpolation",
    "percentile_nearest_rank",
    "percentrank",
    "pivothigh",
    "pivotlow",
    "range",
    "rising",
    "rma",
    "roc",
    "rsi",
    "sar",
    "sma",
    "stdev",
    "stoch",
    "supertrend",
    "swma",
    "tr",
    "tsi",
    "valuewhen",
    "variance",
    "vwap",
    "vwma",
    "wma",
    "wpr",
];

/// The words of `math.` that had no prefix before version 5.
const MATH: &[&str] = &[
    "abs",
    "acos",
    "asin",
    "atan",
    "avg",
    "ceil",
    "cos",
    "exp",
    "floor",
    "log",
    "log10",
    "max",
    "min",
    "pow",
    "random",
    "round",
    "sign",
    "sin",
    "sqrt",
    "sum",
    "tan",
    "todegrees",
    "toradians",
];

/// The version 6 name of a built-in word.
pub fn modern(word: &str, version: u32) -> String {
    if version >= 5 || word.contains('.') {
        return word.to_owned();
    }
    let named = format!("color.{word}");
    if version < 4 && colour(&named).is_some() {
        return named;
    }
    let same = match word {
        "security" => "request.security",
        "n" => "bar_index",
        "tickerid" => "syminfo.tickerid",
        "ticker" => "syminfo.ticker",
        "period" => "timeframe.period",
        "isintraday" => "timeframe.isintraday",
        "study" => "indicator",
        "heikinashi" => "ticker.heikinashi",
        "tostring" => "str.tostring",
        _ if TA.contains(&word) => return format!("ta.{word}"),
        _ if MATH.contains(&word) => return format!("math.{word}"),
        _ => word,
    };
    same.to_owned()
}

/// One of Pine's named colours, as TradingView shows it.
pub fn colour(word: &str) -> Option<f64> {
    let rgb = match word.strip_prefix("color.")? {
        "aqua" => 0x00_BC_D4,
        "black" => 0x36_3A_45,
        "blue" => 0x21_96_F3,
        "fuchsia" => 0xE0_40_FB,
        "gray" => 0x78_7B_86,
        "green" => 0x4C_AF_50,
        "lime" => 0x00_E6_76,
        "maroon" => 0x88_0E_4F,
        "navy" => 0x31_1B_92,
        "olive" => 0x80_80_00,
        "orange" => 0xFF_98_00,
        "purple" => 0x9C_27_B0,
        "red" => 0xF2_36_45,
        "silver" => 0xB2_B5_BE,
        "teal" => 0x08_99_81,
        "white" => 0xFF_FF_FF,
        "yellow" => 0xFD_D8_35,
        _ => return None,
    };
    Some(f64::from(rgb))
}

/// Whether a word is a choice of how something is drawn.
pub fn is_style(word: &str) -> bool {
    const FAMILIES: &[&str] = &[
        "shape", "location", "size", "plot", "extend", "label", "line", "box", "table", "position",
        "text", "display", "format", "hline", "xloc", "yloc", "font", "linefill", "polyline",
    ];
    word.split_once('.')
        .is_some_and(|(family, _)| FAMILIES.contains(&family))
}

/// Whether a call only draws, alerts or writes, and gives back nothing an
/// order could use.
pub fn is_drawing(callee: &str) -> bool {
    const WORDS: &[&str] = &[
        "plot",
        "plotshape",
        "plotchar",
        "plotarrow",
        "plotbar",
        "plotcandle",
        "bgcolor",
        "barcolor",
        "fill",
        "hline",
        "alert",
        "alertcondition",
        "max_bars_back",
    ];
    const FAMILIES: &[&str] = &[
        "label.",
        "line.",
        "linefill.",
        "box.",
        "table.",
        "polyline.",
        "log.",
        "chart.",
    ];
    WORDS.contains(&callee) || FAMILIES.iter().any(|family| callee.starts_with(family))
}

/// The nearest name FlintTrade accepts.
pub fn plain(name: &str) -> String {
    let mut plain: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(56)
        .collect();
    if !plain
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        plain.insert(0, '_');
    }
    if words::is_taken(&plain) {
        plain.push('_');
    }
    plain
}

/// A name made from the words shown beside a setting.
pub fn from_label(label: &str) -> String {
    let words: Vec<String> = label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if words.is_empty() {
        "setting_".to_owned()
    } else {
        plain(&words.join("_"))
    }
}
