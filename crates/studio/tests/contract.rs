//! Contract tests: every pinned route's request and answer, against the
//! fixtures written from the pinned Unsloth source (see `fixtures/README.md`).

use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::api::{
    Acknowledged, ChatCompletion, ChatMessage, ChatRequest, FinishReason, Hardware, Health,
    InferenceStatus, Liveness, LoadRequest, LoadResponse, ModelList, Role, RunStatus,
    StartRequestState, StartStatus, StopRequest, StopResponse, TrainingJobResponse,
    TrainingMetrics, TrainingPhase, TrainingRunList, TrainingStartRequest,
    TrainingStartRequestStatus, TrainingStatus, TrainingType, UploadedDataset,
};
use flinttrade_studio::client::{
    AnswerError, BuildRefused, Client, Method, Route, check_model, read, read_settled,
};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::progress::{ProgressEvent, ProgressReader};
use flinttrade_studio::sse::{StreamEvent, StreamReader, answer_text};
use serde_json::{Value, json};

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn client() -> Client {
    Client::new(StudioAddress::parse("http://127.0.0.1:5120").unwrap())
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
        ..ChatRequest::default()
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
            "max_tokens": 512,
            "enable_tools": false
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
    // Studio turns its tools on when the field is missing; FlintTrade
    // always sends it off.
    assert_eq!(body(&request.body)["enable_tools"], json!(false));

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
        ..LoadRequest::default()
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

    // A load that failed after Studio had already sent 200.
    let settled: LoadResponse = read_settled(200, &fixture("load.json")).unwrap();
    assert_eq!(settled, loaded);
    let late = read_settled::<LoadResponse>(200, &fixture("load_deferred_error.json"));
    let Err(AnswerError::Refused {
        status: 409,
        detail,
    }) = late
    else {
        panic!("a deferred error read as {late:?}");
    };
    assert!(detail.contains("training run"), "{detail}");
    // Read as an ordinary answer, the same body would be unreadable.
    assert!(matches!(
        read::<LoadResponse>(200, &fixture("load_deferred_error.json")),
        Err(AnswerError::Unreadable(_))
    ));
    assert!(matches!(
        read_settled::<serde_json::Value>(200, br#"{"_deferred_error":{"detail":"x"}}"#),
        Err(AnswerError::Failed { status: 500, .. })
    ));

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
        is_decision: false,
        model_subfolder: None,
        num_epochs: None,
        learning_rate: None,
        batch_size: Some(2),
        gradient_accumulation_steps: None,
        max_seq_length: None,
        max_steps: None,
        load_in_4bit: Some(true),
        lora_r: None,
        lora_alpha: None,
        ..TrainingStartRequest::new(String::new(), String::new())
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
    // What the user left alone is left out, so Studio's defaults (and a
    // decision model's own recipe) stand.
    assert_eq!(sent["batch_size"], json!(2));
    assert_eq!(sent["load_in_4bit"], json!(true));
    for unset in [
        "num_epochs",
        "learning_rate",
        "lora_r",
        "lora_alpha",
        "model_subfolder",
    ] {
        assert!(sent.get(unset).is_none(), "{unset}");
    }
    let mut decision = start();
    decision.is_decision = true;
    decision.load_in_4bit = None;
    decision.batch_size = None;
    let sent = body(&client().train_start(&full_key(), &decision).unwrap().body);
    assert_eq!(sent["is_decision"], json!(true));
    assert!(sent.get("load_in_4bit").is_none());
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
    assert_eq!(started.refusal(), None);
    let refused: TrainingJobResponse = read(200, &fixture("train_start_refused.json")).unwrap();
    assert_eq!(refused.status, StartStatus::Error);
    assert_eq!(refused.error.as_deref(), Some("subprocess_start_failed"));
    assert_eq!(refused.refusal(), Some("subprocess_start_failed"));
    // A busy GPU refuses the start with HTTP 200: the status says so.
    let busy: TrainingJobResponse = read(200, &fixture("train_start_gpu_busy.json")).unwrap();
    assert!(busy.refusal().unwrap().contains("GPU"), "{busy:?}");
    // A status a newer Studio adds still reads, and is not a refusal.
    let newer: TrainingJobResponse = serde_json::from_value(json!({
        "job_id": "job-1", "status": "deferred", "message": "Waiting"
    }))
    .unwrap();
    assert_eq!(newer.status, StartStatus::Unknown);
    assert_eq!(newer.refusal(), None);

    let Err(AnswerError::Refused {
        status: 409,
        detail,
    }) = read::<TrainingJobResponse>(409, &fixture("train_start_busy.json"))
    else {
        panic!("not refused");
    };
    assert!(
        detail.contains("inference request is in progress"),
        "{detail}"
    );
}

#[test]
fn a_lost_start_is_looked_up_not_sent_again() {
    let request = client()
        .train_start_request(&full_key(), "ft-laya-20261216-1")
        .unwrap();
    assert_eq!(request.method, Method::Get);
    assert_eq!(
        request.url,
        "http://127.0.0.1:5120/api/train/start-requests/ft-laya-20261216-1"
    );
    let found: TrainingStartRequestStatus =
        read(200, &fixture("train_start_request.json")).unwrap();
    assert_eq!(found.state, StartRequestState::Accepted);
    assert_eq!(found.job_id, "job-7f3e2a");
    assert_eq!(
        read::<TrainingStartRequestStatus>(404, &fixture("train_start_request_missing.json")),
        Err(AnswerError::NotFound(
            "Training start request not found".to_owned()
        ))
    );

    let ack = client()
        .train_acknowledge(&full_key(), "ft-laya-20261216-1")
        .unwrap();
    assert_eq!(ack.method, Method::Post);
    assert_eq!(
        ack.url,
        "http://127.0.0.1:5120/api/train/start-requests/ft-laya-20261216-1/acknowledge"
    );
    assert_eq!(ack.body, None);
    let done: Acknowledged = read(200, &fixture("train_acknowledged.json")).unwrap();
    assert_eq!(done.status, "ok");
    assert!(matches!(
        read::<Acknowledged>(409, &fixture("train_acknowledge_early.json")),
        Err(AnswerError::Refused { status: 409, .. })
    ));

    for bad in ["", "../status", "a/b"] {
        assert_eq!(
            client().train_start_request(&full_key(), bad),
            Err(BuildRefused::BadRequestId)
        );
        assert_eq!(
            client().train_acknowledge(&full_key(), bad),
            Err(BuildRefused::BadRequestId)
        );
    }
    assert_eq!(
        client().train_start_request(&inference_key(), "ft-1"),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::TrainStartRequest
        })
    );
}

