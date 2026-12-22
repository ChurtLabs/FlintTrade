//! The Studio window's Documents tab: Unsloth Studio's knowledge bases, a
//! search of the one chosen, and Studio's latest data recipe run.
//!
//! [`Documents`] is one entity the desk keeps beside the other tabs. It
//! reads the knowledge bases (`GET /api/rag/knowledge-bases`) and the
//! latest recipe job (`GET /api/data-recipe/jobs/current`, a 404 meaning
//! none since Studio started), and searches the chosen knowledge base
//! (`POST /api/rag/search`, words and meaning together, ten passages).
//! Everything goes with the user's full key; Studio embeds on the
//! processor, so a search never takes the graphics card from the loaded
//! model.
//!
//! Adding documents, linking folders and building recipes stay in
//! Studio's own screens. What it never does: delete anything, or place,
//! change or cancel an order.

use std::time::Duration;

use flinttrade_studio::client::{self, AnswerError, Client, Request};
use flinttrade_studio::key::Access;
use flinttrade_studio::rag::{KnowledgeBases, SearchRequest, SearchResults};
use flinttrade_studio::recipes::{JobState, RecipeJob};
use flinttrade_view::assistant::{Problem, Reach};
use flinttrade_view::documents::{BaseInfo, DocsState, HitInfo, RecipeRun};
use gpui_kit::*;
use serde::de::DeserializeOwned;

use super::StudioRunner;
use crate::engine::http::{self, Failure, Limits};
use crate::logbook;

/// Reads and searches.
const QUICK: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(30),
    body: 4 << 20,
};

/// The Documents tab's state.
pub struct Documents {
    runner: Entity<StudioRunner>,
    bases: Vec<BaseInfo>,
    unavailable: Option<String>,
    recipe: RecipeRun,
    chosen: Option<String>,
    hits: Option<Vec<HitInfo>>,
    reading: bool,
    searching: bool,
    problem: Option<String>,
    reach: Reach,
    _subs: Vec<Subscription>,
}

impl Documents {
    /// The tab on `runner`'s Studio.
    pub fn new(runner: Entity<StudioRunner>, cx: &mut Context<'_, Self>) -> Self {
        let subs = vec![cx.observe(&runner, |this, runner, cx| {
            let reach = runner.read(cx).reach();
            this.follow(reach, cx);
        })];
        let reach = runner.read(cx).reach();
        Self {
            runner,
            bases: Vec::new(),
            unavailable: None,
            recipe: RecipeRun::None,
            chosen: None,
            hits: None,
            reading: false,
            searching: false,
            problem: None,
            reach,
            _subs: subs,
        }
    }

    fn follow(&mut self, reach: Reach, cx: &mut Context<'_, Self>) {
        if reach == self.reach {
            return;
        }
        self.reach = reach;
        if reach == Reach::NotConnected {
            // The next Studio may be another one.
            self.bases.clear();
            self.unavailable = None;
            self.recipe = RecipeRun::None;
            self.chosen = None;
            self.hits = None;
        }
        cx.notify();
    }

    /// The knowledge bases.
    pub fn bases(&self) -> &[BaseInfo] {
        &self.bases
    }

    /// The last search's results; `None` before a search.
    pub fn hits(&self) -> Option<&[HitInfo]> {
        self.hits.as_deref()
    }

    /// The latest recipe run.
    pub const fn recipe(&self) -> &RecipeRun {
        &self.recipe
    }

    /// The problem to show, a whole sentence.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Everything the rows, lines and buttons go by.
    pub fn state(&self) -> DocsState {
        DocsState {
            connected: self.reach == Reach::Ready,
            reading: self.reading,
            searching: self.searching,
            unavailable: self.unavailable.clone(),
            chosen: self.chosen.clone(),
        }
    }

