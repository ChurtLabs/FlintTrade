//! What a provider sent back.
//!
//! Only a whole answer counts. One that was refused, cut short or can't be
//! read is a [`Fault`], and the agent then opens nothing new.

use serde_json::Value;

use crate::place::Speech;

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The server could not be reached.
    NotReached,
    /// It took too long.
    TooSlow,
    /// The key was not taken.
    KeyRefused,
    /// The account has no credit left, or its spending limit is reached.
    NoCredit,
    /// There is no such model for this key.
    NoSuchModel,
    /// The model can't be asked this way: most often, it can't hold its
    /// answer to a form.
    NotAble,
    /// Too many questions at once, or the provider is overloaded.
    Busy,
    /// The model, or the provider's own filter, refused to answer.
    Refused,
    /// The answer was cut short.
    Cut,
    /// The answer can't be read.
    Unreadable,
}

impl Fault {
    /// Its name for the screen and the record.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotReached => "not_reached",
            Self::TooSlow => "too_slow",
            Self::KeyRefused => "key_refused",
            Self::NoCredit => "no_credit",
            Self::NoSuchModel => "no_such_model",
            Self::NotAble => "not_able",
            Self::Busy => "busy",
            Self::Refused => "refused",
            Self::Cut => "cut",
            Self::Unreadable => "unreadable",
        }
    }
}

/// A whole answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// What the model said.
    pub text: String,
    /// The model the provider says answered.
    pub model: String,
    /// The tokens it used, asked and answered, where it said so.
    pub tokens: Option<u64>,
}

/// The fault that `status` and its answer name; `None` for a success.
fn fault(status: u16, body: &[u8]) -> Option<Fault> {
    if (200..300).contains(&status) {
        return None;
    }
    let text = String::from_utf8_lossy(&body[..body.len().min(4_000)]).to_ascii_lowercase();
    Some(match status {
        // Gemini and some others answer a wrong key with 400.
        400 if text.contains("api key") || text.contains("api_key") => Fault::KeyRefused,
        401 | 403 => Fault::KeyRefused,
        402 => Fault::NoCredit,
        404 => Fault::NoSuchModel,
        429 if text.contains("insufficient_quota") || text.contains("billing") => Fault::NoCredit,
        408 | 409 | 425 | 429 | 500..=599 => Fault::Busy,
        _ => Fault::NotAble,
    })
}

fn read(status: u16, body: &[u8]) -> Result<Value, Fault> {
    match fault(status, body) {
        Some(fault) => Err(fault),
        None => serde_json::from_slice(body).map_err(|_| Fault::Unreadable),
    }
}

fn text<'a>(from: &'a Value, key: &str) -> Option<&'a str> {
    from.get(key).and_then(Value::as_str)
}

/// Parts of the names of models that don't chat.
const NOT_CHAT: [&str; 14] = [
    "embed",
    "whisper",
    "tts",
    "dall-e",
    "image",
    "audio",
    "realtime",
    "transcribe",
    "moderation",
    "sora",
    "davinci",
    "babbage",
    "video",
    "imagine",
];

/// The names of the chat models in a list, in the order of the alphabet.
///
/// # Errors
///
/// [`Fault`].
pub fn models(speech: Speech, status: u16, body: &[u8]) -> Result<Vec<String>, Fault> {
    let list = read(status, body)?;
    let (rows, name) = match speech {
        Speech::Gemini => ("models", "name"),
        _ => ("data", "id"),
    };
    let rows = list
        .get(rows)
        .and_then(Value::as_array)
        .ok_or(Fault::Unreadable)?;
    let names = |row: &Value, key: &str, wanted: &str| {
        row.get(key)
            .and_then(Value::as_array)
            .is_some_and(|all| all.iter().any(|one| one == wanted))
    };
    let mut models: Vec<String> = rows
        .iter()
        .filter(|row| match speech {
            Speech::Gemini => names(row, "supportedGenerationMethods", "generateContent"),
            Speech::OpenRouter => names(row, "supported_parameters", "structured_outputs"),
            _ => true,
        })
        .filter_map(|row| text(row, name))
        .map(|name| name.strip_prefix("models/").unwrap_or(name))
        .filter(|name| !NOT_CHAT.iter().any(|part| name.contains(part)))
        .map(str::to_owned)
        .collect();
    models.sort();
    models.dedup();
    Ok(models)
}

