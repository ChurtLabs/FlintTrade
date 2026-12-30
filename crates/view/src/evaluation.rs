//! Evaluation and adoption on the desk, in words: the decision model's
//! state, the model runs and adoptions the engine holds, a model run with
//! its trials side by side, an adoption with the qualification evidence it
//! rested on, the saved models' ONNX copies and manifests, signal
//! retraining, and the Live qualification record.
//!
//! Every part is read only. The decision model's state comes from
//! [`Ping`] ([`crate::engine::route::PING`]) on every refresh. The model
//! runs ([`run_row`]) and adoptions ([`adoption_row`]) are listed newest
//! first a page at a time ([`next_offset`], [`append_new`]); picking one,
//! or typing its id ([`valid_id`]), reads it in full: a model run
//! ([`Experiment`]), then each of its trials ([`Trial`], at most
//! [`MOST_TRIALS`]), and an adoption ([`Adoption`]).
//!
//! A backtest's figures and a graded forward test on the held-out window
//! sit in columns side by side ([`side_by_side`]). Each saved model says
//! whether its ONNX copy and manifest are ready ([`model_file_row`]);
//! signal retraining attempts ([`retraining_row`]) and the Live
//! qualification record the engine holds ([`live_qualification`]) are
//! shown as the engine keeps them. Walk-forward results are not kept by
//! the engine, so they are not shown. Figures are read exactly into
//! decimals and shown with Indian grouping; times are shown in IST.
//! Adopting stays in the terminal, and Live stays locked.

use std::str::FromStr;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use rust_decimal::prelude::FromPrimitive;

use crate::en_in;
use crate::engine::{
    Adoption, AdoptionSummary, Experiment, ExperimentSummary, LiveQualification, ModelFile, Ping,
    RetrainAttempt, RunState, Trial,
};
use crate::system::{Line, Tone, engine_time, moment_words};
use crate::words::evaluation as w;

/// The most trials of one model run the window reads.
pub const MOST_TRIALS: usize = 12;

/// The model a plain strategy's backtest names: no model.
const NO_MODEL: &str = "none";

/// The longest id the engine holds.
const LONGEST_ID: usize = 128;

/// The order the known figures are listed in; the rest follow by name.
const METRIC_ORDER: [&str; 9] = [
    "total_return",
    "cagr",
    "sharpe_ratio",
    "sortino_ratio",
    "max_drawdown",
    "win_rate",
    "profit_factor",
    "total_trades",
    "expectancy",
];

/// The id typed, trimmed, when the engine could hold it: 1 to 128 letters,
/// digits and `. _ : -`, the same rule the terminal checks.
#[must_use]
pub fn valid_id(text: &str) -> Option<&str> {
    let id = text.trim();
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-');
    (!id.is_empty() && id.len() <= LONGEST_ID && id.chars().all(allowed)).then_some(id)
}

fn line(label: &'static str, value: impl Into<String>, tone: Tone) -> Line {
    Line {
        label,
        value: value.into(),
        detail: None,
        tone,
    }
}

/// A decision model's state, from its word: ready, degraded or down.
#[must_use]
pub fn model_state(code: &str) -> (&'static str, Tone) {
    match code {
        "ready" => (w::READY, Tone::Good),
        "degraded" => (w::DEGRADED, Tone::Warn),
        "down" => (w::DOWN, Tone::Plain),
        _ => (w::UNKNOWN, Tone::Plain),
    }
}

/// The decision model's lines: Practice, Live, whether a Live
/// qualification record exists, why it is not ready, and when the engine
/// answered.
#[must_use]
pub fn decision_model(ping: &Ping) -> Vec<Line> {
    let (practice, practice_tone) =
        model_state(ping.decision_model_practice.as_deref().unwrap_or_default());
    let (live, live_tone) = model_state(&ping.decision_model);
    let record = match ping.decision_model_live_qualified {
        Some(true) => w::RECORD_EXISTS,
        Some(false) => w::NO_RECORD,
        None => w::UNKNOWN,
    };
    let mut lines = vec![
        line(w::PRACTICE_MODEL, practice, practice_tone),
        line(w::LIVE_MODEL, live, live_tone),
        Line {
            detail: Some(w::LIVE_LOCKED.to_owned()),
            ..line(w::LIVE_QUALIFICATION, record, Tone::Plain)
        },
    ];
    if let Some(code) = ping.decision_model_reason.as_deref() {
        lines.push(line(w::WHY_NOT_READY, w::reason(code), Tone::Warn));
    }
    if let Some(at) = ping.timestamp.as_deref().and_then(engine_time) {
        lines.push(line(w::READ_AT, moment_words(at), Tone::Plain));
    }
    lines
}

