//! The user's AI providers, through the running host, with pretend servers
//! in place of every provider.

mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flinttrade_host::agent_runs::{ChatHost, Picked, Unanswered};
use flinttrade_host::ai_models::{AiModels, FILE};
use flinttrade_host::prices::hub::SystemClock;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_models::jobs::Provider;
use flinttrade_providers::place::{Place, Speech};
use flinttrade_store::account::keep_vault_password;
use flinttrade_studio::api::{ChatMessage, ChatRequest, Role};
use flinttrade_view::ai_models::AiModels as Shown;
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

const KEY: &str = "sk-pretend-0123456789";

/// What the pretend provider does, and what it heard.
#[derive(Default)]
struct Pretend {
    heard: Vec<String>,
    /// Answered in place of a good answer.
    status: Option<u16>,
    /// The model it says answered, in place of the one asked.
    answers_as: Option<&'static str>,
    says: Option<&'static str>,
}

type Server = Arc<Mutex<Pretend>>;

fn good(speech: Speech, path: &str, heard: &str, server: &Pretend) -> Value {
    if !heard.starts_with("POST") {
        return match speech {
            Speech::Gemini => json!({"models": [
                {"name": "models/model-1", "supportedGenerationMethods": ["generateContent"]}]}),
            Speech::OpenRouter if path.ends_with("/key") => {
                json!({"data": {"limit_remaining": 4.5}})
            }
            Speech::OpenRouter => {
                json!({"data": [{"id": "model-1", "supported_parameters": ["structured_outputs"]}]})
            }
            _ => json!({"data": [{"id": "model-1"}, {"id": "small-4b"}]}),
        };
    }
    let model = server.answers_as.unwrap_or("model-1");
    let says = server
        .says
        .unwrap_or("{\"TEST\": {\"action\": \"HOLD\", \"reason\": \"A test.\"}}");
    match speech {
        Speech::Claude => json!({"model": model, "stop_reason": "end_turn",
            "content": [{"type": "text", "text": says}],
            "usage": {"input_tokens": 20, "output_tokens": 10}}),
        Speech::Gemini => json!({"modelVersion": model, "candidates": [
            {"finishReason": "STOP", "content": {"parts": [{"text": says}]}}]}),
        _ => json!({"model": model, "choices": [
            {"finish_reason": "stop", "message": {"role": "assistant", "content": says}}]}),
    }
}

async fn pretend(speech: Speech) -> (String, Server) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}/v1", listener.local_addr().expect("addr"));
    let server = Server::default();
    let shared = Arc::clone(&server);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut heard = Vec::new();
            let mut part = [0; 8192];
            loop {
                let count = stream.read(&mut part).await.unwrap_or(0);
                heard.extend_from_slice(&part[..count]);
                let text = String::from_utf8_lossy(&heard).to_lowercase();
                let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    let length = head.split("content-length: ").nth(1);
                    let length = length.and_then(|rest| rest.lines().next()?.parse().ok());
                    body.len() >= length.unwrap_or(0)
                });
                if count == 0 || whole {
                    break;
                }
            }
            let heard = String::from_utf8_lossy(&heard).into_owned();
            let (status, body) = {
                let mut server = shared.lock().expect("server");
                server.heard.push(heard.clone());
                let path = heard.split(' ').nth(1).unwrap_or_default();
                let body = match server.status {
                    Some(_) => json!({"error": {"message": format!("No {KEY}")}}),
                    None => good(speech, path, &heard, &server),
                };
                (server.status.unwrap_or(200), body.to_string())
            };
            let answer = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    (base, server)
}

/// Unsloth Studio with one chat model.
struct Studio;

impl ChatHost for Studio {
    fn models(&self) -> Result<Vec<String>, Unanswered> {
        Ok(vec!["studio-model".to_owned()])
    }

    fn chat(&self, asked: &ChatRequest, _: Duration) -> Result<String, Unanswered> {
        assert_eq!(asked.model, "studio-model");
        Ok("{\"TEST\": {\"action\": \"BUY\", \"reason\": \"Studio.\"}}".to_owned())
    }
}