#[test]
fn metrics_redraw_the_loss() {
    let request = client()
        .train_metrics(&full_key(), Some("job-7f3e2a"))
        .unwrap();
    assert_eq!(
        request.url,
        "http://127.0.0.1:5120/api/train/metrics?expected_job_id=job-7f3e2a"
    );
    let metrics: TrainingMetrics = read(200, &fixture("train_metrics.json")).unwrap();
    assert_eq!(metrics.step_history, [1, 2, 3, 4]);
    assert_eq!(metrics.loss_history.len(), metrics.step_history.len());
    assert_eq!(metrics.current_step, Some(4));
    assert!(matches!(
        read::<TrainingMetrics>(409, &fixture("train_metrics_superseded.json")),
        Err(AnswerError::Refused { status: 409, .. })
    ));
    assert_eq!(
        client().train_metrics(&full_key(), Some("x y")),
        Err(BuildRefused::BadRequestId)
    );
}

#[test]
fn progress_streams_named_events() {
    let request = client()
        .train_progress(&full_key(), "job-7f3e2a", None)
        .unwrap();
    assert_eq!(request.method, Method::Post);
    assert_eq!(
        request.url,
        "http://127.0.0.1:5120/api/train/progress?expected_job_id=job-7f3e2a"
    );
    assert_eq!(
        header(&request.headers, "Accept"),
        Some("text/event-stream")
    );
    assert_eq!(header(&request.headers, "Last-Event-ID"), None);
    let again = client()
        .train_progress(&full_key(), "job-7f3e2a", Some(2))
        .unwrap();
    assert_eq!(header(&again.headers, "Last-Event-ID"), Some("2"));

    let mut reader = ProgressReader::new();
    let events = reader.feed(&fixture("train_progress.txt")).unwrap();
    assert_eq!(events.len(), 6);
    assert!(matches!(&events[0], ProgressEvent::Step(p) if p.step == 0 && p.total_steps == 0));
    assert!(matches!(&events[1], ProgressEvent::Heartbeat(p) if p.total_steps == 60));
    let ProgressEvent::Step(second) = &events[3] else {
        panic!("not a step");
    };
    assert_eq!(second.loss, Some(2.105));
    let ProgressEvent::Complete(last) = &events[5] else {
        panic!("not the end");
    };
    assert_eq!(last.step, 60);
    assert!(reader.is_done());
    assert_eq!(reader.last_event_id(), Some(60));
    assert_eq!(reader.retry_ms(), Some(3000));

    let mut busy = ProgressReader::new();
    assert_eq!(
        busy.feed(&fixture("train_progress_busy.txt")).unwrap(),
        [ProgressEvent::Busy]
    );
}

#[test]
fn stop_names_the_job_and_says_what_happened() {
    let stopped: StopResponse = read(200, &fixture("train_stop.json")).unwrap();
    assert_eq!(stopped.status, "stopped");
    let idle: StopResponse = read(200, &fixture("train_stop_idle.json")).unwrap();
    assert_eq!(idle.status, "idle");
}