/// What a model run ran: the model, its role, what made it, the strategy,
/// the data, the grader, the training job and the trials.
#[must_use]
pub fn run_lines(run: &Experiment) -> Vec<Line> {
    let manifest = &run.manifest;
    let given = |value: Option<&str>| value.unwrap_or(w::NOT_GIVEN).to_owned();
    vec![
        line(w::MODEL, given(manifest.model.as_deref()), Tone::Plain),
        line(w::ROLE, w::role(&manifest.role), Tone::Plain),
        line(w::MADE_BY, w::producer(&manifest.producer), Tone::Plain),
        line(
            w::STRATEGY,
            given(manifest.strategy.as_ref().map(|s| s.name.as_str())),
            Tone::Plain,
        ),
        line(
            w::DATA,
            manifest.data.as_ref().map_or_else(
                || w::NOT_GIVEN.to_owned(),
                |d| w::data(&d.source, d.provenance_status.as_deref()),
            ),
            Tone::Plain,
        ),
        line(w::GRADER, given(manifest.evaluator.as_deref()), Tone::Plain),
        line(
            w::TRAINING_JOB,
            given(manifest.training_job.as_deref()),
            Tone::Plain,
        ),
        line(w::TRIALS, w::trials(run.trials.len()), Tone::Plain),
    ]
}

/// The trial ids the window reads: the first [`MOST_TRIALS`].
#[must_use]
pub fn trials_to_read(run: &Experiment) -> &[String] {
    &run.trials[..run.trials.len().min(MOST_TRIALS)]
}

/// What kind of trial a column holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrialKind {
    /// A backtest's figures.
    Backtest,
    /// A forward test on the held-out window, graded on a frozen suite.
    ForwardTest,
    /// No evidence yet.
    Unfinished,
}

impl TrialKind {
    /// The kind of `trial`.
    #[must_use]
    pub fn of(trial: &Trial) -> Self {
        let evidence = &trial.evidence;
        if evidence.suite.is_some() {
            Self::ForwardTest
        } else if evidence.stage.as_deref() == Some("metrics") {
            Self::Backtest
        } else {
            Self::Unfinished
        }
    }

    /// The column's heading.
    #[must_use]
    pub const fn heading(self) -> &'static str {
        match self {
            Self::Backtest => w::BACKTEST,
            Self::ForwardTest => w::FORWARD_TEST,
            Self::Unfinished => w::UNFINISHED,
        }
    }
}

/// One cell of the side-by-side table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// The figure, in words.
    pub text: String,
    /// How it looks.
    pub tone: Tone,
}

impl Cell {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Plain,
        }
    }
}

/// One row of the side-by-side table: a label and a cell per trial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparisonRow {
    /// What the row shows.
    pub label: String,
    /// One cell per trial, in the columns' order.
    pub cells: Vec<Cell>,
}

/// A column's heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// What kind of trial it is.
    pub kind: TrialKind,
    /// The trial's id, as the engine holds it.
    pub id: String,
}

/// The trials side by side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// One column per trial, in the run's order.
    pub columns: Vec<Column>,
    /// The rows: state, whether it qualifies, the figures, then the suite,
    /// the receipt and any note. A row no trial fills is left out.
    pub rows: Vec<ComparisonRow>,
}

