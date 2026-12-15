//! The history publication's merge: several sources' bars for one series,
//! checked against a versioned calendar and chosen by priority.
//!
//! The caller validates each part with its own contract rules (identity,
//! scope, source, bar and timestamp readers) and hands over the results; a
//! part whose validation raised is a [`Slot`] holding the error's number,
//! which this merge answers with [`Stop::Raised`] at the point the error
//! stops the publication. Everything else is decided here, in the order the
//! Python publication checks it:
//!
//! 1. The policy: a supported mode, the explicit duplicate and conflict
//!    policies, a revision, a non-empty priority of distinct sources (one
//!    for `single`), and non-empty sessions.
//! 2. The sessions: each must end after it starts on a whole number of
//!    intervals; together they name the expected bar times (UTC ISO text),
//!    which may not overlap or pass [`MAX_EXPECTED`].
//! 3. Each contributor: a new source, the series' identity, its retrieval
//!    time, revision and status, and bars on the calendar, not after the
//!    retrieval (nor published after it), with identical duplicates only.
//!    An unavailable source holds no bars.
//! 4. Every planned source must have reported; then priority picks each
//!    bar time's whole bar, recording any differing bar from a later source
//!    as a conflict (or stopping, under `reject`).

use std::collections::{HashMap, HashSet};

use time::OffsetDateTime;

/// The most bar times one publication may expect.
pub const MAX_EXPECTED: usize = 1_000_000;

/// A validated part, or the number of the error validating it raised.
pub type Slot<T> = Result<T, usize>;

/// How sources combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// One source.
    Single,
    /// Later sources fill the earlier ones' gaps.
    PriorityFillGaps,
}

/// What a conflict between sources does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conflicts {
    /// Stop the publication.
    Reject,
    /// Keep the earlier source's bar and record the conflict.
    PreferPriority,
}

/// A source's (or the publication's) outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Every expected bar.
    Available,
    /// Some.
    Partial,
    /// None.
    Unavailable,
}

impl Status {
    /// The status code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Partial => "partial",
            Self::Unavailable => "unavailable",
        }
    }

    /// The status a code names.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "available" => Some(Self::Available),
            "partial" => Some(Self::Partial),
            "unavailable" => Some(Self::Unavailable),
            _ => None,
        }
    }
}

/// The priority list as given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Priority {
    /// The items, when the priority is a list: each source id, or `None`
    /// for an item that is not text (which no source can match).
    pub items: Option<Vec<Option<String>>>,
    /// Whether the items are distinct (the host's own equality); read only
    /// for a non-empty list.
    pub distinct: Slot<bool>,
}

/// One calendar session, in microseconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    /// Its start.
    pub start: Slot<i64>,
    /// Its end.
    pub end: Slot<i64>,
}

/// The publication's policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// The mode; `None` for one not supported.
    pub mode: Slot<Option<Mode>>,
    /// Whether the duplicate policy is `identical_only`.
    pub identical_only: Slot<bool>,
    /// The conflict policy; `None` for one not supported.
    pub conflicts: Slot<Option<Conflicts>>,
    /// The policy revision's validation.
    pub revision: Slot<()>,
    /// The source priority.
    pub priority: Slot<Priority>,
    /// The sessions; `None` unless a non-empty list.
    pub sessions: Slot<Option<Vec<Session>>>,
}

/// One validated bar.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceBar {
    /// Its time as UTC ISO text (`2026-01-05T03:46:00+00:00`).
    pub timestamp: String,
    /// Its time, in microseconds since the Unix epoch.
    pub at: i64,
    /// Open, high, low and close.
    pub prices: [f64; 4],
    /// Volume, when given.
    pub volume: Option<f64>,
    /// Open interest, when given.
    pub oi: Option<f64>,
    /// When it was published, as UTC ISO text and microseconds.
    pub published: Option<(String, i64)>,
}

impl SourceBar {
    fn fields(&self) -> [Option<f64>; 6] {
        let [open, high, low, close] = self.prices;
        [
            Some(open),
            Some(high),
            Some(low),
            Some(close),
            self.volume,
            self.oi,
        ]
    }

    fn same_observation(&self, other: &Self) -> bool {
        self.fields() == other.fields()
    }
}

