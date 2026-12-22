//! Contract tests for the training and export routes (the fourth coverage
//! PR): training runs beyond start and stop, their preview links, datasets,
//! export, and OpenAI's file and fine-tuning forms, against fixtures
//! written by hand from the pinned Unsloth source (see `fixtures/README.md`).

use std::collections::BTreeSet;

use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::api::{
    ChatMessage, ChatRequest, GrpoReward, GrpoSettings, ModelList, PreferenceSettings, RlMethod,
    Role, TrainingStartRequest, TrainingStartRequestStatus, TrainingType, UploadedDataset,
};
use flinttrade_studio::client::{AnswerError, BuildRefused, Client, Method, Request, Route, read};
use flinttrade_studio::datasets::{
    AiAssist, AiAssistRequest, CachedDatasets, CheckFormat, CheckFormatRequest, DatasetCancel,
    DatasetCancelAnswer, DatasetDeleted, DatasetDownload, DatasetDownloadStarted, DatasetOptions,
    LocalDatasets,
};
use flinttrade_studio::export::{
    CheckpointList, CompressorProbe, DecisionInfo, ExportAnswer, ExportLogEvent, ExportLogReader,
    ExportLogs, ExportPhase, ExportRun, ExportRunRequest, ExportStatus, GgufExport, LoadCheckpoint,
    LoraExport, MergedExport, MergedFormat, MoeInfo, Target,
};
use flinttrade_studio::finetune::{
    FileObject, Job, JobCheckpoint, JobEvent, JobRequest, JobStatus, Page,
};
use flinttrade_studio::hub::{HfToken, Transport};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::training::{
    DrafterCapability, Offload, ParallelCapabilities, ParallelPlan, PlanRequest, PreviewKey,
    ResetAnswer, RunDeleted, TokenPreview, TokenPreviewRequest, TrainingRunDetail, VisibleHardware,
    changes_loaded_models,
};
use serde_json::Value;

const BASE: &str = "http://127.0.0.1:8888";
const RUN: &str = "job_20261222_101500_a1b2c3d4";
const JOB: &str = "ftjob_20261222_101500_a1b2c3d4";
const CHECKPOINT: &str = "/home/u/.unsloth/studio/outputs/job_20261222_101500_a1b2c3d4";
const PREVIEW_SECRET: &str = "c41d7e0a9b3f62d58e1a4c7b0f93d2e6a5b8c1d4e7f0a3b6c9d2e5f8a1b4c7d0";

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn client() -> Client {
    Client::new(StudioAddress::parse(BASE).unwrap())
}

fn full_key() -> ApiKey {
    ApiKey::new("sk-unsloth-fullkey01".to_owned(), Access::Full).unwrap()
}

fn assistant_key() -> ApiKey {
    full_key().for_access(Access::Inference)
}

fn token() -> HfToken {
    HfToken::new("hf_secrettoken99".to_owned()).unwrap()
}

fn preview_key() -> PreviewKey {
    PreviewKey::new(PREVIEW_SECRET.to_owned()).unwrap()
}

fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn body(request: &Request) -> Value {
    serde_json::from_slice(request.body.as_deref().expect("a body")).expect("JSON")
}

fn path_of(request: &Request) -> &str {
    let path = request.url.strip_prefix(BASE).expect("under the address");
    path.split_once('?').map_or(path, |(p, _)| p)
}

fn query_of(request: &Request) -> &str {
    request.url.split_once('?').map_or("", |(_, q)| q)
}

/// Whether `path` is `template` with each `{name}` filled by something.
fn fills(template: &str, path: &str) -> bool {
    match template.find('{') {
        None => template == path,
        Some(open) => {
            let close = template[open..].find('}').expect("a closing brace") + open;
            let (head, rest) = (&template[..open], &template[close + 1..]);
            let Some(after) = path.strip_prefix(head) else {
                return false;
            };
            (1..=after.len()).any(|cut| after.is_char_boundary(cut) && fills(rest, &after[cut..]))
        }
    }
}

fn chat() -> ChatRequest {
    ChatRequest {
        model: RUN.to_owned(),
        messages: vec![ChatMessage {
            role: Role::User,
            content: "Gap up on the index. A or B?".to_owned(),
        }],
        ..ChatRequest::default()
    }
}

fn target(folder: &str) -> Target {
    Target {
        save_directory: folder.to_owned(),
        op_id: Some("ft-export-20261222-1030".to_owned()),
        ..Target::default()
    }
}

