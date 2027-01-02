//! The morning brief: `/api/v1/brief`.
//!
//! The host gathers what is planned for the day and the news of the last
//! day, and writes the question for the user's AI model
//! ([`flinttrade_agent::read`]). The desk shows the user what would leave the
//! computer, sends it to the model they chose and hands the answer back. The
//! host holds no key of the model's, and takes an answer only to the question
//! it wrote last, on the same day and before the close.
//!
//! News is untrusted text. Whatever it says, a brief can only add pauses,
//! raise the risk or switch a strategy off for the day. It reaches no order.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use flinttrade_agent::forms::{Brief, Risk, id};
use flinttrade_agent::read::{Event, Morning, News};
use flinttrade_core::data::nse_events::EventKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::market::Exchange;
use flinttrade_engine::session::{Session, session};
use flinttrade_feed::listed::{Listed, Share};
use flinttrade_feed::subscribe::key_for;
use flinttrade_store::files::{create_private_folders, remove_if_there, save_whole};
use flinttrade_store::strategies::{DB_NAME, StrategiesDb};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::macros::time;
use time::{Date, Duration, Time, Weekday};

use crate::economic_days;
use crate::engine;
use crate::listed::{ListedBook, refuse, success};
use crate::nse_days::{DailyRoutes, changes_shares};
use crate::prices::PriceService;
use crate::prices::hub::Clock;
use crate::reply::Body;
use crate::upstox::{Fault, Upstox};

/// Where the routes are.
pub const BRIEF_PATH: &str = "/api/v1/brief";
/// The most shares in one brief, which is the most Upstox gives news of in
/// one ask.
const SHARES: usize = 30;
/// How long before a board meeting NSE may tell of it, once.
const TOLD_BEFORE: Duration = Duration::days(30);
/// How old news may be: the evening before, and a weekend.
const NEWS_AGE: Duration = Duration::days(3);
/// The most bytes read of Upstox's news.
const NEWS_LIMIT: usize = 4 << 20;
const HOURS: (Time, Time) = (time!(09:15), time!(15:30));
/// The indices whose options move the whole market on the day they expire.
const INDICES: [(Exchange, &str); 3] = [
    (Exchange::Nse, "NIFTY"),
    (Exchange::Nse, "BANKNIFTY"),
    (Exchange::Bse, "SENSEX"),
];
/// The briefs kept.
const KEPT: usize = 100;
/// The longest name of a model.
const MODEL: usize = 200;

/// Where a line of the brief can come from, for the user to look up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Source {
    title: String,
    symbols: Vec<String>,
    /// The article, for news.
    link: Option<String>,
}

/// One question, kept until its answer.
#[derive(Debug, Clone)]
struct Question {
    id: String,
    /// Names the wording of the question, for the reader's version.
    wording: String,
    day: Date,
    now: IstDateTime,
    news: Vec<News>,
    events: Vec<Event>,
    playbooks: Vec<String>,
    sources: BTreeMap<String, Source>,
    missing: Vec<&'static str>,
}

impl Question {
    fn morning(&self) -> Morning<'_> {
        Morning {
            day: self.day,
            now: self.now,
            hours: HOURS,
            news: &self.news,
            events: &self.events,
            playbooks: &self.playbooks,
        }
    }
}

/// A brief as it is kept.
#[derive(Debug, Serialize, Deserialize)]
struct KeptBrief {
    brief: Brief,
    sources: BTreeMap<String, Source>,
    missing: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskBody {
    shares: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerBody {
    question: String,
    model: String,
    text: String,
}

struct Shared {
    upstox: Upstox,
    book: Arc<ListedBook>,
    daily: DailyRoutes,
    clock: Arc<dyn Clock>,
    workspace: PathBuf,
    verifier: JwtVerifier,
    question: Mutex<Option<Question>>,
}

/// The brief's routes.
#[derive(Clone)]
pub struct BriefRoutes(Arc<Shared>);

impl std::fmt::Debug for BriefRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BriefRoutes").finish_non_exhaustive()
    }
}