/// One contributor's report.
#[derive(Debug, Clone, PartialEq)]
pub struct Contributor {
    /// The source's connection id.
    pub source: Slot<String>,
    /// Whether its identity is the series' identity.
    pub same_identity: Slot<bool>,
    /// When it was retrieved, in microseconds since the Unix epoch.
    pub retrieved: Slot<i64>,
    /// The source revision's validation.
    pub revision: Slot<()>,
    /// Its status; `None` for one not known.
    pub status: Slot<Option<Status>>,
    /// Its bars.
    pub bars: Slot<Vec<Slot<SourceBar>>>,
}

/// Why a publication was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `unsupported history mode`.
    UnsupportedMode,
    /// `explicit duplicate and conflict policies required`.
    PoliciesRequired,
    /// `explicit unique source priority required`.
    PriorityRequired,
    /// `single history requires one source`.
    SingleNeedsOne,
    /// `versioned calendar sessions required`.
    SessionsRequired,
    /// `session alignment`.
    SessionAlignment,
    /// `overlapping sessions`.
    OverlappingSessions,
    /// `history window exceeds publication bound`.
    WindowBound,
    /// `duplicate contributor`.
    DuplicateContributor,
    /// `incompatible instrument, venue, units, calendar or adjustment`.
    IncompatibleIdentity,
    /// `source status required`.
    StatusRequired,
    /// `bar outside calendar/session alignment`.
    OutsideCalendar,
    /// `retrieval precedes observation or publication`.
    RetrievalPrecedes,
    /// `conflicting duplicate within source revision`.
    ConflictingDuplicate,
    /// `unavailable contributor contains observations`.
    UnavailableWithBars,
    /// `every planned source must report its outcome`.
    OutcomeMissing,
    /// `conflicting historical observations`.
    ConflictingObservations,
}

impl Refusal {
    /// The refusal's code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::UnsupportedMode => "unsupported_mode",
            Self::PoliciesRequired => "policies_required",
            Self::PriorityRequired => "priority_required",
            Self::SingleNeedsOne => "single_needs_one",
            Self::SessionsRequired => "sessions_required",
            Self::SessionAlignment => "session_alignment",
            Self::OverlappingSessions => "overlapping_sessions",
            Self::WindowBound => "window_bound",
            Self::DuplicateContributor => "duplicate_contributor",
            Self::IncompatibleIdentity => "incompatible_identity",
            Self::StatusRequired => "status_required",
            Self::OutsideCalendar => "outside_calendar",
            Self::RetrievalPrecedes => "retrieval_precedes",
            Self::ConflictingDuplicate => "conflicting_duplicate",
            Self::UnavailableWithBars => "unavailable_with_bars",
            Self::OutcomeMissing => "outcome_missing",
            Self::ConflictingObservations => "conflicting_observations",
        }
    }
}

/// Where a publication stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// A rule refused it.
    Refused(Refusal),
    /// The validation numbered here raised.
    Raised(usize),
}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

fn take<T>(slot: &Slot<T>) -> Result<&T, Stop> {
    slot.as_ref().map_err(|id| Stop::Raised(*id))
}

/// A contributor's kept bars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    /// Positions of its bars, one per time (the last of identical
    /// duplicates), ordered by time.
    pub bars: Vec<usize>,
    /// How many identical duplicates it repeated.
    pub duplicates: usize,
    /// Its status.
    pub status: Status,
}

/// A later source's bar that differs from the chosen one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The bar time.
    pub timestamp: String,
    /// The chosen bar: (contributor, bar position).
    pub selected: (usize, usize),
    /// The differing bar.
    pub other: (usize, usize),
}

/// What a publication holds, by position in the caller's input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    /// Each contributor's kept bars, in input order.
    pub partitions: Vec<Partition>,
    /// Contributors in priority order.
    pub order: Vec<usize>,
    /// The chosen bars, by time: (contributor, bar position).
    pub chosen: Vec<(usize, usize)>,
    /// Conflicts, in the order found.
    pub conflicts: Vec<Conflict>,
    /// How many bar times the calendar expects.
    pub expected: usize,
    /// Expected times with no bar, in order.
    pub missing: Vec<String>,
    /// The publication's status.
    pub status: Status,
}

