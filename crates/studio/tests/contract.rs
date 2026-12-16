//! Contract tests: every pinned route's request and answer, against the
//! fixtures written from the pinned Unsloth source (see `fixtures/README.md`).

use flinttrade_studio::api::{
    ChatCompletion, ChatMessage, ChatRequest, FinishReason, Health, InferenceStatus, Liveness,
    LoadRequest, LoadResponse, ModelList, Role, StartStatus, StopRequest, TrainingJobResponse,
    TrainingPhase, TrainingStartRequest, TrainingStatus, TrainingType,
};
use flinttrade_studio::client::{AnswerError, BuildRefused, Client, Method, Route, read};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::launch::StudioAddress;
use flinttrade_studio::sse::{StreamEvent, StreamReader, answer_text};
use serde_json::{Value, json};

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn client() -> Client {
    Client::new(StudioAddress::local(5120).unwrap())
}

fn inference_key() -> ApiKey {
    ApiKey::new("sk-unsloth-inferencekey01".to_owned(), Access::Inference).unwrap()
}

fn full_key() -> ApiKey {
    ApiKey::new("sk-unsloth-fullkey01".to_owned(), Access::Full).unwrap()
}

fn body(json: &Option<Vec<u8>>) -> Value {
    serde_json::from_slice(json.as_deref().unwrap()).unwrap()
}

fn header<'a>(headers: &'a [(&'static str, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.as_str())
}

#[test]
fn liveness_tells_studio_from_another_program() {
    let request = client().liveness();
    assert_eq!(request.method, Method::Get);
    assert_eq!(request.url, "http://127.0.0.1:5120/api/liveness");
    assert_eq!(header(&request.headers, "Authorization"), None);

    let live: Liveness = read(200, &fixture("liveness.json")).unwrap();
    assert!(live.is_live_studio());
    assert_eq!(live.desktop_protocol_version, Some(1));
    let other: Liveness = read(200, &fixture("liveness_other.json")).unwrap();
    assert!(!other.is_live_studio());
}

#[test]
fn health_says_whether_studio_can_train() {
    let request = client().health(&inference_key()).unwrap();
    assert_eq!(
        header(&request.headers, "Authorization"),
        Some("Bearer sk-unsloth-inferencekey01")
    );
    let health: Health = read(200, &fixture("health.json")).unwrap();
    assert_eq!(health.status, "healthy");
    assert!(health.chat_only);
}

#[test]
fn the_model_list_reads() {
    let request = client().models(&inference_key()).unwrap();
    assert_eq!(request.url, "http://127.0.0.1:5120/v1/models");
    let list: ModelList = read(200, &fixture("models.json")).unwrap();
    assert_eq!(list.data.len(), 2);
    assert!(list.data[0].loaded);
    assert_eq!(list.data[0].quant.as_deref(), Some("Q4_K_M"));
    assert!(!list.data[1].loaded);
}

fn chat(stream: bool) -> ChatRequest {
    ChatRequest {
        model: "unsloth/Qwen3-4B-Instruct-2507-GGUF".to_owned(),
        messages: vec![
            ChatMessage {
                role: Role::System,
                content: "You explain the option chain. You never place orders.".to_owned(),
            },
            ChatMessage {
                role: Role::User,
                content: "Which strike has the most call open interest?".to_owned(),
            },
        ],
        stream,
        temperature: None,
        top_p: None,
        max_tokens: Some(512),
    }
}

#[test]
fn a_whole_chat_answer() {
    let request = client().chat(&inference_key(), &chat(false)).unwrap();
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "http://127.0.0.1:5120/v1/chat/completions");
    assert_eq!(
        header(&request.headers, "Content-Type"),
        Some("application/json")
    );
    assert_eq!(
        body(&request.body),
        json!({
            "model": "unsloth/Qwen3-4B-Instruct-2507-GGUF",
            "messages": [
                {"role": "system", "content": "You explain the option chain. You never place orders."},
                {"role": "user", "content": "Which strike has the most call open interest?"}
            ],
            "stream": false,
            "max_tokens": 512
        })
    );
    let answer: ChatCompletion = read(200, &fixture("chat_completion.json")).unwrap();
    assert_eq!(
        answer.text(),
        Some("The 24,000 call has the most open interest.")
    );
    assert_eq!(answer.choices[0].finish_reason, FinishReason::Stop);
    assert_eq!(answer.usage.total_tokens, 52);
    assert_eq!(
        client().chat(&inference_key(), &chat(true)),
        Err(BuildRefused::StreamFlagMismatch)
    );
}