impl BriefRoutes {
    /// The briefs of `workspace`, with news from Upstox at `upstox`.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(
        upstox: &str,
        (book, prices, daily): (Arc<ListedBook>, Arc<PriceService>, DailyRoutes),
        clock: Arc<dyn Clock>,
        workspace: &Path,
    ) -> anyhow::Result<Self> {
        Ok(Self(Arc::new(Shared {
            upstox: Upstox::new(upstox, prices)?,
            book,
            daily,
            clock,
            workspace: workspace.to_path_buf(),
            verifier: engine::verifier(workspace),
            question: Mutex::default(),
        })))
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path.strip_prefix(BRIEF_PATH)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    /// Answers the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => Arc::new(request),
            Err(refused) => return *refused,
        };
        let (shared, asked) = (Arc::clone(&self.0), Arc::clone(&request));
        // The session check reads files, so off the runtime.
        let signed_in = tokio::task::spawn_blocking(move || {
            session(&shared.verifier, &asked)
                .is_some_and(|session| Session::is_full_session(&session))
        });
        if !signed_in.await.unwrap_or(false) {
            return engine::answer(refuse(StatusCode::UNAUTHORIZED, "Unauthorized"));
        }
        let rest = request.path.strip_prefix(BRIEF_PATH).unwrap_or_default();
        engine::answer(match (rest, &request.method) {
            ("", &Method::GET) => self.blocking(|shared| shared.shown()).await,
            ("/question", &Method::POST) => Shared::ask(&self.0, &request.body).await,
            ("/answer", &Method::POST) => {
                let body = request.body.clone();
                self.blocking(move |shared| shared.take(&body)).await
            }
            ("" | "/question" | "/answer", _) => {
                refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed")
            }
            _ => refuse(StatusCode::NOT_FOUND, "not_found"),
        })
    }

    async fn blocking(&self, work: impl FnOnce(&Shared) -> Answer + Send + 'static) -> Answer {
        let shared = Arc::clone(&self.0);
        tokio::task::spawn_blocking(move || work(&shared))
            .await
            .unwrap_or_else(|_| refuse(StatusCode::INTERNAL_SERVER_ERROR, "Internal error"))
    }
}

/// Whether the day of `now` can still have a brief. A holiday is not known
/// here, and a brief for one does no harm.
fn is_morning(now: IstDateTime) -> bool {
    !matches!(now.date().weekday(), Weekday::Saturday | Weekday::Sunday) && now.time() < HOURS.1
}

impl Shared {
    fn folder(&self) -> PathBuf {
        self.workspace.join("briefs")
    }

    fn shown(&self) -> Answer {
        let day = self.clock.now().date();
        match std::fs::read(self.folder().join(format!("{day}.json"))) {
            Ok(text) => match serde_json::from_slice::<KeptBrief>(&text) {
                Ok(kept) => success(&json!(kept)),
                Err(error) => unavailable(&error.into()),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => success(&Value::Null),
            Err(error) => unavailable(&error),
        }
    }

    /// Writes the question for these shares.
    async fn ask(self: &Arc<Self>, body: &[u8]) -> Answer {
        let now = self.clock.now();
        if !is_morning(now) {
            return refuse(StatusCode::CONFLICT, "brief_market_closed");
        }
        let invalid = || refuse(StatusCode::BAD_REQUEST, "brief_invalid");
        let Ok(asked) = serde_json::from_slice::<AskBody>(body) else {
            return invalid();
        };
        if asked.shares.len() > SHARES {
            return invalid();
        }
        let Some(listed) = self.book.list(Exchange::Nse) else {
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "price_shares_unavailable");
        };
        let mut shares: BTreeMap<&str, &Share> = BTreeMap::new();
        for symbol in &asked.shares {
            let Some(share) = listed.share(symbol) else {
                return invalid();
            };
            shares.insert(&share.symbol, share);
        }
        let shared = Arc::clone(self);
        let playbooks = tokio::task::spawn_blocking(move || shared.playbooks()).await;
        let Ok(Ok(playbooks)) = playbooks else {
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "brief_unavailable");
        };

