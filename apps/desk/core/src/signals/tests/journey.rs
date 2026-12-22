//! Train, evaluate, adopt, score: the whole path from a finished run to
//! the calls the chart and the option chain show, with every other program
//! answered by hand-written or recorded answers on this computer. No Studio
//! or engine is started and nothing is installed.
//!
//! 1. Train: the desk's Train tab path on Studio's training routes, as the
//!    desk sends them (`crates/studio/tests/fixtures`): the start, the
//!    progress stream read to its `complete` event, and the run listed as
//!    completed.
//! 2. Evaluate: the engine's evaluation read routes, as the Evaluation
//!    window reads them (`crates/view/tests/vectors/engine`): the signal
//!    model's run with its trials, the adoption that completed and bound it
//!    for Practice, and the model files with a checked Perpetual copy.
//! 3. Adopt: the engine's export writes the adopted model's Perpetual copy
//!    and manifest into the workspace's models folder. The test writes them
//!    as the export does: the scorer's own test signal model
//!    (`crates/models/tests/vectors/signal_perpetual.*`).
//! 4. Score: the desk reads that model, and the calls on the candles are
//!    that model's and no other's. A second adoption replaces it and the
//!    calls follow; a half-written adoption scores nothing.

use std::io::Write as _;
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Duration;

use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::api::{
    RunStatus, StartStatus, TrainingJobResponse, TrainingRunList, TrainingStartRequest,
    TrainingType,
};
use flinttrade_studio::client::{self as studio_client, Client as StudioClient};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::progress::{ProgressEvent, ProgressReader};
use flinttrade_view::evaluation;
use serde_json::Value;

use super::super::testing::{MANIFEST, MODEL};
use super::super::*;
use super::{candles, workspace};
use crate::engine::client::{Client as EngineClient, Listed, Lookup, Session};
use crate::engine::http::{self, Address, Limits};
use crate::studio::stream::{self, Ended, StreamLimits};

/// A server on this computer that answers each connection in turn with the
/// next of `answers`, and sends back each request it read, head and body.
fn serve(answers: Vec<Vec<u8>>) -> (u16, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("port").port();
    let (seen_tx, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for reply in answers {
            let Ok((mut socket, _)) = listener.accept() else {
                return;
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("timeout");
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 4096];
            loop {
                if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..end]).to_lowercase();
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|n| n.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if raw.len() >= end + 4 + length {
                        break;
                    }
                }
                match socket.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => raw.extend_from_slice(&buffer[..n]),
                }
            }
            let _ = seen_tx.send(String::from_utf8_lossy(&raw).into_owned());
            let _ = socket.write_all(&reply);
        }
    });
    (port, seen)
}

/// An HTTP answer with `status`, `content_type` and `body`, sized.
fn answer(status: u16, content_type: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn repo(path: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(path)
}

/// A hand-written Studio answer from `crates/studio/tests/fixtures`.
fn studio_fixture(name: &str) -> String {
    std::fs::read_to_string(repo("crates/studio/tests/fixtures").join(name)).expect("fixture")
}

/// A recorded engine answer from `crates/view/tests/vectors/engine`, as an
/// HTTP answer.
fn engine_answer(name: &str) -> Vec<u8> {
    let path = repo("crates/view/tests/vectors/engine").join(format!("{name}.json"));
    let value: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("vector")).expect("json");
    let status = u16::try_from(value["status"].as_u64().expect("status")).expect("u16");
    answer(status, "application/json", &value["body"].to_string())
}

fn quick() -> Limits {
    Limits {
        connect: Duration::from_millis(500),
        total: Duration::from_secs(3),
        body: 1 << 20,
    }
}