/// The trials of a model run, side by side, in the run's order.
#[must_use]
pub fn side_by_side(trials: &[Trial]) -> Comparison {
    let columns = trials
        .iter()
        .map(|t| Column {
            kind: TrialKind::of(t),
            id: t.id.clone(),
        })
        .collect();
    let mut rows = vec![ComparisonRow {
        label: w::STATE.to_owned(),
        cells: trials
            .iter()
            .map(|t| Cell {
                text: w::trial_status(&t.status).to_owned(),
                tone: status_tone(&t.status),
            })
            .collect(),
    }];
    let qualifies: Vec<Cell> = trials
        .iter()
        .map(|t| match t.evidence.qualified {
            Some(true) => Cell {
                text: w::YES.to_owned(),
                tone: Tone::Good,
            },
            Some(false) => Cell::plain(w::NO),
            None => Cell::plain(w::NO_FIGURE),
        })
        .collect();
    push_filled(&mut rows, w::QUALIFIES, qualifies);

    for key in metric_keys(trials) {
        let cells = trials
            .iter()
            .map(|t| {
                t.evidence
                    .metrics
                    .as_ref()
                    .and_then(|m| m.get(&key))
                    .map_or_else(|| Cell::plain(w::NO_FIGURE), |n| metric_cell(&key, n))
            })
            .collect();
        rows.push(ComparisonRow {
            label: w::metric(&key),
            cells,
        });
    }

    let text_row = |pick: fn(&Trial) -> Option<&str>| -> Vec<Cell> {
        trials
            .iter()
            .map(|t| Cell::plain(pick(t).unwrap_or(w::NO_FIGURE)))
            .collect()
    };
    push_filled(
        &mut rows,
        w::SUITE,
        text_row(|t| t.evidence.suite.as_deref()),
    );
    push_filled(
        &mut rows,
        w::RECEIPT,
        text_row(|t| {
            t.evidence
                .prospective
                .as_ref()
                .and_then(|p| p.receipt.as_deref())
        }),
    );
    push_filled(
        &mut rows,
        w::REASON,
        text_row(|t| t.evidence.reason.as_deref()),
    );
    Comparison { columns, rows }
}

/// Adds a row unless every cell is empty.
fn push_filled(rows: &mut Vec<ComparisonRow>, label: &str, cells: Vec<Cell>) {
    if cells.iter().any(|c| c.text != w::NO_FIGURE) {
        rows.push(ComparisonRow {
            label: label.to_owned(),
            cells,
        });
    }
}

/// Every figure any trial gave: the known ones in order, then the rest by
/// name.
fn metric_keys(trials: &[Trial]) -> Vec<String> {
    let mut given: Vec<&String> = trials
        .iter()
        .filter_map(|t| t.evidence.metrics.as_ref())
        .flat_map(|m| m.keys())
        .collect();
    given.sort_by_key(|key| {
        (
            METRIC_ORDER
                .iter()
                .position(|known| known == key)
                .unwrap_or(METRIC_ORDER.len()),
            key.as_str(),
        )
    });
    given.dedup();
    given.into_iter().cloned().collect()
}

/// A trial's state, as its tone.
fn status_tone(code: &str) -> Tone {
    match code {
        "completed" => Tone::Good,
        "failed" => Tone::Bad,
        "partial" | "cancelled" => Tone::Warn,
        _ => Tone::Plain,
    }
}