fn export_run() -> ExportRunRequest {
    ExportRunRequest {
        op_id: "ft-export-20261222-1030".to_owned(),
        load: LoadCheckpoint {
            checkpoint_path: CHECKPOINT.to_owned(),
            max_seq_length: None,
            load_in_4bit: None,
            op_id: None,
        },
        merged: vec![MergedExport {
            target: Target {
                save_directory: "journal-notes-16bit".to_owned(),
                ..Target::default()
            },
            format_type: MergedFormat::Fp16,
        }],
        gguf: Some(GgufExport {
            target: Target {
                save_directory: "journal-notes-gguf".to_owned(),
                ..Target::default()
            },
            quantization_method: vec!["Q4_K_M".to_owned(), "Q8_0".to_owned()],
        }),
        lora: None,
    }
}

fn detail() -> TrainingRunDetail {
    read(200, &fixture("train_run_detail.json")).unwrap()
}

/// One call of every method this PR adds, in the route table's order.
#[allow(clippy::too_many_lines)]
fn every_new_request() -> Vec<Request> {
    let c = client();
    let k = full_key();
    let p = preview_key();
    let check = CheckFormatRequest {
        dataset_name: "mlabonne/FineTome-100k".to_owned(),
        ..CheckFormatRequest::default()
    };
    let assist = AiAssistRequest {
        columns: vec!["state".to_owned(), "gold".to_owned()],
        ..AiAssistRequest::default()
    };
    let job = JobRequest {
        model: "unsloth/Qwen3-0.6B".to_owned(),
        training_file: "file-3f2a9c0e7b6d4a1f8e5c2b9a0d7e6f13".to_owned(),
        ..JobRequest::default()
    };
    vec![
        c.train_offload(&k).unwrap(),
        c.train_drafter_capability(&k, "unsloth/Qwen3-0.6B")
            .unwrap(),
        c.train_parallel_capabilities(&k).unwrap(),
        c.train_parallel_plan(
            &k,
            &PlanRequest {
                model_name: "unsloth/Qwen3-0.6B".to_owned(),
                training_type: TrainingType::Lora,
                load_in_4bit: Some(true),
                batch_size: Some(2),
                max_seq_length: None,
                lora_r: None,
                parallel_mode: Some("ddp".to_owned()),
                is_embedding: false,
                is_decision: false,
            },
        )
        .unwrap(),
        c.train_hardware_visible(&k).unwrap(),
        c.train_token_preview(
            &k,
            &TokenPreviewRequest {
                model_name: "unsloth/Qwen3-0.6B".to_owned(),
                dataset_name: None,
                text: Some("Gap up".to_owned()),
                format_type: "auto".to_owned(),
                num_samples: Some(3),
                max_seq_length: None,
            },
        )
        .unwrap(),
        c.train_start_cancel(&k, "ft-train-20261222-1015").unwrap(),
        c.train_reset(&k, Some(RUN)).unwrap(),
        c.train_run(&k, RUN).unwrap(),
        c.train_run_rename(&k, RUN, Some("Journal notes, first pass"))
            .unwrap(),
        c.train_run_delete(&k, RUN, false).unwrap(),
        c.preview_asset("fonts/inter.woff2").unwrap(),
        c.preview_page(RUN, None, &p).unwrap(),
        c.preview_chat(RUN, None, &p, &chat()).unwrap(),
        c.preview_models(RUN, None, &p).unwrap(),
        c.preview_page(RUN, Some("checkpoint-60"), &p).unwrap(),
        c.preview_chat(RUN, Some("checkpoint-60"), &p, &chat())
            .unwrap(),
        c.preview_models(RUN, Some("checkpoint-60"), &p).unwrap(),
        c.dataset_active_downloads(&k, None).unwrap(),
        c.dataset_ai_assist(&k, &assist).unwrap(),
        c.dataset_cached_delete(&k, "mlabonne/FineTome-100k", None)
            .unwrap(),
        c.dataset_cached(&k).unwrap(),
        c.dataset_check_format(&k, &check).unwrap(),
        c.dataset_download(
            &k,
            &DatasetDownload {
                repo_id: "mlabonne/FineTome-100k".to_owned(),
                transport_mode: Some(Transport::Http),
            },
        )
        .unwrap(),
        c.dataset_download_progress(&k, "mlabonne/FineTome-100k", 117_440_512)
            .unwrap(),
        c.dataset_download_status(&k, "mlabonne/FineTome-100k")
            .unwrap(),
        c.dataset_download_cancel(
            &k,
            &DatasetCancel {
                repo_id: "mlabonne/FineTome-100k".to_owned(),
                generation: Some(2),
            },
        )
        .unwrap(),
        c.dataset_hub_options(&k, "mlabonne/FineTome-100k").unwrap(),
        c.dataset_local(&k).unwrap(),
        c.dataset_local_options(&k, "mlabonne/FineTome-100k")
            .unwrap(),
        c.dataset_upload_delete(&k, "3f2a9c0e7b6d4a1f8e5c2b9a0d7e6f13_notes.jsonl")
            .unwrap(),
        c.dataset_transport_status(&k, "mlabonne/FineTome-100k")
            .unwrap(),
        c.datasets_ai_assist_old(&k, &assist).unwrap(),
        c.datasets_check_format_old(&k, &check).unwrap(),
        c.datasets_download_progress_old(&k, "mlabonne/FineTome-100k")
            .unwrap(),
        c.datasets_local_old(&k).unwrap(),
        c.datasets_upload_old(&k, "notes.jsonl", b"{\"a\":1}\n")
            .unwrap(),
        c.export_cancel(&k, "ft-export-20261222-1030").unwrap(),
        c.export_cleanup(&k).unwrap(),
        c.export_decision_info(&k, CHECKPOINT).unwrap(),
        c.export_base(&k, &target("journal-notes-base"), None)
            .unwrap(),
        c.export_gguf(
            &k,
            &GgufExport {
                target: target("journal-notes-gguf"),
                quantization_method: vec!["Q4_K_M".to_owned()],
            },
            None,
        )
        .unwrap(),
        c.export_lora(
            &k,
            &LoraExport {
                target: target("journal-notes-lora"),
                gguf: true,
            },
            None,
        )
        .unwrap(),
        c.export_merged(
            &k,
            &MergedExport {
                target: target("journal-notes-16bit"),
                format_type: MergedFormat::Fp16,
            },
            None,
        )
        .unwrap(),
        c.export_compressor_probe(&k).unwrap(),
        c.export_load(
            &k,
            &LoadCheckpoint {
                checkpoint_path: CHECKPOINT.to_owned(),
                max_seq_length: Some(2048),
                load_in_4bit: Some(true),
                op_id: Some("ft-load-1".to_owned()),
            },
            None,
        )
        .unwrap(),
        c.export_logs(&k, Some(40)).unwrap(),
        c.export_logs_stream(&k, None).unwrap(),
        c.export_moe_info(&k, "unsloth/Qwen3-0.6B").unwrap(),
        c.export_run(&k, &export_run(), None).unwrap(),
        c.export_status(&k, Some("ft-export-20261222-1030"))
            .unwrap(),
        c.files(&k).unwrap(),
        c.file_upload(&k, "notes.jsonl", b"{\"messages\":[]}\n")
            .unwrap(),
        c.file(&k, "file-3f2a9c0e7b6d4a1f8e5c2b9a0d7e6f13").unwrap(),
        c.fine_tuning_jobs(&k, None, Some(20)).unwrap(),
        c.fine_tuning_create(&k, &job, None).unwrap(),
        c.fine_tuning_job(&k, JOB).unwrap(),
        c.fine_tuning_cancel(&k, JOB).unwrap(),
        c.fine_tuning_checkpoints(&k, JOB, None).unwrap(),
        c.fine_tuning_events(&k, JOB, None, Some(50)).unwrap(),
    ]
}

