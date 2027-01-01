//! Which AI does each of the four jobs: forecaster, chooser, reader and helper.
//!
//! The user fills a [`Seat`] for each job with a cloud provider or a model on
//! their own computer. A provider opens here only after its rules on use in a
//! trading app have been read; until then [`Seat::new`] refuses it and says
//! why. A seat holds no key.
//!
//! [`Seats::version`] names one set of choices. Changing any of them gives
//! another version, which starts its test record again.
//!
//! [`Seats::trading`] says whether the chooser may trade alone in Live. One on
//! the user's computer may. A cloud provider's rules can speak against it, so
//! the app shows that provider's [`Warning`] first, and the user decides.
//! Accepting it is the user's step: nothing an agent can call may reach
//! [`Seats::accept`]. It turns on nothing else; Live, the limits and the stop
//! button keep their own checks.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The longest model name, in characters.
const MAX_MODEL_CHARS: usize = 200;
/// The longest address, in characters.
const MAX_ADDRESS_CHARS: usize = 300;

/// One of the four jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Job {
    /// Forecasts how far a price may move, never which way.
    Forecaster,
    /// Takes or skips a trade that tested rules chose.
    Chooser,
    /// Reads news and events, and writes the day's brief.
    Reader,
    /// Answers about the user's own journal and documents, when they ask.
    Helper,
}

/// Who runs the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// A model in Unsloth Studio, which the user runs.
    Local,
    /// A model in another program the user runs, such as Ollama, LM Studio or
    /// llama.cpp.
    OwnServer,
    /// OpenAI.
    OpenAi,
    /// Anthropic.
    Claude,
    /// Google.
    Gemini,
    /// xAI.
    Grok,
    /// OpenRouter, which passes a question on to the maker of the model.
    OpenRouter,
    /// Any other cloud provider that answers as OpenAI's chat does.
    Other,
    /// GitHub Copilot.
    Copilot,
}

/// How the user pays for and reaches a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WayIn {
    /// Nothing to sign in to: a model the user runs.
    None,
    /// The user's own API key.
    Key,
    /// The user's subscription, by signing in.
    Subscription,
}

/// Why a provider cannot be chosen yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    /// Its rules on this use have not been read.
    RulesNotRead,
    /// It does not let other apps use its subscription.
    SubscriptionNotAllowed,
    /// It must accept FlintTrade as a partner first.
    PartnerApproval,
}

/// Why a seat is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SeatError {
    /// The provider is not open this way.
    #[error("this provider cannot be used this way yet")]
    Closed(Closed),
    /// A local model takes no key, and a cloud provider needs a way in.
    #[error("this way of signing in does not fit the provider")]
    WayIn,
    /// The name is empty, too long, or has stray spaces or control characters.
    #[error("the model needs a plain name of up to 200 characters")]
    ModelName,
    /// A server the user names needs an address, and no other provider takes
    /// one.
    #[error("the address does not fit the provider")]
    Address,
}

impl Provider {
    /// Every provider, in the order the app shows them.
    pub const ALL: [Self; 9] = [
        Self::Local,
        Self::OwnServer,
        Self::OpenAi,
        Self::Claude,
        Self::Gemini,
        Self::Grok,
        Self::OpenRouter,
        Self::Other,
        Self::Copilot,
    ];

    /// Whether the user types where it is.
    #[must_use]
    pub const fn has_address(self) -> bool {
        matches!(self, Self::OwnServer | Self::Other)
    }

    /// Whether the model runs at the user's own place, so that nothing is
    /// sent to a company.
    #[must_use]
    pub const fn is_own(self) -> bool {
        matches!(self, Self::Local | Self::OwnServer)
    }

    /// Whether the provider can be used this way, and if not, why.
    ///
    /// # Errors
    ///
    /// [`SeatError::WayIn`] or [`SeatError::Closed`].
    pub const fn open(self, way_in: WayIn) -> Result<(), SeatError> {
        match (self, way_in) {
            (Self::Local | Self::OwnServer, WayIn::None)
            | (
                Self::OwnServer
                | Self::OpenAi
                | Self::Claude
                | Self::Gemini
                | Self::Grok
                | Self::OpenRouter
                | Self::Other,
                WayIn::Key,
            ) => Ok(()),
            (Self::Local, _)
            | (_, WayIn::None)
            | (Self::OwnServer | Self::OpenRouter | Self::Other, WayIn::Subscription) => {
                Err(SeatError::WayIn)
            }
            (Self::Grok, WayIn::Subscription) | (Self::Copilot, _) => {
                Err(SeatError::Closed(Closed::RulesNotRead))
            }
            (Self::OpenAi, WayIn::Subscription) => Err(SeatError::Closed(Closed::PartnerApproval)),
            (Self::Claude | Self::Gemini, WayIn::Subscription) => {
                Err(SeatError::Closed(Closed::SubscriptionNotAllowed))
            }
        }
    }
}