#[test]
fn hardware_reads_with_and_without_a_gpu() {
    let request = client().train_hardware(&full_key()).unwrap();
    assert_eq!(request.url, "http://127.0.0.1:5120/api/train/hardware");
    let gpu: Hardware = read(200, &fixture("train_hardware.json")).unwrap();
    assert!(gpu.available);
    assert_eq!(gpu.backend, "cuda");
    assert_eq!(gpu.devices.len(), 1);
    assert_eq!(gpu.devices[0].vram_total_gb, Some(11.99));
    let none: Hardware = read(200, &fixture("train_hardware_none.json")).unwrap();
    assert!(!none.available);
    assert!(none.devices.is_empty());
}

#[test]
fn past_runs_list_newest_first() {
    let request = client().train_runs(&full_key(), 500, 0).unwrap();
    assert_eq!(
        request.url,
        "http://127.0.0.1:5120/api/train/runs?limit=200&offset=0"
    );
    let list: TrainingRunList = read(200, &fixture("train_runs.json")).unwrap();
    assert_eq!(list.total, 2);
    assert_eq!(list.runs[0].status, RunStatus::Completed);
    assert_eq!(list.runs[1].status, RunStatus::Error);
    assert_eq!(
        list.runs[1].error_message.as_deref(),
        Some("CUDA out of memory.")
    );
}

#[test]
fn a_dataset_is_uploaded_as_studios_page_does() {
    let bytes = b"{\"instruction\": \"Size the trade\", \"output\": \"1 lot\"}\n";
    let request = client()
        .dataset_upload(&full_key(), "/home/trader/journal 2026-12.jsonl", bytes)
        .unwrap();
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "http://127.0.0.1:5120/api/hub/datasets/upload");
    let content_type = header(&request.headers, "Content-Type").unwrap();
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")
        .unwrap();
    let sent = String::from_utf8(request.body.clone().unwrap()).unwrap();
    assert!(sent.starts_with(&format!("--{boundary}\r\n")));
    assert!(sent.contains(
        "Content-Disposition: form-data; name=\"file\"; filename=\"journal_2026-12.jsonl\"\r\n"
    ));
    assert!(sent.ends_with(&format!("\r\n--{boundary}--\r\n")));
    assert!(sent.contains("Size the trade"));

    assert_eq!(
        client().dataset_upload(&full_key(), "notes.txt", bytes),
        Err(BuildRefused::BadDataset)
    );
    assert_eq!(
        client().dataset_upload(&full_key(), "empty.csv", b""),
        Err(BuildRefused::BadDataset)
    );
    assert_eq!(
        client().dataset_upload(&inference_key(), "a.csv", bytes),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::DatasetUpload
        })
    );

    let stored: UploadedDataset = read(200, &fixture("dataset_uploaded.json")).unwrap();
    assert!(stored.stored_path.ends_with("_journal-2026-12.jsonl"));
    assert!(matches!(
        read::<UploadedDataset>(400, &fixture("dataset_unsupported.json")),
        Err(AnswerError::Refused { status: 400, .. })
    ));
}