/// Python's `datetime.isoformat()` of a UTC instant:
/// `YYYY-MM-DDTHH:MM:SS[.ffffff]+00:00`.
#[must_use]
pub fn utc_iso(micros: i64) -> Option<String> {
    let moment = OffsetDateTime::from_unix_timestamp_nanos(i128::from(micros) * 1_000).ok()?;
    let (date, time) = (moment.date(), moment.time());
    let fraction = match time.microsecond() {
        0 => String::new(),
        micro => format!(".{micro:06}"),
    };
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{fraction}+00:00",
        date.year(),
        u8::from(date.month()),
        date.day(),
        time.hour(),
        time.minute(),
        time.second()
    ))
}

const MICROS_PER_SECOND: i64 = 1_000_000;

/// The expected bar times of the sessions, in calendar order.
fn expected_times(sessions: &[Session], interval_seconds: i64) -> Result<Vec<String>, Stop> {
    let mut expected: HashSet<String> = HashSet::new();
    let mut ordered = Vec::new();
    for session in sessions {
        let start = *take(&session.start)?;
        let end = *take(&session.end)?;
        let span = end - start;
        // A span with a fraction of a second is never whole intervals.
        if span <= 0
            || span % MICROS_PER_SECOND != 0
            || (span / MICROS_PER_SECOND) % interval_seconds != 0
        {
            return Err(Refusal::SessionAlignment.into());
        }
        let step = interval_seconds * MICROS_PER_SECOND;
        let mut cursor = start;
        while cursor < end {
            let key = utc_iso(cursor).ok_or(Refusal::SessionAlignment)?;
            if !expected.insert(key.clone()) {
                return Err(Refusal::OverlappingSessions.into());
            }
            ordered.push(key);
            if expected.len() > MAX_EXPECTED {
                return Err(Refusal::WindowBound.into());
            }
            cursor += step;
        }
    }
    Ok(ordered)
}

/// One contributor's bars, checked: `(bars by time, duplicates)`.
fn contributor_bars(
    bars: &[Slot<SourceBar>],
    expected: &HashSet<&str>,
    retrieved: i64,
) -> Result<(Vec<usize>, usize), Stop> {
    let mut kept: HashMap<&str, usize> = HashMap::new();
    let mut duplicates = 0;
    for (position, bar) in bars.iter().enumerate() {
        let bar = take(bar)?;
        if !expected.contains(bar.timestamp.as_str()) {
            return Err(Refusal::OutsideCalendar.into());
        }
        if bar.at > retrieved
            || bar
                .published
                .as_ref()
                .is_some_and(|(_, at)| *at > retrieved)
        {
            return Err(Refusal::RetrievalPrecedes.into());
        }
        if let Some(earlier) = kept.get(bar.timestamp.as_str()) {
            let earlier = take(&bars[*earlier])?;
            if earlier != bar {
                return Err(Refusal::ConflictingDuplicate.into());
            }
            duplicates += 1;
        }
        kept.insert(bar.timestamp.as_str(), position);
    }
    let mut order: Vec<(&str, usize)> = kept.into_iter().collect();
    order.sort_unstable();
    Ok((
        order.into_iter().map(|(_, position)| position).collect(),
        duplicates,
    ))
}

