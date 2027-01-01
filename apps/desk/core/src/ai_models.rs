//! Settings, AI models: what is asked of the engine's AI models route, and
//! what is worked out from its answers for the page.

use flinttrade_view::ai_models::{AiAnswer, AiModel, AiModelList, AiModels};
use flinttrade_view::brief::BriefQuestion;
use flinttrade_view::engine::route;
use flinttrade_view::helper::AiMemory;

use crate::engine::client::{Client, LinkError, Local, Session};
use crate::helper::{self, NoteAct};
use crate::upkeep::Act;

/// The act that lists a provider's models; every other answers with how
/// everything stands then.
pub const LIST: &str = "list";
/// The most models shown at once.
pub const MOST_SHOWN: usize = 40;

/// An answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    /// How everything stands.
    All(Box<AiModels>),
    /// The same, with what the AIs remember where the engine told it.
    Page(Box<AiModels>, Option<AiMemory>),
    /// What the AIs remember.
    Memory(AiMemory),
    /// One provider's models.
    List(AiModelList),
}

/// Does `act`, or with none only reads.
///
/// # Errors
///
/// As every read's. A test of a model can take minutes.
pub fn ask(
    client: &Client,
    session: &Session,
    act: Option<&Act>,
) -> Result<Local<Told>, LinkError> {
    let Some(act) = act else {
        let all = client.local::<AiModels>(session, route::AI_MODELS, None)?;
        let memory = match helper::memory(client, session, &NoteAct::Read) {
            Ok(Local::Told(memory)) => Some(memory),
            _ => None,
        };
        return Ok(all.map(|all| Told::Page(Box::new(all), memory)));
    };
    let path = format!("{}/{}", route::AI_MODELS, act.name);
    let body = Some(act.body.as_slice());
    if act.name == LIST {
        return Ok(client.local(session, &path, body)?.map(Told::List));
    }
    let all = client.local::<AiModels>(session, &path, body)?;
    Ok(all.map(|all| Told::All(Box::new(all))))
}

/// The most a brief may be, in tokens; a model that thinks first needs room
/// for that as well.
const LONGEST_BRIEF: u32 = 8_192;

/// Hands the brief's `question` to the AI the person chose for the news.
///
/// # Errors
///
/// As every read's. An answer can take minutes.
pub fn read_news(
    client: &Client,
    session: &Session,
    question: &BriefQuestion,
) -> Result<Local<AiAnswer>, LinkError> {
    let body = serde_json::json!({
        "rules": question.system,
        "question": question.user,
        "schema": question.schema,
        "max_tokens": LONGEST_BRIEF,
    });
    client.local(session, route::AI_READ, Some(body.to_string().as_bytes()))
}

/// The models whose names hold every word typed, at most [`MOST_SHOWN`],
/// and how many there are in all.
#[must_use]
pub fn found<'a>(models: &'a [AiModel], typed: &str) -> (Vec<&'a AiModel>, usize) {
    let typed = typed.to_lowercase();
    let all = models.iter().filter(|model| {
        let name = model.id.to_lowercase();
        typed.split_whitespace().all(|word| name.contains(word))
    });
    let all: Vec<&AiModel> = all.collect();
    let count = all.len();
    (all.into_iter().take(MOST_SHOWN).collect(), count)
}

/// Whether `rules` is a provider's page that the desk may open: an encrypted
/// one, whole and plain.
#[must_use]
pub fn may_open(rules: &str) -> bool {
    rules
        .strip_prefix("https://")
        .is_some_and(|rest| rest.contains('.'))
        && rules
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '<' | '>' | '\\' | '`'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_is_narrowed_by_every_word_typed() {
        let models: Vec<AiModel> = (0..60)
            .map(|n| AiModel {
                id: format!("maker/Small-{n}b"),
                fit: None,
            })
            .collect();
        let (shown, all) = found(&models, "");
        assert_eq!((shown.len(), all), (MOST_SHOWN, 60));
        let (shown, all) = found(&models, "small  -7B");
        assert_eq!((shown[0].id.as_str(), all), ("maker/Small-7b", 1));
        assert_eq!(found(&models, "large").1, 0);
    }

    #[test]
    fn only_an_encrypted_page_is_opened() {
        assert!(may_open("https://example.com/rules"));
        for wrong in [
            "",
            "http://example.com",
            "file:///etc/x",
            "https://a.b/\" x",
        ] {
            assert!(!may_open(wrong), "{wrong}");
        }
    }
}
