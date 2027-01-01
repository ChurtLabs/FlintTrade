//! Strategy schedules at work: each starts its saved strategy on the Practice
//! account at its time and stops it at another. The rules are in
//! [`flinttrade_automation::strategy_schedule`]; a strategy is started and
//! stopped as [`crate::strategy_runs`] does for the user, with the same
//! checks and warnings.
//!
//! A start is written down before it is made, so a restart can never make it
//! twice. What was at work when FlintTrade stopped is told of and not
//! started again.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use flinttrade_automation::strategy_schedule::{self, Day, Last, Schedule, Spec, Step, Why};
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::{Engine, Market, Response as Answer};
use flinttrade_view::en_in;
use http::{Method, StatusCode};
use serde_json::{Value, json};

use super::kept::{About, Kept, State, Unkept};
use super::{refuse, success, unkept};
use crate::strategy_runs::{Ended, NotStarted, StrategyRuns};

/// The most schedules kept.
const MOST: usize = 50;
/// The code of a start with a warning its owner has not accepted.
const WARNED: &str = "start_warnings";
const NO_PRICES: &str = "prices_unavailable";
/// What ended with FlintTrade.
const RESTARTED: &str = "restarted";
/// What its owner stopped.
const USER: &str = "user";
/// What could not go on, or the kill switch ended.
const ENDED: &str = "ended";
/// The warnings that can be accepted beforehand.
const WARNINGS: [&str; 3] = [
    "position_held",
    "decision_model_down",
    "no_short_in_delivery",
];

/// What is not kept: it ends with FlintTrade.
#[derive(Default)]
struct Now {
    /// The runs the schedules started, by schedule.
    runs: BTreeMap<u64, u64>,
    /// Why a start that is still tried has not been made yet.
    waits: BTreeMap<u64, String>,
    /// The kill switch's presses seen.
    presses: u64,
}

pub(super) struct Schedules {
    kept: Arc<Kept>,
    engine: Arc<Engine>,
    runs: StrategyRuns,
    market: Arc<dyn Market>,
    /// Held while schedules are stepped or changed.
    now: Mutex<Now>,
}

fn named(name: Option<&str>, spec: &Spec) -> String {
    format!("{} on {}", name.unwrap_or("A strategy"), spec.symbol)
}

/// Why a start was not made, for the user.
fn why(code: &str) -> &'static str {
    match code {
        "missed" => "FlintTrade was not running at the start time, or the computer was asleep.",
        "no_calendar" => "FlintTrade could not find out whether the exchange trades today.",
        "kill_switch_active" => {
            "The kill switch is on, or was pressed today. Nothing starts by itself on such a day."
        }
        "ended_today" => {
            "This strategy ended by itself earlier today. Start it yourself if you want it to run."
        }
        NO_PRICES => "Live prices could not be had. Check that your broker is signed in.",
        "contract_unknown" => "The contract is not listed any more. It may have expired.",
        "already_running" => "A strategy is already running on this contract.",
        "too_many_running" => "Too many strategies are running already.",
        "strategy_not_found" => "The strategy was deleted.",
        "position_held" => "You already hold a position in it, and did not accept that beforehand.",
        "decision_model_down" => {
            "The decision model is not answering, and you did not accept that beforehand."
        }
        "no_short_in_delivery" => {
            "The strategy sells first at times, which delivery does not allow, and you did not \
             accept that beforehand."
        }
        RESTARTED => "FlintTrade stopped while it was running. It was not started again.",
        _ => "It could not be started.",
    }
}

impl Schedules {
    pub fn new(
        kept: Arc<Kept>,
        engine: Arc<Engine>,
        runs: StrategyRuns,
        market: Arc<dyn Market>,
    ) -> Self {
        let presses = engine.with_state(|state| state.kill.switch.activation_sequence());
        Self {
            kept,
            engine,
            runs,
            market,
            now: Mutex::new(Now {
                presses,
                ..Now::default()
            }),
        }
    }

