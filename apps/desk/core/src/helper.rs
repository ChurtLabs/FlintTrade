//! What is asked of the engine for the AI that helps: its notes, the
//! documents and the questions.

use flinttrade_view::ai_models::{AiAnswer, AiModels, AiSeat};
use flinttrade_view::engine::route;
use flinttrade_view::helper::{AiDocuments, AiMemory, AiPassage, AiTo, HelpQuestion};
use serde_json::{Value, json};

use crate::engine::client::{Client, LinkError, Local, Session};

/// The longest answer, in tokens; a model that thinks first needs room for
/// that as well.
const LONGEST_ANSWER: u32 = 8_192;

/// What every question is put together with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Standing {
    /// The AI that would answer; none for Unsloth Studio's loaded model.
    pub seat: Option<AiSeat>,
    /// Whether that AI runs at the person's own place.
    pub own: bool,
    /// What the AIs remember.
    pub memory: AiMemory,
}

/// Reads who would answer and what it remembers.
///
/// # Errors
///
/// As every read's.
pub fn standing(client: &Client, session: &Session) -> Result<Local<Standing>, LinkError> {
    let all = match client.local::<AiModels>(session, route::AI_MODELS, None)? {
        Local::Told(all) => all,
        other => return Ok(other.map(|_| Standing::default())),
    };
    let memory = client.local::<AiMemory>(session, route::AI_MEMORY, None)?;
    let own = all.helper.as_ref().is_none_or(|seat| {
        let mut providers = all.providers.iter();
        providers.any(|one| one.code == seat.provider && one.own)
    });
    Ok(memory.map(|memory| Standing {
        seat: all.helper,
        own,
        memory,
    }))
}

/// Sends `question`, which the person read, to the AI they were shown.
///
/// # Errors
///
/// As every read's. An answer can take minutes.
pub fn send(
    client: &Client,
    session: &Session,
    question: &HelpQuestion,
    to: &AiTo,
) -> Result<Local<AiAnswer>, LinkError> {
    let body = json!({
        "rules": question.rules,
        "question": question.question,
        "schema": question.schema,
        "max_tokens": LONGEST_ANSWER,
        "to": to,
    });
    post(client, session, route::AI_HELP, &body)
}

fn post<T: serde::de::DeserializeOwned>(
    client: &Client,
    session: &Session,
    path: &str,
    body: &Value,
) -> Result<Local<T>, LinkError> {
    client.local(session, path, Some(body.to_string().as_bytes()))
}

/// A change of what the AIs remember; with none it is only read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteAct {
    /// Reads.
    Read,
    /// Adds a note.
    Add {
        /// What it says.
        text: String,
        /// Whether its words were an AI's.
        from_ai: bool,
    },
    /// Forgets one.
    Forget(u64),
}

/// Does `act` and reads what is remembered then.
///
/// # Errors
///
/// As every read's.
pub fn memory(
    client: &Client,
    session: &Session,
    act: &NoteAct,
) -> Result<Local<AiMemory>, LinkError> {
    match act {
        NoteAct::Read => client.local(session, route::AI_MEMORY, None),
        NoteAct::Add { text, from_ai } => {
            let body = json!({"text": text, "from_ai": from_ai});
            post(client, session, route::AI_MEMORY_ADD, &body)
        }
        NoteAct::Forget(id) => post(client, session, route::AI_MEMORY_FORGET, &json!({"id": id})),
    }
}

/// A change of the documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentAct {
    /// Reads the list.
    Read,
    /// Keeps a copy.
    Add {
        /// Its file's name.
        name: String,
        /// Its text.
        text: String,
    },
    /// Removes the copy.
    Remove(String),
}

/// Does `act` and reads the list then.
///
/// # Errors
///
/// As every read's.
pub fn documents(
    client: &Client,
    session: &Session,
    act: &DocumentAct,
) -> Result<Local<AiDocuments>, LinkError> {
    match act {
        DocumentAct::Read => client.local(session, route::AI_DOCUMENTS, None),
        DocumentAct::Add { name, text } => {
            let body = json!({"name": name, "text": text});
            post(client, session, route::AI_DOCUMENTS_ADD, &body)
        }
        DocumentAct::Remove(id) => post(
            client,
            session,
            route::AI_DOCUMENTS_REMOVE,
            &json!({"id": id}),
        ),
    }
}

/// The passages that fit `question`, found on this computer.
///
/// # Errors
///
/// As every read's.
pub fn search(
    client: &Client,
    session: &Session,
    question: &str,
) -> Result<Local<Vec<AiPassage>>, LinkError> {
    let body = json!({"question": question});
    post(client, session, route::AI_DOCUMENTS_SEARCH, &body)
}
