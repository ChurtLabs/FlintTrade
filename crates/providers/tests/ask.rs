//! What is sent to each provider.

use flinttrade_providers::ask::{ProviderKey, Request, THINKING_ROOM, chat, models, remaining};
use flinttrade_providers::place::{Place, Speech};
use flinttrade_studio::api::{ChatMessage, ChatRequest, Role};
use serde_json::{Value, json};

const KEY: &str = "sk-pretend-0123456789";
const ALL: [Speech; 6] = [
    Speech::OpenAi,
    Speech::Claude,
    Speech::Gemini,
    Speech::Grok,
    Speech::OpenRouter,
    Speech::Alike,
];

fn key() -> ProviderKey {
    ProviderKey::parse(KEY).expect("key")
}

fn asked() -> ChatRequest {
    let message = |role, content: &str| ChatMessage {
        role,
        content: content.to_owned(),
    };
    let schema = json!({
        "type": "object",
        "properties": {
            "pattern": {"type": "object", "properties": {
                "reason": {"type": "string", "maxLength": 300},
            }, "required": ["reason"], "additionalProperties": false},
        },
        "required": ["pattern"],
        "additionalProperties": false,
    });
    ChatRequest {
        max_tokens: Some(220),
        ..ChatRequest::strict_json(
            "model-1".to_owned(),
            vec![
                message(Role::System, "The rules."),
                message(Role::User, "The question."),
            ],
            "choices",
            schema,
            0,
        )
    }
}

fn sent(speech: Speech) -> (Request, Value) {
    let place = Place::at(speech, "https://ai.example/v1/");
    let request = chat(&place, Some(&key()), &asked()).expect("request");
    let body = serde_json::from_str(request.body.as_deref().expect("body")).expect("json");
    (request, body)
}

fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    let mut all = request.headers.iter();
    all.find(|(key, _)| *key == name).map(|(_, v)| v.as_str())
}

#[test]
fn the_key_goes_in_a_header_and_nowhere_else() {
    for speech in ALL {
        let place = Place::at(speech, "https://ai.example/v1");
        let (question, _) = sent(speech);
        for request in [question, models(&place, Some(&key()))] {
            assert!(!request.url.contains(KEY), "{speech:?}");
            assert!(!request.body.as_deref().unwrap_or_default().contains(KEY));
            assert!(!format!("{request:?}").contains(KEY));
            let name = match speech {
                Speech::Claude => "x-api-key",
                Speech::Gemini => "x-goog-api-key",
                _ => "authorization",
            };
            assert!(header(&request, name).is_some_and(|value| value.ends_with(KEY)));
        }
    }
    assert!(!format!("{:?}", key()).contains("pretend"));
}

#[test]
fn each_provider_gets_its_own_form_of_the_question() {
    let most = 220 + THINKING_ROOM;
    let plain = json!({
        "type": "object",
        "properties": {
            "pattern": {"type": "object", "properties": {"reason": {"type": "string"}},
                "required": ["reason"], "additionalProperties": false},
        },
        "required": ["pattern"],
        "additionalProperties": false,
    });

    let (request, body) = sent(Speech::OpenAi);
    assert_eq!(request.url, "https://ai.example/v1/chat/completions");
    assert_eq!(body["max_completion_tokens"], most);
    assert_eq!(body["store"], false);
    assert_eq!(body["messages"][0]["content"], "The rules.");
    let form = &body["response_format"]["json_schema"];
    assert_eq!((&form["schema"], &form["strict"]), (&plain, &json!(true)));

    let (request, body) = sent(Speech::Claude);
    assert_eq!(request.url, "https://ai.example/v1/messages");
    assert_eq!(header(&request, "anthropic-version"), Some("2026-10-21"));
    assert_eq!(
        (&body["system"], &body["max_tokens"]),
        (&json!("The rules."), &json!(most))
    );
    assert_eq!(body["output_config"]["format"]["schema"], plain);

    let (request, body) = sent(Speech::Gemini);
    assert_eq!(
        request.url,
        "https://ai.example/v1/models/model-1:generateContent"
    );
    assert_eq!(body["systemInstruction"]["parts"][0]["text"], "The rules.");
    assert_eq!(body["contents"][0]["parts"][0]["text"], "The question.");
    let text = &body["generationConfig"]["responseFormat"]["text"];
    assert_eq!(
        (&text["mimeType"], &text["schema"]),
        (&json!("APPLICATION_JSON"), &plain)
    );

    let (_, body) = sent(Speech::Grok);
    assert_eq!(body["max_completion_tokens"], most);
    assert_eq!(body.get("store"), None);

    let (_, body) = sent(Speech::OpenRouter);
    let wanted = json!({"require_parameters": true, "data_collection": "deny"});
    assert_eq!(body["provider"], wanted);

    // A server that leaves the form out is told of it in words too.
    let (_, body) = sent(Speech::Alike);
    let rules = body["messages"][0]["content"].as_str().expect("rules");
    assert!(
        rules.starts_with("The rules.") && rules.contains("\"reason\""),
        "{rules}"
    );

    // Many models refuse these.
    for speech in ALL {
        let (_, body) = sent(speech);
        for left_out in ["temperature", "top_p", "top_k", "seed", "thinking", "tools"] {
            assert_eq!(body.get(left_out), None, "{speech:?} {left_out}");
        }
    }
}

#[test]
fn a_name_that_would_change_the_address_is_not_sent() {
    let place = Place::at(Speech::Gemini, "https://ai.example/v1beta");
    for name in ["../x", "a/b", "a?b", "", ".."] {
        let asked = ChatRequest {
            model: name.to_owned(),
            ..asked()
        };
        assert_eq!(chat(&place, Some(&key()), &asked), None, "{name}");
    }
}

#[test]
fn a_server_without_a_key_gets_none() {
    let place = Place::at(Speech::Alike, "http://127.0.0.1:11434/v1");
    assert!(models(&place, None).headers.is_empty());
    assert_eq!(remaining(&place, &key()), None);
    let router = Place::at(Speech::OpenRouter, "https://openrouter.ai/api/v1");
    let request = remaining(&router, &key()).expect("request");
    assert_eq!(request.url, "https://openrouter.ai/api/v1/key");
    assert_eq!(
        models(&router, None).url,
        "https://openrouter.ai/api/v1/models/user"
    );
}

#[test]
fn a_key_is_one_line_of_visible_text() {
    assert_eq!(
        ProviderKey::parse(" sk-pretend-01\n")
            .expect("key")
            .expose(),
        "sk-pretend-01"
    );
    for wrong in [
        "",
        "short",
        "two words here",
        "a\nbcdefghij",
        "ключ-ключ-ключ",
        &"k".repeat(501),
    ] {
        assert_eq!(ProviderKey::parse(wrong), None, "{wrong}");
    }
}
