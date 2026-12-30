//! Row 74: the kill switch, one for Practice and Live, with two buttons.
//!
//! `POST /api/v1/safety/kill-switch` turns it on. Its `action` is `stop` (no
//! new order goes in; what is open or resting stays) or `close` (that, and
//! every resting order is cancelled and every position closed); with no
//! `action` it closes. Any signed-in session may press it in either mode and
//! no PIN is asked: it only ever reduces exposure. It latches the switch
//! first. A `close` empties the Practice account at live prices, again on
//! each check until nothing is left ([`State::watch_kill_switch`]); from a
//! Live session it then asks the emergency runner to do the same on every
//! Live account. A `stop` pressed while it is closing does not call that off.
//! The switch stays latched whatever closes; what did not is HTTP 207.
//! Narrowing it to one broker or account is refused: L5 is global.
//!
//! `GET` says whether it is on, what it still has to close and what turning
//! it off needs.
//!
//! `DELETE` turns it off. When Live accounts were to be closed, or that is
//! not known, it needs a Live session unlocked with the PIN: it is refused
//! with HTTP 409 while the last emergency writes are incomplete, unless the
//! body confirms `RESET WITH OPEN EXPOSURE`, and then runs the kill switch's
//! own reset checks (running work, incomplete writes, the journal, the
//! operator's authority over every affected account) before unlatching.
//! Otherwise the PIN in the body is enough, from the screen the user signed
//! in on.
//!
//! The latch outlives a restart: with an emergency journal bound
//! ([`EmergencyJournal`], the file the Python engine keeps too), an
//! activation also makes a durable Layer 5 episode there, every ordinary
//! Live write and every Practice entry asks the journal first
//! ([`KillState::admit`]), and a reset ends the episode before it unlatches.
//! The journal says whether the switch is on, so one turned off in the
//! Python engine goes off here too. A journal that cannot be read refuses
//! the write and the reset; one that cannot be written never holds back an
//! activation, and the answer says so (`journal_recorded`). The press itself
//! is kept beside the order limits ([`KillPress`]): what it closes, and a
//! latch the journal could not keep, which is written there once it can be.
//!
//! Both are written to a durable audit ([`KillAudit`]): who, when, why, and
//! how the emergency writes ended. An activation is never held back by its
//! audit (the switch latches whatever the record does, and the answer says
//! whether it was written); a reset is refused, and the switch stays
//! latched, unless its record is written first.

use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::{IntradaySquareOff, PracticeStatus};
use flinttrade_core::safety::KillReason;
use flinttrade_core::safety::kill::{
    Authorisation, JournalAnswer, KillSwitch, ResetInputs, ResetJournal, ResetRefusal,
    WriteRefusal, activation_failure,
};
use flinttrade_store::emergency_journal::{
    EVERY_ACCOUNT, EmergencyJournal, EmergencySource, Episode, MANUAL_SESSION,
};
use flinttrade_store::order_limits::{AiEnd, AiEnding, KillPress};
use http::StatusCode;
use serde_json::{Map, Value, json};

use crate::http::{Request, Response};
use crate::mode_switch::automation_caller;
use crate::pin::PinAnswer;
use crate::session::{
    Mode, ModeClaim, Session, header_mismatch, live_session, mode_claim, session,
};
use crate::{Held, Market, Services, State};

/// The route's path.
pub const KILL_SWITCH_PATH: &str = "/api/v1/safety/kill-switch";

/// How long a press that closes Live accounts waits for the writes already on
/// their way to a broker: longer than a broker call may take.
const WRITES_FINISH: Duration = Duration::from_secs(25);

/// The reason recorded when none is given.
pub const DEFAULT_REASON: &str = "Manual kill switch via API";

/// The words a reset with open exposure must carry.
pub const RESET_CONFIRMATION: &str = "RESET WITH OPEN EXPOSURE";