struct Rig {
    addr: SocketAddr,
    dir: tempfile::TempDir,
    models: AiModels,
    _shutdown: watch::Sender<bool>,
}

async fn rig(places: Vec<(Provider, Speech, String)>) -> Rig {
    let dir = signed_in_workspace();
    keep_vault_password(dir.path(), "a long enough pretend password").expect("password");
    let places = move |provider| {
        let found = places.iter().find(|(one, ..)| *one == provider);
        found.map(|(_, speech, base)| Place::at(*speech, base))
    };
    let models = AiModels::new(
        dir.path(),
        Arc::new(Studio),
        Arc::new(places),
        Arc::new(SystemClock),
        tokio::runtime::Handle::current(),
    )
    .expect("models");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::alone(None).with_ai_models(models.clone());
    tokio::spawn(host.serve(listener, receiver));
    Rig {
        addr,
        dir,
        models,
        _shutdown: shutdown,
    }
}

impl Rig {
    async fn ask(&self, path: &str, body: &Value) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let method = if path.is_empty() { "GET" } else { "POST" };
        let path = format!("/v1/ai/models{path}");
        let headers = [("Authorization", bearer.as_str())];
        let (status, answer) = send(self.addr, method, &path, &headers, body).await;
        assert!(!answer.to_string().contains("pretend-0"), "{answer}");
        (status, answer)
    }

    async fn done(&self, path: &str, body: Value) -> Shown {
        let (status, answer) = self.ask(path, &body).await;
        assert_eq!(status, 200, "{path}: {answer}");
        serde_json::from_value(answer["data"].clone()).expect("the page")
    }

    async fn refused(&self, path: &str, body: Value) -> String {
        let (status, answer) = self.ask(path, &body).await;
        assert!(status >= 400, "{answer}");
        answer["message"].as_str().expect("why").to_owned()
    }

    async fn pick(&self, wanted: &'static str) -> Result<Picked, String> {
        let models = self.models.clone();
        tokio::task::spawn_blocking(move || models.pick(wanted))
            .await
            .expect("pick")
    }

    async fn chat(&self, picked: &Picked) -> Result<String, Unanswered> {
        let (models, picked) = (self.models.clone(), picked.clone());
        tokio::task::spawn_blocking(move || {
            let asked = question(&picked.model);
            models.chat_as(&picked, &asked, Duration::from_secs(5))
        })
        .await
        .expect("chat")
    }
}

fn question(model: &str) -> ChatRequest {
    let message = ChatMessage {
        role: Role::User,
        content: "What now?".to_owned(),
    };
    ChatRequest::strict_json(model.to_owned(), vec![message], "a", json!({}), 0)
}

fn job(job: &str, provider: &str, model: &str) -> Value {
    json!({"job": job, "provider": provider, "model": model})
}