/// What is left of an OpenRouter key's own spending limit, in US dollars;
/// `None` when the key has no limit or the answer can't be read.
#[must_use]
pub fn remaining(status: u16, body: &[u8]) -> Option<f64> {
    read(status, body)
        .ok()?
        .get("data")?
        .get("limit_remaining")?
        .as_f64()
        .filter(|left| left.is_finite())
}

/// The whole answer to one question.
///
/// # Errors
///
/// [`Fault`].
pub fn chat(speech: Speech, status: u16, body: &[u8]) -> Result<Reply, Fault> {
    let answer = read(status, body)?;
    let (said, model, tokens) = match speech {
        Speech::Claude => claude(&answer)?,
        Speech::Gemini => gemini(&answer)?,
        _ => openai(&answer)?,
    };
    if said.trim().is_empty() {
        return Err(Fault::Unreadable);
    }
    Ok(Reply {
        text: said,
        model: model.ok_or(Fault::Unreadable)?.to_owned(),
        tokens,
    })
}

type Read<'a> = (String, Option<&'a str>, Option<u64>);

fn count(usage: Option<&Value>, keys: &[&str]) -> Option<u64> {
    let usage = usage?;
    let found: Vec<u64> = keys
        .iter()
        .filter_map(|key| usage.get(key).and_then(Value::as_u64))
        .collect();
    (!found.is_empty()).then(|| found.iter().sum())
}

fn openai(answer: &Value) -> Result<Read<'_>, Fault> {
    // OpenRouter can answer 200 with the fault of the host it asked.
    if let Some(error) = answer.get("error").filter(|error| !error.is_null()) {
        let status = error.get("code").and_then(Value::as_u64);
        let status = status.and_then(|code| u16::try_from(code).ok());
        return Err(fault(status.unwrap_or(500), b"").unwrap_or(Fault::Busy));
    }
    let choice = answer
        .get("choices")
        .and_then(|choices| choices.get(0))
        .ok_or(Fault::Unreadable)?;
    let message = choice.get("message").ok_or(Fault::Unreadable)?;
    if text(message, "refusal").is_some_and(|refusal| !refusal.is_empty()) {
        return Err(Fault::Refused);
    }
    match text(choice, "finish_reason") {
        Some("stop") => {}
        Some("length") => return Err(Fault::Cut),
        Some("content_filter") => return Err(Fault::Refused),
        _ => return Err(Fault::Unreadable),
    }
    Ok((
        text(message, "content").unwrap_or_default().to_owned(),
        text(answer, "model"),
        count(answer.get("usage"), &["prompt_tokens", "completion_tokens"]),
    ))
}

fn claude(answer: &Value) -> Result<Read<'_>, Fault> {
    match text(answer, "stop_reason") {
        Some("end_turn") => {}
        Some("max_tokens" | "model_context_window_exceeded") => return Err(Fault::Cut),
        Some("refusal") => return Err(Fault::Refused),
        // `schema_enforcement_failed` among them: what it holds does not
        // follow the form.
        _ => return Err(Fault::Unreadable),
    }
    let blocks = answer
        .get("content")
        .and_then(Value::as_array)
        .ok_or(Fault::Unreadable)?;
    let said = blocks
        .iter()
        .filter(|block| text(block, "type") == Some("text"))
        .filter_map(|block| text(block, "text"))
        .collect();
    Ok((
        said,
        text(answer, "model"),
        count(answer.get("usage"), &["input_tokens", "output_tokens"]),
    ))
}

fn gemini(answer: &Value) -> Result<Read<'_>, Fault> {
    let Some(candidate) = answer.get("candidates").and_then(|all| all.get(0)) else {
        let blocked = answer
            .get("promptFeedback")
            .and_then(|feedback| text(feedback, "blockReason"));
        return Err(blocked.map_or(Fault::Unreadable, |_| Fault::Refused));
    };
    match text(candidate, "finishReason") {
        Some("STOP") => {}
        Some("MAX_TOKENS") => return Err(Fault::Cut),
        Some(
            "SAFETY" | "RECITATION" | "LANGUAGE" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII",
        ) => return Err(Fault::Refused),
        _ => return Err(Fault::Unreadable),
    }
    let parts = candidate
        .get("content")
        .and_then(|content| content.get("parts"))
        .and_then(Value::as_array)
        .ok_or(Fault::Unreadable)?;
    let said = parts
        .iter()
        .filter(|part| part.get("thought") != Some(&Value::Bool(true)))
        .filter_map(|part| text(part, "text"))
        .collect();
    Ok((
        said,
        text(answer, "modelVersion"),
        count(answer.get("usageMetadata"), &["totalTokenCount"]),
    ))
}
