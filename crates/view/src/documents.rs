//! The Studio window's Documents tab, in words: Unsloth Studio's knowledge
//! bases, a search of the one chosen, and the latest data recipe run.
//!
//! The desk's entity reads Studio and fills [`BaseInfo`], [`HitInfo`],
//! [`RecipeRun`] and [`DocsState`]; this module turns them into rows, lines
//! and which buttons are live. Adding documents, linking folders and
//! building recipes stay in Studio's own screens. Nothing here places an
//! order.

use flinttrade_core::Decimal;

use crate::en_in;
use crate::system::{Line, Tone};
use crate::words::documents as w;

/// One knowledge base, as Studio lists it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BaseInfo {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Documents in it.
    pub documents: u64,
    /// Searchable.
    pub indexed: u64,
    /// Being indexed.
    pub indexing: u64,
}

/// One search result.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HitInfo {
    /// The document's name.
    pub file: String,
    /// Its page.
    pub page: Option<u64>,
    /// Studio's score.
    pub score: f64,
    /// The passage.
    pub text: String,
}

/// Studio's latest data recipe run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RecipeRun {
    /// None since Studio started, or not read yet.
    #[default]
    None,
    /// Running, with rows done and in all when Studio counts them.
    Running {
        /// Rows made.
        done: Option<u64>,
        /// Rows in all.
        total: Option<u64>,
    },
    /// Finished.
    Done {
        /// Rows made.
        rows: Option<u64>,
    },
    /// Failed, with Studio's reason.
    Failed(String),
    /// Stopped.
    Cancelled,
    /// Another Studio account's run.
    OtherAccount,
}

/// Where the tab stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocsState {
    /// Whether the desk can reach Studio.
    pub connected: bool,
    /// A read is in flight.
    pub reading: bool,
    /// A search is in flight.
    pub searching: bool,
    /// Studio's reason document search cannot run, when it cannot.
    pub unavailable: Option<String>,
    /// The knowledge base chosen.
    pub chosen: Option<String>,
}

/// One row of the knowledge bases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseRow {
    /// Its id, for the press.
    pub id: String,
    /// Its name.
    pub name: String,
    /// `4 documents, 3 indexed`.
    pub counts: String,
    /// Ready, indexing or empty.
    pub state: (&'static str, Tone),
    /// It is the one searched.
    pub chosen: bool,
    /// Its button is live.
    pub can_choose: bool,
}

/// One result row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitRow {
    /// `file, page 2`.
    pub place: String,
    /// `0.83`.
    pub score: String,
    /// The passage.
    pub text: String,
}

/// Which of the tab's buttons are live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocsButtons {
    /// Refresh.
    pub refresh: bool,
    /// Search.
    pub search: bool,
}

/// The knowledge bases, in Studio's order.
#[must_use]
pub fn base_rows(bases: &[BaseInfo], state: &DocsState) -> Vec<BaseRow> {
    bases
        .iter()
        .map(|b| {
            let status = if b.indexing > 0 {
                (w::INDEXING, Tone::Warn)
            } else if b.indexed > 0 {
                (w::READY, Tone::Good)
            } else {
                (w::EMPTY, Tone::Plain)
            };
            let chosen = state.chosen.as_deref() == Some(b.id.as_str());
            BaseRow {
                id: b.id.clone(),
                name: b.name.clone(),
                counts: w::counts(
                    &en_in::quantity(as_i64(b.documents)),
                    &en_in::quantity(as_i64(b.indexed)),
                ),
                state: status,
                chosen,
                can_choose: state.connected && !chosen && !state.searching,
            }
        })
        .collect()
}