/// The routes the docs and the first three coverage PRs built.
const EARLIER: usize = 187;

/// This PR's routes: the 60 after those.
const THIS_PR: std::ops::Range<usize> = EARLIER..EARLIER + 60;

#[test]
fn every_new_route_has_a_method_that_builds_its_method_and_path() {
    let requests = every_new_request();
    let built: BTreeSet<String> = requests.iter().map(|r| format!("{:?}", r.route)).collect();
    let wanted: BTreeSet<String> = Route::ALL[THIS_PR]
        .iter()
        .map(|r| format!("{r:?}"))
        .collect();
    assert_eq!(built, wanted);
    assert_eq!(wanted.len(), 60);
    for request in &requests {
        let route = request.route;
        assert_eq!(request.method, route.method(), "{route:?}");
        assert!(
            fills(route.path(), path_of(request)),
            "{route:?}: {}",
            request.url
        );
        // The API key goes where the route takes one; a preview link takes
        // its own key; neither is ever in the address or printed.
        let bearer = header(request, "Authorization");
        if route.needs().is_some() {
            assert_eq!(bearer, Some("Bearer sk-unsloth-fullkey01"), "{route:?}");
        } else if route == Route::PreviewAsset {
            assert_eq!(bearer, None);
        } else {
            assert_eq!(bearer, Some(format!("Bearer {PREVIEW_SECRET}").as_str()));
        }
        let shown = format!("{request:?}");
        for secret in ["sk-unsloth", PREVIEW_SECRET, "hf_secret"] {
            assert!(!request.url.contains(secret), "{route:?}");
            assert!(!shown.contains(secret), "{route:?}");
        }
    }
}