/// The AI chosen for one job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SavedSeat")]
pub struct Seat {
    provider: Provider,
    way_in: WayIn,
    model: String,
    /// Left out where there is none, so that older versions keep their name.
    #[serde(skip_serializing_if = "Option::is_none")]
    address: Option<String>,
}

/// A seat as it is saved, before it is checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSeat {
    provider: Provider,
    way_in: WayIn,
    model: String,
    #[serde(default)]
    address: Option<String>,
}

impl TryFrom<SavedSeat> for Seat {
    type Error = SeatError;

    fn try_from(saved: SavedSeat) -> Result<Self, SeatError> {
        Self::at(
            saved.provider,
            saved.way_in,
            &saved.model,
            saved.address.as_deref(),
        )
    }
}

impl Seat {
    /// A model at a provider that is open this way and has no address of its
    /// own.
    ///
    /// # Errors
    ///
    /// A [`SeatError`].
    pub fn new(provider: Provider, way_in: WayIn, model: &str) -> Result<Self, SeatError> {
        Self::at(provider, way_in, model, None)
    }

    /// A model at a provider that is open this way, at `address` where the
    /// user names one ([`Provider::has_address`]).
    ///
    /// # Errors
    ///
    /// A [`SeatError`].
    pub fn at(
        provider: Provider,
        way_in: WayIn,
        model: &str,
        address: Option<&str>,
    ) -> Result<Self, SeatError> {
        provider.open(way_in)?;
        let plain = |text: &str, most: usize| {
            !text.is_empty()
                && text.trim() == text
                && !text.chars().any(char::is_control)
                && text.chars().count() <= most
        };
        if !plain(model, MAX_MODEL_CHARS) {
            return Err(SeatError::ModelName);
        }
        if address.is_some() != provider.has_address()
            || address.is_some_and(|address| !plain(address, MAX_ADDRESS_CHARS))
        {
            return Err(SeatError::Address);
        }
        Ok(Self {
            provider,
            way_in,
            model: model.to_owned(),
            address: address.map(str::to_owned),
        })
    }

    /// Who runs it.
    #[must_use]
    pub const fn provider(&self) -> Provider {
        self.provider
    }

    /// How it is reached.
    #[must_use]
    pub const fn way_in(&self) -> WayIn {
        self.way_in
    }

    /// The model's name at the provider.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Where the server is, when the user named one.
    #[must_use]
    pub fn address(&self) -> Option<&str> {
        self.address.as_deref()
    }

    /// Who answers for it: the provider, and where the user named one, its
    /// address.
    fn who(&self) -> (Provider, Option<&str>) {
        (self.provider, self.address())
    }

    /// Whether an answer came from the chosen model, by the name the provider
    /// gave with it. When it did not, the provider changed something, and the
    /// agent goes back to Practice.
    #[must_use]
    pub fn answered_by(&self, name: &str) -> bool {
        self.model == name
    }
}

/// What a cloud provider's own rules say about trading alone, for the app to
/// show before the user decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Warning {
    /// Whose rules.
    pub provider: Provider,
    /// The code of what they say.
    pub code: &'static str,
    /// Where they are; empty when FlintTrade does not know the provider.
    pub rules: &'static str,
    /// The day they were read, as `YYYY-MM-DD`. A new day here asks the user
    /// again.
    pub read_on: &'static str,
}

