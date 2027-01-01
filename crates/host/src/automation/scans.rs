//! Scan alerts at work: each saved scan runs over its shares while NSE
//! trades, and tells of those that begin to match. The rules are in
//! [`flinttrade_automation::scan_alert`]; the routes answer as Flask's do.
//!
//! The candles are the ones charts show ([`crate::history`]), kept in the
//! workspace. A daily scan adds the day so far: from the broker's quotes, or
//! without a signed-in broker from today's minutes, for a short list. What
//! can't be had is told ([`Outcome::problem`]); no price is ever made up.
//!
//! An alert only tells. Nothing here places an order.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration as Wait;

use flinttrade_automation::scan_alert::{
    self, AlertSpec, CUSTOM_UNIVERSE, ConditionValue, Draft, MatchLine, Notified,
};
use flinttrade_core::Decimal;
use flinttrade_core::data::time::BarInterval;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::money::to_f64;
use flinttrade_core::scan::condition::{self, Condition, Threshold};
use flinttrade_core::scan::evaluate::{Bars, Params, combine, evaluate};
use flinttrade_core::scan::rank::{self, Hit};
use flinttrade_engine::Response as Answer;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::history::Length;
use flinttrade_feed::listed::{Listed, Share};
use flinttrade_feed::model::InstrumentId;
use flinttrade_feed::subscribe::key_for;
use flinttrade_store::scan_alerts::{DB_NAME, ScanAlertDb, ScanAlertError, StoredAlert};
use http::{Method, StatusCode};
use serde_json::{Map, Number, Value, json};
use time::Duration;

use super::kept::{About, Kept};
use super::members::Members;
use super::{refuse, success};
use crate::history::History;
use crate::listed::ListedBook;
use crate::scan::Day;
use crate::upstox::{Fault, Upstox};

/// The indices and lists an alert can scan.
const UNIVERSES: [&str; 4] = ["nifty50", "niftybank", "nifty200", "all_fno"];
const ALL_FNO: &str = "all_fno";
/// The candle sizes an alert can read, and the days back that give each its
/// few hundred candles.
const SIZES: [(&str, i64); 8] = [
    ("1D", 400),
    ("1m", 5),
    ("3m", 7),
    ("5m", 10),
    ("10m", 15),
    ("15m", 21),
    ("30m", 35),
    ("1h", 70),
];
const DAILY: &str = "1D";
/// The most shares whose minutes are read in one run. Each is an ask of its
/// own.
const MOST_BY_MINUTE: usize = 50;
/// The same for an index of fifty, which NSE lets hold a few more for some
/// days when a company splits.
const MOST_OF_INDEX: usize = 60;
/// The code of a source that asks for patience.
const BUSY: &str = "history_busy";
/// How long to wait when the source asks for patience, and how often.
const PATIENCE: Wait = Wait::from_secs(5);
const TRIES: usize = 6;

/// How an alert's last run went.
#[derive(Debug, Clone, Default)]
struct Outcome {
    at_ms: i64,
    /// The shares read, and those that matched.
    checked: usize,
    matched: usize,
    /// What could not be had.
    problem: Option<String>,
}

pub(super) struct Scans {
    kept: Arc<Kept>,
    db: Option<Mutex<ScanAlertDb>>,
    history: Arc<History>,
    book: Arc<ListedBook>,
    upstox: Upstox,
    members: Members,
    outcomes: Mutex<HashMap<i64, Outcome>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One share's candles, as the conditions read them.
#[derive(Default)]
struct Columns {
    open: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
    volume: Vec<f64>,
}

impl Columns {
    fn push(&mut self, prices: [Decimal; 4], volume: f64) {
        let [open, high, low, close] = prices.map(to_f64);
        self.open.push(open);
        self.high.push(high);
        self.low.push(low);
        self.close.push(close);
        self.volume.push(volume);
    }

    fn bars(&self) -> Bars<'_> {
        Bars {
            open: &self.open,
            high: &self.high,
            low: &self.low,
            close: &self.close,
            volume: &self.volume,
        }
    }
}

/// A condition's own figures, as the alert keeps them.
struct Given<'a>(&'a BTreeMap<String, Number>);

