//! The requests: a list of models, and one question.
//!
//! The key is only ever in a header, never in an address or a body. No
//! request carries an account number, a broker's name or a tool, and none
//! asks for more than one answer.

use std::fmt;

use flinttrade_studio::api::{ChatRequest, ResponseFormat, Role};
use serde_json::{Map, Value, json};

use crate::place::{Place, Speech};

/// What a model that thinks first may use for it, in tokens, on top of the
/// answer. Most providers count both against one limit, and an answer cut
/// short is no answer.
pub const THINKING_ROOM: u32 = 8_000;

/// The dated form of Anthropic's messages this crate writes.
const CLAUDE_VERSION: &str = "2026-10-21";

/// Limits on a text or a number that some providers refuse in a schema. The
/// answer is checked again here in any case.
const LEFT_OUT: [&str; 8] = [
    "maxLength",
    "minLength",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "pattern",
];

/// The user's key at one provider. It never prints, and its text is wiped
/// when it is dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderKey(String);

impl ProviderKey {
    /// The key in `text`, without the space around it: one line of 8 to 500
    /// visible ASCII characters, or `None`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let fits = (8..=500).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic());
        fits.then(|| Self(text.to_owned()))
    }

    /// The key itself, to keep it encrypted or to send it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ProviderKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProviderKey(..)")
    }
}

impl Drop for ProviderKey {
    fn drop(&mut self) {
        // Best effort, in place: zeroes are valid text.
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

/// One request to send. Its headers hold the key, so it does not print them.
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    /// Where to.
    pub url: String,
    /// Names in lower case. Each value is secret.
    pub headers: Vec<(&'static str, String)>,
    /// The JSON to post; a `GET` when there is none.
    pub body: Option<String>,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

fn headers(speech: Speech, key: Option<&ProviderKey>) -> Vec<(&'static str, String)> {
    let mut headers = Vec::new();
    if let Some(key) = key {
        let key = key.expose();
        headers.push(match speech {
            Speech::Claude => ("x-api-key", key.to_owned()),
            Speech::Gemini => ("x-goog-api-key", key.to_owned()),
            _ => ("authorization", format!("Bearer {key}")),
        });
    }
    if speech == Speech::Claude {
        headers.push(("anthropic-version", CLAUDE_VERSION.to_owned()));
    }
    headers
}

/// Asks which models the key may use.
#[must_use]
pub fn models(place: &Place, key: Option<&ProviderKey>) -> Request {
    let list = match place.speech() {
        Speech::Claude => "models?limit=1000",
        Speech::Gemini => "models?pageSize=1000",
        // The ones this key may use; the plain list needs no key at all.
        Speech::OpenRouter => "models/user",
        _ => "models",
    };
    Request {
        url: format!("{}/{list}", place.base()),
        headers: headers(place.speech(), key),
        body: None,
    }
}

/// Asks OpenRouter what is left of the key's own spending limit; `None` for
/// a provider that has no such answer.
#[must_use]
pub fn remaining(place: &Place, key: &ProviderKey) -> Option<Request> {
    (place.speech() == Speech::OpenRouter).then(|| Request {
        url: format!("{}/key", place.base()),
        headers: headers(place.speech(), Some(key)),
        body: None,
    })
}

/// `schema` without what [`LEFT_OUT`] names. A property may bear one of
/// those names, so a list of properties is gone through by its values.
fn plain(schema: &Value) -> Value {
    let Value::Object(schema) = schema else {
        return schema.clone();
    };
    let kept = schema
        .iter()
        .filter(|(name, _)| !LEFT_OUT.contains(&name.as_str()))
        .map(|(name, part)| {
            let part = match (name.as_str(), part) {
                ("properties", Value::Object(all)) => Value::Object(
                    all.iter()
                        .map(|(name, one)| (name.clone(), plain(one)))
                        .collect::<Map<_, _>>(),
                ),
                ("items", one) => plain(one),
                _ => part.clone(),
            };
            (name.clone(), part)
        });
    Value::Object(kept.collect())
}

/// Whether a model's name can stand in an address, which Gemini's does.
fn stands_in_a_path(model: &str) -> bool {
    !model.is_empty()
        && !model.starts_with('.')
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

/// Puts `asked` to the model it names. `None` when that name can't be sent.
///
/// A model in the cloud gets no temperature or seed: many refuse them.
#[must_use]
pub fn chat(place: &Place, key: Option<&ProviderKey>, asked: &ChatRequest) -> Option<Request> {
    let speech = place.speech();
    let said = |system: bool| -> Vec<&str> {
        asked
            .messages
            .iter()
            .filter(|message| (message.role == Role::System) == system)
            .map(|message| message.content.as_str())
            .collect()
    };
    let (rules, question) = (said(true).join("\n\n"), said(false).join("\n\n"));
    let schema = match &asked.response_format {
        Some(ResponseFormat::JsonSchema { json_schema }) => {
            Some((&json_schema.name, plain(&json_schema.schema)))
        }
        _ => None,
    };
    let most = asked.max_tokens.unwrap_or(2_000) + THINKING_ROOM;
    let model = &asked.model;
    let (path, body) = match speech {
        Speech::Claude => {
            // No `fallbacks`: another model's answer is not the one the user
            // chose, so a refusal stays one.
            let mut body = json!({
                "model": model,
                "max_tokens": most,
                "system": rules,
                "messages": [{"role": "user", "content": question}],
            });
            if let Some((_, schema)) = schema {
                body["output_config"] =
                    json!({"format": {"type": "json_schema", "schema": schema}});
            }
            ("messages".to_owned(), body)
        }
        Speech::Gemini => {
            if !stands_in_a_path(model) {
                return None;
            }
            let mut settings = json!({"maxOutputTokens": most});
            if let Some((_, schema)) = schema {
                settings["responseFormat"] =
                    json!({"text": {"mimeType": "APPLICATION_JSON", "schema": schema}});
            }
            let body = json!({
                "systemInstruction": {"parts": [{"text": rules}]},
                "contents": [{"role": "user", "parts": [{"text": question}]}],
                "generationConfig": settings,
            });
            (format!("models/{model}:generateContent"), body)
        }
        Speech::OpenAi | Speech::Grok | Speech::OpenRouter | Speech::Alike => {
            let mut rules = rules;
            // Some of these leave the schema out without saying so.
            if let (Speech::Alike, Some((_, schema))) = (speech, &schema) {
                rules = format!(
                    "{rules}\n\nAnswer with one JSON object and nothing else. It must follow this JSON schema: {schema}"
                );
            }
            let mut body = json!({
                "model": model,
                "messages": [
                    {"role": "system", "content": rules},
                    {"role": "user", "content": question},
                ],
            });
            let limit = match speech {
                Speech::OpenAi | Speech::Grok => "max_completion_tokens",
                _ => "max_tokens",
            };
            body[limit] = json!(most);
            if let Some((name, schema)) = schema {
                body["response_format"] = json!({
                    "type": "json_schema",
                    "json_schema": {"name": name, "schema": schema, "strict": true},
                });
            }
            match speech {
                // Not kept at OpenAI.
                Speech::OpenAi => body["store"] = json!(false),
                // Only to a host that follows the schema and does not keep
                // what it is sent.
                Speech::OpenRouter => {
                    body["provider"] =
                        json!({"require_parameters": true, "data_collection": "deny"});
                }
                _ => {}
            }
            ("chat/completions".to_owned(), body)
        }
    };
    Some(Request {
        url: format!("{}/{path}", place.base()),
        headers: headers(speech, key),
        body: Some(body.to_string()),
    })
}