    /// Reads the knowledge bases and the latest recipe run.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        if self.reach != Reach::Ready || self.reading {
            return;
        }
        let Some(bases) = self.build(cx, |c, k| c.rag_knowledge_bases(k)) else {
            return;
        };
        let Some(recipe) = self.build(cx, |c, k| c.recipe_job_current(k)) else {
            return;
        };
        self.reading = true;
        self.problem = None;
        cx.notify();
        self.exchange::<KnowledgeBases>(bases, cx, |this, answer, cx| {
            this.reading = false;
            match answer {
                Ok(list) => {
                    this.unavailable = (!list.availability.rag_available)
                        .then(|| list.availability.rag_unavailable_reason.unwrap_or_default());
                    this.bases = list
                        .knowledge_bases
                        .into_iter()
                        .map(|kb| BaseInfo {
                            id: kb.id,
                            name: kb.name,
                            documents: kb.document_count,
                            indexed: kb.indexed_count,
                            indexing: kb.indexing_count,
                        })
                        .collect();
                    if this
                        .chosen
                        .as_ref()
                        .is_some_and(|id| !this.bases.iter().any(|b| &b.id == id))
                    {
                        this.chosen = None;
                        this.hits = None;
                    }
                }
                Err(error) => this.failed(&error, cx),
            }
        });
        self.exchange::<RecipeJob>(recipe, cx, |this, answer, _cx| {
            this.recipe = match answer {
                Ok(job) => recipe_run(&job),
                // No job since Studio started.
                Err(Exchange::Answer(AnswerError::NotFound(_))) => RecipeRun::None,
                Err(error) => {
                    logbook::note(&format!("documents: recipe job not read: {error:?}"));
                    RecipeRun::None
                }
            };
        });
    }

    /// Chooses the knowledge base to search.
    pub fn choose(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if self.bases.iter().any(|b| b.id == id) && self.chosen.as_deref() != Some(id) {
            self.chosen = Some(id.to_owned());
            self.hits = None;
            cx.notify();
        }
    }

    /// Searches the chosen knowledge base for `query`.
    pub fn search(&mut self, query: &str, cx: &mut Context<'_, Self>) {
        let query = query.trim().to_owned();
        let Some(kb) = self.chosen.clone() else {
            return;
        };
        if query.is_empty() || self.searching || self.reach != Reach::Ready {
            return;
        }
        let Some(request) = self.build(cx, |c, k| {
            c.rag_search(k, &SearchRequest::knowledge_base(&kb, &query))
        }) else {
            return;
        };
        self.searching = true;
        self.problem = None;
        cx.notify();
        self.exchange::<SearchResults>(request, cx, |this, answer, cx| {
            this.searching = false;
            match answer {
                Ok(found) => {
                    this.hits = Some(
                        found
                            .results
                            .into_iter()
                            .map(|h| HitInfo {
                                file: h.filename,
                                page: h.page,
                                score: h.score,
                                text: h.text,
                            })
                            .collect(),
                    );
                }
                Err(error) => this.failed(&error, cx),
            }
        });
    }

    fn build(
        &mut self,
        cx: &mut Context<'_, Self>,
        make: impl FnOnce(
            Client,
            &flinttrade_studio::key::ApiKey,
        ) -> Result<Request, client::BuildRefused>,
    ) -> Option<Request> {
        let runner = self.runner.read(cx);
        let client = Client::new(runner.address());
        match runner.key(Access::Full).map(|key| make(client, key)) {
            Some(Ok(request)) => Some(request),
            Some(Err(refused)) => {
                logbook::note(&format!("documents: request not built: {refused:?}"));
                self.problem = Some(Problem::Forbidden.sentence());
                cx.notify();
                None
            }
            None => {
                self.problem = Some(Problem::NotConnected.sentence());
                cx.notify();
                None
            }
        }
    }

    /// Sends one request off the UI thread and reads its answer as `T`.
    fn exchange<T: DeserializeOwned + Send + 'static>(
        &mut self,
        request: Request,
        cx: &mut Context<'_, Self>,
        then: impl FnOnce(&mut Self, Result<T, Exchange>, &mut Context<'_, Self>) + 'static,
    ) {
        let address = self.runner.read(cx).address();
        let answer = cx.background_executor().spawn(async move {
            match http::send_studio(&address, request, QUICK) {
                Ok(response) => {
                    client::read::<T>(response.status, &response.body).map_err(Exchange::Answer)
                }
                Err(failure) => Err(Exchange::Failure(failure)),
            }
        });
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                then(this, answer, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn failed(&mut self, error: &Exchange, cx: &mut Context<'_, Self>) {
        let problem = problem_of(error);
        if problem == Problem::KeyRefused {
            self.runner.update(cx, |runner, cx| runner.key_refused(cx));
        }
        self.problem = Some(problem.sentence());
    }
}

/// A recipe job as the tab's line takes it.
fn recipe_run(job: &RecipeJob) -> RecipeRun {
    let progress = job.progress.as_ref();
    match job.status {
        JobState::Completed => RecipeRun::Done {
            rows: job.rows.or_else(|| progress.and_then(|p| p.done)),
        },
        JobState::Error => RecipeRun::Failed(job.error.clone().unwrap_or_default()),
        JobState::Cancelled | JobState::Cancelling => RecipeRun::Cancelled,
        JobState::Busy => RecipeRun::OtherAccount,
        JobState::Idle => RecipeRun::None,
        JobState::Created | JobState::Pending | JobState::Active | JobState::Unknown => {
            RecipeRun::Running {
                done: progress.and_then(|p| p.done),
                total: progress.and_then(|p| p.total),
            }
        }
    }
}

/// How an exchange failed.
#[derive(Debug)]
enum Exchange {
    /// Studio answered with an error, or an answer that cannot be read.
    Answer(AnswerError),
    /// No answer.
    Failure(Failure),
}

fn problem_of(error: &Exchange) -> Problem {
    match error {
        Exchange::Answer(AnswerError::Unauthorized) => Problem::KeyRefused,
        Exchange::Answer(AnswerError::Forbidden) => Problem::Forbidden,
        Exchange::Answer(
            AnswerError::NotFound(detail)
            | AnswerError::Refused { detail, .. }
            | AnswerError::Failed { detail, .. },
        ) => Problem::StudioSaid(detail.clone()),
        Exchange::Answer(AnswerError::Unreadable(_) | AnswerError::WrongModel { .. }) => {
            Problem::Unreadable
        }
        Exchange::Failure(Failure::NotRunning | Failure::Secure) => Problem::NoAnswer,
        Exchange::Failure(Failure::TimedOut) => Problem::TimedOut,
        Exchange::Failure(Failure::Broken(_)) => Problem::Unreadable,
        Exchange::Failure(Failure::TooLarge) => Problem::TooLarge,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(json: &str) -> RecipeJob {
        serde_json::from_str(json).unwrap()
    }

    #[::core::prelude::v1::test]
    fn a_recipe_job_reads_as_the_tabs_line() {
        assert_eq!(
            recipe_run(&job(
                r#"{"status":"active","progress":{"done":250,"total":1000}}"#
            )),
            RecipeRun::Running {
                done: Some(250),
                total: Some(1000)
            }
        );
        assert_eq!(
            recipe_run(&job(r#"{"status":"completed","rows":1000}"#)),
            RecipeRun::Done { rows: Some(1000) }
        );
        assert_eq!(
            recipe_run(&job(r#"{"status":"error","error":"No model loaded"}"#)),
            RecipeRun::Failed("No model loaded".to_owned())
        );
        assert_eq!(
            recipe_run(&job(r#"{"status":"busy"}"#)),
            RecipeRun::OtherAccount
        );
    }

    #[::core::prelude::v1::test]
    fn the_tab_reaches_no_engine_route_and_never_deletes() {
        let source = include_str!("documents.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        for banned in [
            concat!("engine::", "client"),
            concat!("order_", "gate"),
            concat!("Engine", "Link"),
            concat!("_del", "ete"),
            concat!("/api/", "chat"),
            concat!("Access::", "Inference"),
        ] {
            assert!(!code.contains(banned), "{banned}");
        }
    }
}
