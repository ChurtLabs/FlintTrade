//! Which AI does each of the three jobs: forecaster, chooser and reader.
//!
//! The user fills a [`Seat`] for each job with a cloud provider or a model on
//! their own computer. A provider opens here only after its rules on use in a
//! trading app have been read; until then [`Seat::new`] refuses it and says
//! why. A seat holds no key.
//!
//! [`Seats::version`] names one set of choices. Changing any of them gives
//! another version, which starts its test record again.
//!
//! [`Seats::trading`] says whether the chooser may start a trade by itself.
//! Only one that runs on the user's computer may. OpenAI's
//! [usage policies](https://openai.com/policies/usage-policies/) (17 December
//! 2026) prohibit automating high-stakes financial actions without human
//! review, and Google's
//! [prohibited use policy](https://policies.google.com/terms/generative-ai/use-policy)
//! asks for human supervision in finance. So a cloud chooser can only hold
//! back a trade that tested rules chose.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The longest model name, in characters.
const MAX_MODEL_CHARS: usize = 200;

/// One of the three jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Job {
    /// Forecasts how far a price may move, never which way.
    Forecaster,
    /// Takes or skips a trade that tested rules chose.
    Chooser,
    /// Reads news and events, and writes the day's brief.
    Reader,
}

/// Who runs the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// A model on the user's own computer.
    Local,
    /// OpenAI.
    OpenAi,
    /// Anthropic.
    Claude,
    /// Google.
    Gemini,
    /// xAI.
    Grok,
    /// GitHub Copilot.
    Copilot,
}

/// How the user pays for and reaches a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WayIn {
    /// Nothing to sign in to: a local model.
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
}

impl Provider {
    /// Whether the provider can be used this way, and if not, why.
    ///
    /// # Errors
    ///
    /// [`SeatError::WayIn`] or [`SeatError::Closed`].
    pub const fn open(self, way_in: WayIn) -> Result<(), SeatError> {
        match (self, way_in) {
            (Self::Local, WayIn::None)
            | (Self::OpenAi | Self::Claude | Self::Gemini, WayIn::Key) => Ok(()),
            (Self::Local, _) | (_, WayIn::None) => Err(SeatError::WayIn),
            (Self::Grok | Self::Copilot, _) => Err(SeatError::Closed(Closed::RulesNotRead)),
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
}

/// A seat as it is saved, before it is checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSeat {
    provider: Provider,
    way_in: WayIn,
    model: String,
}

impl TryFrom<SavedSeat> for Seat {
    type Error = SeatError;

    fn try_from(saved: SavedSeat) -> Result<Self, SeatError> {
        Self::new(saved.provider, saved.way_in, &saved.model)
    }
}

impl Seat {
    /// A model at a provider that is open this way.
    ///
    /// # Errors
    ///
    /// A [`SeatError`].
    pub fn new(provider: Provider, way_in: WayIn, model: &str) -> Result<Self, SeatError> {
        provider.open(way_in)?;
        let plain = !model.is_empty()
            && model.trim() == model
            && !model.chars().any(char::is_control)
            && model.chars().count() <= MAX_MODEL_CHARS;
        if !plain {
            return Err(SeatError::ModelName);
        }
        Ok(Self {
            provider,
            way_in,
            model: model.to_owned(),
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

    /// Whether an answer came from the chosen model, by the name the provider
    /// gave with it. When it did not, the provider changed something, and the
    /// agent goes back to Practice.
    #[must_use]
    pub fn answered_by(&self, name: &str) -> bool {
        self.model == name
    }
}

/// What the chooser may do with a trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trading {
    /// Take a trade that tested rules chose, or skip it.
    Start,
    /// Only stop or shrink one.
    HoldBack,
}

/// The AI chosen for each job. A job with none is not done by an AI.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seats {
    forecaster: Option<Seat>,
    chooser: Option<Seat>,
    reader: Option<Seat>,
}

impl Seats {
    /// The AI for a job.
    #[must_use]
    pub const fn get(&self, job: Job) -> Option<&Seat> {
        match job {
            Job::Forecaster => self.forecaster.as_ref(),
            Job::Chooser => self.chooser.as_ref(),
            Job::Reader => self.reader.as_ref(),
        }
    }

    /// Gives a job to an AI, or to none.
    pub fn set(&mut self, job: Job, seat: Option<Seat>) {
        match job {
            Job::Forecaster => self.forecaster = seat,
            Job::Chooser => self.chooser = seat,
            Job::Reader => self.reader = seat,
        }
    }

    /// Whether the chooser may start a trade by itself.
    #[must_use]
    pub fn trading(&self) -> Trading {
        match &self.chooser {
            Some(seat) if seat.provider == Provider::Local => Trading::Start,
            _ => Trading::HoldBack,
        }
    }

    /// The name of this exact set of choices, as 64 hexadecimal digits.
    #[must_use]
    pub fn version(&self) -> String {
        // Hashed as it is saved, so a rename in this file changes no version.
        let saved = serde_json::json!(self).to_string();
        let mut text = String::new();
        for byte in Sha256::digest(saved) {
            let _ = write!(text, "{byte:02x}");
        }
        text
    }
}