        let mut missing = Vec::new();
        if !economic_days::is_known(now.date()) {
            missing.push("economic_calendar");
        }
        let mut events = economic_days::on(now.date());
        events.extend(self.expiries(now.date(), &listed, &shares));
        match self.company_events(now, &shares).await {
            Some((found, is_whole)) => {
                events.extend(found);
                if !is_whole {
                    missing.push("company_events");
                }
            }
            None => missing.push("company_events"),
        }
        let mut sources = BTreeMap::new();
        for (n, event) in events.iter_mut().enumerate() {
            event.id = format!("e{}", n + 1);
            let source = Source {
                title: event.title.clone(),
                symbols: event.symbols.clone(),
                link: None,
            };
            sources.insert(event.id.clone(), source);
        }
        let news = match self.news(now, &shares).await {
            Ok(news) => news,
            Err(fault) => {
                missing.push(match fault {
                    Fault::SignIn => "news_sign_in",
                    Fault::TooMany => "news_busy",
                    Fault::Unavailable | Fault::None => "news",
                });
                Vec::new()
            }
        };
        let news = news.into_iter().map(|(news, link)| {
            let source = Source {
                title: news.title.clone(),
                symbols: news.symbols.clone(),
                link,
            };
            sources.insert(news.id.clone(), source);
            news
        });
        let mut question = Question {
            id: String::new(),
            wording: String::new(),
            day: now.date(),
            now,
            news: news.collect(),
            events,
            playbooks,
            sources,
            missing,
        };
        let ask = question.morning().ask();
        question.wording = id(&ask.system);
        question.id = id(&(now.unix_millis(), &ask.user));
        let answer = json!({
            "question": question.id,
            "day": question.day.to_string(),
            "name": ask.name,
            "system": ask.system,
            "user": ask.user,
            "schema": ask.schema,
            "sources": question.sources,
            "missing": question.missing,
        });
        *self.question.lock().unwrap_or_else(PoisonError::into_inner) = Some(question);
        success(&answer)
    }

    /// The user's saved strategies, by a name that is theirs alone.
    fn playbooks(&self) -> Result<Vec<String>, flinttrade_store::strategies::StrategiesError> {
        let path = self.workspace.join(DB_NAME);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let saved = StrategiesDb::open(&path)?.list()?;
        let named = |of: &flinttrade_store::strategies::Summary| format!("{}: {}", of.id, of.name);
        Ok(saved.iter().map(named).collect())
    }

    /// The options that expire on `day`: of the indices, and of these shares.
    fn expiries(&self, day: Date, nse: &Listed, shares: &BTreeMap<&str, &Share>) -> Vec<Event> {
        let known_at = IstDateTime::new(day, Time::MIDNIGHT);
        let expires = |listed: &Listed, name: &str| {
            listed
                .underlying(name)
                .is_some_and(|of| of.options.contains_key(&day))
        };
        let event = |name: &str, symbols| Event {
            id: String::new(),
            known_at,
            at: None,
            symbols,
            risk: Risk::Raised,
            title: format!("{name} options expire today"),
        };
        let indices = INDICES
            .iter()
            .filter(|(exchange, name)| {
                self.book
                    .list(*exchange)
                    .is_some_and(|listed| expires(&listed, name))
            })
            .map(|(_, name)| event(name, Vec::new()));
        let shares = shares
            .keys()
            .filter(|symbol| expires(nse, symbol))
            .map(|symbol| event(symbol, vec![(*symbol).to_owned()]));
        indices.chain(shares).collect()
    }

    /// What NSE told of these shares for today, and whether every day's file
    /// was there.
    async fn company_events(
        &self,
        now: IstDateTime,
        shares: &BTreeMap<&str, &Share>,
    ) -> Option<(Vec<Event>, bool)> {
        let day = now.date();
        let told = (day - TOLD_BEFORE, day.previous_day()?);
        let symbols = shares.keys().map(|symbol| (*symbol).to_owned()).collect();
        let (found, missing) = self.daily.told(symbols, told).await?;
        let events = found
            .into_iter()
            .filter(|told| told.event.day == Some(day) && !told.replaced)
            .filter_map(|told| {
                let event = told.event;
                let risk = match event.kind {
                    // Results move a share at an hour nobody tells.
                    EventKind::Meeting if event.is_for_results() => Risk::High,
                    EventKind::Meeting => Risk::Raised,
                    EventKind::Action if changes_shares(&event.purpose) => Risk::Raised,
                    EventKind::Action => Risk::Usual,
                    EventKind::Results => return None,
                };
                let what = match event.kind {
                    EventKind::Action => "ex-date",
                    _ => "board meeting",
                };
                Some(Event {
                    id: String::new(),
                    known_at: IstDateTime::new(day, Time::MIDNIGHT),
                    at: None,
                    title: format!("{} {what}: {}", event.symbol, event.purpose),
                    symbols: vec![event.symbol],
                    risk,
                })
            })
            .collect();
        Some((events, missing.is_empty()))
    }

    /// Upstox's news of these shares, each article once, with its link.
    async fn news(
        &self,
        now: IstDateTime,
        shares: &BTreeMap<&str, &Share>,
    ) -> Result<Vec<(News, Option<String>)>, Fault> {
        let by_key: BTreeMap<String, &str> = shares
            .iter()
            .filter_map(|(symbol, share)| Some((key_for(&share.instrument).ok()?, *symbol)))
            .collect();
        if by_key.is_empty() {
            return Ok(Vec::new());
        }
        let token = self.upstox.token()?;
        let keys: Vec<&str> = by_key.keys().map(String::as_str).collect();
        let path = format!(
            "/v2/news?category=instrument_keys&instrument_keys={}&page_size=100",
            keys.join(",").replace('|', "%7C")
        );
        let answer = match self.upstox.get(&path, &token, NEWS_LIMIT).await {
            Err(Fault::None) => return Ok(Vec::new()),
            answer => answer?,
        };
        let articles = articles(&answer, &by_key).ok_or(Fault::Unavailable)?;
        let oldest = now.unix_millis() - i64::try_from(NEWS_AGE.whole_milliseconds()).unwrap_or(0);
        let recent = articles
            .into_iter()
            .filter(|article| (oldest..=now.unix_millis()).contains(&article.published));
        let named = recent.enumerate().filter_map(|(n, article)| {
            let news = News {
                id: format!("n{}", n + 1),
                publisher: "Upstox".to_owned(),
                known_at: IstDateTime::from_unix_millis(article.published)?,
                symbols: article.symbols.into_iter().collect(),
                title: article.title,
                text: article.text,
            };
            Some((news, article.link))
        });
        Ok(named.collect())
    }

    /// Takes the model's answer to the last question.
    fn take(&self, body: &[u8]) -> Answer {
        let named = |model: &str| {
            !model.trim().is_empty()
                && model.chars().count() <= MODEL
                && !model.chars().any(char::is_control)
        };
        let given = match serde_json::from_slice::<AnswerBody>(body) {
            Ok(given) if named(&given.model) => given,
            _ => return refuse(StatusCode::BAD_REQUEST, "brief_invalid"),
        };
        let now = self.clock.now();
        let mut held = self.question.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(question) = held
            .as_ref()
            .filter(|of| of.id == given.question && of.day == now.date() && is_morning(now))
        else {
            return refuse(StatusCode::CONFLICT, "brief_question_old");
        };
        let version = format!("{}, question {}", given.model, &question.wording[..12]);
        let brief = match question.morning().read_answer(&version, &given.text, now) {
            Ok(brief) => brief,
            Err(error) => {
                let mut answer = refuse(StatusCode::UNPROCESSABLE_ENTITY, "brief_not_usable");
                answer.body["message"] = Value::String(error.to_string());
                return answer;
            }
        };
        let kept = KeptBrief {
            brief,
            sources: question.sources.clone(),
            missing: question.missing.iter().map(|&of| of.to_owned()).collect(),
        };
        if let Err(error) = self.keep(&kept) {
            return unavailable(&error);
        }
        *held = None;
        success(&json!(kept))
    }

    fn keep(&self, kept: &KeptBrief) -> io::Result<()> {
        let folder = self.folder();
        create_private_folders(&folder)?;
        let file = folder.join(format!("{}.json", kept.brief.day));
        save_whole(&file, &serde_json::to_vec(kept)?)?;
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&folder)? {
            files.push(entry?.path());
        }
        files.retain(|path| path.extension().is_some_and(|end| end == "json"));
        // Named by day, so the oldest come last.
        files.sort_unstable_by(|a, b| b.cmp(a));
        files
            .iter()
            .skip(KEPT)
            .try_for_each(|old| remove_if_there(old).map(drop))
    }
}