impl Params for Given<'_> {
    type Error = ();

    fn int(&mut self, key: &'static str, default: i64) -> Result<i64, ()> {
        self.0.get(key).map_or(Ok(default), |value| {
            #[allow(
                clippy::cast_possible_truncation,
                reason = "a period, checked when saved"
            )]
            let whole = || value.as_f64().map(|value| value.trunc() as i64);
            value.as_i64().or_else(whole).ok_or(())
        })
    }

    fn float(&mut self, key: &'static str, default: f64) -> Result<f64, ()> {
        self.0
            .get(key)
            .map_or(Ok(default), |value| value.as_f64().ok_or(()))
    }
}

/// The share of the alert's conditions that hold, when all do. One that
/// can't be worked out does not hold.
fn score(spec: &AlertSpec, columns: &Columns) -> Option<f64> {
    let held: Vec<bool> = spec
        .conditions
        .iter()
        .map(|one| {
            let (threshold, is_pair) = match one.value {
                ConditionValue::One(value) => (Threshold::One(value), false),
                ConditionValue::Pair([low, high]) => (Threshold::Pair(low, high), true),
            };
            condition::check(Some(&one.indicator), Some(&one.operator), is_pair).is_ok_and(
                |(indicator, operator)| {
                    let condition = Condition {
                        indicator,
                        operator,
                        threshold,
                    };
                    evaluate(&condition, &columns.bars(), &mut Given(&one.params)).unwrap_or(false)
                },
            )
        })
        .collect();
    let all = combine(&held);
    all.matched.then_some(all.score)
}

/// What a code of the history's means to the user.
fn told(code: &str) -> &'static str {
    match code {
        BUSY => "Too many prices were asked for at once. It tries again next time.",
        "history_sign_in_needed" => "Sign in to your broker to read these prices.",
        "no_history" => "There are no past prices for these shares.",
        "history_not_kept" => "Past prices can't be kept. Check the disk.",
        _ => "Past prices can't be reached now.",
    }
}

/// How many shares could not be read.
fn unread(count: usize) -> String {
    match count {
        1 => "1 share could not be read.".to_owned(),
        count => format!("{count} shares could not be read."),
    }
}

impl Scans {
    pub fn new(
        workspace: &Path,
        kept: Arc<Kept>,
        (history, book): (Arc<History>, Arc<ListedBook>),
        upstox: Upstox,
        members: Members,
    ) -> Self {
        let db = ScanAlertDb::open(&workspace.join(DB_NAME))
            .inspect_err(|error| eprintln!("flinttrade-host: the scan alerts: {error}"))
            .ok();
        Self {
            kept,
            db: db.map(Mutex::new),
            history,
            book,
            upstox,
            members,
            outcomes: Mutex::default(),
        }
    }

    /// Runs each alert that is due, one after another, for as long as `now`
    /// gives a time. Answers whether any ran, and what went wrong with the
    /// last that failed.
    pub async fn run_due(
        &self,
        now: impl Fn() -> Option<IstDateTime>,
    ) -> Option<Result<(), String>> {
        let all = lock(self.db.as_ref()?).enabled();
        let all = match all {
            Ok(all) => all,
            Err(error) => {
                eprintln!("flinttrade-host: the scan alerts: {error}");
                return Some(Err("The scan alerts can't be read.".to_owned()));
            }
        };
        let mut ran = None;
        for alert in all {
            let Some(at) = now() else { break };
            let now_ms = at.unix_millis();
            // A run that failed waits its turn too.
            let tried = lock(&self.outcomes).get(&alert.id).map(|one| one.at_ms);
            let last = alert.last_run_ms.max(tried);
            let is_changed = last.is_some_and(|last| alert.updated_ms > last);
            if !is_changed && !scan_alert::is_due(alert.spec.every_minutes, last, now_ms) {
                continue;
            }
            let outcome = match self.run(&alert, at).await {
                Ok(outcome) => outcome,
                Err(problem) => Outcome {
                    at_ms: now_ms,
                    problem: Some(problem),
                    ..Outcome::default()
                },
            };
            // A share left out is told at the alert; the run was made.
            if let Some(problem) = outcome.problem.as_ref().filter(|_| outcome.checked == 0) {
                ran = Some(Err(format!("{}: {problem}", alert.spec.name)));
            } else if ran.is_none() {
                ran = Some(Ok(()));
            }
            if self.is_same(&alert) {
                lock(&self.outcomes).insert(alert.id, outcome);
            }
        }
        ran
    }

    /// Whether the alert is still what it was when it was read.
    fn is_same(&self, alert: &StoredAlert) -> bool {
        let now = self.db.as_ref().and_then(|db| lock(db).get(alert.id).ok());
        now.flatten()
            .is_some_and(|now| now.enabled && now.updated_ms == alert.updated_ms)
    }

