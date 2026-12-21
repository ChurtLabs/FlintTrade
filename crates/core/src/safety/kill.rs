//! L5: the kill switch.
//!
//! Activation latches the switch at once and counts an activation; the
//! caller then drains the ordinary broker writes already admitted and runs
//! the emergency reducing writes (cancel every order, close every position).
//! While it is latched no order passes [`KillSwitch::validate`] and no
//! ordinary broker write is admitted; only an emergency reduction is, since
//! an ordinary cancellation could remove a protective exit. Only a manual
//! reset unlatches it, and only once no admitted work is still running.
//!
//! The durable emergency journal, the dispatcher, the drain and the threads
//! stay with the caller, which passes what they report.

use super::{KillReason, LayerResult, Refusal};

/// The kill switch's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KillSwitch {
    active: bool,
    reason: KillReason,
    activation_sequence: u64,
}

impl Default for KillSwitch {
    fn default() -> Self {
        Self::new()
    }
}

/// What the durable emergency journal says when an ordinary write asks to
/// be admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalAnswer {
    /// No journal is bound.
    NotBound,
    /// The journal answered; `l5` says whether an L5 episode blocks the
    /// selector.
    Blocking {
        /// An L5 episode blocks writes.
        l5: bool,
    },
    /// The journal could not be read.
    Unavailable,
}

/// Why a broker write was not admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteRefusal {
    /// The kill switch is latched.
    KillSwitchActive,
    /// The emergency journal could not be read.
    JournalUnavailable,
}

impl WriteRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::KillSwitchActive => "kill_switch_active",
            Self::JournalUnavailable => "emergency_journal_unavailable",
        }
    }
}

/// Why an activation's emergency writes did not run. The switch is latched
/// either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmergencyFailure {
    /// The journal could not record the episode and no process-local
    /// stand-in was ready.
    IntentJournalUnavailable,
    /// Ordinary writes admitted before the latch did not finish in time.
    NormalWriteDrainTimeout,
    /// No emergency dispatcher is bound.
    DispatcherUnavailable,
}

impl EmergencyFailure {
    /// The stable code every policy verb reports.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::IntentJournalUnavailable => "intent_journal_unavailable",
            Self::NormalWriteDrainTimeout => "normal_write_drain_timeout",
            Self::DispatcherUnavailable => "dispatcher_unavailable",
        }
    }
}

/// What the durable journal says at a reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetJournal {
    /// No journal is bound.
    NotBound,
    /// The journal answered: whether an L5 episode is active.
    Episode {
        /// An L5 episode is active.
        active: bool,
    },
    /// The journal could not be read.
    Unavailable,
}

/// The caller's answer on whether the principal may reset every affected
/// account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authorisation {
    /// Every affected account may be reset.
    Granted,
    /// Not every affected account.
    Denied,
    /// The answer could not be worked out.
    Unverifiable,
}

/// What a reset reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetInputs {
    /// Admitted ordinary writes or emergency dispatches are still running.
    pub work_in_progress: bool,
    /// The caller requires the last emergency result to be complete.
    pub require_complete: bool,
    /// Whether the last emergency result was complete; `None` when no
    /// activation has run.
    pub last_result_complete: Option<bool>,
    /// The durable journal.
    pub journal: ResetJournal,
    /// The authorisation answer, when the caller checks one.
    pub authorisation: Option<Authorisation>,
}

/// What a reset may go on to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetPlan {
    /// Deactivate the journal's L5 episode first. If that fails the reset
    /// is refused with [`ResetRefusal::JournalUnavailable`] and the switch
    /// stays latched.
    pub deactivate_episode: bool,
}

/// Why a reset was refused; the switch stays as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetRefusal {
    /// Admitted work is still running.
    WorkInProgress,
    /// The emergency writes did not all complete.
    EmergencyIncomplete,
    /// The journal could not be read or changed.
    JournalUnavailable,
    /// The switch is latched but the journal holds no L5 episode.
    EpisodeMissing,
    /// Authorisation could not be worked out.
    AuthorisationUnverifiable,
    /// The principal may not reset every affected account.
    NotAuthorised,
}

impl ResetRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::WorkInProgress => "work_in_progress",
            Self::EmergencyIncomplete => "emergency_incomplete",
            Self::JournalUnavailable => "emergency_journal_unavailable",
            Self::EpisodeMissing => "episode_missing",
            Self::AuthorisationUnverifiable => "authorisation_unverifiable",
            Self::NotAuthorised => "not_authorised",
        }
    }
}