#[tokio::test(flavor = "multi_thread")]
async fn every_cloud_provider_can_trade_once_its_warning_is_accepted() {
    for (provider, code, speech) in [
        (Provider::OpenAi, "open_ai", Speech::OpenAi),
        (Provider::Claude, "claude", Speech::Claude),
        (Provider::Gemini, "gemini", Speech::Gemini),
        (Provider::Grok, "grok", Speech::Grok),
        (Provider::OpenRouter, "open_router", Speech::OpenRouter),
    ] {
        let (base, server) = pretend(speech).await;
        let rig = rig(vec![(provider, speech, base)]).await;
        let page = rig
            .done("/connect", json!({"provider": code, "key": KEY}))
            .await;
        let row = page.providers.iter().find(|row| row.code == code);
        let row = row.expect("the provider");
        assert!(row.connected && row.has_key && row.needs_key, "{row:?}");

        let (_, list) = rig.ask("/list", &json!({"provider": code})).await;
        assert_eq!(list["data"]["models"][0]["id"], "model-1", "{list}");
        let left = &list["data"]["remaining_usd"];
        assert_eq!(left.as_f64(), (code == "open_router").then_some(4.5));

        let page = rig.done("/job", job("chooser", code, "model-1")).await;
        let chooser = page.chooser.expect("chooser");
        assert_eq!(
            (&*chooser.model, &*chooser.state),
            ("model-1", "warn_first")
        );
        let why = rig.pick("").await.expect_err("not accepted");
        assert!(why.contains("accept"), "{why}");

        let warning = row.warning.clone().expect("warning");
        let yes = json!({"provider": code, "code": warning.code, "read_on": warning.read_on});
        let page = rig.done("/accept", yes).await;
        assert_eq!(page.chooser.expect("chooser").state, "ready");
        let picked = rig.pick("").await.expect("picked");
        assert_eq!((&*picked.model, &*picked.provider), ("model-1", code));
        assert!(rig.chat(&picked).await.expect("answer").contains("HOLD"));

        let heard = server.lock().expect("server").heard.join("\n");
        assert!(heard.contains(KEY) && !heard.to_lowercase().contains("upstox"));
        let kept = std::fs::read_to_string(rig.dir.path().join(FILE)).expect("file");
        assert!(!kept.contains(KEY), "{kept}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_that_is_refused_is_not_kept() {
    let (base, server) = pretend(Speech::OpenAi).await;
    server.lock().expect("server").status = Some(401);
    let rig = rig(vec![(Provider::OpenAi, Speech::OpenAi, base)]).await;
    let connect = json!({"provider": "open_ai", "key": KEY});
    let why = rig.refused("/connect", connect).await;
    assert_eq!(why, "OpenAI: It refused the key.");
    let page = rig.done("", json!({})).await;
    assert!(page.providers.iter().all(|provider| !provider.connected));
    for (body, part) in [
        (json!({"provider": "open_ai"}), "needs your key"),
        (
            json!({"provider": "open_ai", "key": "a b"}),
            "look like a key",
        ),
        (json!({"provider": "copilot", "key": KEY}), "rules"),
        (json!({"provider": "nobody"}), "Name one"),
        (
            json!({"provider": "other", "key": KEY, "address": "http://127.0.0.1:1"}),
            "https",
        ),
        (
            json!({"provider": "own_server", "address": "http://8.8.8.8"}),
            "https",
        ),
    ] {
        let why = rig.refused("/connect", body).await;
        assert!(why.contains(part), "{why}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_model_or_provider_stops_new_answers() {
    let (base, server) = pretend(Speech::OpenAi).await;
    let (own, _) = pretend(Speech::Alike).await;
    let rig = rig(vec![(Provider::OpenAi, Speech::OpenAi, base)]).await;
    let connect = json!({"provider": "own_server", "address": own});
    rig.done("/connect", connect).await;
    rig.done("/job", job("chooser", "own_server", "model-1"))
        .await;
    let picked = rig
        .pick("")
        .await
        .expect("a model of one's own needs no warning");
    assert!(rig.pick("another").await.is_err());
    assert!(rig.chat(&picked).await.is_ok());

    // The user chooses another AI while the agent is at work.
    rig.done("/connect", json!({"provider": "open_ai", "key": KEY}))
        .await;
    let page = rig.done("/job", job("chooser", "open_ai", "model-1")).await;
    assert_eq!(rig.chat(&picked).await, Err(Unanswered::Because("changed")));
    let warning = page.providers.iter().find(|row| row.code == "open_ai");
    let warning = warning
        .and_then(|row| row.warning.clone())
        .expect("warning");
    let stale = json!({"provider": "open_ai", "code": warning.code, "read_on": "2020-01-01"});
    rig.refused("/accept", stale).await;
    let yes = json!({"provider": "open_ai", "code": warning.code, "read_on": warning.read_on});
    rig.done("/accept", yes).await;
    let picked = rig.pick("model-1").await.expect("picked");

    // The provider puts another model behind the name.
    server.lock().expect("server").answers_as = Some("model-2");
    let answer = rig.chat(&picked).await;
    assert_eq!(answer, Err(Unanswered::Because("another_model")));
    server.lock().expect("server").answers_as = None;
    server.lock().expect("server").status = Some(529);
    assert_eq!(rig.chat(&picked).await, Err(Unanswered::Because("busy")));
    server.lock().expect("server").status = None;
    assert!(rig.chat(&picked).await.is_ok());

    // Without its key it can't be asked.
    let page = rig
        .done("/disconnect", json!({"provider": "open_ai"}))
        .await;
    assert_eq!(page.chooser.expect("chooser").state, "no_key");
    assert_eq!(rig.chat(&picked).await, Err(Unanswered::Because("no_key")));

    // And back to Unsloth Studio, whatever it has loaded.
    let page = rig.done("/job", json!({"job": "chooser"})).await;
    assert_eq!(page.chooser, None);
    assert_eq!(rig.pick("").await.expect("picked").model, "studio-model");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_that_fails_its_test_gets_no_job() {
    let (own, server) = pretend(Speech::Alike).await;
    let rig = rig(Vec::new()).await;
    rig.done(
        "/connect",
        json!({"provider": "own_server", "address": own}),
    )
    .await;
    for says in ["I would hold.", "{\"TEST\": {\"action\": \"WAIT\"}}"] {
        server.lock().expect("server").says = Some(says);
        let why = rig
            .refused("/job", job("chooser", "own_server", "model-1"))
            .await;
        assert!(why.contains("in the form"), "{why}");
    }
    let page = rig.done("", json!({})).await;
    assert_eq!(page.chooser, None);
    let (_, list) = rig.ask("/list", &json!({"provider": "own_server"})).await;
    let small = &list["data"]["models"][1];
    assert_eq!(small["id"], "small-4b");
    assert!(small["fit"].is_string(), "it runs on this computer: {list}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_model_of_ones_own_reads_the_news() {
    let (base, _) = pretend(Speech::OpenAi).await;
    let (own, server) = pretend(Speech::Alike).await;
    let rig = rig(vec![(Provider::OpenAi, Speech::OpenAi, base)]).await;
    rig.done("/connect", json!({"provider": "open_ai", "key": KEY}))
        .await;
    let why = rig
        .refused("/job", job("reader", "open_ai", "model-1"))
        .await;
    assert!(why.contains("Upstox"), "{why}");
    let asked = json!({"rules": "Read.", "question": "The news.",
                       "schema": {"type": "object"}, "max_tokens": 500});
    rig.refused("/read", asked.clone()).await;

    rig.done(
        "/connect",
        json!({"provider": "own_server", "address": own}),
    )
    .await;
    rig.done("/job", job("reader", "own_server", "model-1"))
        .await;
    server.lock().expect("server").says = Some("{\"brief\": 1}");
    let (status, answer) = rig.ask("/read", &asked).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["data"]["text"], "{\"brief\": 1}");

    // Unsloth Studio's own models can have a job by name too.
    let page = rig
        .done("/job", job("reader", "local", "studio-model"))
        .await;
    assert_eq!(page.reader.expect("reader").state, "ready");
    let why = rig.refused("/job", job("reader", "local", "gone")).await;
    assert!(why.contains("not loaded"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_else_can_change_the_ai() {
    let rig = rig(Vec::new()).await;
    let (status, _) = send(rig.addr, "GET", "/v1/ai/models", &[], &json!({})).await;
    assert_eq!(status, 401);
    let bearer = format!("Bearer {}", session("practice", false, "desk"));
    let headers = [("Authorization", bearer.as_str()), ("X-API-Key", "any")];
    let (status, _) = send(rig.addr, "GET", "/v1/ai/models", &headers, &json!({})).await;
    assert_eq!(status, 403);

    // A broken file changes nothing and starts nothing.
    std::fs::write(rig.dir.path().join(FILE), "{").expect("write");
    rig.refused("/job", json!({"job": "chooser"})).await;
    assert!(rig.pick("").await.is_err());
}