    async fn run(&self, alert: &StoredAlert, at: IstDateTime) -> Result<Outcome, String> {
        let spec = &alert.spec;
        let (shares, unknown) = self.shares(spec, at).await?;
        let (columns, failed) = if spec.timeframe == DAILY {
            self.daily(&shares, at).await?
        } else {
            self.by_minute(spec, &shares, at).await?
        };
        let checked = columns.len();
        let hits = tokio::task::block_in_place(|| {
            let mut hits: Vec<(&str, rank::Row)> = Vec::new();
            for (share, columns) in &columns {
                let (Some(&last_close), Some(score)) = (columns.close.last(), score(spec, columns))
                else {
                    continue;
                };
                let before = columns.close.iter().rev().nth(1).copied();
                let hit = Hit {
                    last_close,
                    close_before: before,
                    score,
                };
                hits.push((&share.symbol, rank::row(hit)));
            }
            hits
        });
        self.tell(alert, &hits, at)?;
        let mut problems = Vec::new();
        if !unknown.is_empty() {
            problems.push(format!(
                "Not listed on {}: {}.",
                spec.exchange,
                unknown.join(", ")
            ));
        }
        if failed > 0 {
            problems.push(unread(failed));
        }
        Ok(Outcome {
            at_ms: at.unix_millis(),
            checked,
            matched: hits.len(),
            problem: (!problems.is_empty()).then(|| problems.join(" ")),
        })
    }

    /// Records the run and tells of what began to match, unless the alert
    /// was changed while it ran.
    fn tell(
        &self,
        alert: &StoredAlert,
        hits: &[(&str, rank::Row)],
        at: IstDateTime,
    ) -> Result<(), String> {
        let unkept = |error: ScanAlertError| {
            eprintln!("flinttrade-host: the scan alerts: {error}");
            "The scan alerts can't be saved.".to_owned()
        };
        let now_ms = at.unix_millis();
        let Some(db) = &self.db else { return Ok(()) };
        let mut db = lock(db);
        let same = |now: &StoredAlert| now.enabled && now.updated_ms == alert.updated_ms;
        if !db.get(alert.id).map_err(unkept)?.as_ref().is_some_and(same) {
            return Ok(());
        }
        let before = db.notified(alert.id).map_err(unkept)?;
        let before: Vec<Notified<'_>> = before
            .iter()
            .map(|(symbol, at_ms)| Notified {
                symbol,
                at_ms: *at_ms,
            })
            .collect();
        let symbols: Vec<&str> = hits.iter().map(|(symbol, _)| *symbol).collect();
        let quiet = alert.spec.cooldown_minutes;
        let fresh = scan_alert::new_matches(&symbols, &before, quiet, now_ms);
        let names: Vec<String> = fresh.iter().map(|&at| symbols[at].to_owned()).collect();
        db.record_run(alert.id, now_ms, &names).map_err(unkept)?;
        drop(db);
        if fresh.is_empty() {
            return Ok(());
        }
        let lines: Vec<MatchLine<'_>> = fresh
            .iter()
            .map(|&at| MatchLine {
                symbol: symbols[at],
                ltp: hits[at].1.ltp,
                change_pct: hits[at].1.change_pct,
            })
            .collect();
        let words = (
            scan_alert::title(&alert.spec.name),
            scan_alert::body(&lines, at),
        );
        self.kept
            .change(|state| state.tell(at, About::Scan, false, words))
            .map_err(|_| "The notices can't be saved.".to_owned())
    }

    // ---- What is scanned ----

    /// The shares of the alert's list, and the symbols that aren't listed.
    async fn shares(
        &self,
        spec: &AlertSpec,
        at: IstDateTime,
    ) -> Result<(Vec<Share>, Vec<String>), String> {
        let missing = |exchange: &str| format!("The list of {exchange} shares is not here yet.");
        let exchange = if spec.exchange == "BSE" {
            Exchange::Bse
        } else {
            Exchange::Nse
        };
        let listed = self
            .book
            .list(exchange)
            .ok_or_else(|| missing(&spec.exchange))?;
        if spec.universe == CUSTOM_UNIVERSE {
            let mut unknown = Vec::new();
            let mut shares = Vec::new();
            for symbol in &spec.symbols {
                match listed.share(symbol) {
                    Some(share) => shares.push(share.clone()),
                    None => unknown.push(symbol.clone()),
                }
            }
            return Ok((shares, unknown));
        }
        let isins: Vec<String> = if spec.universe == ALL_FNO {
            let nse = self
                .book
                .list(Exchange::Nse)
                .ok_or_else(|| missing("NSE"))?;
            let traded = |share: &&Share| nse.underlying(&share.symbol).is_some();
            let shares = nse.shares().filter(traded);
            shares
                .map(|one| one.instrument.token().to_owned())
                .collect()
        } else {
            self.members
                .of(&spec.universe, at.date())
                .await
                .ok_or("NSE's list of the index can't be had now.")?
        };
        Ok((of_isins(&listed, &isins), Vec::new()))
    }

