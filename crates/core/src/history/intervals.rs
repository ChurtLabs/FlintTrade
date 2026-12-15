//! Interval codes: a broker's choices, the shared ones, and the download's
//! canonical spelling.

/// The intraday interval codes a broker serves in chunks of about a month,
/// and the normaliser cuts at the session close.
pub const INTRADAY_INTERVALS: [&str; 8] = ["1m", "2m", "3m", "5m", "10m", "15m", "30m", "1h"];

/// Whether `code` is one of [`INTRADAY_INTERVALS`] (exact spelling).
#[must_use]
pub fn is_intraday(code: &str) -> bool {
    INTRADAY_INTERVALS.contains(&code)
}

/// The spelling a download asks the broker for: `1d` is `D`, every other
/// code is kept as given (unknown ones too).
#[must_use]
pub fn canonical_interval(code: &str) -> &str {
    if code == "1d" { "D" } else { code }
}

/// The interval choices a broker's capability declares: its intraday minutes
/// (sorted, each once, whole hours as `Nh` and the rest as `Nm`) and then its
/// calendar codes lower-cased, each choice once, first spelling kept.
#[must_use]
pub fn interval_choices(minutes: &[i64], calendar: &[&str]) -> Vec<String> {
    let mut sorted = minutes.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let intraday = sorted.into_iter().map(|minute| {
        if minute.rem_euclid(60) == 0 {
            format!("{}h", minute.div_euclid(60))
        } else {
            format!("{minute}m")
        }
    });
    let mut choices: Vec<String> = Vec::new();
    for choice in intraday.chain(calendar.iter().map(|code| code.to_lowercase())) {
        if !choices.contains(&choice) {
            choices.push(choice);
        }
    }
    choices
}

/// The intervals every list holds, in the first list's order; none for no
/// lists.
#[must_use]
pub fn common_intervals(lists: &[Vec<String>]) -> Vec<String> {
    let Some((first, rest)) = lists.split_first() else {
        return Vec::new();
    };
    first
        .iter()
        .filter(|interval| rest.iter().all(|list| list.contains(interval)))
        .cloned()
        .collect()
}