impl Provider {
    /// The warning for this provider, or `None` where there is no provider
    /// or its rules have not been read.
    #[must_use]
    pub const fn warning(self) -> Option<Warning> {
        let (code, rules, read_on) = match self {
            // "automation of high-stakes actions in sensitive areas without
            // human review", which names financial activities.
            Self::OpenAi => (
                "prohibits_without_human_review",
                "https://openai.com/policies/usage-policies/",
                "2026-12-29",
            ),
            // Personal advice to buy or sell is high-risk use, which needs a
            // qualified person's review and a notice that AI was used.
            Self::Claude => (
                "asks_for_qualified_review",
                "https://www.anthropic.com/legal/aup",
                "2026-12-29",
            ),
            // Automated decisions that harm individual rights in finance need
            // human supervision.
            Self::Gemini => (
                "asks_for_human_supervision",
                "https://policies.google.com/terms/generative-ai/use-policy",
                "2026-12-29",
            ),
            // "Making high-stakes automated decisions that affect a person's
            // safety, legal or material rights, or well-being", and working
            // in a regulated industry without following its rules.
            Self::Grok => (
                "prohibits_high_stakes_decisions",
                "https://x.ai/legal/acceptable-use-policy",
                "2027-01-01",
            ),
            // Each model's own maker sets its terms, and the user must add
            // human review and safeguards that fit the use.
            Self::OpenRouter => (
                "passes_on_the_makers_rules",
                "https://openrouter.ai/terms",
                "2027-01-01",
            ),
            // FlintTrade can't read the rules of a provider it doesn't know.
            Self::Other => ("rules_not_known", "", "2027-01-01"),
            Self::Local | Self::OwnServer | Self::Copilot => return None,
        };
        Some(Warning {
            provider: self,
            code,
            rules,
            read_on,
        })
    }
}

/// Whether the chooser may trade alone in Live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trading {
    /// It may take or skip a trade that tested rules chose.
    Alone,
    /// The user must see this warning and accept it first.
    WarnFirst(Warning),
    /// No AI has the job, or its provider is closed.
    NoChooser,
}

/// A warning the user accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Accepted {
    provider: Provider,
    read_on: String,
}

/// The AI chosen for each job. A job with none is not done by an AI.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seats {
    forecaster: Option<Seat>,
    chooser: Option<Seat>,
    reader: Option<Seat>,
    /// Left out where there is none, so that older versions keep their file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    helper: Option<Seat>,
    /// The warning the user accepted for the chooser's provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accepted: Option<Accepted>,
}

impl Seats {
    /// The AI for a job.
    #[must_use]
    pub const fn get(&self, job: Job) -> Option<&Seat> {
        match job {
            Job::Forecaster => self.forecaster.as_ref(),
            Job::Chooser => self.chooser.as_ref(),
            Job::Reader => self.reader.as_ref(),
            Job::Helper => self.helper.as_ref(),
        }
    }

    /// Gives a job to an AI, or to none. A chooser from another provider
    /// needs the user's yes to that provider's warning.
    pub fn set(&mut self, job: Job, seat: Option<Seat>) {
        if job == Job::Chooser
            && seat.as_ref().map(Seat::who) != self.chooser.as_ref().map(Seat::who)
        {
            self.accepted = None;
        }
        match job {
            Job::Forecaster => self.forecaster = seat,
            Job::Chooser => self.chooser = seat,
            Job::Reader => self.reader = seat,
            Job::Helper => self.helper = seat,
        }
    }

    /// Whether the chooser may trade alone in Live.
    #[must_use]
    pub fn trading(&self) -> Trading {
        let Some(chooser) = &self.chooser else {
            return Trading::NoChooser;
        };
        if chooser.provider.is_own() {
            return Trading::Alone;
        }
        let Some(warning) = chooser.provider.warning() else {
            return Trading::NoChooser;
        };
        let accepted = self.accepted.as_ref().is_some_and(|accepted| {
            accepted.provider == warning.provider && accepted.read_on == warning.read_on
        });
        if accepted {
            Trading::Alone
        } else {
            Trading::WarnFirst(warning)
        }
    }

    /// Records that the user accepted the warning they were shown. Answers
    /// `false`, and records nothing, when it is not the chooser's warning as
    /// it stands now.
    pub fn accept(&mut self, shown: Warning) -> bool {
        let current = self
            .chooser
            .as_ref()
            .and_then(|seat| seat.provider.warning());
        if current != Some(shown) {
            return false;
        }
        self.accepted = Some(Accepted {
            provider: shown.provider,
            read_on: shown.read_on.to_owned(),
        });
        true
    }

    /// The name of this exact set of choices, as 64 hexadecimal digits.
    #[must_use]
    pub fn version(&self) -> String {
        // Hashed as it is saved, so a rename in this file changes no version.
        // Accepting a warning is not a change of AI, so it is left out.
        let mut jobs = vec![&self.forecaster, &self.chooser, &self.reader];
        // Left out when empty, so that older sets keep their name.
        if self.helper.is_some() {
            jobs.push(&self.helper);
        }
        let saved = serde_json::json!(jobs).to_string();
        let mut text = String::new();
        for byte in Sha256::digest(saved) {
            let _ = write!(text, "{byte:02x}");
        }
        text
    }
}