#[test]
fn a_streamed_chat_answer() {
    let request = client().chat_stream(&inference_key(), &chat(true)).unwrap();
    assert_eq!(
        header(&request.headers, "Accept"),
        Some("text/event-stream")
    );
    assert_eq!(body(&request.body)["stream"], json!(true));

    let mut reader = StreamReader::new();
    let events = reader.feed(&fixture("chat_stream.txt")).unwrap();
    assert_eq!(
        answer_text(&events),
        "The 24,000 call has the most open interest."
    );
    assert_eq!(events.last(), Some(&StreamEvent::Done));
    let StreamEvent::Chunk(last) = &events[events.len() - 2] else {
        panic!("no last piece");
    };
    assert_eq!(last.choices[0].finish_reason, Some(FinishReason::Stop));
    assert_eq!(last.usage.map(|u| u.total_tokens), Some(52));
    assert_eq!(
        client().chat_stream(&inference_key(), &chat(false)),
        Err(BuildRefused::StreamFlagMismatch)
    );
}

#[test]
fn loading_needs_the_full_key() {
    let load = LoadRequest {
        model_path: "unsloth/Qwen3-4B-Instruct-2507-GGUF".to_owned(),
        max_seq_length: 0,
        load_in_4bit: true,
        gguf_variant: Some("Q4_K_M".to_owned()),
    };
    assert_eq!(
        client().load(&inference_key(), &load),
        Err(BuildRefused::KeyTooNarrow { route: Route::Load })
    );
    let request = client().load(&full_key(), &load).unwrap();
    assert_eq!(request.url, "http://127.0.0.1:5120/api/inference/load");
    assert_eq!(
        body(&request.body),
        json!({
            "model_path": "unsloth/Qwen3-4B-Instruct-2507-GGUF",
            "max_seq_length": 0,
            "load_in_4bit": true,
            "gguf_variant": "Q4_K_M"
        })
    );
    let loaded: LoadResponse = read(200, &fixture("load.json")).unwrap();
    assert!(loaded.is_gguf);
    assert_eq!(loaded.memory_warning, None);

    let status: InferenceStatus = read(200, &fixture("inference_status.json")).unwrap();
    assert_eq!(status.loaded, ["unsloth/Qwen3-4B-Instruct-2507-GGUF"]);
    assert!(status.loading.is_empty());
}

fn start() -> TrainingStartRequest {
    TrainingStartRequest {
        model_name: "unsloth/Qwen3-4B-Instruct-2507".to_owned(),
        training_type: TrainingType::Lora,
        format_type: "auto".to_owned(),
        local_datasets: vec!["flinttrade-journal-2026-12".to_owned()],
        hf_dataset: None,
        project_name: Some("FlintTrade".to_owned()),
        start_request_id: "ft-laya-20261216-1".to_owned(),
        num_epochs: 1,
        learning_rate: "2e-4".to_owned(),
        batch_size: 2,
        max_seq_length: 2048,
        load_in_4bit: true,
        lora_r: 16,
        lora_alpha: 16,
        is_decision: false,
    }
}