/// A figure, read exactly from the number the engine sent.
fn metric_cell(key: &str, number: &serde_json::Number) -> Cell {
    let text = number.to_string();
    let Some(value) = Decimal::from_str(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .ok()
    else {
        return Cell::plain(text);
    };
    let shown = match key {
        "total_return" | "cagr" | "max_drawdown" | "win_rate" => en_in::percent(value, 2),
        "total_trades" => number
            .as_i64()
            .map_or_else(|| en_in::number(value, 0), en_in::quantity),
        "expectancy" => en_in::rupees(value, 2),
        _ => en_in::number(value, 2),
    };
    let tone = if key == "max_drawdown" && value.is_sign_negative() {
        Tone::Warn
    } else {
        Tone::Plain
    };
    Cell { text: shown, tone }
}

/// Where an adoption ended, as its tone.
fn outcome_tone(code: &str) -> Tone {
    match code {
        "completed" => Tone::Good,
        "refused" | "failed" => Tone::Bad,
        _ => Tone::Warn,
    }
}

fn run_state(state: &RunState) -> String {
    w::bound(
        state.binding.as_deref(),
        &state.environment,
        state.generation,
    )
}

/// An adoption: the model, what was asked, the run, where it ended, the
/// last step, the engine's reason, and the run before and after.
#[must_use]
pub fn adoption_lines(adoption: &Adoption) -> Vec<Line> {
    let request = &adoption.request;
    let mut lines = vec![
        line(w::CANDIDATE, request.candidate.clone(), Tone::Plain),
        line(w::KIND, w::kind(&request.kind), Tone::Plain),
        line(
            w::RUN,
            format!("{} ({})", request.run_id, w::role(&request.role)),
            Tone::Plain,
        ),
        line(
            w::OUTCOME,
            w::outcome(&adoption.status),
            outcome_tone(&adoption.status),
        ),
    ];
    if let Some(phase) = adoption.phase.as_deref() {
        lines.push(line(w::STEP, w::step(phase), Tone::Plain));
    }
    if let Some(reason) = adoption.reason.as_deref() {
        lines.push(line(w::REASON, reason, Tone::Plain));
    }
    if let Some(prior) = &adoption.prior {
        lines.push(line(w::BEFORE, run_state(prior), Tone::Plain));
    }
    if let Some(bound) = &adoption.bound {
        lines.push(line(w::AFTER, run_state(bound), Tone::Plain));
    }
    lines
}

/// The qualification evidence an adoption rested on; empty when none was
/// attached.
#[must_use]
pub fn qualification_lines(adoption: &Adoption) -> Vec<Line> {
    let Some(q) = &adoption.qualification else {
        return Vec::new();
    };
    let yes_no = |value: bool| if value { w::YES } else { w::NO };
    let mut lines = vec![
        line(w::MODEL, q.candidate.clone(), Tone::Plain),
        line(w::ROLE, w::role(&q.role), Tone::Plain),
        line(
            w::QUALIFIES,
            yes_no(q.qualified),
            if q.qualified { Tone::Good } else { Tone::Bad },
        ),
    ];
    if let Some(independent) = q.independent {
        lines.push(line(w::INDEPENDENT, yes_no(independent), Tone::Plain));
    }
    if let Some(policy) = q.policy.as_deref() {
        lines.push(line(w::POLICY, policy, Tone::Plain));
    }
    if let Some(receipt) = q.receipt.as_deref() {
        lines.push(line(w::RECEIPT, receipt, Tone::Plain));
    }
    if let Some(until) = q.valid_until.and_then(unix_seconds) {
        lines.push(line(w::VALID_UNTIL, moment_words(until), Tone::Plain));
    }
    lines
}

/// The model this adoption bound for Practice, when it completed on a
/// Practice run.
#[must_use]
pub fn adopted_for_practice(adoption: &Adoption) -> Option<&str> {
    if adoption.status != "completed" {
        return None;
    }
    adoption
        .bound
        .as_ref()
        .filter(|bound| bound.environment == "paper")
        .and_then(|bound| bound.binding.as_deref())
}

/// Seconds since the Unix epoch, as the engine stamps a qualification.
fn unix_seconds(seconds: f64) -> Option<IstDateTime> {
    if !seconds.is_finite() {
        return None;
    }
    let millis = Decimal::from_f64(seconds * 1000.0)?.round();
    IstDateTime::from_unix_millis(i64::try_from(millis).ok()?)
}

/// One row of a list: what it is, a few details, and where it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The record's id, as the engine holds it: what picking the row reads.
    pub id: String,
    /// What it is, in a few words.
    pub title: String,
    /// A line each under the title.
    pub details: Vec<String>,
    /// Where it stands.
    pub status: String,
    /// How the status looks.
    pub tone: Tone,
}

/// Where the next page of a list starts, when the engine holds more than
/// this page and the ones before it: `offset` plus the rows it gave.
#[must_use]
pub fn next_offset(offset: u64, given: usize, total: u64) -> Option<u64> {
    let next = offset.saturating_add(u64::try_from(given).unwrap_or(u64::MAX));
    (given > 0 && next < total).then_some(next)
}

/// Adds the next page's rows, leaving out any already shown: a record
/// added while reading moves the older ones down a place.
pub fn append_new(rows: &mut Vec<Row>, more: Vec<Row>) {
    for row in more {
        if !rows.iter().any(|shown| shown.id == row.id) {
            rows.push(row);
        }
    }
}

/// A `YYYY-MM-DD` day as `2 Nov 2026`; any other text as it came.
#[must_use]
pub fn day_words(text: &str) -> String {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    time::Date::parse(text, format).map_or_else(|_| text.to_owned(), en_in::date)
}

/// The engine's decimal text in rupees; any other text as it came.
fn rupee_words(text: &str) -> String {
    Decimal::from_str(text).map_or_else(|_| text.to_owned(), |v| en_in::rupees(v, 2))
}