#[test]
fn the_assistants_key_reaches_none_of_it() {
    let c = client();
    let a = assistant_key();
    for &route in &Route::ALL[THIS_PR] {
        // Every new route but the preview link's takes the full key.
        assert_eq!(
            route.needs().is_none(),
            route.path().starts_with("/p/"),
            "{route:?}"
        );
        if route.needs().is_some() {
            assert_eq!(route.needs(), Some(Access::Full), "{route:?}");
        }
    }
    assert!(matches!(
        c.export_run(&a, &export_run(), None),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::ExportRun
        })
    ));
    assert!(matches!(
        c.train_resume(&a, &detail(), "ft-resume-1", None),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
    assert!(matches!(
        c.fine_tuning_jobs(&a, None, None),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
}

#[test]
fn calls_that_change_studios_models_are_named() {
    // Starting, exporting, a preview chat and the column helper change what
    // Studio holds in memory; reads never do.
    for route in [
        Route::TrainStart,
        Route::FineTuningCreate,
        Route::ExportRun,
        Route::ExportLoad,
        Route::ExportGguf,
        Route::PreviewChat,
        Route::DatasetAiAssist,
    ] {
        assert!(changes_loaded_models(route), "{route:?}");
    }
    for &route in Route::ALL {
        if matches!(route.method(), Method::Get | Method::Head) {
            assert!(!changes_loaded_models(route), "{route:?}");
        }
    }
}

#[test]
fn a_past_run_reads_with_its_resume_and_preview() {
    let detail = detail();
    assert_eq!(detail.run.id, RUN);
    assert!(detail.run.can_resume);
    assert!(detail.run.has_preview_model);
    // The preview key never prints.
    let shown = format!("{detail:?}");
    assert!(!shown.contains(PREVIEW_SECRET));
    assert!(shown.contains("PreviewKey(hidden)"));
    assert_eq!(detail.metrics.losses().len(), 4);
    assert_eq!(detail.metrics.losses()[3], (4, 1.41));
    let renamed: flinttrade_studio::api::TrainingRunSummary =
        read(200, &fixture("train_run_renamed.json")).unwrap();
    assert_eq!(
        renamed.display_name.as_deref(),
        Some("Journal notes, first pass")
    );
    let deleted: RunDeleted = read(200, &fixture("train_run_deleted.json")).unwrap();
    assert!(!deleted.artifacts_deleted);
    assert_eq!(
        deleted.artifacts_kept_reason.as_deref(),
        Some("shared_output_dir")
    );
}

#[test]
fn resume_starts_again_from_the_saved_settings() {
    let c = client();
    let k = full_key();
    let request = c.train_resume(&k, &detail(), "ft-resume-1", None).unwrap();
    assert_eq!(request.route, Route::TrainStart);
    let sent = body(&request);
    assert_eq!(
        sent["resume_from_checkpoint"],
        "ref:5e1d2c3b4a5968778695a4b3c2d1e0f9"
    );
    assert_eq!(sent["start_request_id"], "ft-resume-1");
    assert_eq!(sent["model_name"], "unsloth/Qwen3-0.6B");
    assert_eq!(sent["batch_size"], 2);
    assert!(sent.get("hf_token").is_none());
    // The user's own token goes in the body for a gated model, and never
    // prints.
    let with_token = c
        .train_resume(&k, &detail(), "ft-resume-2", Some(&token()))
        .unwrap();
    assert_eq!(body(&with_token)["hf_token"], "hf_secrettoken99");
    assert!(!format!("{with_token:?}").contains("hf_secret"));
    // A decision model is never resumed, nor a run Studio says cannot go on.
    let decision: TrainingRunDetail = read(200, &fixture("train_run_decision.json")).unwrap();
    assert!(matches!(
        c.train_resume(&k, &decision, "ft-resume-3", None),
        Err(BuildRefused::BadTraining(_))
    ));
    let mut done = detail();
    done.run.can_resume = false;
    assert!(matches!(
        c.train_resume(&k, &done, "ft-resume-4", None),
        Err(BuildRefused::BadTraining(_))
    ));
    assert_eq!(
        c.train_resume(&k, &detail(), "bad id!", None),
        Err(BuildRefused::BadRequestId)
    );
}

#[test]
fn every_training_type_builds_and_studios_refusals_are_caught_first() {
    let c = client();
    let k = full_key();
    let mut dpo = TrainingStartRequest::new("unsloth/Qwen3-0.6B".to_owned(), "ft-dpo-1".to_owned());
    dpo.local_datasets = vec!["/data/prefs.jsonl".to_owned()];
    dpo.rl_method = Some(RlMethod::Dpo);
    dpo.preference = Some(PreferenceSettings {
        chosen_column: Some("chosen".to_owned()),
        rejected_column: Some("rejected".to_owned()),
        ..PreferenceSettings::default()
    });
    let sent = body(&c.train_start(&k, &dpo).unwrap());
    assert_eq!(sent["rl_method"], "dpo");
    assert_eq!(sent["preference"]["chosen_column"], "chosen");
    assert!(sent.get("is_embedding").is_none());

    let mut grpo =
        TrainingStartRequest::new("unsloth/Qwen3-0.6B".to_owned(), "ft-grpo-1".to_owned());
    grpo.rl_method = Some(RlMethod::Grpo);
    grpo.grpo = Some(GrpoSettings {
        rewards: vec![GrpoReward {
            kind: "exact_match".to_owned(),
            weight: None,
            pattern: None,
        }],
        ..GrpoSettings::default()
    });
    // Studio's default batch of 1 does not divide by four generations.
    assert!(matches!(
        c.train_start(&k, &grpo),
        Err(BuildRefused::BadTraining(_))
    ));
    grpo.batch_size = Some(4);
    let sent = body(&c.train_start(&k, &grpo).unwrap());
    assert_eq!(sent["grpo"]["rewards"][0]["type"], "exact_match");

    let mut kto = TrainingStartRequest::new("unsloth/Qwen3-0.6B".to_owned(), "ft-kto-1".to_owned());
    kto.rl_method = Some(RlMethod::Kto);
    assert!(matches!(
        c.train_start(&k, &kto),
        Err(BuildRefused::BadTraining(_))
    ));
    kto.batch_size = Some(2);
    assert!(c.train_start(&k, &kto).is_ok());
    kto.training_type = TrainingType::Full;
    assert!(matches!(
        c.train_start(&k, &kto),
        Err(BuildRefused::BadTraining(_))
    ));

    let mut embed =
        TrainingStartRequest::new("unsloth/bge-small-en-v1.5".to_owned(), "ft-e-1".to_owned());
    embed.is_embedding = true;
    assert_eq!(
        body(&c.train_start(&k, &embed).unwrap())["is_embedding"],
        true
    );
    embed.is_decision = true;
    assert!(matches!(
        c.train_start(&k, &embed),
        Err(BuildRefused::BadTraining(_))
    ));

    let with_token = c.train_start_with_token(&k, &dpo, &token()).unwrap();
    assert_eq!(body(&with_token)["hf_token"], "hf_secrettoken99");
    assert!(!format!("{with_token:?}").contains("hf_secret"));
}

#[test]
fn the_checks_before_a_start_read() {
    let offload: Offload = read(200, &fixture("train_offload.json")).unwrap();
    assert!(offload.active);
    assert_eq!(offload.reading["gpu_layers"], 20);
    let off: Offload = read(200, &fixture("train_offload_off.json")).unwrap();
    assert!(!off.active && off.reading.is_empty());
    let drafter: DrafterCapability = read(200, &fixture("train_drafter.json")).unwrap();
    assert_eq!(drafter.strategy.as_deref(), Some("eagle3"));
    let caps: ParallelCapabilities =
        read(200, &fixture("train_parallel_capabilities.json")).unwrap();
    assert!(!caps.multi_process);
    assert_eq!(caps.gpus[0].name, "NVIDIA GeForce RTX 3070");
    assert!(caps.modes.iter().any(|m| m.mode == "ddp" && !m.available));
    // A refused mode is an answer in a 200.
    let plan: ParallelPlan = read(200, &fixture("train_parallel_plan.json")).unwrap();
    assert_eq!(plan.mode, "single");
    assert_eq!(
        plan.error.as_ref().unwrap().alternative.as_deref(),
        Some("single")
    );
    assert_eq!(plan.estimate.unwrap().required_gb, Some(4.8));
    let visible: VisibleHardware = read(200, &fixture("train_hardware_visible.json")).unwrap();
    assert_eq!(visible.devices[0].vram_total_gb, Some(8.0));
    let preview: TokenPreview = read(200, &fixture("train_token_preview.json")).unwrap();
    let sample = &preview.samples[0];
    assert_eq!(sample.num_trained, 1);
    assert!(sample.tokens.last().unwrap().2);
    assert!(!sample.tokens[0].2);
    let cancelled: TrainingStartRequestStatus =
        read(200, &fixture("train_start_cancelled.json")).unwrap();
    assert_eq!(cancelled.job_id, RUN);
    let reset: ResetAnswer = read(200, &fixture("train_reset.json")).unwrap();
    assert_eq!(reset.status, "ok");
    assert!(matches!(
        read::<ResetAnswer>(409, &fixture("train_reset_running.json")),
        Err(AnswerError::Refused { status: 409, .. })
    ));
}

#[test]
fn the_requests_carry_what_studio_reads() {
    let c = client();
    let k = full_key();
    let delete = c.train_run_delete(&k, RUN, true).unwrap();
    assert_eq!(query_of(&delete), "delete_artifacts=true");
    assert_eq!(query_of(&c.train_run_delete(&k, RUN, false).unwrap()), "");
    let rename = c.train_run_rename(&k, RUN, None).unwrap();
    assert_eq!(body(&rename), serde_json::json!({"display_name": null}));
    assert_eq!(
        c.train_run_rename(&k, RUN, Some(&"x".repeat(121))),
        Err(BuildRefused::BadPart)
    );
    assert_eq!(
        body(&c.train_reset(&k, None).unwrap()),
        serde_json::json!({})
    );
    let drafter = c
        .train_drafter_capability(&k, "unsloth/Qwen3-0.6B")
        .unwrap();
    assert_eq!(query_of(&drafter), "model_name=unsloth%2FQwen3-0.6B");
    assert_eq!(
        c.train_token_preview(
            &k,
            &TokenPreviewRequest {
                model_name: "m".to_owned(),
                dataset_name: None,
                text: None,
                format_type: "auto".to_owned(),
                num_samples: None,
                max_seq_length: None,
            }
        ),
        Err(BuildRefused::BadPart)
    );
    // A token for a gated repo goes in the header each route reads.
    let moe = c
        .export_moe_info(&k, "unsloth/Qwen3-0.6B")
        .unwrap()
        .with_hf_token(&token());
    assert_eq!(header(&moe, "X-HF-Token"), Some("hf_secrettoken99"));
    let check = c
        .dataset_check_format(
            &k,
            &CheckFormatRequest {
                dataset_name: "someone/private-notes".to_owned(),
                ..CheckFormatRequest::default()
            },
        )
        .unwrap()
        .with_hf_token(&token());
    assert_eq!(
        header(&check, "X-Unsloth-HF-Token"),
        Some("hf_secrettoken99")
    );
    assert!(!format!("{check:?}").contains("hf_secret"));
}

#[test]
fn a_preview_link_takes_its_own_key_and_turns_tools_off() {
    let c = client();
    let p = preview_key();
    let chat = c
        .preview_chat(RUN, Some("checkpoint-60"), &p, &chat())
        .unwrap();
    assert_eq!(
        path_of(&chat),
        format!("/p/{RUN}/checkpoint-60/v1/chat/completions")
    );
    assert_eq!(body(&chat)["enable_tools"], false);
    assert_eq!(query_of(&chat), "");
    let page = c.preview_page(RUN, None, &p).unwrap();
    assert_eq!(header(&page, "Accept"), Some("text/html"));
    assert_eq!(c.preview_page("..", None, &p), Err(BuildRefused::BadPart));
    assert!(PreviewKey::new(String::new()).is_none());
    assert_eq!(format!("{p:?}"), "PreviewKey(hidden)");
    let models: ModelList = read(200, &fixture("preview_models.json")).unwrap();
    assert_eq!(models.data[0].id, RUN);
    assert!(matches!(
        read::<ModelList>(404, &fixture("preview_missing.json")),
        Err(AnswerError::NotFound(_))
    ));
}

#[test]
fn datasets_read() {
    let local: LocalDatasets = read(200, &fixture("datasets_local.json")).unwrap();
    assert_eq!(local.datasets.len(), 2);
    assert!(local.datasets[0].is_upload());
    assert!(!local.datasets[1].is_upload());
    assert_eq!(local.datasets[1].rows, Some(1000));
    let old: LocalDatasets = read(200, &fixture("datasets_local_old.json")).unwrap();
    assert!(old.datasets[0].source.is_none());
    let cached: CachedDatasets = read(200, &fixture("datasets_cached.json")).unwrap();
    assert_eq!(cached.cached[0].size_bytes, 117_440_512);
    let format: CheckFormat = read(200, &fixture("dataset_check_format.json")).unwrap();
    assert_eq!(format.detected_format, "chatml");
    assert_eq!(format.total_rows, Some(420));
    assert_eq!(format.preview_samples.unwrap().len(), 1);
    let assist: AiAssist = read(200, &fixture("dataset_ai_assist.json")).unwrap();
    assert!(!assist.success && assist.warning.is_some());
    let options: DatasetOptions = read(200, &fixture("dataset_options.json")).unwrap();
    assert_eq!(options.splits[0].split, "train");
    let started: DatasetDownloadStarted =
        read(202, &fixture("dataset_download_started.json")).unwrap();
    assert!(started.accepted);
    let cancel: DatasetCancelAnswer = read(202, &fixture("dataset_cancel.json")).unwrap();
    assert_eq!(cancel.state, "cancelling");
    let upload: DatasetDeleted = read(200, &fixture("dataset_upload_deleted.json")).unwrap();
    assert!(upload.id.is_some());
    let cached: DatasetDeleted = read(200, &fixture("dataset_cached_deleted.json")).unwrap();
    assert_eq!(cached.repo_id.as_deref(), Some("mlabonne/FineTome-100k"));
    let uploaded: UploadedDataset = read(200, &fixture("dataset_uploaded.json")).unwrap();
    assert!(!uploaded.stored_path.is_empty());

    let c = client();
    let k = full_key();
    // An upload's delete is a DELETE with the id in a JSON body.
    let delete = c
        .dataset_upload_delete(&k, "3f2a9c0e7b6d4a1f8e5c2b9a0d7e6f13_notes.jsonl")
        .unwrap();
    assert_eq!(delete.method, Method::Delete);
    assert_eq!(
        body(&delete),
        serde_json::json!({"id": "3f2a9c0e7b6d4a1f8e5c2b9a0d7e6f13_notes.jsonl"})
    );
    assert_eq!(
        c.dataset_upload_delete(&k, "../secrets.csv"),
        Err(BuildRefused::BadPart)
    );
    assert_eq!(
        c.datasets_upload_old(&k, "notes.exe", b"x"),
        Err(BuildRefused::BadDataset)
    );
}

#[test]
fn an_export_run_sends_the_token_to_every_part_and_reads_back() {
    let c = client();
    let k = full_key();
    let plain = body(&c.export_run(&k, &export_run(), None).unwrap());
    assert_eq!(plain["load"]["checkpoint_path"], CHECKPOINT);
    assert_eq!(plain["merged"][0]["format_type"], "16-bit (FP16)");
    assert_eq!(plain["gguf"]["quantization_method"][1], "Q8_0");
    assert!(plain.get("lora").is_none());
    assert!(plain["load"].get("hf_token").is_none());
    let request = c.export_run(&k, &export_run(), Some(&token())).unwrap();
    let sent = body(&request);
    assert_eq!(sent["load"]["hf_token"], "hf_secrettoken99");
    assert_eq!(sent["merged"][0]["hf_token"], "hf_secrettoken99");
    assert_eq!(sent["gguf"]["hf_token"], "hf_secrettoken99");
    assert!(sent.get("hf_token").is_none());
    assert!(!format!("{request:?}").contains("hf_secret"));

    // Studio refuses ref: handles on export; a push needs a repo and a token;
    // a folder never climbs out.
    let mut handle = export_run();
    handle.load.checkpoint_path = "ref:5e1d2c3b4a5968778695a4b3c2d1e0f9".to_owned();
    assert!(matches!(
        c.export_run(&k, &handle, None),
        Err(BuildRefused::BadTraining(_))
    ));
    let mut push = export_run();
    push.merged[0].target.push_to_hub = true;
    push.merged[0].target.repo_id = Some("someone/journal-notes".to_owned());
    assert!(matches!(
        c.export_run(&k, &push, None),
        Err(BuildRefused::BadTraining(_))
    ));
    assert!(c.export_run(&k, &push, Some(&token())).is_ok());
    let mut climb = export_run();
    climb.merged[0].target.save_directory = "../../elsewhere".to_owned();
    assert_eq!(c.export_run(&k, &climb, None), Err(BuildRefused::BadPart));
    let mut empty = export_run();
    empty.merged.clear();
    empty.gguf = None;
    assert_eq!(c.export_run(&k, &empty, None), Err(BuildRefused::BadPart));
    // A cancel always names its run.
    assert_eq!(
        body(&c.export_cancel(&k, "ft-export-20261222-1030").unwrap()),
        serde_json::json!({"expected_op_id": "ft-export-20261222-1030"})
    );

    let run: ExportRun = read(200, &fixture("export_run.json")).unwrap();
    assert_eq!(run.phase, ExportPhase::Success);
    assert!(run.phase.is_over());
    assert_eq!(
        run.output_paths(),
        ["journal-notes-gguf", "journal-notes-lora"]
    );
    let status: ExportStatus = read(200, &fixture("export_status.json")).unwrap();
    assert_eq!(status.run.unwrap().id, "ft-export-20261222-1030");
    let running: ExportStatus = read(200, &fixture("export_status_running.json")).unwrap();
    assert!(running.is_export_active);
    assert!(!running.run.unwrap().phase.is_over());
    let answer: ExportAnswer = read(200, &fixture("export_answer.json")).unwrap();
    assert_eq!(answer.output_path(), Some("journal-notes-gguf"));
    let cancelled: ExportAnswer = read(200, &fixture("export_cancelled.json")).unwrap();
    assert!(cancelled.success && cancelled.output_path().is_none());
    assert!(matches!(
        read::<ExportAnswer>(400, &fixture("export_failed.json")),
        Err(AnswerError::Refused { status: 400, .. })
    ));
    assert!(matches!(
        read::<ExportAnswer>(400, &fixture("export_push_without_token.json")),
        Err(AnswerError::Refused { .. })
    ));
    let decision: DecisionInfo = read(200, &fixture("export_decision_info.json")).unwrap();
    let decision = decision.decision.unwrap();
    assert_eq!(decision.layout, "laya");
    assert_eq!(decision.default_quantization, "Q8_0");
    let moe: MoeInfo = read(200, &fixture("export_moe_info.json")).unwrap();
    assert!(moe.num_experts.is_none());
    let probe: CompressorProbe = read(200, &fixture("export_compressor_probe.json")).unwrap();
    assert!(probe.needs_consent && !probe.ready);
    let logs: ExportLogs = read(200, &fixture("export_logs.json")).unwrap();
    assert_eq!(logs.cursor, 42);
    assert_eq!(logs.entries[1].stream, "stderr");
    let checkpoints: CheckpointList = read(200, &fixture("models_checkpoints.json")).unwrap();
    let run = checkpoints.run(RUN).unwrap();
    assert_eq!(run.checkpoints.len(), 2);
    assert_eq!(run.peft_type.as_deref(), Some("LORA"));
}

#[test]
fn the_export_log_stream_reads_in_any_pieces() {
    let stream = fixture("export_logs_stream.txt");
    for cut in [1, 7, 33, stream.len()] {
        let mut reader = ExportLogReader::new();
        let mut events = Vec::new();
        for piece in stream.chunks(cut) {
            events.extend(reader.feed(piece).unwrap());
        }
        assert_eq!(events.len(), 4, "pieces of {cut}");
        assert!(matches!(&events[0], ExportLogEvent::Line(l) if l.seq == 41));
        assert_eq!(events[1], ExportLogEvent::Heartbeat);
        assert_eq!(events[3], ExportLogEvent::Complete);
        assert!(reader.is_done());
        assert_eq!(reader.last_seq(), Some(42));
    }
    let mut reader = ExportLogReader::new();
    let events = reader
        .feed(b"event: error\ndata: {\"error\": \"worker died\"}\n\n")
        .unwrap();
    assert_eq!(events, [ExportLogEvent::Failed("worker died".to_owned())]);
    assert!(reader.feed(b"event: log\ndata: {}\n\n").is_err());
    let request = client().export_logs_stream(&full_key(), Some(42)).unwrap();
    assert_eq!(header(&request, "Accept"), Some("text/event-stream"));
    assert_eq!(query_of(&request), "since=42");
}

#[test]
fn files_and_fine_tuning_jobs_read() {
    let file: FileObject = read(200, &fixture("ft_file.json")).unwrap();
    assert_eq!(file.filename, "notes.jsonl");
    let files: Page<FileObject> = read(200, &fixture("ft_files.json")).unwrap();
    assert_eq!(files.data.len(), 1);
    let job: Job = read(200, &fixture("ft_job.json")).unwrap();
    assert_eq!(job.status, JobStatus::Succeeded);
    assert_eq!(job.fine_tuned_model.as_deref(), Some(RUN));
    let jobs: Page<Job> = read(200, &fixture("ft_jobs.json")).unwrap();
    assert_eq!(jobs.data[0].status, JobStatus::Queued);
    let events: Page<JobEvent> = read(200, &fixture("ft_events.json")).unwrap();
    assert_eq!(events.data[0].data.as_ref().unwrap().train_loss, Some(1.41));
    assert!(events.data[1].data.is_none());
    let checkpoints: Page<JobCheckpoint> = read(200, &fixture("ft_checkpoints.json")).unwrap();
    assert_eq!(
        checkpoints.data[0].fine_tuned_model_checkpoint,
        format!("{RUN}/checkpoint-60")
    );
    // Pause and resume, which the client never builds, come back in OpenAI's
    // envelope.
    assert!(matches!(
        read::<Job>(400, &fixture("ft_pause_refused.json")),
        Err(AnswerError::Refused { status: 400, detail }) if detail.contains("not supported")
    ));

    let c = client();
    let k = full_key();
    let upload = c.file_upload(&k, "notes.jsonl", b"{}\n").unwrap();
    let text = String::from_utf8(upload.body.clone().unwrap()).unwrap();
    assert!(text.contains("name=\"purpose\"\r\n\r\nfine-tune\r\n"));
    assert!(text.contains("filename=\"notes.jsonl\""));
    assert!(text.trim_end().ends_with("--"));
    assert_eq!(c.file(&k, "file-../x"), Err(BuildRefused::BadPart));
    assert_eq!(
        c.fine_tuning_job(&k, "job_1/../x"),
        Err(BuildRefused::BadPart)
    );
    let create = c
        .fine_tuning_create(
            &k,
            &JobRequest {
                model: "unsloth/Qwen3-0.6B".to_owned(),
                training_file: "file-3f2a".to_owned(),
                ..JobRequest::default()
            },
            Some(&token()),
        )
        .unwrap();
    assert_eq!(body(&create)["hf_token"], "hf_secrettoken99");
    assert!(!format!("{create:?}").contains("hf_secret"));
    let jobs = c.fine_tuning_jobs(&k, Some(JOB), Some(500)).unwrap();
    assert_eq!(query_of(&jobs), format!("after={JOB}&limit=100"));
}