/// Merges a publication (see the module notes). `interval_seconds` is the
/// validated identity's (positive); `contributors` the validated reports.
///
/// # Errors
///
/// The first [`Stop`]: a rule's refusal or a validation that raised.
pub fn publish(
    interval_seconds: i64,
    policy: &Policy,
    contributors: &Slot<Vec<Contributor>>,
) -> Result<Publication, Stop> {
    let Some(mode) = *take(&policy.mode)? else {
        return Err(Refusal::UnsupportedMode.into());
    };
    if !*take(&policy.identical_only)? {
        return Err(Refusal::PoliciesRequired.into());
    }
    let Some(conflict_rule) = *take(&policy.conflicts)? else {
        return Err(Refusal::PoliciesRequired.into());
    };
    take(&policy.revision)?;
    let priority = take(&policy.priority)?;
    let items = match &priority.items {
        Some(items) if !items.is_empty() => items,
        _ => return Err(Refusal::PriorityRequired.into()),
    };
    if !*take(&priority.distinct)? {
        return Err(Refusal::PriorityRequired.into());
    }
    if mode == Mode::Single && items.len() != 1 {
        return Err(Refusal::SingleNeedsOne.into());
    }
    let Some(sessions) = take(&policy.sessions)? else {
        return Err(Refusal::SessionsRequired.into());
    };
    let ordered = expected_times(sessions, interval_seconds)?;
    let expected: HashSet<&str> = ordered.iter().map(String::as_str).collect();

    let contributors = take(contributors)?;
    let mut partitions: Vec<Partition> = Vec::new();
    let mut ids: HashMap<&str, usize> = HashMap::new();
    for contributor in contributors {
        let source = take(&contributor.source)?;
        if ids.contains_key(source.as_str()) {
            return Err(Refusal::DuplicateContributor.into());
        }
        if !*take(&contributor.same_identity)? {
            return Err(Refusal::IncompatibleIdentity.into());
        }
        let retrieved = *take(&contributor.retrieved)?;
        take(&contributor.revision)?;
        let Some(status) = *take(&contributor.status)? else {
            return Err(Refusal::StatusRequired.into());
        };
        let (bars, duplicates) = contributor_bars(take(&contributor.bars)?, &expected, retrieved)?;
        if status == Status::Unavailable && !bars.is_empty() {
            return Err(Refusal::UnavailableWithBars.into());
        }
        ids.insert(source.as_str(), partitions.len());
        partitions.push(Partition {
            bars,
            duplicates,
            status,
        });
    }
    let planned: HashSet<Option<&str>> = items.iter().map(Option::as_deref).collect();
    let reported: HashSet<Option<&str>> = ids.keys().map(|id| Some(*id)).collect();
    if planned != reported {
        return Err(Refusal::OutcomeMissing.into());
    }
    let order: Vec<usize> = items
        .iter()
        .filter_map(|item| item.as_deref().and_then(|id| ids.get(id).copied()))
        .collect();

    let bar = |(contributor, position): (usize, usize)| -> Result<&SourceBar, Stop> {
        let bars = take(&contributors[contributor].bars)?;
        take(&bars[position])
    };
    let mut chosen: HashMap<&str, (usize, usize)> = HashMap::new();
    let mut conflicts = Vec::new();
    for &contributor in &order {
        for &position in &partitions[contributor].bars {
            let candidate = bar((contributor, position))?;
            match chosen.get(candidate.timestamp.as_str()) {
                Some(&selected) => {
                    if !bar(selected)?.same_observation(candidate) {
                        conflicts.push(Conflict {
                            timestamp: candidate.timestamp.clone(),
                            selected,
                            other: (contributor, position),
                        });
                        if conflict_rule == Conflicts::Reject {
                            return Err(Refusal::ConflictingObservations.into());
                        }
                    }
                }
                None => {
                    chosen.insert(candidate.timestamp.as_str(), (contributor, position));
                }
            }
        }
    }
    let mut missing: Vec<String> = ordered
        .iter()
        .filter(|key| !chosen.contains_key(key.as_str()))
        .cloned()
        .collect();
    missing.sort_unstable();
    let status = if chosen.is_empty() {
        Status::Unavailable
    } else if missing.is_empty() && partitions.iter().all(|p| p.status == Status::Available) {
        Status::Available
    } else {
        Status::Partial
    };
    let mut by_time: Vec<(&str, (usize, usize))> = chosen.into_iter().collect();
    by_time.sort_unstable();
    Ok(Publication {
        partitions,
        order,
        chosen: by_time.into_iter().map(|(_, pick)| pick).collect(),
        conflicts,
        expected: ordered.len(),
        missing,
        status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_iso_matches_python() {
        assert_eq!(utc_iso(0).as_deref(), Some("1970-01-01T00:00:00+00:00"));
        assert_eq!(
            utc_iso(1_500_000).as_deref(),
            Some("1970-01-01T00:00:01.500000+00:00")
        );
        assert_eq!(
            utc_iso(-62_135_596_800_000_000).as_deref(),
            Some("0001-01-01T00:00:00+00:00")
        );
    }

    #[test]
    fn sessions_expand_on_the_interval() {
        let session = Session {
            start: Ok(0),
            end: Ok(180_000_000),
        };
        let times = expected_times(&[session], 60).expect("times");
        assert_eq!(times.len(), 3);
        assert_eq!(
            expected_times(&[session, session], 60),
            Err(Stop::Refused(Refusal::OverlappingSessions))
        );
        let ragged = Session {
            start: Ok(0),
            end: Ok(90_000_000),
        };
        assert_eq!(
            expected_times(&[ragged], 60),
            Err(Stop::Refused(Refusal::SessionAlignment))
        );
        let raised = Session {
            start: Err(4),
            end: Ok(0),
        };
        assert_eq!(expected_times(&[raised], 60), Err(Stop::Raised(4)));
    }
}