/// A number the engine sent, exactly, as a decimal.
fn exact(number: &serde_json::Number) -> Option<Decimal> {
    let text = number.to_string();
    Decimal::from_str(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .ok()
}

/// A model run in the list: its model (or its strategy, for a plain
/// backtest) and role, then what made it, the instrument, the days, the
/// capital, the data and the trials, and its newest trial's state.
#[must_use]
pub fn run_row(run: &ExperimentSummary) -> Row {
    let model = run.model.as_deref().filter(|m| *m != NO_MODEL);
    let name = model
        .or(run.strategy.as_deref())
        .unwrap_or(w::NOT_GIVEN)
        .to_owned();
    let title = match run.role.as_deref() {
        Some(role) => format!("{name} ({})", w::role(role)),
        None => name,
    };
    let mut about = Vec::new();
    if let Some(producer) = run.producer.as_deref() {
        about.push(w::producer(producer));
    }
    if let (Some(_), Some(strategy)) = (model, run.strategy.as_deref()) {
        about.push(strategy.to_owned());
    }
    if let Some(symbol) = run.symbol.as_deref() {
        about.push(w::instrument(symbol, run.exchange.as_deref()));
    }
    if let Some(interval) = run.interval.as_deref() {
        about.push(w::bars(interval));
    }
    let mut details = vec![about.join(", ")];
    let span = match (run.start_date.as_deref(), run.end_date.as_deref()) {
        (Some(from), Some(to)) => Some(w::days(&day_words(from), &day_words(to))),
        (Some(from), None) => Some(w::from_day(&day_words(from))),
        (None, Some(to)) => Some(w::to_day(&day_words(to))),
        (None, None) => None,
    };
    let mut money = Vec::new();
    if let Some(span) = span {
        money.push(span);
    }
    if let Some(capital) = run.initial_capital.as_deref() {
        money.push(w::capital(&rupee_words(capital)));
    }
    details.push(money.join(", "));
    let mut data = Vec::new();
    if let Some(source) = run.data_source.as_deref() {
        data.push(w::data(source, run.provenance_status.as_deref()));
    }
    data.push(w::trials(
        usize::try_from(run.trial_count).unwrap_or(usize::MAX),
    ));
    details.push(data.join(", "));
    details.retain(|d| !d.is_empty());
    let (status, tone) = run.latest_trial.as_ref().map_or_else(
        || (w::NO_TRIALS_YET.to_owned(), Tone::Plain),
        |t| {
            (
                w::newest_trial(w::trial_status(&t.status)),
                status_tone(&t.status),
            )
        },
    );
    Row {
        id: run.id.clone(),
        title,
        details,
        status,
        tone,
    }
}

/// An adoption in the list: the model and the run it binds, what was
/// asked, the generation expected, the last step and the engine's reason,
/// and where it ended.
#[must_use]
pub fn adoption_row(adoption: &AdoptionSummary) -> Row {
    let candidate = adoption.candidate.as_deref().unwrap_or(w::NOT_GIVEN);
    let mut title = match adoption.run_id.as_deref() {
        Some(run) => w::adoption_title(candidate, run),
        None => candidate.to_owned(),
    };
    if let Some(role) = adoption.role.as_deref() {
        title = format!("{title} ({})", w::role(role));
    }
    let mut asked = Vec::new();
    if let Some(kind) = adoption.kind.as_deref() {
        asked.push(w::kind(kind));
    }
    if let Some(generation) = adoption.expected_generation {
        asked.push(w::expected_generation(generation));
    }
    if let Some(phase) = adoption.phase.as_deref() {
        asked.push(w::last_step(&w::step(phase)));
    }
    let mut details = vec![asked.join(", ")];
    if let Some(reason) = adoption.reason.as_deref() {
        details.push(reason.to_owned());
    }
    details.retain(|d| !d.is_empty());
    let code = adoption.status.as_deref().unwrap_or_default();
    Row {
        id: adoption.id.clone(),
        title,
        details,
        status: w::outcome(code).to_owned(),
        tone: outcome_tone(code),
    }
}

/// Whether a saved model's copy (Perpetual or ONNX) and manifest are ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilesState {
    /// Both are beside it and the manifest matches the copy.
    Ready,
    /// No model copy is beside it.
    MissingCopy,
    /// A model copy, but no manifest.
    MissingManifest,
    /// The manifest does not match the export or the copy.
    Mismatch,
}