/// What one activation's emergency writes came to.
#[derive(Debug, Clone, PartialEq)]
pub struct EmergencyReport {
    /// Every write completed and every account reads flat.
    pub complete: bool,
    /// Per-verb outcomes, bounded codes only.
    pub actions: Value,
    /// The writes have an owner of their own, and it wrote this activation
    /// to the audit already.
    pub recorded_by_owner: bool,
}

impl EmergencyReport {
    /// A report for an activation whose writes could not run at all.
    #[must_use]
    pub fn not_run(code: &str) -> Self {
        Self {
            complete: false,
            actions: json!({"complete": false, "failure": code}),
            recorded_by_owner: false,
        }
    }
}

/// What the emergency path answers a reset with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetAnswer {
    /// Whether the principal may reset every affected account.
    pub authorisation: Authorisation,
    /// The writes have an owner of their own, and it wrote this reset to
    /// the audit already.
    pub recorded_by_owner: bool,
}

impl From<Authorisation> for ResetAnswer {
    fn from(authorisation: Authorisation) -> Self {
        Self {
            authorisation,
            recorded_by_owner: false,
        }
    }
}

/// Who signed the activation or reset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    /// The signed-in subject.
    pub actor_id: String,
    /// The token's id.
    pub token_id: String,
}

/// The emergency path: the gated reducing writes on every account. It never
/// releases this route's latch.
///
/// Each call gets the request it serves, so a runner that hands the writes
/// to their owner can send the same signed session with them.
pub trait EmergencyRunner: Send + Sync {
    /// Whether a dispatcher is bound at all.
    fn bound(&self) -> bool;
    /// Cancel every resting order and close every position, as `principal`.
    fn run(&self, principal: &Principal, request: &Request) -> EmergencyReport;
    /// Whether `principal` may reset every account the last activation
    /// touched. A runner whose writes have an owner of their own resets it
    /// there first and answers [`Authorisation::Granted`] only once that
    /// reset held.
    fn authorise_reset(&self, principal: &Principal, request: &Request) -> ResetAnswer;
}

/// No dispatcher bound: an activation latches and sends nothing, and a
/// reset cannot be authorised.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoEmergency;

impl EmergencyRunner for NoEmergency {
    fn bound(&self) -> bool {
        false
    }

    fn run(&self, _principal: &Principal, _request: &Request) -> EmergencyReport {
        EmergencyReport::not_run("dispatcher_unavailable")
    }

    fn authorise_reset(&self, _principal: &Principal, _request: &Request) -> ResetAnswer {
        Authorisation::Unverifiable.into()
    }
}

/// What a kill-switch change was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    /// `POST`: latched.
    Activated,
    /// `DELETE`: unlatched.
    Reset,
}

impl AuditAction {
    /// The record's word for it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Activated => "kill_switch_activated",
            Self::Reset => "kill_switch_reset",
        }
    }
}

/// One kill-switch change, as the audit keeps it. It names the signed-in
/// subject, never the token or its id.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditEntry {
    /// Latched or unlatched.
    pub action: AuditAction,
    /// When, in IST.
    pub at: IstDateTime,
    /// The signed-in subject.
    pub actor_id: String,
    /// The reason given (activation) or empty.
    pub reason: String,
    /// An activation that closes everything, rather than only stopping new
    /// orders.
    pub closing: bool,
    /// Whether the emergency writes completed (activation), or whether the
    /// last ones had (reset); `None` when none ran.
    pub emergency_complete: Option<bool>,
    /// A reset confirmed with open exposure.
    pub override_incomplete: bool,
    /// The emergency writes' owner wrote the same change to the audit.
    pub recorded_by_owner: bool,
}

/// The durable audit of kill-switch changes.
pub trait KillAudit: Send + Sync {
    /// Writes `entry` durably; `false` when it could not be.
    fn record(&self, entry: &AuditEntry) -> bool;
}

/// No audit bound: nothing can be recorded, so a reset is refused.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoAudit;

impl KillAudit for NoAudit {
    fn record(&self, _entry: &AuditEntry) -> bool {
        false
    }
}