pub(crate) struct Article {
    pub(crate) symbols: BTreeSet<String>,
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) link: Option<String>,
    pub(crate) published: i64,
}

/// The articles in Upstox's answer, the newest first. One told of two shares
/// is one article of both.
pub(crate) fn articles(answer: &[u8], by_key: &BTreeMap<String, &str>) -> Option<Vec<Article>> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    if answer.get("status")?.as_str()? != "success" {
        return None;
    }
    let mut found: BTreeMap<(i64, String), Article> = BTreeMap::new();
    for (key, items) in answer.get("data")?.as_object()? {
        let Some(symbol) = by_key.get(key) else {
            continue;
        };
        for item in items.as_array()? {
            let text = |name: &str| item.get(name).and_then(Value::as_str).map(str::to_owned);
            let title = text("heading").unwrap_or_default();
            let published = item.get("published_time").and_then(Value::as_i64);
            let (false, Some(published)) = (title.trim().is_empty(), published) else {
                continue;
            };
            found
                .entry((-published, title.clone()))
                .or_insert_with(|| Article {
                    symbols: BTreeSet::new(),
                    title,
                    text: text("summary").unwrap_or_default(),
                    link: text("article_link").filter(|link| link.starts_with("https://")),
                    published,
                })
                .symbols
                .insert((*symbol).to_owned());
        }
    }
    Some(found.into_values().collect())
}

fn unavailable(error: &io::Error) -> Answer {
    eprintln!("flinttrade-host: morning brief: {error}");
    refuse(StatusCode::SERVICE_UNAVAILABLE, "brief_unavailable")
}