#[test]
fn training_starts_with_studios_own_names() {
    assert_eq!(
        client().train_start(&inference_key(), &start()),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::TrainStart
        })
    );
    let request = client().train_start(&full_key(), &start()).unwrap();
    let sent = body(&request.body);
    assert_eq!(sent["training_type"], json!("LoRA/QLoRA"));
    assert_eq!(sent["start_request_id"], json!("ft-laya-20261216-1"));
    assert!(sent.get("hf_dataset").is_none());
    assert_eq!(
        serde_json::to_value(TrainingType::Full).unwrap(),
        json!("Full Finetuning")
    );
    assert_eq!(
        serde_json::to_value(TrainingType::ContinuedPretraining).unwrap(),
        json!("Continued Pretraining")
    );

    let mut bad = start();
    bad.start_request_id = "has space".to_owned();
    assert_eq!(
        client().train_start(&full_key(), &bad),
        Err(BuildRefused::BadRequestId)
    );

    let started: TrainingJobResponse = read(200, &fixture("train_start.json")).unwrap();
    assert_eq!(started.status, StartStatus::Queued);
    let refused: TrainingJobResponse = read(200, &fixture("train_start_refused.json")).unwrap();
    assert_eq!(refused.status, StartStatus::Error);
    assert_eq!(refused.error.as_deref(), Some("subprocess_start_failed"));
}

#[test]
fn training_status_and_stop() {
    let status: TrainingStatus = read(200, &fixture("train_status.json")).unwrap();
    assert_eq!(status.phase, TrainingPhase::Training);
    assert!(!status.phase.is_over());
    assert!(status.is_training_running);
    assert_eq!(
        status.start_request_id.as_deref(),
        Some("ft-laya-20261216-1")
    );

    let stop = StopRequest {
        expected_job_id: status.job_id,
        save: true,
    };
    let request = client().train_stop(&full_key(), &stop).unwrap();
    assert_eq!(request.url, "http://127.0.0.1:5120/api/train/stop");
    assert_eq!(
        body(&request.body),
        json!({"expected_job_id": "job-7f3e2a", "save": true})
    );
    assert_eq!(
        client().train_status(&inference_key()),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::TrainStatus
        })
    );
}

#[test]
fn errors_read_as_errors() {
    assert_eq!(
        read::<Health>(401, &fixture("error_unauthorized.json")),
        Err(AnswerError::Unauthorized)
    );
    let Err(AnswerError::Refused { status, detail }) =
        read::<TrainingJobResponse>(422, &fixture("error_validation.json"))
    else {
        panic!("not refused");
    };
    assert_eq!(status, 422);
    assert!(detail.contains("LoRA/QLoRA"), "{detail}");
    assert!(matches!(
        read::<Health>(500, b"Internal Server Error"),
        Err(AnswerError::Failed { status: 500, .. })
    ));
    assert!(matches!(
        read::<Health>(200, b"{}"),
        Err(AnswerError::Unreadable(_))
    ));
}

#[test]
fn every_route_is_covered_and_scoped() {
    let covered = [
        Route::Liveness,
        Route::Health,
        Route::Models,
        Route::ChatCompletions,
        Route::InferenceStatus,
        Route::Load,
        Route::Unload,
        Route::TrainStart,
        Route::TrainStatus,
        Route::TrainStop,
        Route::DesktopLogin,
        Route::ApiKeys,
        Route::CreateApiKey,
        Route::RevokeApiKey,
    ];
    assert_eq!(covered, Route::ALL);
    for route in Route::ALL {
        match route.needs() {
            None => assert!(route == Route::Liveness || route.is_owner(), "{route:?}"),
            Some(Access::Inference) => assert!(
                !route.path().starts_with("/api/train") && route != Route::Load,
                "{route:?}"
            ),
            Some(Access::Full) => {}
        }
    }
}

#[test]
fn a_request_never_prints_its_key() {
    let request = client().models(&full_key()).unwrap();
    let shown = format!("{request:?}");
    assert!(!shown.contains("fullkey01"), "Debug shows the key");
    assert!(shown.contains("/v1/models"));
}
