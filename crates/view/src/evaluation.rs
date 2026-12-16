//! Evaluation and adoption on the desk, in words: the decision model's
//! state, a model run with its trials side by side, and an adoption with
//! the qualification evidence it rested on.
//!
//! Every part is read only. The decision model's state comes from
//! [`Ping`] ([`crate::engine::route::PING`]) on every refresh. The engine
//! keeps no list of model runs or adoptions, so each is read by its exact
//! id ([`valid_id`]): a model run ([`Experiment`]), then each of its trials
//! ([`Trial`], at most [`MOST_TRIALS`]), and an adoption ([`Adoption`]).
//!
//! A backtest's figures and a graded forward test on the held-out window
//! sit in columns side by side ([`side_by_side`]). Walk-forward results are
//! not kept by the engine, and nothing answers whether a saved model has
//! its ONNX copy and manifest, so that line is always "Not checked"
//! ([`onnx`]). Figures are read exactly into decimals and shown with Indian
//! grouping; times are shown in IST. Adopting stays in the terminal.

use std::str::FromStr;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use rust_decimal::prelude::FromPrimitive;

use crate::en_in;
use crate::engine::{Adoption, Experiment, Ping, RunState, Trial};
use crate::system::{Line, Tone, engine_time, moment_words};
use crate::words::evaluation as w;

/// The most trials of one model run the window reads.
pub const MOST_TRIALS: usize = 12;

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

/// The saved model's ONNX copy and manifest: always not checked, because
/// no engine route says.
#[must_use]
pub fn onnx() -> Line {
    Line {
        detail: Some(w::NOT_CHECKED_DETAIL.to_owned()),
        ..line(w::ONNX, w::NOT_CHECKED, Tone::Plain)
    }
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
        assert_eq!(onnx().value, w::NOT_CHECKED);
    }
}