/// The switch and the last activation's report.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KillState {
    /// Layer 5.
    pub switch: KillSwitch,
    /// The last activation's emergency report.
    pub last: Option<EmergencyReport>,
    /// The last press, while the switch is on.
    pub press: Option<KillPress>,
    /// Presses and resets that are waiting on something outside the engine.
    working: usize,
}

impl KillState {
    /// Takes over a press kept from before a restart. Whether it still holds
    /// is [`Self::follow`]'s to say.
    pub fn remember(&mut self, press: KillPress) {
        self.press = Some(press);
    }

    /// The journal has no latch. One that was there has been ended by the
    /// Python engine; one that never was still holds.
    fn ended_elsewhere(&mut self) {
        if self.working > 0 {
            return;
        }
        let was_there = match &self.press {
            Some(press) => press.journalled,
            None => *self.switch.reason() == KillReason::RestoredEpisode,
        };
        if was_there {
            self.switch.clear();
            self.press = None;
            self.last = None;
        }
    }

    /// Brings the switch in step with the journal, both ways, and writes a
    /// press there that it could not keep before. A journal that can't be
    /// read changes nothing, except that a press kept from before a restart
    /// holds.
    pub fn follow(&mut self, journal: Option<&EmergencyJournal>) {
        let episode = journal.map(|journal| journal.active(EmergencySource::L5, EVERY_ACCOUNT));
        match (episode, journal) {
            (Some(Ok(Some(_))), _) => {
                if let Some(press) = &mut self.press {
                    press.journalled = true;
                }
                self.switch.restore_episode();
            }
            (Some(Ok(None)), Some(journal)) => {
                if let Some(press) = self.press.as_mut().filter(|press| !press.journalled) {
                    press.journalled = latch_durably(journal, &press.reason);
                } else {
                    self.ended_elsewhere();
                }
            }
            _ => {}
        }
        if self.press.is_some() && !self.switch.is_active() {
            self.switch.restore_episode();
        }
    }

    /// Whether the Live accounts are being closed now. An order of anyone's
    /// own could then close a position twice.
    #[must_use]
    pub const fn closing_live(&self) -> bool {
        self.working > 0
    }

    /// The switch as a Live write about to leave meets it, the journal asked
    /// first ([`Self::admit`]). It is on while the journal can't be read. A
    /// person's cancel or proven exit (`reduces`) meets it off, unless the
    /// accounts are being closed.
    pub(crate) fn for_a_write(
        &mut self,
        journal: Option<&EmergencyJournal>,
        selector: &str,
        reduces: bool,
    ) -> KillSwitch {
        let admitted = self.admit(journal, selector);
        if reduces
            && !self.closing_live()
            && !matches!(admitted, Err(WriteRefusal::JournalUnavailable))
        {
            return KillSwitch::new();
        }
        let mut switch = self.switch.clone();
        if admitted.is_err() && !switch.is_active() {
            switch.restore_episode();
        }
        switch
    }

    /// Whether an ordinary Live write or a Practice entry may start: not
    /// while the switch is latched, and the journal is asked first, so a
    /// latch from before a restart or one the Python engine made holds here
    /// too, and one it ended does not.
    ///
    /// # Errors
    ///
    /// [`WriteRefusal`] when it may not.
    pub fn admit(
        &mut self,
        journal: Option<&EmergencyJournal>,
        selector: &str,
    ) -> Result<(), WriteRefusal> {
        let answer = match journal.map(|journal| journal.blocks(EmergencySource::L5, selector)) {
            None => JournalAnswer::NotBound,
            Some(Ok(l5)) => {
                if !l5 {
                    self.ended_elsewhere();
                }
                JournalAnswer::Blocking { l5 }
            }
            Some(Err(_)) => JournalAnswer::Unavailable,
        };
        self.switch.admit_write(false, answer)
    }
}

