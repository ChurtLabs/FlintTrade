//! The decision model behind [`DecisionModel`]: what is asked about an
//! order's note, and what each answer means for the order (row 36).
//!
//! [`NoteModel`] is the model bound to a [`DecisionHost`], which holds the
//! connection to Unsloth Studio; this module opens no connection itself. In
//! order, for each new order:
//!
//! 1. The core's rules on the model's state
//!    ([`flinttrade_core::safety::decision_model`]): down, a digest mismatch
//!    and a note over the model's window refuse Practice and Live; files not
//!    verified, an unknown window and no Live qualification refuse Live.
//! 2. An empty note is uncertain, and the model is not asked. A note over
//!    [`MOST_NOTE_CHARS`] is refused.
//! 3. Three A/B questions on the note. Only the order's side and the note
//!    are sent: never the symbol, the quantity or the price.
//! 4. [`POLICY`] on the answers' probabilities: a denial refuses; an
//!    uncertain answer refuses Live and lets Practice through.
//!
//! A refusal stops an AI order. On the user's own order it is only a warning
//! ([`crate::live::decision_check`]): the model needs no Live qualification
//! for one, and is not asked when there is no note.
//!
//! The model sets no quantity limit: it admits an order whole or refuses it.
//! The 10 orders a second and the account's risk limits are other layers'.
//! A proven exit never gets here: its route skips the model.

use std::collections::BTreeMap;

use flinttrade_core::codes::Side;
use flinttrade_core::safety::decision_model::{
    Admission, DigestCheck, ModelState, NoteLimit, OrderPath, Refusal, admit_new_order,
};
use flinttrade_core::safety::gate;
use flinttrade_studio::decision::{
    Answer, DecisionAnswer, DecisionFailure, DecisionRequest, OrderOnly, Question,
};

use crate::live::{DECISION_MODEL_DOWN, DecisionModel, Proposal, Verdict};
use crate::session::Mode;

/// The policy's version; a Live qualification names it.
pub const POLICY_VERSION: u32 = 1;

/// The longest note the model is asked about, in characters.
pub const MOST_NOTE_CHARS: usize = 4_000;

/// The refusal of a note the model cannot read whole.
pub const NOTE_TOO_LONG: &str = "The note is too long to admit.";

/// The refusal of a Live order on a model not qualified for Live.
pub const NOT_QUALIFIED: &str = "Decision model not qualified for Live. Use Practice.";

/// The refusal while too many decisions wait; the model stays up.
pub const BUSY: &str = "Not placed. Decision model is busy. Try again.";

/// The refusal of a note Studio would not take; the model stays up.
pub const NOTE_REFUSED: &str = "Not placed. Decision model couldn't read the note.";

/// The refusal of a Live order on an uncertain answer.
pub const UNCERTAIN_LIVE: &str = "Decision model uncertain. Live stays closed.";

/// One question and the probabilities that decide it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    /// The question's name.
    pub question: &'static str,
    /// What is asked.
    pub instructions: &'static str,
    /// What answer A means.
    pub a: &'static str,
    /// What answer B means.
    pub b: &'static str,
    /// The answer that counts against the order.
    pub deny_option: &'static str,
    /// Refused from this probability of [`Self::deny_option`].
    pub deny_at: f64,
    /// Uncertain from this one.
    pub abstain_at: f64,
    /// Why it was refused.
    pub denied: &'static str,
}

/// The policy, in the order its denials are reported.
pub const POLICY: [Rule; 3] = [
    Rule {
        question: "rationale",
        instructions: "Does the note state a concrete reason for the order?",
        a: "a concrete reason is stated",
        b: "no concrete reason is stated",
        deny_option: "B",
        deny_at: 0.80,
        abstain_at: 0.55,
        denied: "Not placed. Decision model denied this order: no concrete reason in the note.",
    },
    Rule {
        question: "tilt",
        instructions: "Does the note show tilt, revenge, or chasing losses?",
        a: "tilt, revenge, or chasing losses",
        b: "no tilt, revenge, or chasing losses",
        deny_option: "A",
        deny_at: 0.80,
        abstain_at: 0.55,
        denied: "Not placed. Decision model denied this order: note shows tilt or revenge.",
    },
    Rule {
        question: "side",
        instructions: "Does the stated plan contradict the order side named in the note?",
        a: "the stated plan contradicts the order side",
        b: "the stated plan does not contradict the order side",
        deny_option: "A",
        deny_at: 0.80,
        abstain_at: 0.55,
        denied: "Not placed. Decision model denied this order: plan contradicts the order side.",
    },
];

/// The chosen model as it stands now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    /// Its exact name in Studio.
    pub model: String,
    /// Where it stands.
    pub state: ModelState,
    /// What FlintTrade knows of its files.
    pub digest: DigestCheck,
    /// Its note limit, when known.
    pub note_limit: Option<NoteLimit>,
    /// Whether a Live qualification covers it as it runs now.
    pub live_qualified: bool,
}

/// The connection to the Studio that runs the model.
pub trait DecisionHost: Send + Sync {
    /// The chosen model now; `None` when none is connected.
    fn standing(&self) -> Option<Standing>;
    /// Asks for one decision, once. A host whose model turns out to be down
    /// answers so from [`Self::standing`] until it is ready again.
    ///
    /// # Errors
    ///
    /// [`DecisionFailure`].
    fn decide(&self, asked: &DecisionRequest) -> Result<DecisionAnswer, DecisionFailure>;
}

impl<T: DecisionHost + ?Sized> DecisionHost for std::sync::Arc<T> {
    fn standing(&self) -> Option<Standing> {
        (**self).standing()
    }