impl FilesState {
    /// The state of `file`.
    #[must_use]
    pub fn of(file: &ModelFile) -> Self {
        let has_copy = file.onnx || file.copy.is_some();
        match (file.manifest_check.as_str(), has_copy) {
            ("ok", true) => Self::Ready,
            (_, false) => Self::MissingCopy,
            ("missing", true) => Self::MissingManifest,
            _ => Self::Mismatch,
        }
    }

    /// The state, in words, and its tone.
    #[must_use]
    pub const fn words(self) -> (&'static str, Tone) {
        match self {
            Self::Ready => (w::FILES_READY, Tone::Good),
            Self::MissingCopy => (w::MISSING_COPY, Tone::Warn),
            Self::MissingManifest => (w::MISSING_MANIFEST, Tone::Warn),
            Self::Mismatch => (w::MANIFEST_MISMATCH, Tone::Bad),
        }
    }
}

/// A saved model: its file name, what it is and when it was written, the
/// model's shape from a matching manifest, or why it is not ready.
#[must_use]
pub fn model_file_row(file: &ModelFile) -> Row {
    let state = FilesState::of(file);
    let (status, tone) = state.words();
    let kind = if file.kind == "bundle" {
        w::BUNDLE
    } else {
        w::SAVED_MODEL
    };
    let written = file
        .modified_at
        .as_deref()
        .and_then(engine_time)
        .map(moment_words);
    let mut details = vec![w::written(kind, written.as_deref())];
    let why = match state {
        FilesState::Ready => Some(w::model_shape(
            file.model_kind.as_deref(),
            file.feature_count,
            file.labels.as_deref(),
        )),
        FilesState::MissingCopy => match (file.manifest_check.as_str(), file.reason.as_deref()) {
            ("missing", _) => Some(w::NO_MANIFEST_EITHER.to_owned()),
            (_, Some("onnx_missing" | "model_missing") | None) => None,
            (_, Some(code)) => Some(w::manifest_reason(code)),
        },
        FilesState::MissingManifest => Some(w::COPY_WITHOUT_MANIFEST.to_owned()),
        FilesState::Mismatch => file.reason.as_deref().map(w::manifest_reason),
    };
    details.extend(why.filter(|d| !d.is_empty()));
    Row {
        id: file.name.clone(),
        title: file.name.clone(),
        details,
        status: status.to_owned(),
        tone,
    }
}

/// How many of the saved models listed are ready, of all the engine found.
#[must_use]
pub fn model_files_summary(files: &[ModelFile], total: u64) -> Line {
    let ready = files
        .iter()
        .filter(|f| FilesState::of(f) == FilesState::Ready)
        .count();
    let tone = if total > 0 && u64::try_from(ready).ok() == Some(total) {
        Tone::Good
    } else {
        Tone::Plain
    };
    line(w::READY_COUNT, w::ready_of(ready, total), tone)
}

/// A retraining attempt: the instrument, when, the test and training
/// accuracy, the drift, how long it took and the engine's reason, and
/// whether the new model replaced the old one.
#[must_use]
pub fn retraining_row(attempt: &RetrainAttempt) -> Row {
    let percent = |n: &serde_json::Number| {
        exact(n).map_or_else(
            || n.to_string(),
            |v| en_in::percent(v * Decimal::ONE_HUNDRED, 2),
        )
    };
    let figure = |n: &serde_json::Number, places: u32| {
        exact(n).map_or_else(|| n.to_string(), |v| en_in::number(v, places))
    };
    let when =
        engine_time(&attempt.timestamp).map_or_else(|| attempt.timestamp.clone(), moment_words);
    let details = vec![
        when,
        w::accuracy(
            &percent(&attempt.test_accuracy),
            &percent(&attempt.train_accuracy),
        ),
        format!(
            "{}, {}",
            w::drift(&figure(&attempt.drift_score, 2), attempt.drift_detected),
            w::took(&figure(&attempt.duration_seconds, 1)).to_lowercase()
        ),
        attempt.reason.clone(),
    ];
    let (status, tone) = if !attempt.completed {
        (w::NOT_COMPLETED, Tone::Warn)
    } else if attempt.accepted {
        (w::ACCEPTED, Tone::Good)
    } else {
        (w::KEPT_OLD, Tone::Plain)
    };
    Row {
        id: format!(
            "{}:{}:{}",
            attempt.timestamp, attempt.exchange, attempt.symbol
        ),
        title: w::instrument(&attempt.symbol, Some(&attempt.exchange)),
        details: details.into_iter().filter(|d| !d.is_empty()).collect(),
        status: status.to_owned(),
        tone,
    }
}