impl State {
    /// Brings the kill switch in step with the journal and saves its press.
    pub fn follow_kill_switch(&mut self, journal: Option<&EmergencyJournal>) {
        self.kill.follow(journal);
        // Not saved now, it is tried again on the next check.
        let _ = self.remembered.keep_press(self.kill.press.as_ref());
        if self.kill.switch.is_active() || self.pressed_since_given(journal) == Some(true) {
            let _ = self.end_ai_as_pressed();
        } else {
            let _ = self.remembered.end_ai_again();
        }
    }

    /// Whether the kill switch was pressed after the AI permission was given,
    /// here or by the Python engine, even if it is off again. `None` when the
    /// journal can't be read.
    pub(crate) fn pressed_since_given(&self, journal: Option<&EmergencyJournal>) -> Option<bool> {
        let Some(given) = self.remembered.ai_permission() else {
            return Some(false);
        };
        Some(newest_press(journal)? != given.presses)
    }

    /// The Practice account's open positions and resting orders.
    fn practice_standing(&self) -> (usize, usize) {
        let book = &self.practice.book;
        let open = book.positions.iter().filter(|held| held.net_qty != 0);
        let resting = book
            .orders
            .iter()
            .filter(|order| order.status == PracticeStatus::Pending);
        (open.count(), resting.count())
    }

    /// While the kill switch closes everything, closes what the Practice
    /// account still holds. Answers what was closed, or `None` when nothing
    /// was to be.
    pub fn watch_kill_switch(
        &mut self,
        market: &dyn Market,
        now: IstDateTime,
    ) -> Option<IntradaySquareOff> {
        let closing = self.kill.switch.is_active()
            && self.kill.press.as_ref().is_some_and(|press| press.closing);
        (closing && self.practice_standing() != (0, 0))
            .then(|| self.practice.close_all(market, now))
    }
}

fn principal(session: &crate::session::Session) -> Result<Principal, Response> {
    let actor_id = session.subject();
    let token_id = session.token_id();
    if actor_id.is_empty() || token_id.is_empty() {
        return Err(Response::error(
            StatusCode::UNAUTHORIZED,
            "Authenticated emergency principal is missing identity claims",
        ));
    }
    Ok(Principal { actor_id, token_id })
}

fn text(body: &Map<String, Value>, key: &str) -> String {
    match body.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(other) => other.to_string(),
    }
}

/// The newest press the journal holds, ended or not; `None` when it can't be
/// read.
pub(crate) fn newest_press(journal: Option<&EmergencyJournal>) -> Option<i64> {
    journal.map_or(Some(0), |journal| journal.newest(EmergencySource::L5).ok())
}

fn latch_durably(journal: &EmergencyJournal, reason: &str) -> bool {
    journal
        .activate(EmergencySource::L5, EVERY_ACCOUNT, MANUAL_SESSION, reason)
        .is_ok()
}

/// A press made while the switch was being turned off. Whoever was asked may
/// have ended the latch it was written to, so it is written again.
fn keep_on(state: &mut State, journal: Option<&EmergencyJournal>) -> Response {
    if let (Some(press), Some(journal)) = (&mut state.kill.press, journal) {
        press.journalled = latch_durably(journal, &press.reason);
    }
    let _ = state.remembered.keep_press(state.kill.press.as_ref());
    pressed_again()
}

/// Ends the durable episode that was `read` before the emergency writes'
/// owner was asked. The owner shares the journal and may have ended it
/// already. `false` when it could not be ended or another activation has
/// made a new one since.
fn end_episode(journal: &EmergencyJournal, read: &Episode) -> bool {
    match journal.active(EmergencySource::L5, EVERY_ACCOUNT) {
        Ok(None) => true,
        Ok(Some(now)) => now.id == read.id && journal.deactivate(&now).is_ok(),
        Err(_) => false,
    }
}