    fn held(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes what ended, then does what is due. Waits for orders on their
    /// way.
    pub fn step(&self, at: IstDateTime, runtime: &tokio::runtime::Handle) {
        let mut now = self.held();
        self.settle(&mut now, at);
        let is_on = self
            .engine
            .with_state(|state| state.kill.switch.is_active());
        let Ok((schedules, killed_on)) = self
            .kept
            .read(|state| (state.schedules.clone(), state.killed_on))
        else {
            return;
        };
        for schedule in schedules {
            let day = Day {
                trades: self.market.trading_day(&schedule.spec.exchange, at.date()),
                killed: is_on || killed_on == Some(at.date()),
                ended_itself: self.runs.ended_itself(&schedule.spec, at.date()),
            };
            match schedule.next_step(at, &day) {
                Some(Step::Start) => self.start(&mut now, &schedule, at, runtime),
                Some(Step::Stop) => self.stop(&mut now, &schedule, at),
                Some(Step::Skip(reason)) => {
                    let waited = now.waits.remove(&schedule.id);
                    let waited = waited.filter(|_| reason == Why::Missed);
                    let code = waited.as_deref().unwrap_or(reason.code());
                    self.not_started(&schedule, at, code, None);
                }
                None => {
                    now.waits.remove(&schedule.id);
                }
            }
        }
    }

    /// Notes the kill switch, and which of the strategies ended.
    fn settle(&self, now: &mut Now, at: IstDateTime) {
        let presses = self
            .engine
            .with_state(|state| state.kill.switch.activation_sequence());
        let pressed = presses > now.presses;
        let noted = self
            .kept
            .read(|state| !pressed || state.killed_on == Some(at.date()));
        if noted == Ok(false) {
            let _ = self.kept.change(|state| state.killed_on = Some(at.date()));
        }
        now.presses = presses;

        let Ok(schedules) = self.kept.read(|state| state.schedules.clone()) else {
            return;
        };
        for schedule in schedules {
            if schedule.last.as_ref().is_none_or(|last| last.over) {
                continue;
            }
            let (code, words) = match now.runs.get(&schedule.id) {
                None => (RESTARTED, Some(why(RESTARTED).to_owned())),
                Some(run) => match self.runs.ended(*run) {
                    None => continue,
                    Some(Ended::ByUser) => (USER, None),
                    Some(Ended::Itself(reason)) if reason == "kill_switch" => {
                        (ENDED, Some("The kill switch was pressed.".to_owned()))
                    }
                    Some(Ended::Itself(reason)) => (ENDED, Some(reason)),
                },
            };
            let title = format!("{} ended early", self.name(&schedule.spec));
            let over = self.kept.change(|state| {
                finish(state, schedule.id, Some(code));
                if let Some(words) = words {
                    let words = format!("{words} What it held stays in your Practice account.");
                    state.tell(at, About::Schedule, true, (title, words));
                }
            });
            if over.is_ok() {
                now.runs.remove(&schedule.id);
            }
        }
    }

    fn name(&self, spec: &Spec) -> String {
        named(self.runs.name_of(spec.strategy).as_deref(), spec)
    }

    fn start(
        &self,
        now: &mut Now,
        schedule: &Schedule,
        at: IstDateTime,
        runtime: &tokio::runtime::Handle,
    ) {
        let before = schedule.last.clone();
        let written = self.kept.change(|state| {
            if let Some(kept) = find(state, schedule.id) {
                kept.last = Some(Last::started(at));
            }
        });
        // One that can't be written down could be made twice.
        if written.is_err() {
            return;
        }
        match self.runs.start_for(&schedule.spec, runtime) {
            Ok(run) => {
                now.waits.remove(&schedule.id);
                now.runs.insert(schedule.id, run);
                let title = format!("{} started", self.name(&schedule.spec));
                let words = format!(
                    "On your Practice account, by its schedule. It stops at {}.",
                    en_in::time_hm(schedule.spec.stop)
                );
                let _ = self.kept.change(|state| {
                    state.tell(at, About::Schedule, false, (title, words));
                });
            }
            Err(NotStarted { code, .. }) if code == NO_PRICES => {
                now.waits.insert(schedule.id, code);
                let _ = self.kept.change(|state| {
                    if let Some(kept) = find(state, schedule.id) {
                        kept.last = before;
                    }
                });
            }
            Err(refused) => {
                now.waits.remove(&schedule.id);
                let code = match refused.warnings.first() {
                    Some(warning) if refused.code == WARNED => warning,
                    _ => &refused.code,
                };
                self.not_started(schedule, at, code, refused.message.as_deref());
            }
        }
    }

    fn not_started(&self, schedule: &Schedule, at: IstDateTime, code: &str, more: Option<&str>) {
        let title = format!("{} was not started", self.name(&schedule.spec));
        let words = more.map_or_else(
            || why(code).to_owned(),
            |more| format!("{} {more}", why(code)),
        );
        let _ = self.kept.change(|state| {
            if let Some(kept) = find(state, schedule.id) {
                kept.last = Some(Last::skipped(at, code));
            }
            state.tell(at, About::Schedule, true, (title, words));
        });
    }

    fn stop(&self, now: &mut Now, schedule: &Schedule, at: IstDateTime) {
        let close = schedule.spec.close;
        let run = now.runs.get(&schedule.id).copied();
        let Some(shown) = run.and_then(|run| self.runs.stop_for(run, close)) else {
            return;
        };
        let holds = !shown["position"].is_null();
        let words = match (holds, close) {
            (false, _) => "It holds nothing.",
            (true, false) => "What it holds stays in your Practice account.",
            (true, true) => {
                "Its position could not be closed in full. Look at your Practice account."
            }
        };
        let title = format!("{} stopped", self.name(&schedule.spec));
        let over = self.kept.change(|state| {
            finish(state, schedule.id, None);
            state.tell(
                at,
                About::Schedule,
                holds && close,
                (title, words.to_owned()),
            );
        });
        if over.is_ok() {
            now.runs.remove(&schedule.id);
        }
    }

    // ---- Routes ----

    /// Answers `method` on the schedules, or on the one at `rest`.
    pub fn answer(&self, method: &Method, rest: &str, body: &Value, at: IstDateTime) -> Answer {
        let mut now = self.held();
        self.settle(&mut now, at);
        let answered = match (method, rest.split_once('/')) {
            (&Method::GET, None) if rest.is_empty() => self.list(&now),
            (&Method::POST, None) if rest.is_empty() => self.add(&now, body, at),
            (_, parts) => {
                let (id, act) = parts.unwrap_or((rest, ""));
                let Ok(id) = id.parse::<u64>() else {
                    return refuse(StatusCode::NOT_FOUND, "Not found");
                };
                match (method, act) {
                    (&Method::PUT, "") => self.change(&now, id, body, at),
                    (&Method::DELETE, "") => self.delete(&mut now, id),
                    (&Method::POST, "enable") => self.switch(&mut now, id, Some(at)),
                    (&Method::POST, "disable") => self.switch(&mut now, id, None),
                    _ => return refuse(StatusCode::NOT_FOUND, "Not found"),
                }
            }
        };
        answered.unwrap_or_else(|Unkept| unkept())
    }

    fn list(&self, now: &Now) -> Result<Answer, Unkept> {
        let rows = self.kept.read(|state| state.schedules.clone())?;
        let rows: Vec<Value> = rows.iter().map(|one| self.shown(now, one)).collect();
        Ok(success(&json!({"schedules": rows})))
    }

    fn shown(&self, now: &Now, schedule: &Schedule) -> Value {
        let mut shown = json!(schedule);
        shown["name"] = json!(self.runs.name_of(schedule.spec.strategy));
        shown["run"] = json!(now.runs.get(&schedule.id));
        shown["waits_for"] = json!(now.waits.get(&schedule.id));
        shown
    }

    fn one(&self, now: &Now, id: u64, status: StatusCode) -> Result<Answer, Unkept> {
        let found = self
            .kept
            .read(|state| state.schedules.iter().find(|one| one.id == id).cloned())?;
        Ok(found.map_or_else(not_found, |schedule| Answer {
            status,
            ..success(&json!({"schedule": self.shown(now, &schedule)}))
        }))
    }

    /// The schedule in `body`, if it can be kept beside the others; `id` is
    /// the one it replaces.
    fn read(&self, body: &Value, id: Option<u64>) -> Result<Result<Spec, Answer>, Unkept> {
        let wrong = |message: &str| Ok(Err(refuse(StatusCode::BAD_REQUEST, message)));
        let spec = match strategy_schedule::read(body) {
            Ok(spec) => spec,
            Err(message) => return wrong(&message),
        };
        let unknown = |code: &String| !WARNINGS.contains(&code.as_str());
        if spec.understood.iter().any(unknown) {
            return wrong("It accepts a warning that is not known.");
        }
        if self.runs.name_of(spec.strategy).is_none() {
            return wrong("The strategy is not saved here.");
        }
        if let Ok(None) = self.engine.watch_contract(&spec.exchange, &spec.symbol) {
            return wrong("The contract is not listed on this exchange.");
        }
        let (is_twin, count) = self.kept.read(|state| {
            let others = || state.schedules.iter().filter(|one| Some(one.id) != id);
            let twin = others().any(|one| {
                let other = &one.spec;
                (other.strategy, &other.exchange, &other.symbol)
                    == (spec.strategy, &spec.exchange, &spec.symbol)
            });
            (twin, others().count())
        })?;
        let conflict = |message: &str| Ok(Err(refuse(StatusCode::CONFLICT, message)));
        if is_twin {
            return conflict("This strategy has a schedule on this contract already.");
        }
        if count >= MOST {
            return conflict("There are 50 schedules, the most there can be. Delete one first.");
        }
        Ok(Ok(spec))
    }

    fn add(&self, now: &Now, body: &Value, at: IstDateTime) -> Result<Answer, Unkept> {
        let spec = match self.read(body, None)? {
            Ok(spec) => spec,
            Err(refused) => return Ok(refused),
        };
        let id = self.kept.change(|state| {
            state.last_schedule += 1;
            let id = state.last_schedule;
            state.schedules.push(Schedule {
                id,
                spec,
                enabled: true,
                since: at,
                last: None,
            });
            id
        })?;
        self.one(now, id, StatusCode::CREATED)
    }

    fn change(&self, now: &Now, id: u64, body: &Value, at: IstDateTime) -> Result<Answer, Unkept> {
        if let Some(refused) = self.at_work(id)? {
            return Ok(refused);
        }
        let spec = match self.read(body, Some(id))? {
            Ok(spec) => spec,
            Err(refused) => return Ok(refused),
        };
        let waits = now.waits.contains_key(&id);
        self.kept.change(|state| {
            if let Some(schedule) = find(state, id) {
                // A start that waits for prices waits on, at its time or later.
                if !(waits && spec.start >= schedule.spec.start) {
                    schedule.since = at;
                }
                schedule.spec = spec;
            }
        })?;
        self.one(now, id, StatusCode::OK)
    }

    fn delete(&self, now: &mut Now, id: u64) -> Result<Answer, Unkept> {
        if let Some(refused) = self.at_work(id)? {
            return Ok(refused);
        }
        self.kept
            .change(|state| state.schedules.retain(|schedule| schedule.id != id))?;
        now.waits.remove(&id);
        self.list(now)
    }

    /// Why the schedule can't be changed now, if it can't.
    fn at_work(&self, id: u64) -> Result<Option<Answer>, Unkept> {
        let found = self.kept.read(|state| {
            let schedule = state.schedules.iter().find(|one| one.id == id)?;
            Some(schedule.last.as_ref().is_some_and(|last| !last.over))
        })?;
        Ok(match found {
            None => Some(not_found()),
            Some(true) => Some(refuse(
                StatusCode::CONFLICT,
                "Its strategy is running. Stop it first.",
            )),
            Some(false) => None,
        })
    }

    /// Switches it on since `on`, or off.
    fn switch(&self, now: &mut Now, id: u64, on: Option<IstDateTime>) -> Result<Answer, Unkept> {
        self.kept.change(|state| {
            if let Some(schedule) = find(state, id)
                && schedule.enabled != on.is_some()
            {
                schedule.enabled = on.is_some();
                schedule.since = on.unwrap_or(schedule.since);
            }
        })?;
        if on.is_none() {
            now.waits.remove(&id);
        }
        self.one(now, id, StatusCode::OK)
    }
}

fn not_found() -> Answer {
    refuse(StatusCode::NOT_FOUND, "There is no such schedule.")
}

fn find(state: &mut State, id: u64) -> Option<&mut Schedule> {
    state.schedules.iter_mut().find(|one| one.id == id)
}

/// Nothing of its last start is left to stop.
fn finish(state: &mut State, id: u64, reason: Option<&str>) {
    if let Some(last) = find(state, id).and_then(|one| one.last.as_mut()) {
        last.over = true;
        last.reason = reason.map(str::to_owned);
    }
}
