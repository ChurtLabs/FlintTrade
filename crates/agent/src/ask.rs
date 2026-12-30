//! Questions for a model that answers in text: an LLM or a decision model,
//! in the cloud or on the user's computer.
//!
//! This crate only writes the question and reads the answer. The caller sends
//! it with the user's key or to Unsloth Studio, and shows the user what
//! leaves the computer. A question never holds a key or an account number.

use serde::de::DeserializeOwned;

/// The longest answer read, in bytes.
const MAX_ANSWER: usize = 64 * 1024;

/// One question. The answer must be JSON that fits `schema`.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    /// A short name for the schema.
    pub name: &'static str,
    /// What the model is told to do. FlintTrade's own words only.
    pub system: String,
    /// The facts, as JSON. Text from outside is only ever here, inside
    /// strings.
    pub user: String,
    /// The JSON schema of the answer.
    pub schema: serde_json::Value,
}

/// Why an answer was not used. The trade is then skipped, or the day has no
/// brief.
#[derive(Debug, thiserror::Error)]
pub enum AskError {
    /// It is far longer than any answer.
    #[error("the answer is too long")]
    TooLong,
    /// It is not the JSON asked for.
    #[error("the answer is not the JSON asked for: {0}")]
    Shape(#[from] serde_json::Error),
    /// It is, but it makes no sense.
    #[error("the answer makes no sense: {0}")]
    Nonsense(&'static str),
}

pub(crate) fn read<T: DeserializeOwned>(text: &str) -> Result<T, AskError> {
    if text.len() > MAX_ANSWER {
        return Err(AskError::TooLong);
    }
    Ok(serde_json::from_str(text.trim())?)
}