/// Any signed-in session, with whether it is a Live one.
fn signed_in(services: &Services, request: &Request) -> Result<(Session, bool), Response> {
    let Some(session) = session(services.verifier.as_ref(), request) else {
        return Err(Response::error(
            StatusCode::UNAUTHORIZED,
            "Authentication required. Provide a valid JWT",
        ));
    };
    if let Some(refused) = header_mismatch(request, &session.mode_text()) {
        return Err(refused);
    }
    let live = mode_claim(&session) == ModeClaim::Mode(Mode::Live);
    if !live && !session.is_full_session() {
        return Err(Response::error(StatusCode::UNAUTHORIZED, "Unauthorized"));
    }
    Ok((session, live))
}

/// The Practice account's part in an answer.
fn practice_left(state: &State) -> Value {
    let (positions, orders) = state.practice_standing();
    json!({"positions": positions, "orders": orders})
}

/// Whether turning the switch off takes the Live way: Live accounts were to
/// be closed, or nothing here says they were not.
fn live_part(kill: &KillState, episode: Option<&Episode>) -> bool {
    kill.press.as_ref().is_none_or(|press| press.live)
        || episode.is_some_and(|episode| !episode.affected.is_empty())
}

/// `GET /api/v1/safety/kill-switch`.
pub fn read(state: &mut State, services: &Services, request: &Request) -> Response {
    if let Err(refused) = signed_in(services, request) {
        return refused;
    }
    let _ = state.open_limits();
    let journal = services.journal.as_ref();
    state.follow_kill_switch(journal);
    let synced = state.practice.sync(services.clock.now()).is_ok();
    let episode = journal.map(|journal| journal.active(EmergencySource::L5, EVERY_ACCOUNT));
    let readable = !matches!(episode, Some(Err(_)));
    let episode = episode.and_then(Result::ok).flatten();
    let kill = &state.kill;
    let active = kill.switch.is_active();
    let press = kill.press.as_ref().filter(|_| active);
    let closing = press.is_some_and(|press| press.closing)
        && (kill.working > 0 || !synced || state.practice_standing() != (0, 0));
    let live = active && live_part(kill, episode.as_ref());
    let live_closed = live.then(|| kill.last.as_ref().is_some_and(|report| report.complete));
    Response::new(
        StatusCode::OK,
        json!({
            "status": "success",
            "data": {
                "is_active": active,
                "readable": readable,
                "closing": closing,
                "reason": press.map(|press| press.reason.clone()),
                "pressed_ms": press.map(|press| press.pressed_ms),
                "practice": synced.then(|| practice_left(state)),
                "emergency_actions": kill.last.as_ref().map(|report| report.actions.clone()),
                "live_closed": live_closed,
                "reset_needs": active.then_some(if live { "live" } else { "pin" }),
            },
        }),
    )
}

/// What a press asks for: whether it closes everything, and why.
fn asked(body: &Map<String, Value>) -> Result<(bool, String), Response> {
    let closing = match body.get("action") {
        None => true,
        Some(Value::String(action)) if action == "close" => true,
        Some(Value::String(action)) if action == "stop" => false,
        Some(_) => {
            return Err(Response::error(
                StatusCode::BAD_REQUEST,
                "The kill switch's action must be stop or close",
            ));
        }
    };
    let mut reason: String = text(body, "reason").chars().take(500).collect();
    reason = reason.trim().to_owned();
    if reason.is_empty() {
        DEFAULT_REASON.clone_into(&mut reason);
    }
    let adapter = text(body, "broker");
    let account = text(body, "account_id");
    if adapter.is_empty() != account.is_empty() {
        return Err(Response::error(
            StatusCode::BAD_REQUEST,
            "Emergency target requires both broker and account_id, or neither",
        ));
    }
    if !adapter.is_empty() {
        return Err(Response::error(
            StatusCode::BAD_REQUEST,
            "The L5 kill switch is global and cannot be narrowed to one account",
        ));
    }
    Ok((closing, reason))
}