#[test]
fn training_status_and_stop() {
    let status: TrainingStatus = read(200, &fixture("train_status.json")).unwrap();
    assert_eq!(status.phase, TrainingPhase::Training);
    assert!(!status.phase.is_over());
    assert_eq!(
        status.start_request_state,
        Some(StartRequestState::Accepted)
    );
    assert!(!status.eval_enabled);
    for over in ["completed", "error", "stopped", "idle"] {
        let phase: TrainingPhase = serde_json::from_value(json!(over)).unwrap();
        assert!(phase.is_over(), "{over}");
    }
    // A phase a newer Studio adds reads as Unknown, and is taken as a run
    // still going.
    let newer: TrainingPhase = serde_json::from_value(json!("success")).unwrap();
    assert_eq!(newer, TrainingPhase::Unknown);
    assert!(!newer.is_over());
    let drafter: TrainingStatus = read(200, &fixture("train_status_drafter.json")).unwrap();
    assert_eq!(drafter.phase, TrainingPhase::TrainingDrafter);
    assert!(!drafter.phase.is_over());
    let unknown: TrainingStatus = read(200, &fixture("train_status_unknown_phase.json")).unwrap();
    assert_eq!(unknown.phase, TrainingPhase::Unknown);
    assert_eq!(
        unknown.start_request_state,
        Some(StartRequestState::Unknown)
    );
    for (text, status) in [
        ("running", RunStatus::Running),
        ("queued", RunStatus::Unknown),
    ] {
        assert_eq!(
            serde_json::from_value::<RunStatus>(json!(text)).unwrap(),
            status
        );
    }
    assert_eq!(
        serde_json::from_value::<FinishReason>(json!("pause_turn")).unwrap(),
        FinishReason::Unknown
    );
    assert_eq!(
        serde_json::from_value::<Role>(json!("critic")).unwrap(),
        Role::Unknown
    );
    assert!(
        serde_json::to_value(Role::Unknown).is_err(),
        "Unknown is never sent"
    );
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
        Route::TrainStartRequest,
        Route::TrainStartAcknowledge,
        Route::TrainMetrics,
        Route::TrainProgress,
        Route::TrainHardware,
        Route::TrainRuns,
        Route::DatasetUpload,
        Route::Account,
        Route::KeyCreate,
        Route::DecisionSettings,
        Route::DecisionSettingsUpdate,
        Route::DecisionValidate,
        Route::DecisionResolve,
        Route::DecisionConnections,
        Route::DecisionUnload,
        Route::Decide,
        Route::AuthStatus,
        Route::KeyList,
        Route::KeyUpdate,
        Route::KeyRevoke,
        Route::ModelAccess,
        Route::Version,
        Route::Capabilities,
        Route::System,
        Route::SystemDisk,
        Route::GpuVisibility,
        Route::SystemHardware,
        Route::SystemLive,
        Route::UpdateStatus,
        Route::InstallSource,
        Route::ReleaseNotes,
        Route::TransportCapabilities,
    ];
    // The docs' routes come first; the coverage PRs' routes follow, each
    // tested in its own file.
    assert_eq!(covered, Route::ALL[..covered.len()]);
    for &route in Route::ALL {
        match route.needs() {
            // Only the routes Studio serves to anyone take no key, a run's
            // preview link takes its own, and a file link Studio signed
            // carries its own token.
            None => assert!(
                matches!(
                    route,
                    Route::Liveness
                        | Route::AuthStatus
                        | Route::ArtifactFrame
                        | Route::ArtifactPage
                        | Route::McpAppFrame
                        | Route::RagDocumentFileSigned
                        | Route::LibraryItemStream
                        | Route::LibraryItemStreamHead
                        | Route::AudioClipFileSigned
                        | Route::ImageFileSigned
                        | Route::VideoFileSigned
                        | Route::WebApp
                        | Route::ApiDocs
                        | Route::ApiReference
                        | Route::OpenApi
                ) || route.path().starts_with("/api/hub/modelscope/")
                    || route.path().starts_with("/p/"),
                "{route:?}"
            ),
            Some(Access::Inference) => assert!(
                !route.path().starts_with("/api/train")
                    && !route.path().starts_with("/api/hub")
                    && !route.path().starts_with("/api/settings")
                    && route != Route::Load
                    && route != Route::KeyCreate,
                "{route:?}"
            ),
            Some(Access::Full) => {}
        }
    }
}

#[test]
fn requests_go_under_the_address_the_user_gave() {
    for (address, url) in [
        (
            "http://100.101.102.103:8888",
            "http://100.101.102.103:8888/api/inference/status",
        ),
        (
            "https://studio.example.net",
            "https://studio.example.net:443/api/inference/status",
        ),
        (
            "http://[fd7a:115c:a1e0::1]:8888/",
            "http://[fd7a:115c:a1e0::1]:8888/api/inference/status",
        ),
    ] {
        let client = Client::new(StudioAddress::parse(address).unwrap());
        let request = client.inference_status(&inference_key()).unwrap();
        assert_eq!(request.url, url);
        assert_eq!(client.address().base_url() + "/api/inference/status", url);
    }
}

#[test]
fn a_request_never_prints_its_key() {
    let request = client().models(&full_key()).unwrap();
    let shown = format!("{request:?}");
    assert!(!shown.contains("fullkey01"), "Debug shows the key");
    assert!(shown.contains("/v1/models"));
}

#[test]
fn a_chat_answered_by_another_model_is_caught() {
    let asked = "unsloth/Qwen3-4B-Instruct-2507-GGUF";
    let answer: ChatCompletion = read(200, &fixture("chat_completion.json")).unwrap();
    assert_eq!(check_model(asked, &answer.model), Ok(()));
    assert_eq!(check_model(asked, &format!("{asked}:Q4_K_M")), Ok(()));
    assert_eq!(check_model(&format!("{asked}:Q4_K_M"), asked), Ok(()));
    for other in [
        "unsloth/gemma-3-1b-it",
        "unsloth/Qwen3-4B-Instruct-2507-GGUF:",
        "unsloth/Qwen3-4B-Instruct-2507-GGUF:a/b",
        "",
    ] {
        assert_eq!(
            check_model(asked, other),
            Err(AnswerError::WrongModel {
                asked: asked.to_owned(),
                answered: other.to_owned(),
            }),
            "{other}"
        );
    }
}
