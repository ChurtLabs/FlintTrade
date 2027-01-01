//! What is made of each provider's answers.

use flinttrade_providers::answer::{Fault, Reply, chat, models, remaining};
use flinttrade_providers::place::Speech;
use serde_json::{Value, json};

fn read(speech: Speech, body: &Value) -> Result<Reply, Fault> {
    chat(speech, 200, body.to_string().as_bytes())
}

fn reply(text: &str) -> Result<Reply, Fault> {
    Ok(Reply {
        text: text.to_owned(),
        model: "model-1".to_owned(),
        tokens: Some(30),
    })
}

#[test]
fn an_openai_answer_counts_only_when_it_is_whole() {
    let answer = |reason: &str, message: Value| {
        json!({"model": "model-1", "choices": [{"finish_reason": reason, "message": message}],
               "usage": {"prompt_tokens": 20, "completion_tokens": 10, "total_tokens": 30}})
    };
    let whole = json!({"content": "{}", "refusal": null});
    for speech in [
        Speech::OpenAi,
        Speech::Grok,
        Speech::OpenRouter,
        Speech::Alike,
    ] {
        assert_eq!(read(speech, &answer("stop", whole.clone())), reply("{}"));
    }
    let read = |body: &Value| read(Speech::OpenAi, body);
    assert_eq!(read(&answer("length", whole.clone())), Err(Fault::Cut));
    assert_eq!(read(&answer("content_filter", whole)), Err(Fault::Refused));
    let refused = json!({"content": null, "refusal": "I can't help with that."});
    assert_eq!(read(&answer("stop", refused)), Err(Fault::Refused));
    let empty = json!({"content": " "});
    assert_eq!(read(&answer("stop", empty)), Err(Fault::Unreadable));
    assert_eq!(read(&json!({})), Err(Fault::Unreadable));
    assert_eq!(read(&json!({"error": {"code": 402}})), Err(Fault::NoCredit));
    assert_eq!(read(&json!({"error": {"message": "?"}})), Err(Fault::Busy));
}

#[test]
fn a_claude_answer_leaves_its_thinking_out() {
    let answer = |reason: &str| {
        json!({"model": "model-1", "stop_reason": reason, "usage": {"input_tokens": 20, "output_tokens": 10},
               "content": [{"type": "thinking", "thinking": "Hm."}, {"type": "text", "text": "{}"}]})
    };
    let read = |reason| read(Speech::Claude, &answer(reason));
    assert_eq!(read("end_turn"), reply("{}"));
    assert_eq!(read("max_tokens"), Err(Fault::Cut));
    assert_eq!(read("refusal"), Err(Fault::Refused));
    assert_eq!(read("schema_enforcement_failed"), Err(Fault::Unreadable));
}

#[test]
fn a_gemini_answer_leaves_its_thoughts_out() {
    let answer = |reason: &str| {
        json!({"modelVersion": "model-1", "usageMetadata": {"totalTokenCount": 30},
               "candidates": [{"finishReason": reason, "content": {"parts": [
                   {"text": "Hm.", "thought": true}, {"text": "{}"}]}}]})
    };
    let read = |body: &Value| read(Speech::Gemini, body);
    assert_eq!(read(&answer("STOP")), reply("{}"));
    assert_eq!(read(&answer("MAX_TOKENS")), Err(Fault::Cut));
    assert_eq!(read(&answer("SAFETY")), Err(Fault::Refused));
    let blocked = json!({"promptFeedback": {"blockReason": "OTHER"}});
    assert_eq!(read(&blocked), Err(Fault::Refused));
}

#[test]
fn a_refused_request_says_what_the_user_can_do() {
    for (status, body, fault) in [
        (
            400,
            "API key not valid. Please pass a valid API key.",
            Fault::KeyRefused,
        ),
        (400, "response_format is not supported", Fault::NotAble),
        (401, "", Fault::KeyRefused),
        (402, "", Fault::NoCredit),
        (404, "", Fault::NoSuchModel),
        (429, "insufficient_quota", Fault::NoCredit),
        (429, "slow down", Fault::Busy),
        (529, "", Fault::Busy),
    ] {
        assert_eq!(
            chat(Speech::OpenAi, status, body.as_bytes()),
            Err(fault),
            "{status} {body}"
        );
        assert_eq!(models(Speech::OpenAi, status, body.as_bytes()), Err(fault));
    }
}

#[test]
fn only_models_that_can_answer_are_listed() {
    let list = |speech, body: Value| models(speech, 200, body.to_string().as_bytes());
    let openai = json!({"data": [{"id": "gpt-b"}, {"id": "gpt-a"}, {"id": "text-embedding-3"},
                                 {"id": "gpt-realtime"}, {"id": "gpt-a"}]});
    let names = |names: &[&str]| Ok(names.iter().map(|name| (*name).to_owned()).collect());
    assert_eq!(list(Speech::OpenAi, openai), names(&["gpt-a", "gpt-b"]));
    let gemini = json!({"models": [
        {"name": "models/gemini-a", "supportedGenerationMethods": ["generateContent"]},
        {"name": "models/gemini-b", "supportedGenerationMethods": ["countTokens"]}]});
    assert_eq!(list(Speech::Gemini, gemini), names(&["gemini-a"]));
    let router = json!({"data": [
        {"id": "a/one", "supported_parameters": ["structured_outputs"]},
        {"id": "a/two", "supported_parameters": ["tools"]}]});
    assert_eq!(list(Speech::OpenRouter, router), names(&["a/one"]));
    assert_eq!(list(Speech::OpenAi, json!([])), Err(Fault::Unreadable));
}

#[test]
fn a_keys_own_limit_is_read_when_it_has_one() {
    let left = |body: &str| remaining(200, body.as_bytes());
    assert_eq!(left("{\"data\": {\"limit_remaining\": 4.5}}"), Some(4.5));
    assert_eq!(left("{\"data\": {\"limit_remaining\": null}}"), None);
    assert_eq!(remaining(401, b"{}"), None);
}