/// `POST /api/v1/safety/kill-switch`.
pub fn activate(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
    let signed = signed_in(services, request)
        .and_then(|(session, live)| principal(&session).map(|principal| (principal, live)));
    let (principal, live) = match signed {
        Ok(signed) => signed,
        Err(refused) => return refused,
    };
    let (closing, reason) = match asked(&request.json_object()) {
        Ok(asked) => asked,
        Err(refused) => return refused,
    };
    let now = services.clock.now();

    // No order passes while the state is held, so what was kept or pressed
    // before is read first and this press adds to it.
    let _ = state.open_limits();
    state.kill.follow(services.journal.as_ref());
    let before = state.kill.press.take();
    // On, with nothing here to say what it closed: Live may have been part.
    let unknown = before.is_none() && state.kill.switch.is_active();
    state.kill.switch.activate(reason.clone());
    let earlier = |part: fn(&KillPress) -> bool| before.as_ref().is_some_and(part);
    let mut press = KillPress {
        reason: reason.clone(),
        pressed_ms: now.unix_millis(),
        closing: closing || earlier(|press| press.closing),
        live: (closing && live) || unknown || earlier(|press| press.live),
        journalled: false,
    };
    let _ = state.remembered.end_ai(AiEnding {
        end: AiEnd::KillSwitch,
        at_ms: Some(press.pressed_ms),
        by: principal.actor_id.clone(),
    });
    // Kept before the journal is asked, so neither failing alone loses it.
    let _ = state.remembered.keep_press(Some(&press));
    press.journalled = services
        .journal
        .as_ref()
        .is_some_and(|journal| latch_durably(journal, &reason));
    let journalled = press.journalled;
    let kept = state.remembered.keep_press(Some(&press)) || journalled;
    state.kill.press = Some(press);

    let mut practice_done = true;
    if closing {
        practice_done = state.practice.sync(now).is_ok();
        let _ = state.watch_kill_switch(services.market.as_ref(), now);
        practice_done &= state.practice_standing() == (0, 0);
    }
    // The Live accounts take a while, so the state is let go meanwhile.
    let report = (closing && live).then(|| {
        state.kill.last = None;
        state.kill.working += 1;
        let runner = services.emergency.as_ref();
        // What is already on its way to a broker is let in first, so that it
        // is closed too.
        let sent = state.unlocked(|| services.turns.finished(WRITES_FINISH));
        let report = match activation_failure(true, sent, runner.bound()) {
            Some(failure) => EmergencyReport::not_run(failure.code()),
            None => state.unlocked(|| runner.run(&principal, request)),
        };
        state.kill.working -= 1;
        state.kill.last = Some(report.clone());
        report
    });
    let complete = kept && practice_done && report.as_ref().is_none_or(|report| report.complete);
    let ran = report
        .as_ref()
        .filter(|report| report.actions.get("failure").is_none());
    let recorded = services.audit.record(&AuditEntry {
        action: AuditAction::Activated,
        at: now,
        actor_id: principal.actor_id,
        reason: reason.clone(),
        closing,
        emergency_complete: ran.map(|report| report.complete),
        override_incomplete: false,
        recorded_by_owner: report.as_ref().is_some_and(|r| r.recorded_by_owner),
    });
    let message = pressed_words(state, closing, kept, practice_done, report.as_ref());
    Response::new(
        if complete {
            StatusCode::OK
        } else {
            StatusCode::MULTI_STATUS
        },
        json!({
            "status": if complete { "success" } else { "partial" },
            "message": message,
            "data": {
                "message": message,
                "action": if closing { "close" } else { "stop" },
                "reason": reason,
                "is_active": state.kill.switch.is_active(),
                "practice": practice_left(state),
                "emergency_actions": report.map(|report| report.actions),
                "audit_recorded": recorded,
                "journal_recorded": journalled,
            },
        }),
    )
}