impl KillSwitch {
    /// An unlatched switch that has never been activated.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active: false,
            reason: KillReason::Given(String::new()),
            activation_sequence: 0,
        }
    }

    /// Whether the switch is latched.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Why it was latched; an empty given reason once reset.
    #[must_use]
    pub const fn reason(&self) -> &KillReason {
        &self.reason
    }

    /// How many activations there have been. A reset keeps the count, so an
    /// earlier activation's answer cannot stand for a later one.
    #[must_use]
    pub const fn activation_sequence(&self) -> u64 {
        self.activation_sequence
    }

    /// L5's verdict on an order.
    #[must_use]
    pub fn validate(&self) -> LayerResult {
        if self.active {
            LayerResult::fail(Refusal::KillSwitchActive {
                reason: self.reason.clone(),
            })
        } else {
            LayerResult::pass(super::Layer::KillSwitch)
        }
    }

    /// Latches the switch with `reason` and counts the activation; returns
    /// the activation's sequence number.
    pub fn activate(&mut self, reason: impl Into<String>) -> u64 {
        self.active = true;
        self.reason = KillReason::Given(reason.into());
        self.activation_sequence += 1;
        self.activation_sequence
    }

    /// Latches the switch for a durable L5 episode found in the journal,
    /// keeping a reason already held.
    pub fn restore_episode(&mut self) {
        self.active = true;
        if self.reason.is_empty() {
            self.reason = KillReason::RestoredEpisode;
        }
    }

    /// Whether a broker write may start now. An emergency reduction always
    /// may; an ordinary write may not while the switch is latched, and an L5
    /// episode in the journal latches it first. The caller counts an
    /// admitted ordinary write until it returns.
    ///
    /// # Errors
    ///
    /// [`WriteRefusal`] when the write may not start.
    pub fn admit_write(
        &mut self,
        emergency_reduction: bool,
        journal: JournalAnswer,
    ) -> Result<(), WriteRefusal> {
        if emergency_reduction {
            return Ok(());
        }
        match journal {
            JournalAnswer::Unavailable => return Err(WriteRefusal::JournalUnavailable),
            JournalAnswer::Blocking { l5: true } => self.restore_episode(),
            JournalAnswer::Blocking { l5: false } | JournalAnswer::NotBound => {}
        }
        if self.active {
            Err(WriteRefusal::KillSwitchActive)
        } else {
            Ok(())
        }
    }

    /// Whether a reset may go ahead. Nothing changes here: on `Ok` the
    /// caller deactivates the journal's episode when the plan says so, then
    /// calls [`clear`](Self::clear).
    ///
    /// # Errors
    ///
    /// [`ResetRefusal`], checked in this order: running work, incomplete
    /// emergency writes when required, the journal, then authorisation.
    pub fn check_reset(&self, inputs: &ResetInputs) -> Result<ResetPlan, ResetRefusal> {
        if inputs.work_in_progress {
            return Err(ResetRefusal::WorkInProgress);
        }
        if inputs.require_complete && self.active && inputs.last_result_complete != Some(true) {
            return Err(ResetRefusal::EmergencyIncomplete);
        }
        let episode = match inputs.journal {
            ResetJournal::NotBound => false,
            ResetJournal::Unavailable => return Err(ResetRefusal::JournalUnavailable),
            ResetJournal::Episode { active } => {
                if self.active && !active {
                    return Err(ResetRefusal::EpisodeMissing);
                }
                active
            }
        };
        match inputs.authorisation {
            None | Some(Authorisation::Granted) => {}
            Some(Authorisation::Denied) => return Err(ResetRefusal::NotAuthorised),
            Some(Authorisation::Unverifiable) => {
                return Err(ResetRefusal::AuthorisationUnverifiable);
            }
        }
        Ok(ResetPlan {
            deactivate_episode: episode,
        })
    }

    /// Unlatches the switch after a reset was allowed and the journal's
    /// episode, if any, was deactivated. The activation count is kept.
    pub fn clear(&mut self) {
        self.active = false;
        self.reason = KillReason::Given(String::new());
    }
}

/// Why an activation's emergency writes cannot run, from what the caller
/// found: whether the journal (or a process-local stand-in) recorded the
/// episode, whether the admitted ordinary writes drained in time, and
/// whether a dispatcher is bound. `None` means the dispatch goes ahead.
#[must_use]
pub const fn activation_failure(
    journal_ready: bool,
    writes_drained: bool,
    dispatcher_bound: bool,
) -> Option<EmergencyFailure> {
    if !journal_ready {
        Some(EmergencyFailure::IntentJournalUnavailable)
    } else if !writes_drained {
        Some(EmergencyFailure::NormalWriteDrainTimeout)
    } else if !dispatcher_bound {
        Some(EmergencyFailure::DispatcherUnavailable)
    } else {
        None
    }
}