    /// Each share's finished days and the day so far; those that haven't
    /// traded today are left out. Also how many could not be read.
    async fn daily(
        &self,
        shares: &[Share],
        at: IstDateTime,
    ) -> Result<(Vec<(Share, Columns)>, usize), String> {
        let today = at.date();
        let mut days: HashMap<InstrumentId, Option<Day>> = HashMap::new();
        match self.quotes(shares).await {
            Ok(quotes) => days.extend(quotes),
            Err(Fault::SignIn) if shares.len() <= MOST_OF_INDEX => {
                for share in shares {
                    match self.day_so_far(&share.instrument, at).await {
                        Ok(day) => {
                            days.insert(share.instrument.clone(), day);
                        }
                        Err(BUSY) => return Err(told(BUSY).to_owned()),
                        // Counted with its past below.
                        Err(_) => {}
                    }
                }
            }
            Err(Fault::SignIn) => {
                return Err(format!(
                    "Sign in to Upstox to scan more than {MOST_BY_MINUTE} shares."
                ));
            }
            Err(_) => return Err("Today's prices can't be reached now.".to_owned()),
        }
        let from = today - Duration::days(400);
        let yesterday = today - Duration::days(1);
        let mut found = Vec::new();
        let (mut failed, mut why) = (0, None);
        for share in shares {
            let day = match days.remove(&share.instrument) {
                None => {
                    failed += 1;
                    continue;
                }
                Some(day) => day.filter(|day| day.traded == today),
            };
            let Some(day) = day else { continue };
            let past = self
                .candles(&share.instrument, BarInterval::DAY, (from, yesterday))
                .await;
            match past {
                Ok(past) => {
                    let mut columns = columns(&past);
                    let last = day.last;
                    #[allow(clippy::cast_precision_loss, reason = "shares traded in a day")]
                    let volume = day.volume.unwrap_or(0) as f64;
                    columns.push(
                        [
                            day.open.unwrap_or(last),
                            day.high.unwrap_or(last).max(last),
                            day.low.unwrap_or(last).min(last),
                            last,
                        ],
                        volume,
                    );
                    found.push((share.clone(), columns));
                }
                Err(BUSY) => return Err(told(BUSY).to_owned()),
                Err(code) => {
                    failed += 1;
                    why = Some(code);
                }
            }
        }
        enough(found, failed, why)
    }

    async fn quotes(&self, shares: &[Share]) -> Result<HashMap<InstrumentId, Option<Day>>, Fault> {
        let keys: HashMap<String, InstrumentId> = shares
            .iter()
            .filter_map(|share| Some((key_for(&share.instrument).ok()?, share.instrument.clone())))
            .collect();
        let asked: Vec<String> = keys.keys().cloned().collect();
        let token = self.upstox.token()?;
        let mut quotes = self.upstox.quotes(&asked, &token, Day::read).await?;
        // A share without a quote has not traded.
        let each = keys.into_iter();
        Ok(each.map(|(key, id)| (id, quotes.remove(&key))).collect())
    }