/// What a press came to, in words.
fn pressed_words(
    state: &State,
    closing: bool,
    kept: bool,
    practice_done: bool,
    live: Option<&EmergencyReport>,
) -> String {
    let mut words = String::from("The kill switch is on. No new order goes in.");
    if closing {
        words.push(' ');
        words.push_str(if practice_done {
            "Your Practice account is closed."
        } else if state.practice_standing().0 > 0 {
            "Some Practice positions can't be closed yet. Each is closed as soon as it has a live price and its market is open."
        } else {
            "Your Practice account could not be closed yet. FlintTrade keeps trying."
        });
        words.push_str(match live {
            None => {
                " Live accounts were not closed. To close them, switch to Live and press it again."
            }
            Some(report) if report.complete => " Your Live accounts are closed.",
            Some(_) => {
                " Some Live orders or positions may still be open. Check them at your broker."
            }
        });
    } else {
        words.push_str(" Open positions and resting orders stay as they are.");
    }
    if !kept {
        words.push_str(" It could not be saved, so press it again after a restart.");
    }
    words
}

fn incomplete(kill: &KillState) -> Response {
    Response::new(
        StatusCode::CONFLICT,
        json!({
            "status": "error",
            "message": "Emergency broker actions are incomplete; retry flattening before reset",
            "data": {
                "is_active": kill.switch.is_active(),
                "emergency_actions": kill.last.as_ref().map(|report| report.actions.clone()),
            },
        }),
    )
}

fn journal_unusable() -> Response {
    Response::error(
        StatusCode::SERVICE_UNAVAILABLE,
        "The emergency journal could not be read or changed; kill switch remains active",
    )
}

fn pressed_again() -> Response {
    Response::error(
        StatusCode::CONFLICT,
        "The kill switch was pressed again; it remains active",
    )
}

fn reset_refused(kill: &KillState, refusal: ResetRefusal) -> Response {
    match refusal {
        ResetRefusal::EmergencyIncomplete => incomplete(kill),
        ResetRefusal::NotAuthorised | ResetRefusal::AuthorisationUnverifiable => Response::error(
            StatusCode::FORBIDDEN,
            "Kill-switch reset is not authorised for every affected account",
        ),
        ResetRefusal::WorkInProgress => Response::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Emergency work is still running; kill switch remains active",
        ),
        ResetRefusal::JournalUnavailable => journal_unusable(),
        ResetRefusal::EpisodeMissing => Response::error(
            StatusCode::CONFLICT,
            "The emergency journal holds no record of this kill switch; press it again before resetting it",
        ),
    }
}

/// The PIN, asked for where no Live account is part of the reset. The check
/// takes a moment on purpose, so the state is not held for it. An account
/// with no PIN has nothing to ask for.
fn pin_refusal(state: &mut Held<'_>, services: &Services, request: &Request) -> Option<Response> {
    let body = request.json_object();
    let pin = body.get("pin").and_then(Value::as_str).unwrap_or_default();
    match state.unlocked(|| services.pin.check(pin, &request.peer)) {
        PinAnswer::NotSet => None,
        answer => answer.refusal(),
    }
}