/// Step 1: the run is started and followed to its end, and Studio lists it
/// as completed. Returns the run's job id.
fn train() -> String {
    let (port, seen) = serve(vec![
        answer(200, "application/json", &studio_fixture("train_start.json")),
        answer(
            200,
            "text/event-stream",
            &studio_fixture("train_progress.txt"),
        ),
        answer(200, "application/json", &studio_fixture("train_runs.json")),
    ]);
    let address = StudioAddress::parse(&format!("http://127.0.0.1:{port}")).expect("address");
    let studio = StudioClient::new(address.clone());
    let key = ApiKey::new("sk-unsloth-made_in_studio".to_owned(), Access::Full).expect("key");

    let start = TrainingStartRequest {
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
        batch_size: None,
        gradient_accumulation_steps: None,
        max_seq_length: None,
        max_steps: None,
        load_in_4bit: None,
        lora_r: None,
        lora_alpha: None,
        rl_method: None,
        grpo: None,
        preference: None,
        is_embedding: false,
        resume_from_checkpoint: None,
    };
    let request = studio.train_start(&key, &start).expect("start request");
    let started = http::send_studio(&address, request, quick()).expect("start sent");
    let job: TrainingJobResponse =
        studio_client::read(started.status, &started.body).expect("start answer");
    assert_eq!(job.status, StartStatus::Queued);
    assert!(
        seen.recv()
            .expect("start")
            .starts_with("POST /api/train/start HTTP/1.1\r\n")
    );

    let request = studio
        .train_progress(&key, &job.job_id, None)
        .expect("progress request");
    let mut last = None;
    let ended = stream::stream_with(
        &address,
        request,
        StreamLimits {
            idle: Duration::from_secs(3),
            ..StreamLimits::TRAINING
        },
        &AtomicBool::new(false),
        ProgressReader::new(),
        |events| last = events.into_iter().last(),
    )
    .expect("progress read");
    assert_eq!(ended, Ended::Done);
    let Some(ProgressEvent::Complete(done)) = last else {
        panic!("the run did not complete: {last:?}");
    };
    assert_eq!(done.job_id, job.job_id);
    assert_eq!(done.step, done.total_steps);
    assert!(seen.recv().expect("progress").starts_with(&format!(
        "POST /api/train/progress?expected_job_id={} HTTP/1.1\r\n",
        job.job_id
    )));

    let request = studio.train_runs(&key, 10, 0).expect("runs request");
    let listed = http::send_studio(&address, request, quick()).expect("runs sent");
    let runs: TrainingRunList = studio_client::read(listed.status, &listed.body).expect("runs");
    let run = runs
        .runs
        .iter()
        .find(|r| r.id == job.job_id)
        .expect("the run is listed");
    assert_eq!(run.status, RunStatus::Completed);
    assert!(
        seen.recv()
            .expect("runs")
            .starts_with("GET /api/train/runs?")
    );
    job.job_id
}

/// Step 2: the engine's evaluation of the signal model and the adoption
/// that bound it for Practice, read and nothing written. Returns the
/// adopted model's name.
fn evaluate() -> String {
    let run_id = "e".repeat(32);
    let (port, seen) = serve(vec![
        engine_answer("evaluation_experiment"),
        engine_answer("evaluation_trial_backtest"),
        engine_answer("evaluation_trial_forward"),
        engine_answer("evaluation_trial_unfinished"),
        engine_answer("evaluation_adoption"),
        engine_answer("evaluation_model_files"),
    ]);
    let socket = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let engine =
        EngineClient::with_limits(Address::from_socket(socket).expect("loopback"), quick());
    let session = Session::for_tests("recorded-session");

    let Ok(Lookup::Found(reading)) = engine.run(&session, &run_id) else {
        panic!("the model run");
    };
    let manifest = &reading.run.manifest;
    assert_eq!(manifest.role, "signal");
    let evaluated = manifest.model.clone().expect("the model evaluated");
    assert_eq!(reading.trials.len(), 3);

    let Ok(Lookup::Found(adoption)) = engine.adoption(&session, "adopt-practice-signal-1") else {
        panic!("the adoption");
    };
    let adopted = evaluation::adopted_for_practice(&adoption)
        .expect("adopted for Practice")
        .to_owned();
    assert_eq!(adopted, evaluated, "the model adopted is the one evaluated");

    let Ok(Listed::Found(files)) = engine.model_files(&session) else {
        panic!("the model files");
    };
    let file = files
        .models
        .iter()
        .find(|f| f.name == format!("{}.joblib", adopted.replace('-', "_")))
        .expect("the adopted model's file");
    assert_eq!(file.copy.as_deref(), Some("perpetual"));
    assert!(!file.onnx && file.manifest && file.manifest_check == "ok");
    assert_eq!(file.model_kind.as_deref(), Some("perpetual"));
    assert_eq!(
        file.labels.as_deref(),
        Some(&["SELL".to_owned(), "HOLD".to_owned(), "BUY".to_owned()][..])
    );

    let lines: Vec<String> = seen
        .iter()
        .take(6)
        .map(|r| r.lines().next().unwrap_or_default().to_owned())
        .collect();
    assert!(lines.iter().all(|l| l.starts_with("GET ")), "{lines:?}");
    adopted
}