    /// The day so far from its minutes; `None` when it has not traded.
    async fn day_so_far(
        &self,
        instrument: &InstrumentId,
        at: IstDateTime,
    ) -> Result<Option<Day>, &'static str> {
        let today = at.date();
        let minutes = self
            .candles(instrument, Length::Minute.interval(), (today, today))
            .await?;
        let (Some(first), Some(last)) = (minutes.first(), minutes.last()) else {
            return Ok(None);
        };
        let (mut high, mut low) = (first.bar.high, first.bar.low);
        let mut volume = Decimal::ZERO;
        for minute in &minutes {
            high = high.max(minute.bar.high);
            low = low.min(minute.bar.low);
            volume += minute.bar.volume.unwrap_or_default();
        }
        let prices = [first.bar.open, high, low, last.bar.close];
        Ok(Some(Day::so_far(today, prices, u64::try_from(volume).ok())))
    }

    /// Each share's candles of some minutes, the newest finished one today's.
    async fn by_minute(
        &self,
        spec: &AlertSpec,
        shares: &[Share],
        at: IstDateTime,
    ) -> Result<(Vec<(Share, Columns)>, usize), String> {
        let size = SIZES.iter().find(|(code, _)| *code == spec.timeframe);
        let size = size.and_then(|(code, days)| Some((BarInterval::from_code(code).ok()?, *days)));
        let (interval, back) = size.ok_or("The candle size is not known.")?;
        if shares.len() > MOST_OF_INDEX {
            return Err(too_many());
        }
        let today = at.date();
        let from = today - Duration::days(back);
        let mut found = Vec::new();
        let (mut failed, mut why) = (0, None);
        for share in shares {
            match self
                .candles(&share.instrument, interval, (from, today))
                .await
            {
                Ok(candles) => {
                    let newest = candles.last().map(|one| one.open_at.date());
                    if newest == Some(today) {
                        found.push((share.clone(), columns(&candles)));
                    }
                }
                Err(BUSY) => return Err(told(BUSY).to_owned()),
                Err(code) => {
                    failed += 1;
                    why = Some(code);
                }
            }
        }
        enough(found, failed, why)
    }

    /// The finished candles of `days`, waiting its turn at the source. A run
    /// ends when that took too long: what it has read by then is kept for the
    /// next one.
    async fn candles(
        &self,
        instrument: &InstrumentId,
        interval: BarInterval,
        days: (time::Date, time::Date),
    ) -> Result<Vec<flinttrade_backtest::replay::Candle>, &'static str> {
        let length = if interval.is_daily() {
            Length::Day
        } else {
            Length::Minute
        };
        for part in History::parts(length, days) {
            let mut tries = 1;
            loop {
                match self.history.fetch(instrument, length, part).await {
                    Ok(()) => break,
                    Err(BUSY) if tries < TRIES => {
                        tries += 1;
                        tokio::time::sleep(PATIENCE).await;
                    }
                    Err(code) => return Err(code),
                }
            }
        }
        let (seen, _) = self.history.as_seen(instrument, interval, days).await?;
        Ok(seen.candles)
    }

    // ---- Routes ----

    /// Answers `method` on the alerts, or on the one at `rest`. The answers
    /// are those of Flask's `scan_alert_routes.py`, and each alert also says
    /// how its last run went.
    pub fn answer(&self, method: &Method, rest: &str, body: &Value, at: IstDateTime) -> Answer {
        let Some(db) = &self.db else {
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "Scan alerts are unavailable.",
            );
        };
        let db = lock(db);
        let now_ms = at.unix_millis();
        let answered = if rest.is_empty() {
            match *method {
                Method::GET => self.list(&db),
                Method::POST => self.create(&db, body, now_ms),
                _ => return refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
            }
        } else {
            let (id, act) = rest.split_once('/').unwrap_or((rest, ""));
            let Ok(id) = id.parse::<i64>() else {
                return refuse(StatusCode::NOT_FOUND, "Not found");
            };
            match (method, act) {
                (&Method::GET, "") => self.one(&db, id, StatusCode::OK),
                (&Method::PUT, "") => self.update(&db, id, body, now_ms),
                (&Method::DELETE, "") => db.delete(id).map(|deleted| {
                    lock(&self.outcomes).remove(&id);
                    if deleted {
                        success(&json!({"id": id, "deleted": true}))
                    } else {
                        not_found(id)
                    }
                }),
                (&Method::POST, "enable" | "disable") => db
                    .set_enabled(id, act == "enable", now_ms)
                    .and_then(|_| self.one(&db, id, StatusCode::OK)),
                _ => return refuse(StatusCode::NOT_FOUND, "Not found"),
            }
        };
        answered.unwrap_or_else(|error| {
            eprintln!("flinttrade-host: the scan alerts: {error}");
            refuse(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
        })
    }

    fn shown(&self, alert: &StoredAlert) -> Value {
        let mut shown = json!(alert);
        let outcomes = lock(&self.outcomes);
        let outcome = outcomes.get(&alert.id);
        shown["problem"] = json!(outcome.and_then(|one| one.problem.as_ref()));
        shown["checked"] = json!(outcome.map(|one| one.checked));
        shown["matched"] = json!(outcome.map(|one| one.matched));
        shown
    }

    fn list(&self, db: &ScanAlertDb) -> Result<Answer, ScanAlertError> {
        let all = db.list()?;
        let rows: Vec<Value> = all.iter().map(|alert| self.shown(alert)).collect();
        Ok(success(&json!({"alerts": rows})))
    }

    fn one(&self, db: &ScanAlertDb, id: i64, status: StatusCode) -> Result<Answer, ScanAlertError> {
        Ok(db.get(id)?.map_or_else(
            || not_found(id),
            |alert| Answer {
                status,
                ..success(&json!({"alert": self.shown(&alert)}))
            },
        ))
    }

    fn create(
        &self,
        db: &ScanAlertDb,
        body: &Value,
        now_ms: i64,
    ) -> Result<Answer, ScanAlertError> {
        let draft = match read(body) {
            Ok(draft) => draft,
            Err(errors) => return Ok(refused(&errors)),
        };
        let id = db.create(&draft.spec, draft.enabled.unwrap_or(false), now_ms)?;
        self.one(db, id, StatusCode::CREATED)
    }

    fn update(
        &self,
        db: &ScanAlertDb,
        id: i64,
        body: &Value,
        now_ms: i64,
    ) -> Result<Answer, ScanAlertError> {
        let Some(stored) = db.get(id)? else {
            return Ok(not_found(id));
        };
        // The fields left out keep their values.
        let merged = match (json!(stored.spec), body.as_object()) {
            (Value::Object(kept), Some(changes)) => {
                let mut all: Map<String, Value> = kept;
                all.extend(changes.clone());
                Value::Object(all)
            }
            _ => body.clone(),
        };
        let draft = match read(&merged) {
            Ok(draft) => draft,
            Err(errors) => return Ok(refused(&errors)),
        };
        db.update(id, &draft.spec, draft.enabled, now_ms)?;
        // Changed, it runs at the next look.
        lock(&self.outcomes).remove(&id);
        self.one(db, id, StatusCode::OK)
    }
}