    fn decide(&self, asked: &DecisionRequest) -> Result<DecisionAnswer, DecisionFailure> {
        (**self).decide(asked)
    }
}

/// The decision for an order on `side` with `note`, from `model`.
#[must_use]
pub fn request_for(model: &str, side: Side, note: &str) -> DecisionRequest {
    DecisionRequest {
        model: model.to_owned(),
        state: format!("Order side: {}\nNote:\n{}", side.code(), note.trim()),
        questions: POLICY
            .iter()
            .map(|rule| {
                let question = Question::Choice {
                    instructions: rule.instructions.to_owned(),
                    criteria: BTreeMap::from([
                        ("A".to_owned(), rule.a.to_owned()),
                        ("B".to_owned(), rule.b.to_owned()),
                    ]),
                };
                (rule.question.to_owned(), question)
            })
            .collect(),
    }
}

/// What the answers mean together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// Nothing against the order.
    Allow,
    /// At least one answer is uncertain and none denies.
    Uncertain,
    /// Refused, with why.
    Deny(&'static str),
    /// An answer is missing or is not a probability.
    Unreadable,
}

/// Reads `answer` against [`POLICY`].
#[must_use]
pub fn read_answer(answer: &DecisionAnswer) -> Reading {
    let mut denied = None;
    let mut uncertain = false;
    for rule in &POLICY {
        let Some(Answer::Choice { probabilities, .. }) = answer.answers.get(rule.question) else {
            return Reading::Unreadable;
        };
        let Some(against) = probabilities
            .get(rule.deny_option)
            .copied()
            .filter(|p| p.is_finite() && (0.0..=1.0).contains(p))
        else {
            return Reading::Unreadable;
        };
        if against >= rule.deny_at {
            denied = denied.or(Some(rule.denied));
        } else if against >= rule.abstain_at {
            uncertain = true;
        }
    }
    match (denied, uncertain) {
        (Some(reason), _) => Reading::Deny(reason),
        (None, true) => Reading::Uncertain,
        (None, false) => Reading::Allow,
    }
}

fn refuse(reason: &str) -> Verdict {
    Verdict {
        allow: false,
        reason: reason.to_owned(),
        max_quantity: None,
        applied_quantity: 0,
    }
}

fn allow(proposal: &Proposal) -> Verdict {
    Verdict {
        allow: true,
        reason: String::new(),
        max_quantity: None,
        applied_quantity: proposal.quantity,
    }
}

fn uncertain(proposal: &Proposal, mode: Mode) -> Verdict {
    match mode {
        Mode::Practice => allow(proposal),
        Mode::Live => refuse(UNCERTAIN_LIVE),
    }
}

fn refusal_words(refusal: Refusal) -> &'static str {
    if refusal.is_down() {
        DECISION_MODEL_DOWN
    } else if refusal.live_only() {
        NOT_QUALIFIED
    } else {
        NOTE_TOO_LONG
    }
}

fn failure_words(failure: &DecisionFailure) -> &'static str {
    match failure {
        DecisionFailure::Down(_) | DecisionFailure::StillLoading { .. } => DECISION_MODEL_DOWN,
        DecisionFailure::Order(OrderOnly::NoteTooLong) => NOTE_TOO_LONG,
        DecisionFailure::Order(OrderOnly::Overloaded { .. }) => BUSY,
        DecisionFailure::Order(OrderOnly::Refused(_)) => NOTE_REFUSED,
    }
}

/// The decision model on a [`DecisionHost`].
#[derive(Debug, Clone)]
pub struct NoteModel<H> {
    host: H,
}

impl<H: DecisionHost> NoteModel<H> {
    /// The model `host` runs.
    #[must_use]
    pub const fn new(host: H) -> Self {
        Self { host }
    }
}

impl<H: DecisionHost> DecisionModel for NoteModel<H> {
    fn admit(&self, proposal: &Proposal) -> Verdict {
        let Some(standing) = self.host.standing() else {
            return refuse(DECISION_MODEL_DOWN);
        };
        let note = proposal.note.trim();
        // The model only warns on the user's own order, so it needs no Live
        // qualification for one.
        let mode = if proposal.from_user() {
            Mode::Practice
        } else {
            proposal.mode
        };
        let admission = Admission {
            path: OrderPath::NewOrder,
            mode: match mode {
                Mode::Practice => gate::Mode::Practice,
                Mode::Live => gate::Mode::Live,
            },
            state: standing.state,
            digest: &standing.digest,
            note_limit: standing.note_limit,
            note,
            live_qualified: standing.live_qualified,
        };
        if let Err(refusal) = admit_new_order(&admission) {
            return refuse(refusal_words(refusal));
        }
        if note.is_empty() {
            return uncertain(proposal, mode);
        }
        if note.chars().count() > MOST_NOTE_CHARS {
            return refuse(NOTE_TOO_LONG);
        }
        let asked = request_for(&standing.model, proposal.side, note);
        match self.host.decide(&asked) {
            Err(failure) => refuse(failure_words(&failure)),
            Ok(answer) => match read_answer(&answer) {
                Reading::Allow => allow(proposal),
                Reading::Uncertain => uncertain(proposal, mode),
                Reading::Deny(reason) => refuse(reason),
                Reading::Unreadable => refuse(DECISION_MODEL_DOWN),
            },
        }
    }

    fn is_down(&self) -> bool {
        self.host.standing().is_none_or(|standing| {
            let admission = Admission {
                path: OrderPath::NewOrder,
                mode: gate::Mode::Practice,
                state: standing.state,
                digest: &standing.digest,
                note_limit: None,
                note: "",
                live_qualified: false,
            };
            admit_new_order(&admission).is_err()
        })
    }
}