/// The same boosters with their classes read the other way: a second signal
/// model whose calls are the first's mirrored, standing in for a model
/// adopted later.
fn mirrored() -> String {
    let mut manifest: Value = serde_json::from_str(MANIFEST).expect("manifest");
    manifest["name"] = "signal_perpetual_mirrored".into();
    manifest["labels"] = serde_json::json!(["BUY", "HOLD", "SELL"]);
    serde_json::to_string_pretty(&manifest).expect("json")
}

const fn mirror(call: Signal) -> Signal {
    match call {
        Signal::Long => Signal::Short,
        Signal::Short => Signal::Long,
        Signal::Flat => Signal::Flat,
    }
}

#[test]
fn a_trained_evaluated_and_adopted_model_is_the_one_that_scores_the_signals() {
    let job = train();
    assert_eq!(job, "job-7f3e2a");
    let adopted_name = evaluate();
    assert_eq!(adopted_name, "nifty-signal-v3");

    let dir = workspace("journey");
    let files = ModelFiles::in_workspace(&dir);
    let bars = candles(90);
    let closed = &bars[..bars.len() - 1];
    let first_index = 500;

    // Before the engine writes the adopted model's files: nothing to score
    // with, and no calls.
    assert!(matches!(read_adopted(&files), Adopted::Missing));
    let mut kept = BarSignals::default();
    kept.update(
        read_adopted(&files).model().map(|m| &**m),
        closed,
        first_index,
    );
    assert_eq!(kept.iter().count(), 0);

    // Step 3: the adoption's export writes the Perpetual copy and its
    // manifest.
    std::fs::write(&files.model, MODEL).expect("model");
    std::fs::write(&files.manifest, MANIFEST).expect("manifest");
    let first = read_adopted(&files);
    let model = first.model().expect("the adopted model loads");
    assert_eq!(Some(model.identity().to_owned()), manifest_digest(&files));

    // Step 4: the calls are that model's own, bar for bar.
    assert!(kept.update(Some(model), closed, first_index));
    let direct = model.score(closed).expect("scored");
    let scored: Vec<_> = kept.iter().collect();
    assert_eq!(scored.len(), closed.len() - WARM_UP);
    for (index, call) in &scored {
        let k = usize::try_from(index - first_index).expect("index");
        assert_eq!(Some(*call), direct[k]);
    }
    assert!(
        scored.iter().any(|(_, c)| *c != Signal::Flat),
        "the candles give the model something to call"
    );

    // A later adoption replaces the files: the manifest's digest changes,
    // the desk reads the new model, and every call is the new model's.
    let before = manifest_digest(&files);
    std::fs::write(&files.manifest, mirrored()).expect("manifest");
    assert_ne!(manifest_digest(&files), before, "the change is seen");
    let second = read_adopted(&files);
    let replaced = second.model().expect("the new model loads");
    assert_eq!(replaced.name(), "signal_perpetual_mirrored");
    assert_ne!(replaced.identity(), model.identity());
    assert!(
        kept.update(Some(replaced), closed, first_index),
        "scored again"
    );
    for (index, call) in kept.iter() {
        let earlier = scored
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, c)| *c)
            .expect("the same bar");
        assert_eq!(call, mirror(earlier));
    }

    // A half-written adoption (a manifest that pins other model text) is
    // refused, and nothing is scored with it.
    let pinned = model.sha256().to_owned();
    let half = MANIFEST.replace(&pinned, &"0".repeat(64));
    assert_ne!(half, MANIFEST);
    std::fs::write(&files.manifest, half).expect("manifest");
    let refused = read_adopted(&files);
    assert!(matches!(refused, Adopted::Refused(_)));
    assert!(kept.update(refused.model().map(|m| &**m), closed, first_index));
    assert_eq!(kept.iter().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