/// `DELETE /api/v1/safety/kill-switch`.
pub fn reset(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
    let journal = services.journal.as_ref();
    let (session, live_mode) = match signed_in(services, request) {
        Ok(signed) => signed,
        Err(refused) => return refused,
    };
    let principal = match principal(&session) {
        Ok(principal) => principal,
        Err(refused) => return refused,
    };
    let _ = state.open_limits();
    state.follow_kill_switch(journal);
    let read = || journal.map(|journal| journal.active(EmergencySource::L5, EVERY_ACCOUNT));
    let mut episode = read();
    let live = live_part(
        &state.kill,
        episode
            .as_ref()
            .and_then(|read| read.as_ref().ok()?.as_ref()),
    );
    let sequence = state.kill.switch.activation_sequence();
    if live {
        if !live_mode && !state.kill.switch.is_active() && !matches!(episode, Some(Err(_))) {
            return turned_off();
        }
        if !live_mode {
            return Response::coded(
                StatusCode::FORBIDDEN,
                "reset_needs_live",
                "Not turned off. Live accounts may have been closed with it, so switch to Live and turn it off there.",
            );
        }
        let unlocked = live_session(
            services.verifier.as_ref(),
            request,
            true,
            (StatusCode::FORBIDDEN, "Live mode is required"),
        );
        if let Err(refused) = unlocked {
            return refused;
        }
    } else if !(live_mode && session.live_unlocked()) {
        if automation_caller(request).is_some() {
            return Response::coded(
                StatusCode::FORBIDDEN,
                "reset_screen_only",
                "Not turned off. The kill switch is turned off only from the FlintTrade screen you signed in on.",
            );
        }
        if let Some(refused) = pin_refusal(state, services, request) {
            return refused;
        }
        if state.kill.switch.activation_sequence() != sequence {
            return pressed_again();
        }
        episode = read();
        let found = episode
            .as_ref()
            .and_then(|read| read.as_ref().ok()?.as_ref());
        if live_part(&state.kill, found) {
            return pressed_again();
        }
    }
    let body = request.json_object();
    let override_incomplete = live
        && body.get("confirm_incomplete") == Some(&Value::Bool(true))
        && body.get("confirmation").and_then(Value::as_str) == Some(RESET_CONFIRMATION);
    let last_complete = state.kill.last.as_ref().map(|report| report.complete);
    if live
        && state.kill.working == 0
        && state.kill.switch.is_active()
        && last_complete != Some(true)
        && !override_incomplete
    {
        return incomplete(&state.kill);
    }
    let mut inputs = ResetInputs {
        work_in_progress: state.kill.working > 0 || services.turns.any(),
        require_complete: live && !override_incomplete,
        last_result_complete: last_complete,
        journal: match &episode {
            None => ResetJournal::NotBound,
            Some(Ok(episode)) => ResetJournal::Episode {
                active: episode.is_some(),
            },
            Some(Err(_)) => ResetJournal::Unavailable,
        },
        authorisation: None,
    };
    // The owner of the emergency writes resets its own switch when asked, so
    // it is asked only once everything here allows the reset, and only when
    // it had a part in the press.
    let mut recorded_by_owner = false;
    let mut checked = state.kill.switch.check_reset(&inputs).map(|_| ());
    if checked.is_ok() && live {
        state.kill.working += 1;
        let answer = state.unlocked(|| services.emergency.authorise_reset(&principal, request));
        state.kill.working -= 1;
        recorded_by_owner = answer.recorded_by_owner;
        inputs.authorisation = Some(answer.authorisation);
        if state.kill.switch.activation_sequence() != sequence {
            return keep_on(state, journal);
        }
        checked = state.kill.switch.check_reset(&inputs).map(|_| ());
    }
    if let Err(refusal) = checked {
        return reset_refused(&state.kill, refusal);
    }
    let durable = match (journal, episode) {
        (Some(journal), Some(Ok(Some(episode)))) => Some((journal, episode)),
        _ => None,
    };
    if let Some((journal, episode)) = &durable
        && !end_episode(journal, episode)
    {
        return journal_unusable();
    }
    let recorded = services.audit.record(&AuditEntry {
        action: AuditAction::Reset,
        at: services.clock.now(),
        actor_id: principal.actor_id,
        reason: String::new(),
        closing: false,
        emergency_complete: last_complete,
        override_incomplete,
        recorded_by_owner,
    });
    if !recorded {
        // The switch stays latched, so its durable record is made again.
        if let Some((journal, _)) = &durable {
            let again = latch_durably(journal, DEFAULT_REASON);
            if let Some(press) = &mut state.kill.press {
                press.journalled = again;
            }
        }
        return Response::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "The kill-switch reset could not be recorded; kill switch remains active",
        );
    }
    state.kill.switch.clear();
    state.kill.press = None;
    state.kill.last = None;
    let _ = state.remembered.keep_press(None);
    turned_off()
}

fn turned_off() -> Response {
    let message = "Kill switch reset. Trading may resume";
    Response::new(
        StatusCode::OK,
        json!({"status": "success", "message": message, "data": {"message": message}}),
    )
}