/// Reads an alert, and says what this version can't run.
fn read(body: &Value) -> Result<Draft, Vec<String>> {
    let draft = scan_alert::validate(body, &UNIVERSES)?;
    let spec = &draft.spec;
    let mut errors = Vec::new();
    if !SIZES.iter().any(|(code, _)| *code == spec.timeframe) {
        let codes: Vec<&str> = SIZES.iter().map(|(code, _)| *code).collect();
        errors.push(format!("Candles must be one of: {}.", codes.join(", ")));
    } else if spec.timeframe != DAILY
        && (spec.symbols.len() > MOST_BY_MINUTE
            || matches!(spec.universe.as_str(), "nifty200" | ALL_FNO))
    {
        errors.push(too_many());
    }
    if errors.is_empty() {
        Ok(draft)
    } else {
        Err(errors)
    }
}

fn too_many() -> String {
    format!("Candles shorter than a day can be scanned on {MOST_BY_MINUTE} shares at the most.")
}

fn refused(errors: &[String]) -> Answer {
    let first = errors.first().map_or("", String::as_str);
    let mut answer = refuse(StatusCode::BAD_REQUEST, first);
    answer.body["errors"] = json!(errors);
    answer
}

fn not_found(id: i64) -> Answer {
    refuse(
        StatusCode::NOT_FOUND,
        &format!("Scan alert {id} not found."),
    )
}

fn of_isins(listed: &Listed, isins: &[String]) -> Vec<Share> {
    let wanted: std::collections::HashSet<&str> = isins.iter().map(String::as_str).collect();
    let is_wanted = |share: &&Share| wanted.contains(share.instrument.token());
    listed.shares().filter(is_wanted).cloned().collect()
}

fn columns(candles: &[flinttrade_backtest::replay::Candle]) -> Columns {
    let mut columns = Columns::default();
    for candle in candles {
        let bar = &candle.bar;
        columns.push(
            [bar.open, bar.high, bar.low, bar.close],
            bar.volume.map_or(0.0, to_f64),
        );
    }
    columns
}

/// What was read, or why nothing was.
fn enough(
    found: Vec<(Share, Columns)>,
    failed: usize,
    why: Option<&str>,
) -> Result<(Vec<(Share, Columns)>, usize), String> {
    match why {
        Some(code) if found.is_empty() => Err(told(code).to_owned()),
        _ if found.is_empty() && failed > 0 => {
            Err("Today's prices can't be reached now.".to_owned())
        }
        _ => Ok((found, failed)),
    }
}