/// A revision as shown: a long hex digest cut to its first 12 digits.
fn short_revision(text: &str) -> String {
    if text.len() > 16 && text.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("{}…", &text[..12])
    } else {
        text.to_owned()
    }
}

/// The Live qualification record the engine holds: the suite, the record
/// and whether it qualified on how many cases, its model and policy
/// revisions, and until when it counts. Live stays locked whatever it says.
#[must_use]
pub fn live_qualification(record: &LiveQualification) -> Vec<Line> {
    let lifetime = record
        .max_age_seconds
        .as_ref()
        .and_then(exact)
        .and_then(|v| u64::try_from(v.trunc()).ok())
        .map(w::lifetime);
    let suite = if record.configured {
        line(
            w::SUITE_LINE,
            w::suite(record.case_count, lifetime.as_deref()),
            Tone::Plain,
        )
    } else {
        line(w::SUITE_LINE, w::NOT_SET_UP, Tone::Plain)
    };
    let mut lines = vec![suite];
    let Some(held) = &record.record else {
        lines.push(Line {
            detail: Some(w::LIVE_LOCKED.to_owned()),
            ..line(w::RECORD_HELD, w::NONE_HELD, Tone::Plain)
        });
        return lines;
    };
    let (value, tone) = if held.qualified {
        (w::QUALIFIED, Tone::Good)
    } else {
        (w::NOT_QUALIFIED, Tone::Bad)
    };
    lines.push(Line {
        detail: Some(match held.case_count {
            Some(n) => format!("{}. {}", w::on_cases(n), w::LIVE_LOCKED),
            None => w::LIVE_LOCKED.to_owned(),
        }),
        ..line(w::RECORD_HELD, value, tone)
    });
    if let Some(model) = held.model_revision.as_deref() {
        lines.push(line(w::MODEL_REVISION, short_revision(model), Tone::Plain));
    }
    if let Some(policy) = held.policy_revision.as_deref() {
        lines.push(line(
            w::POLICY_REVISION,
            short_revision(policy),
            Tone::Plain,
        ));
    }
    match (
        record.expired,
        record.expires_at.as_deref().and_then(engine_time),
    ) {
        (Some(true), _) => lines.push(Line {
            detail: Some(w::RAN_OUT_DETAIL.to_owned()),
            ..line(w::EXPIRES, w::RAN_OUT, Tone::Warn)
        }),
        (Some(false), Some(at)) => lines.push(line(w::EXPIRES, moment_words(at), Tone::Plain)),
        _ => {}
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_checked_as_the_terminal_checks_them() {
        assert_eq!(
            valid_id("  adopt-practice-signal-1 "),
            Some("adopt-practice-signal-1")
        );
        assert_eq!(valid_id("a.b_c:d-1"), Some("a.b_c:d-1"));
        assert_eq!(valid_id(""), None);
        assert_eq!(valid_id("   "), None);
        assert_eq!(valid_id("has space"), None);
        assert_eq!(valid_id("../up"), None);
        assert_eq!(valid_id("a/b"), None);
        assert_eq!(valid_id(&"x".repeat(128)).map(str::len), Some(128));
        assert_eq!(valid_id(&"x".repeat(129)), None);
        assert_eq!(valid_id("é"), None);
    }

    #[test]
    fn states_read_as_words() {
        assert_eq!(model_state("ready"), (w::READY, Tone::Good));
        assert_eq!(model_state("degraded"), (w::DEGRADED, Tone::Warn));
        assert_eq!(model_state("down"), (w::DOWN, Tone::Plain));
        assert_eq!(model_state("READY"), (w::UNKNOWN, Tone::Plain));
    }

    #[test]
    fn pages_go_on_only_while_the_engine_holds_more() {
        assert_eq!(next_offset(0, 20, 45), Some(20));
        assert_eq!(next_offset(20, 20, 45), Some(40));
        assert_eq!(next_offset(40, 5, 45), None);
        assert_eq!(
            next_offset(0, 0, 45),
            None,
            "an empty page never asks again"
        );
        assert_eq!(next_offset(0, 3, 3), None);
    }

    #[test]
    fn a_next_page_never_repeats_a_row() {
        let row = |id: &str| Row {
            id: id.to_owned(),
            title: String::new(),
            details: Vec::new(),
            status: String::new(),
            tone: Tone::Plain,
        };
        let mut rows = vec![row("a"), row("b")];
        append_new(&mut rows, vec![row("b"), row("c")]);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
    }

    #[test]
    fn model_files_say_what_is_missing() {
        let file = |onnx: bool, manifest: bool, check: &str, reason: Option<&str>| ModelFile {
            name: "m.joblib".to_owned(),
            kind: "joblib".to_owned(),
            modified_at: None,
            onnx,
            copy: onnx.then(|| "onnx".to_owned()),
            manifest,
            manifest_check: check.to_owned(),
            reason: reason.map(str::to_owned),
            model_kind: None,
            feature_count: None,
            labels: None,
        };
        let state = |f: &ModelFile| FilesState::of(f);
        assert_eq!(state(&file(true, true, "ok", None)), FilesState::Ready);
        assert_eq!(
            state(&file(false, false, "missing", None)),
            FilesState::MissingCopy
        );
        assert_eq!(
            state(&file(false, true, "invalid", Some("onnx_missing"))),
            FilesState::MissingCopy
        );
        assert_eq!(
            state(&file(true, false, "missing", None)),
            FilesState::MissingManifest
        );
        assert_eq!(
            state(&file(true, true, "invalid", Some("schema"))),
            FilesState::Mismatch
        );
        assert_eq!(
            state(&file(true, true, "something-new", None)),
            FilesState::Mismatch,
            "a check the desk does not know is never Ready"
        );
        let row = model_file_row(&file(true, false, "missing", None));
        assert_eq!(row.details, [w::SAVED_MODEL, w::COPY_WITHOUT_MANIFEST]);
        // A Perpetual copy is a copy, though no ONNX file is there.
        let perpetual = ModelFile {
            copy: Some("perpetual".to_owned()),
            model_kind: Some("perpetual".to_owned()),
            feature_count: Some(18),
            labels: Some(vec!["SELL".to_owned(), "HOLD".to_owned(), "BUY".to_owned()]),
            ..file(false, true, "ok", None)
        };
        assert_eq!(state(&perpetual), FilesState::Ready);
        assert_eq!(
            model_file_row(&perpetual).details[1],
            "Perpetual, 18 features, labels SELL, HOLD, BUY"
        );
        let gone = ModelFile {
            copy: None,
            ..file(false, true, "invalid", Some("model_missing"))
        };
        assert_eq!(state(&gone), FilesState::MissingCopy);
        assert_eq!(model_file_row(&gone).details, [w::SAVED_MODEL]);
        let changed = ModelFile {
            copy: Some("perpetual".to_owned()),
            ..file(false, true, "invalid", Some("model_sha256_mismatch"))
        };
        assert_eq!(state(&changed), FilesState::Mismatch);
        assert_eq!(
            model_file_row(&changed).details[1],
            "The Perpetual copy changed after the manifest was written."
        );
        let row = model_file_row(&file(true, true, "invalid", Some("brand_new")));
        assert_eq!(
            row.details[1],
            "The manifest does not match the export (brand new)."
        );
        assert_eq!(model_files_summary(&[], 0).value, "0 of 0 ready");
    }

    #[test]
    fn lifetimes_read_in_the_largest_whole_unit() {
        assert_eq!(w::lifetime(600), "10 minutes");
        assert_eq!(w::lifetime(3600), "1 hour");
        assert_eq!(w::lifetime(7200), "2 hours");
        assert_eq!(w::lifetime(90), "90 seconds");
        assert_eq!(w::lifetime(1), "1 second");
    }

    #[test]
    fn days_and_amounts_read_in_en_in() {
        assert_eq!(day_words("2026-11-02"), "2 Nov 2026");
        assert_eq!(day_words("soon"), "soon");
        assert_eq!(rupee_words("1000000.0"), "₹10,00,000.00");
        assert_eq!(rupee_words("250000"), "₹2,50,000.00");
        assert_eq!(rupee_words("lots"), "lots");
        assert_eq!(short_revision(&"6d".repeat(32)), "6d6d6d6d6d6d…");
        assert_eq!(short_revision("laya-decision-rev-3"), "laya-decision-rev-3");
        assert_eq!(short_revision("rev-1"), "rev-1");
    }
}