fn as_i64(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// The results, best first as Studio sends them.
#[must_use]
pub fn hit_rows(hits: &[HitInfo]) -> Vec<HitRow> {
    hits.iter()
        .map(|h| HitRow {
            place: w::place(&h.file, h.page.map(|p| p.to_string()).as_deref()),
            score: Decimal::try_from(h.score)
                .map(|d| en_in::number(d, 2))
                .unwrap_or_default(),
            text: h.text.split_whitespace().collect::<Vec<_>>().join(" "),
        })
        .collect()
}

/// The line under the list: the latest data recipe run.
#[must_use]
pub fn recipe_line(run: &RecipeRun) -> Line {
    let (value, tone) = match run {
        RecipeRun::None => (w::RECIPE_NONE.to_owned(), Tone::Plain),
        RecipeRun::Running {
            done: Some(done),
            total: Some(total),
        } => (
            w::recipe_running(
                &en_in::quantity(as_i64(*done)),
                &en_in::quantity(as_i64(*total)),
            ),
            Tone::Warn,
        ),
        RecipeRun::Running { .. } => (w::RECIPE_STARTING.to_owned(), Tone::Warn),
        RecipeRun::Done { rows } => (
            w::recipe_done(&rows.map_or_else(|| "?".to_owned(), |r| en_in::quantity(as_i64(r)))),
            Tone::Good,
        ),
        RecipeRun::Failed(why) => (w::recipe_failed(why), Tone::Bad),
        RecipeRun::Cancelled => (w::RECIPE_CANCELLED.to_owned(), Tone::Plain),
        RecipeRun::OtherAccount => (w::RECIPE_OTHER.to_owned(), Tone::Plain),
    };
    Line {
        label: w::RECIPE,
        value,
        detail: None,
        tone,
    }
}

/// Which buttons are live.
#[must_use]
pub fn docs_buttons(state: &DocsState) -> DocsButtons {
    let idle = state.connected && !state.reading && !state.searching;
    DocsButtons {
        refresh: idle,
        search: idle && state.chosen.is_some() && state.unavailable.is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bases() -> Vec<BaseInfo> {
        vec![
            BaseInfo {
                id: "kb1".to_owned(),
                name: "Contract circulars".to_owned(),
                documents: 1200,
                indexed: 1199,
                indexing: 1,
            },
            BaseInfo {
                id: "kb2".to_owned(),
                name: "Trade notes".to_owned(),
                documents: 3,
                indexed: 3,
                indexing: 0,
            },
            BaseInfo {
                id: "kb3".to_owned(),
                name: "Empty".to_owned(),
                ..BaseInfo::default()
            },
        ]
    }

    #[test]
    fn rows_say_how_each_knowledge_base_stands() {
        let state = DocsState {
            connected: true,
            chosen: Some("kb2".to_owned()),
            ..DocsState::default()
        };
        let rows = base_rows(&bases(), &state);
        assert_eq!(rows[0].counts, "1,200 documents, 1,199 indexed");
        assert_eq!(rows[0].state, (w::INDEXING, Tone::Warn));
        assert_eq!(rows[1].state, (w::READY, Tone::Good));
        assert_eq!(rows[2].state, (w::EMPTY, Tone::Plain));
        assert!(rows[1].chosen && !rows[1].can_choose);
        assert!(rows[0].can_choose);
        let offline = base_rows(&bases(), &DocsState::default());
        assert!(offline.iter().all(|r| !r.can_choose));
    }

    #[test]
    fn search_is_live_only_with_a_choice_where_rag_runs() {
        let mut state = DocsState {
            connected: true,
            ..DocsState::default()
        };
        assert!(!docs_buttons(&state).search);
        state.chosen = Some("kb1".to_owned());
        assert!(docs_buttons(&state).search);
        state.searching = true;
        assert_eq!(
            docs_buttons(&state),
            DocsButtons {
                refresh: false,
                search: false
            }
        );
        state.searching = false;
        state.unavailable = Some("no index".to_owned());
        assert!(!docs_buttons(&state).search && docs_buttons(&state).refresh);
    }

    #[test]
    fn results_read_as_a_place_a_score_and_one_line() {
        let rows = hit_rows(&[HitInfo {
            file: "lot-size-revision.pdf".to_owned(),
            page: Some(2),
            score: 0.834,
            text: "The revised lot size\napplies  from the next expiry.".to_owned(),
        }]);
        assert_eq!(rows[0].place, "lot-size-revision.pdf, page 2");
        assert_eq!(rows[0].score, "0.83");
        assert_eq!(
            rows[0].text,
            "The revised lot size applies from the next expiry."
        );
    }

    #[test]
    fn the_recipe_line_reads_each_state() {
        let running = recipe_line(&RecipeRun::Running {
            done: Some(250),
            total: Some(1000),
        });
        assert_eq!(running.value, "Running: 250 of 1,000 rows");
        assert_eq!(running.tone, Tone::Warn);
        assert_eq!(
            recipe_line(&RecipeRun::Done { rows: Some(1000) }).value,
            "Done: 1,000 rows"
        );
        assert_eq!(
            recipe_line(&RecipeRun::Failed("no model".to_owned())).tone,
            Tone::Bad
        );
        assert_eq!(recipe_line(&RecipeRun::None).value, w::RECIPE_NONE);
        assert_eq!(recipe_line(&RecipeRun::OtherAccount).value, w::RECIPE_OTHER);
    }
}
