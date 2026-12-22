//! Contract tests for the models and chat routes (the third coverage PR):
//! the hub and its downloads, the fit check, the engines, and the
//! inference routes beyond plain chat, against fixtures written by hand
//! from the pinned Unsloth source (see `fixtures/README.md`).

use std::collections::BTreeSet;

use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::api::{ChatCompletion, ChatMessage, ChatRequest, ModelList, Role};
use flinttrade_studio::client::{
    AnswerError, BuildRefused, Client, Method, Request, Route, read, read_settled,
};
use flinttrade_studio::engines::{Backend, Engine, LlamaAction, LlamaBackend, LlamaUpdateStatus};
use flinttrade_studio::hub::{
    ActiveDownloads, AddScanFolder, Cached, CachedTarget, CancelAnswer, CancelDownload,
    DeleteImpact, Deleted, DownloadProgress, DownloadRequest, DownloadStarted, DownloadState,
    DownloadStatus, HfToken, LocalModels, LocalTarget, ModelScopeSearch, Quants, Repo, RepoKind,
    ScanFolder, TokenCheck, TokenState, Transport,
};
use flinttrade_studio::inference::{
    ActiveGenerations, AnthropicMessage, CancelState, CancelTarget, Cancelled, ChatRunRequest,
    CompactRequest, Completion, CompletionRequest, CountTokensRequest, Detokenized,
    EmbeddingRequest, Embeddings, EstimateRequest, InputTokens, LoadProgress, LoadedModels,
    MacCheck, Managed, MemoryEstimate, MessagesAnswer, MessagesRequest, OpenAiAccount, Props,
    ResponsesAnswer, ResponsesRequest, SamplingDefaults, TokenCount, Tokens, ToolDecision,
    ValidateRequest, Validated,
};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::models::{
    ChatTemplate, DeleteFinetuned, Fit, KvEstimate, KvQuery, ModelConfig, fit,
};
use serde_json::Value;

const REPO: &str = "unsloth/Qwen3-4B-Instruct-2507-GGUF";
const BASE: &str = "http://127.0.0.1:8888";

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

fn chat_messages() -> Vec<ChatMessage> {
    vec![ChatMessage {
        role: Role::User,
        content: "Which strike has the most open interest?".to_owned(),
    }]
}

/// One call of every method this PR adds, in the route table's order.
#[allow(clippy::too_many_lines)]
fn every_new_request() -> Vec<Request> {
    let c = client();
    let k = full_key();
    let a = assistant_key();
    let token = HfToken::new("hf_testtoken".to_owned()).unwrap();
    let target = CachedTarget {
        repo_id: REPO.to_owned(),
        variant: Some("Q4_K_M".to_owned()),
        cache_path: Some("ref:9a8b7c6d5e4f30211203948576a5b4c3".to_owned()),
    };
    let local = LocalTarget {
        path: "ref:3f1c2a9b8e7d6c5b4a39281706f5e4d3".to_owned(),
        id: None,
    };
    let folder = AddScanFolder {
        path: "D:\\models".to_owned(),
        recursive: Some(true),
    };
    let repo = Repo {
        kind: RepoKind::Models,
        owner: "Qwen",
        name: "Qwen3-4B",
    };
    let datasets = Repo {
        kind: RepoKind::Datasets,
        ..repo
    };
    let account = OpenAiAccount::default();
    let chat = ChatRequest {
        model: REPO.to_owned(),
        messages: chat_messages(),
        ..ChatRequest::default()
    };
    let messages = MessagesRequest {
        model: REPO.to_owned(),
        max_tokens: 256,
        messages: vec![AnthropicMessage {
            role: "user",
            content: "Hello".to_owned(),
        }],
        ..MessagesRequest::default()
    };
    vec![
        c.engines(&k).unwrap(),
        c.engine_install(&k, "vllm", false).unwrap(),
        c.engine_cancel(&k, "vllm").unwrap(),
        c.engine_remove(&k, "sglang").unwrap(),
        c.engine_rollback(&k, "strata").unwrap(),
        c.wsl_remove(&k).unwrap(),
        c.llama_update_status(&k, true).unwrap(),
        c.llama_update(&k).unwrap(),
        c.llama_changelog(&k, Some("b7400"), Some("b7466")).unwrap(),
        c.llama_backend(&k, false).unwrap(),
        c.llama_backend_switch(&k, Backend::Cuda).unwrap(),
        c.hub_active_downloads(&k, None).unwrap(),
        c.hub_cached_gguf(&k).unwrap(),
        c.hub_cached_models(&k).unwrap(),
        c.hub_checkpoint_update(&k, "unsloth/Qwen3-4B").unwrap(),
        c.hub_delete_cached(&k, &target, true).unwrap(),
        c.hub_delete_impact(&k, &target).unwrap(),
        c.hub_download(
            &k,
            &DownloadRequest {
                repo_id: REPO.to_owned(),
                gguf_variant: Some("Q8_0".to_owned()),
                transport_mode: Some(Transport::Http),
                update_cache_path: None,
            },
        )
        .unwrap(),
        c.hub_download_progress(&k, "unsloth/Qwen3-4B", 8_044_936_192)
            .unwrap(),
        c.hub_download_status(&k, REPO, Some("Q8_0")).unwrap(),
        c.hub_download_cancel(
            &k,
            &CancelDownload {
                repo_id: REPO.to_owned(),
                gguf_variant: Some("Q8_0".to_owned()),
                generation: Some(3),
            },
        )
        .unwrap(),
        c.hub_engram_delete(&k, REPO, "fp16").unwrap(),
        c.hub_gguf_progress(&k, REPO, "Q8_0", 4_280_405_600)
            .unwrap(),
        c.hub_gguf_variants(&k, REPO, false).unwrap(),
        c.hub_hidden_models(&k).unwrap(),
        c.hub_local(&k).unwrap(),
        c.hub_local_delete(&k, &local).unwrap(),
        c.hub_local_reveal(&k, &local).unwrap(),
        c.hub_models_folder(&k).unwrap(),
        c.hub_orphans(&k).unwrap(),
        c.hub_proxy(&k, "hfm-1a2b/api/models/unsloth/Qwen3-4B")
            .unwrap(),
        c.hub_proxy_head(&k, "hfm-1a2b/unsloth/Qwen3-4B/resolve/main/config.json")
            .unwrap(),
        c.hub_scan_folders(&k).unwrap(),
        c.hub_scan_folder_add(&k, &folder).unwrap(),
        c.hub_scan_folder_remove(&k, 4).unwrap(),
        c.hub_sdxl_checkpoint(&k, "stabilityai/sdxl", "sd_xl_base_1.0.safetensors")
            .unwrap(),
        c.hub_token_validate(&k, &token).unwrap(),
        c.hub_transport_status(&k, REPO, Some("Q8_0")).unwrap(),
        c.hub_unsloth_models(&k).unwrap(),
        c.modelscope_ping(),
        c.modelscope_ping_head(),
        c.modelscope_search(&k, RepoKind::Models, &ModelScopeSearch::default())
            .unwrap(),
        c.modelscope_repo(&k, repo).unwrap(),
        c.modelscope_auth_check(&k, repo).unwrap(),
        c.modelscope_paths_info(&k, repo, "master", &["config.json".to_owned()])
            .unwrap(),
        c.modelscope_revision(&k, repo, "master").unwrap(),
        c.modelscope_tree(&k, repo, "master", None).unwrap(),
        c.modelscope_tree(&k, repo, "master", Some("onnx")).unwrap(),
        c.modelscope_page(datasets).unwrap(),
        c.modelscope_file(datasets, "master", "data/train.jsonl", false)
            .unwrap(),
        c.modelscope_file(datasets, "master", "data/train.jsonl", true)
            .unwrap(),
        c.modelscope_page(repo).unwrap(),
        c.modelscope_file(repo, "master", "config.json", false)
            .unwrap(),
        c.modelscope_file(repo, "master", "config.json", true)
            .unwrap(),
        c.models_browse_folders(&k, None).unwrap(),
        c.models_cached_gguf(&k).unwrap(),
        c.models_cached_path(&k, REPO, Some("Q4_K_M")).unwrap(),
        c.models_cached_models(&k).unwrap(),
        c.model_check_embedding(&k, "unsloth/bge-small-en-v1.5")
            .unwrap(),
        c.model_check_vision(&k, "unsloth/Qwen3-VL-4B").unwrap(),
        c.models_checkpoints(&k).unwrap(),
        c.model_config(&k, "unsloth/Qwen3-4B-Instruct-2507", false)
            .unwrap(),
        c.models_delete_cached(&k, &target).unwrap(),
        c.models_delete_finetuned(
            &k,
            &DeleteFinetuned {
                model_path: "/home/u/.unsloth/outputs/run-1".to_owned(),
                source: "training".to_owned(),
                export_type: None,
                gguf_variant: None,
            },
        )
        .unwrap(),
        c.model_discard_code(&k, "someone/custom-code-model")
            .unwrap(),
        c.models_download_progress(&k, "unsloth/Qwen3-4B").unwrap(),
        c.model_export_size(&k, "unsloth/Qwen3-4B").unwrap(),
        c.models_gguf_progress(&k, REPO, "Q8_0", 4_280_405_600)
            .unwrap(),
        c.models_gguf_variants(&k, REPO).unwrap(),
        c.kv_cache_estimate(
            &k,
            &KvQuery {
                repo_id: REPO.to_owned(),
                quant: "Q4_K_M".to_owned(),
                n_ctx: Some(16_384),
                ..KvQuery::default()
            },
        )
        .unwrap(),
        c.models_list(&k).unwrap(),
        c.models_local(&k).unwrap(),
        c.models_loras(&k).unwrap(),
        c.models_lora_base(&k, "/home/u/.unsloth/outputs/run-1")
            .unwrap(),
        c.models_recommended_folders(&k).unwrap(),
        c.model_code_scan(&k, "someone/custom-code-model").unwrap(),
        c.models_reveal_cached(&k, &target).unwrap(),
        c.models_scan_folders(&k).unwrap(),
        c.models_scan_folder_add(&k, &folder).unwrap(),
        c.models_scan_folder_remove(&k, 4).unwrap(),
        c.chat_template(&k, REPO, Some("Q4_K_M")).unwrap(),
        c.chat_template_check(&k, "{{ messages }}").unwrap(),
        c.active_generations(&a, None).unwrap(),
        c.mac_check(&k, MacCheck::AnePrefill, REPO).unwrap(),
        c.artifact_frame(),
        c.artifact_page_create(&k, "<p>chart</p>", false).unwrap(),
        c.artifact_page("tok_abc").unwrap(),
        c.artifact_react_compile(&k, "export default () => null", true)
            .unwrap(),
        c.browser_action_result(&k, Some("s1"), "act-1", &serde_json::json!({}))
            .unwrap(),
        c.cancel(&a, &CancelTarget::CancelId("ft-assistant-7".to_owned()))
            .unwrap(),
        c.cancel_status(&a, "ft-assistant-7").unwrap(),
        c.chat_run(
            &k,
            &ChatRunRequest {
                run_id: "run-1".to_owned(),
                thread_id: "thread-1".to_owned(),
                user_message_id: "m1".to_owned(),
                assistant_message_id: "m2".to_owned(),
                request_payload: chat.clone(),
            },
        )
        .unwrap(),
        c.chat_runs_active(&k, "thread-1").unwrap(),
        c.chat_run_get(&k, "run-1").unwrap(),
        c.chat_run_cancel(&k, "run-1").unwrap(),
        c.chat_run_events(&k, "run-1", Some(12)).unwrap(),
        c.chat_compact(
            &a,
            &CompactRequest {
                messages: chat_messages(),
                context_length: 4096,
                max_tokens: 512,
                preserve_indices: vec![0],
            },
        )
        .unwrap(),
        c.chat_resume(&a, "stream-1", 0).unwrap(),
        c.chat_resume_stop(&a, "stream-1").unwrap(),
        c.count_tokens(
            &a,
            &CountTokensRequest {
                model: REPO.to_owned(),
                messages: chat_messages(),
                reserve_output_tokens: Some(512),
            },
        )
        .unwrap(),
        c.completions(
            &a,
            &CompletionRequest {
                model: REPO.to_owned(),
                prompt: "Is the trend up? Answer:".to_owned(),
                max_tokens: 1,
                logprobs: Some(2),
                ..CompletionRequest::default()
            },
        )
        .unwrap(),
        c.embeddings(
            &a,
            &EmbeddingRequest::new("unsloth/bge-small-en-v1.5".to_owned(), vec!["a".into()]),
        )
        .unwrap(),
        c.estimate_memory(
            &k,
            &EstimateRequest {
                model_path: REPO.to_owned(),
                gguf_variant: Some("Q4_K_M".to_owned()),
                n_ctx: 16_384,
                ..EstimateRequest::default()
            },
        )
        .unwrap(),
        c.openai_container_create(&k, &account, "scratch", 20)
            .unwrap(),
        c.openai_container_delete(&k, &account, "cntr_1").unwrap(),
        c.openai_containers(&k, &account).unwrap(),
        c.mac_check(&k, MacCheck::FastVerify, REPO).unwrap(),
        c.generate_stream(&a, &chat_messages(), 256).unwrap(),
        c.install_transformers(&k, "5.0.0").unwrap(),
        c.mac_check(&k, MacCheck::Int8Prefill, REPO).unwrap(),
        c.llama_flags(&k, true).unwrap(),
        c.load_progress(&a).unwrap(),
        c.loaded_models(&a).unwrap(),
        c.mcp_app_frame(),
        c.media_catalog(&a).unwrap(),
        c.messages(&a, &messages).unwrap(),
        c.messages_count_tokens(&a, &messages).unwrap(),
        c.mac_check(&k, MacCheck::MlxDrafters, REPO).unwrap(),
        c.model_entry(&a, REPO).unwrap(),
        c.monitor_clear(&k).unwrap(),
        c.monitor(&k).unwrap(),
        c.monitor_delete(&k, "entry-1").unwrap(),
        c.monitor_entry(&k, "entry-1").unwrap(),
        c.responses(
            &a,
            &ResponsesRequest {
                model: REPO.to_owned(),
                input: "Hello".to_owned(),
                ..ResponsesRequest::default()
            },
        )
        .unwrap(),
        c.sampling_defaults(&a, REPO, Some("Q4_K_M"), true).unwrap(),
        c.sandbox_list(&k, "s1").unwrap(),
        c.sandbox_open(&k, "s1", "chart.png").unwrap(),
        c.sandbox_reveal(&k, "s1", None).unwrap(),
        c.sandbox_upload(&k, "s1", "notes.txt", b"hello", false)
            .unwrap(),
        c.sandbox_file(&k, "s1", "out/chart.png", false).unwrap(),
        c.sandbox_file(&k, "s1", "out/chart.png", true).unwrap(),
        c.tool_approval_status(&k, "s1", "ap-1").unwrap(),
        c.tool_confirm(&k, "s1", "ap-1", ToolDecision::Deny)
            .unwrap(),
        c.tool_task(&k, "thread-1", "build", 40).unwrap(),
        c.tool_task_stop(&k, "task-1").unwrap(),
        c.transformers_check(&k, "unsloth/Qwen3-4B").unwrap(),
        c.validate(
            &k,
            &ValidateRequest {
                model_path: REPO.to_owned(),
                gguf_variant: Some("Q4_K_M".to_owned()),
                include_context_length: true,
            },
        )
        .unwrap(),
        c.detokenize(&a, &[785, 3349]).unwrap(),
        c.metrics(&k).unwrap(),
        c.llama_models(&a).unwrap(),
        c.llama_load(&k, "unsloth/Qwen3-4B-Instruct-2507-GGUF:Q4_K_M")
            .unwrap(),
        c.llama_unload(&k, REPO).unwrap(),
        c.props(&a).unwrap(),
        c.slots(&k).unwrap(),
        c.tokenize(&a, "The market opened.").unwrap(),
    ]
}

/// The routes the docs and the first two coverage PRs built.
const EARLIER: usize = 42;
/// The routes this PR built; the later PRs' follow in the table.
const THIS_PR: std::ops::Range<usize> = EARLIER..EARLIER + 145;

#[test]
fn every_new_route_has_a_method_that_builds_its_method_and_path() {
    let requests = every_new_request();
    let built: BTreeSet<String> = requests.iter().map(|r| format!("{:?}", r.route)).collect();
    let wanted: BTreeSet<String> = Route::ALL[THIS_PR]
        .iter()
        .map(|r| format!("{r:?}"))
        .collect();
    assert_eq!(built, wanted);
    assert_eq!(wanted.len(), 145);
    for request in &requests {
        let route = request.route;
        assert_eq!(request.method, route.method(), "{route:?}");
        assert!(
            fills(route.path(), path_of(request)),
            "{route:?}: {}",
            request.url
        );
        // A key goes only where the route takes one, and never in the
        // address.
        assert_eq!(
            header(request, "Authorization").is_some(),
            route.needs().is_some(),
            "{route:?}"
        );
        assert!(!request.url.contains("sk-unsloth"), "{route:?}");
        assert!(!format!("{request:?}").contains("sk-unsloth"), "{route:?}");
    }
}

#[test]
fn the_assistants_key_reaches_chat_and_reads_only() {
    let c = client();
    let a = assistant_key();
    assert!(matches!(
        c.hub_download(
            &a,
            &DownloadRequest {
                repo_id: REPO.to_owned(),
                ..DownloadRequest::default()
            }
        ),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::HubDownload
        })
    ));
    assert!(matches!(
        c.llama_update(&a),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
    assert!(matches!(
        c.llama_load(&a, REPO),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
    assert!(matches!(
        c.engine_install(&a, "vllm", true),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
    assert!(c.tokenize(&a, "x").is_ok());
    assert!(c.loaded_models(&a).is_ok());
    // Every route the Assistant's key reaches is chat, a count, a list of
    // models or a cancel: nothing that loads, downloads, deletes or
    // installs.
    for &route in &Route::ALL[THIS_PR] {
        if route.needs() == Some(Access::Inference) {
            assert!(
                matches!(route.method(), Method::Get | Method::Post | Method::Delete),
                "{route:?}"
            );
            for step in route.path().split('/') {
                assert!(
                    !matches!(
                        step,
                        "hub" | "engines" | "llama" | "load" | "unload" | "sandbox" | "models"
                    ) || matches!(route, Route::ModelEntry | Route::LlamaModels),
                    "{route:?}"
                );
            }
        }
    }
}

#[test]
fn chat_bodies_always_turn_studios_tools_off() {
    let c = client();
    let a = assistant_key();
    let k = full_key();
    let count = c
        .count_tokens(
            &a,
            &CountTokensRequest {
                model: REPO.to_owned(),
                messages: chat_messages(),
                reserve_output_tokens: None,
            },
        )
        .unwrap();
    assert_eq!(body(&count)["enable_tools"], false);
    let messages = MessagesRequest {
        model: REPO.to_owned(),
        max_tokens: 64,
        messages: vec![AnthropicMessage {
            role: "user",
            content: "Hi".to_owned(),
        }],
        ..MessagesRequest::default()
    };
    assert_eq!(
        body(&c.messages(&a, &messages).unwrap())["enable_tools"],
        false
    );
    assert_eq!(
        body(&c.messages_count_tokens(&a, &messages).unwrap())["enable_tools"],
        false
    );
    let run = c
        .chat_run(
            &k,
            &ChatRunRequest {
                run_id: "run-1".to_owned(),
                thread_id: "t".to_owned(),
                user_message_id: "u".to_owned(),
                assistant_message_id: "v".to_owned(),
                request_payload: ChatRequest {
                    model: REPO.to_owned(),
                    messages: chat_messages(),
                    ..ChatRequest::default()
                },
            },
        )
        .unwrap();
    let run = body(&run);
    assert_eq!(run["requestPayload"]["enable_tools"], false);
    assert_eq!(run["runId"], "run-1");
    // Messages need max_tokens.
    assert_eq!(
        c.messages(
            &a,
            &MessagesRequest {
                max_tokens: 0,
                ..messages
            }
        ),
        Err(BuildRefused::NotSent)
    );
}

#[test]
fn a_strict_json_chat_is_repeatable_and_does_not_think() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": { "bias": { "enum": ["up", "down", "flat"] } },
        "required": ["bias"]
    });
    let chat = ChatRequest::strict_json(REPO.to_owned(), chat_messages(), "bias", schema, 7);
    let request = client().chat(&assistant_key(), &chat).unwrap();
    let sent = body(&request);
    assert_eq!(sent["enable_tools"], false);
    assert_eq!(sent["enable_thinking"], false);
    assert_eq!(sent["seed"], 7);
    assert_eq!(sent["temperature"], 0.0);
    assert_eq!(sent["response_format"]["type"], "json_schema");
    assert_eq!(sent["response_format"]["json_schema"]["strict"], true);
    assert_eq!(sent["response_format"]["json_schema"]["name"], "bias");
    // The plain chat sends none of the new fields.
    let plain = ChatRequest {
        model: REPO.to_owned(),
        messages: chat_messages(),
        ..ChatRequest::default()
    };
    let sent = body(&client().chat(&assistant_key(), &plain).unwrap());
    for field in ["seed", "response_format", "enable_thinking", "cancel_id"] {
        assert!(sent.get(field).is_none(), "{field}");
    }
    let answer: ChatCompletion = read(200, &fixture("chat_completion.json")).unwrap();
    assert!(answer.text().is_some());
}

#[test]
fn log_probabilities_come_from_text_completion() {
    let request = client()
        .completions(
            &assistant_key(),
            &CompletionRequest {
                model: REPO.to_owned(),
                prompt: "Answer yes or no:".to_owned(),
                max_tokens: 1,
                temperature: Some(0.0),
                seed: Some(1),
                logprobs: Some(2),
                ..CompletionRequest::default()
            },
        )
        .unwrap();
    assert_eq!(request.url, format!("{BASE}/v1/completions"));
    let sent = body(&request);
    assert_eq!(sent["logprobs"], 2);
    assert_eq!(sent["max_tokens"], 1);
    let answer: Completion = read(200, &fixture("completion_logprobs.json")).unwrap();
    let steps = &answer.choices[0].logprobs.as_ref().unwrap().content;
    assert_eq!(steps[0].token, " yes");
    assert!((steps[0].logprob + 0.105).abs() < 1e-9);
    assert_eq!(steps[0].top_logprobs[1].token, " no");
    // No answer length, or a grammar and a schema together, is not sent.
    let c = client();
    assert_eq!(
        c.completions(
            &assistant_key(),
            &CompletionRequest {
                model: REPO.to_owned(),
                prompt: "x".to_owned(),
                ..CompletionRequest::default()
            }
        ),
        Err(BuildRefused::NotSent)
    );
    assert_eq!(
        c.completions(
            &assistant_key(),
            &CompletionRequest {
                model: REPO.to_owned(),
                prompt: "x".to_owned(),
                max_tokens: 4,
                grammar: Some("root ::= \"y\"".to_owned()),
                json_schema: Some(serde_json::json!({})),
                ..CompletionRequest::default()
            }
        ),
        Err(BuildRefused::NotSent)
    );
}

#[test]
fn embeddings_tokens_and_counts_read() {
    let embeddings: Embeddings = read(200, &fixture("embeddings.json")).unwrap();
    assert_eq!(embeddings.data.len(), 2);
    assert_eq!(embeddings.data[1].index, 1);
    assert_eq!(embeddings.data[0].embedding.len(), 3);
    let count: TokenCount = read(200, &fixture("token_count.json")).unwrap();
    assert_eq!(count.input_tokens, 412);
    assert_eq!(count.fits_context, Some(true));
    let tokens: Tokens = read(200, &fixture("tokenize.json")).unwrap();
    assert_eq!(tokens.tokens.len(), 4);
    let text: Detokenized = read(200, &fixture("detokenize.json")).unwrap();
    assert_eq!(text.content, "The market opened.");
    let messages: MessagesAnswer = read(200, &fixture("messages_answer.json")).unwrap();
    assert_eq!(messages.text(), "Calls are heavier at 24000.");
    let count: InputTokens = read(200, &fixture("messages_count.json")).unwrap();
    assert_eq!(count.input_tokens, 40);
    let responses: ResponsesAnswer = read(200, &fixture("responses_answer.json")).unwrap();
    assert_eq!(responses.text(), "Calls are heavier at 24000.");
    assert!(
        client()
            .embeddings(
                &assistant_key(),
                &EmbeddingRequest::new("m".to_owned(), vec![])
            )
            .is_err()
    );
}

#[test]
fn the_hub_lists_models_and_quants() {
    let local: LocalModels = read(200, &fixture("hub_local.json")).unwrap();
    assert_eq!(local.models.len(), 2);
    assert_eq!(local.models[0].source, "hf_cache");
    assert!(local.models[0].capabilities.can_chat);
    assert!(local.models[0].capabilities.requires_variant);
    // A key sees no path: a model at a path has a ref handle instead.
    assert!(local.models.iter().all(|m| m.path.is_empty()));
    assert!(
        local.models[1]
            .load_id
            .as_deref()
            .unwrap()
            .starts_with("ref:")
    );

    let quants: Quants = read(200, &fixture("hub_gguf_variants.json")).unwrap();
    assert_eq!(quants.default_variant.as_deref(), Some("Q4_K_M"));
    let q8 = quants.find("Q8_0").unwrap();
    assert!(!q8.downloaded && q8.partial);
    assert_eq!(q8.download_remaining_bytes, Some(1_980_405_600));
    let older: Quants = read(200, &fixture("models_gguf_variants.json")).unwrap();
    assert_eq!(older.context_length, Some(262_144));
    assert_eq!(older.variants[0].context_length, Some(262_144));

    let cached: Cached = read(200, &fixture("hub_cached_gguf.json")).unwrap();
    assert!(!cached.scan_confirmed);
    assert_eq!(
        cached.cached[0].cache_ref.as_deref(),
        Some("ref:9a8b7c6d5e4f30211203948576a5b4c3")
    );

    let request = client().hub_gguf_variants(&full_key(), REPO, true).unwrap();
    assert_eq!(
        query_of(&request),
        "repo_id=unsloth%2FQwen3-4B-Instruct-2507-GGUF&offline=true"
    );
}

#[test]
fn a_download_is_started_polled_and_cancelled() {
    let c = client();
    let k = full_key();
    let request = c
        .hub_download(
            &k,
            &DownloadRequest {
                repo_id: REPO.to_owned(),
                gguf_variant: Some("Q8_0".to_owned()),
                ..DownloadRequest::default()
            },
        )
        .unwrap();
    assert_eq!(
        body(&request),
        serde_json::json!({ "repo_id": REPO, "gguf_variant": "Q8_0" })
    );
    let started: DownloadStarted = read(202, &fixture("hub_download_started.json")).unwrap();
    assert!(started.accepted);
    assert_eq!(started.generation, 3);
    // 202 with accepted false: nothing started.
    let not: DownloadStarted = read(202, &fixture("hub_download_not_accepted.json")).unwrap();
    assert!(!not.accepted);

    let status: DownloadStatus = read(200, &fixture("hub_download_status.json")).unwrap();
    assert_eq!(status.state, DownloadState::Running);
    assert!(!status.state.is_over());
    assert_eq!(status.attempt, 2);
    let newer: DownloadStatus = read(200, &fixture("hub_download_status_new.json")).unwrap();
    assert_eq!(newer.state, DownloadState::Unknown);

    let progress: DownloadProgress = read(200, &fixture("hub_download_progress.json")).unwrap();
    assert!((progress.fraction().unwrap() - 0.5373).abs() < 1e-9);
    let unmeasured: DownloadProgress =
        read(200, &fixture("hub_download_progress_unmeasured.json")).unwrap();
    assert_eq!(unmeasured.fraction(), None);

    let active: ActiveDownloads = read(200, &fixture("hub_active_downloads.json")).unwrap();
    assert_eq!(active.downloads[0].variant.as_deref(), Some("Q8_0"));

    let cancel = c
        .hub_download_cancel(
            &k,
            &CancelDownload {
                repo_id: REPO.to_owned(),
                gguf_variant: Some("Q8_0".to_owned()),
                generation: Some(3),
            },
        )
        .unwrap();
    assert_eq!(body(&cancel)["generation"], 3);
    let answer: CancelAnswer = read(202, &fixture("hub_download_cancel.json")).unwrap();
    assert_eq!(answer.state, "cancelling");
    assert_eq!(
        c.hub_download(&k, &DownloadRequest::default()),
        Err(BuildRefused::BadPart)
    );
}

#[test]
fn deletes_carry_their_body_and_ask_the_impact_first() {
    let c = client();
    let k = full_key();
    let target = CachedTarget {
        repo_id: REPO.to_owned(),
        variant: Some("Q4_K_M".to_owned()),
        cache_path: Some("ref:9a8b7c6d5e4f30211203948576a5b4c3".to_owned()),
    };
    let delete = c.hub_delete_cached(&k, &target, true).unwrap();
    assert_eq!(delete.method, Method::Delete);
    assert_eq!(
        body(&delete),
        serde_json::json!({
            "repo_id": REPO,
            "variant": "Q4_K_M",
            "cache_path": "ref:9a8b7c6d5e4f30211203948576a5b4c3",
            "only_if_orphan": true,
        })
    );
    let impact: DeleteImpact = read(200, &fixture("hub_delete_impact.json")).unwrap();
    assert_eq!(impact.reclaimed_bytes, 2_497_281_120);
    assert_eq!(impact.blocked_by, ["loaded"]);
    let deleted: Deleted = read(200, &fixture("hub_deleted.json")).unwrap();
    assert_eq!(deleted.status, "deleted");
    let scan: ScanFolder = read(200, &fixture("hub_scan_folder.json")).unwrap();
    assert!(scan.path.is_empty());
}

#[test]
fn the_fit_check_reads_studios_estimate() {
    let estimate: KvEstimate = read(200, &fixture("kv_cache_estimate.json")).unwrap();
    const GB: u64 = 1 << 30;
    // An RTX 3070 with 7 GB free: the 4B model at 16k context fits.
    assert_eq!(fit(&estimate, Some(7 * GB)), Fit::Fits);
    assert_eq!(fit(&estimate, Some(3 * GB)), Fit::PartlyOnProcessor);
    assert_eq!(fit(&estimate, Some(GB)), Fit::TooBig);
    let unknown: KvEstimate = read(200, &fixture("kv_cache_estimate_unknown.json")).unwrap();
    assert_eq!(unknown, KvEstimate::default());
    assert_eq!(fit(&unknown, Some(7 * GB)), Fit::Unknown);

    let request = client()
        .kv_cache_estimate(
            &full_key(),
            &KvQuery {
                repo_id: REPO.to_owned(),
                quant: "Q4_K_M".to_owned(),
                n_ctx: Some(16_384),
                cache_type_kv: Some("q8_0".to_owned()),
                n_parallel: Some(1),
                disable_vision: false,
            },
        )
        .unwrap();
    assert_eq!(
        query_of(&request),
        "repo_id=unsloth%2FQwen3-4B-Instruct-2507-GGUF&quant=Q4_K_M&n_ctx=16384&cache_type_kv=q8_0&n_parallel=1"
    );

    let memory: MemoryEstimate = read(200, &fixture("estimate_memory.json")).unwrap();
    assert!(memory.available);
    assert_eq!(memory.gpu_bytes, 3_401_580_544);
    let missing: MemoryEstimate =
        read(200, &fixture("estimate_memory_not_downloaded.json")).unwrap();
    assert_eq!(missing.reason.as_deref(), Some("not_downloaded"));
}

#[test]
fn a_model_id_keeps_its_slash_in_the_path_and_nothing_can_climb_out() {
    let c = client();
    let k = full_key();
    let request = c
        .model_config(&k, "unsloth/Qwen3-4B-Instruct-2507", true)
        .unwrap();
    assert_eq!(
        request.url,
        format!("{BASE}/api/models/config/unsloth/Qwen3-4B-Instruct-2507?as_decision=true")
    );
    let entry = c
        .model_entry(&assistant_key(), "unsloth/Qwen3-4B-GGUF:Q4_K_M")
        .unwrap();
    assert_eq!(
        entry.url,
        format!("{BASE}/v1/models/unsloth/Qwen3-4B-GGUF%3AQ4_K_M")
    );
    for bad in ["", "a/../b", "..", "a\nb", "./x"] {
        assert_eq!(
            c.model_config(&k, bad, false),
            Err(BuildRefused::BadPart),
            "{bad:?}"
        );
    }
    // A name that may not hold a slash has it escaped.
    let status = c.cancel_status(&assistant_key(), "a/b").unwrap();
    assert_eq!(status.url, format!("{BASE}/api/inference/cancel/a%2Fb"));
    assert_eq!(
        c.engine_install(&k, "../x", true),
        Err(BuildRefused::BadPart)
    );
    let long = "a".repeat(4097);
    assert_eq!(
        c.hub_gguf_variants(&k, &long, false),
        Err(BuildRefused::BadPart)
    );
}

#[test]
fn a_hugging_face_token_goes_in_its_header_and_never_prints() {
    let c = client();
    let k = full_key();
    let token = HfToken::new("hf_secretvalue".to_owned()).unwrap();
    let request = c.hub_token_validate(&k, &token).unwrap();
    assert_eq!(
        header(&request, "X-Unsloth-HF-Token"),
        Some("hf_secretvalue")
    );
    assert!(!request.url.contains("hf_secret"));
    assert!(!format!("{request:?}").contains("hf_secret"));
    let size = c
        .model_export_size(&k, "unsloth/Qwen3-4B")
        .unwrap()
        .with_hf_token(&token);
    assert_eq!(header(&size, "X-HF-Token"), Some("hf_secretvalue"));
    let proxy = c
        .hub_proxy(&k, "hfm-1a2b/api/models/x")
        .unwrap()
        .with_hf_token(&token);
    assert_eq!(
        header(&proxy, "X-HF-Authorization"),
        Some("Bearer hf_secretvalue")
    );
    assert!(!format!("{proxy:?}").contains("hf_secret"));
    let check: TokenCheck = read(200, &fixture("hub_token_rate_limited.json")).unwrap();
    assert_eq!(check.status, TokenState::RateLimited);
    assert_eq!(check.retry_after_seconds, Some(30));
}

#[test]
fn modelscope_reads_go_through_studio_and_writes_are_never_built() {
    let c = client();
    let k = full_key();
    let search = c
        .modelscope_search(
            &k,
            RepoKind::Models,
            &ModelScopeSearch {
                search: Some("qwen gguf".to_owned()),
                page: Some(2),
                ..ModelScopeSearch::default()
            },
        )
        .unwrap();
    assert_eq!(
        search.url,
        format!("{BASE}/api/hub/modelscope/api/models?search=qwen%20gguf&p=2")
    );
    let repo = Repo {
        kind: RepoKind::Models,
        owner: "Qwen",
        name: "Qwen3-4B",
    };
    let info = c
        .modelscope_paths_info(
            &k,
            repo,
            "master",
            &["config.json".to_owned(), "a b.json".to_owned()],
        )
        .unwrap();
    assert_eq!(
        info.body.as_deref(),
        Some(&b"paths=config.json&paths=a%20b.json"[..])
    );
    assert_eq!(
        header(&info, "Content-Type"),
        Some("application/x-www-form-urlencoded")
    );
    let file = c
        .modelscope_file(repo, "master", "onnx/model.onnx", true)
        .unwrap();
    assert_eq!(file.method, Method::Head);
    assert_eq!(header(&file, "Authorization"), None);
    // No route of the client writes to ModelScope.
    for route in Route::ALL {
        if route.path().starts_with("/api/hub/modelscope/") {
            assert!(
                route.method() == Method::Get
                    || route.method() == Method::Head
                    || *route == Route::ModelScopePathsInfo,
                "{route:?}"
            );
        }
    }
}

#[test]
fn engines_and_llama_cpp_read() {
    let engines: Vec<Engine> = read(200, &fixture("engines.json")).unwrap();
    assert_eq!(engines.len(), 2);
    assert!(engines[0].unsupported_reason.is_some());
    assert_eq!(engines[0].host.as_deref(), Some("wsl"));
    assert!(engines[1].installed && engines[1].current);
    let status: LlamaUpdateStatus = read(200, &fixture("llama_update_status.json")).unwrap();
    assert!(status.update_available);
    assert_eq!(status.latest_tag.as_deref(), Some("b7466"));
    assert_eq!(status.job.state, "idle");
    // An update answers 200 whether it started or not.
    let refused: LlamaAction = read(200, &fixture("llama_update_refused.json")).unwrap();
    assert!(!refused.started);
    assert_eq!(refused.reason.as_deref(), Some("already_running"));
    let backend: LlamaBackend = read(200, &fixture("llama_backend.json")).unwrap();
    assert_eq!(backend.backend.as_deref(), Some("cuda"));
    let switch = client()
        .llama_backend_switch(&full_key(), Backend::Cpu)
        .unwrap();
    assert_eq!(body(&switch), serde_json::json!({ "backend": "cpu" }));
    let install = client().engine_install(&full_key(), "vllm", false).unwrap();
    assert_eq!(query_of(&install), "repair=false");
}

#[test]
fn the_model_in_memory_reads() {
    let progress: LoadProgress = read(200, &fixture("load_progress.json")).unwrap();
    assert_eq!(progress.phase.as_deref(), Some("mmap"));
    assert!((progress.fraction - 0.5).abs() < 1e-9);
    let loaded: LoadedModels = read(200, &fixture("loaded_models.json")).unwrap();
    assert!(loaded.data[0].primary);
    assert_eq!(loaded.data[0].vram_fit_context_length, Some(40_960));
    let active: ActiveGenerations = read(200, &fixture("active_generations.json")).unwrap();
    assert_eq!((active.count, active.parallel_slots), (1, 4));
    let cancelled: Cancelled = read(200, &fixture("cancelled.json")).unwrap();
    assert_eq!(cancelled.cancelled, 1);
    let state: CancelState = read(200, &fixture("cancel_state.json")).unwrap();
    assert_eq!(state.state, "stopped");
    let cancel = client()
        .cancel(
            &assistant_key(),
            &CancelTarget::CancelId("ft-assistant-7".to_owned()),
        )
        .unwrap();
    assert_eq!(
        body(&cancel),
        serde_json::json!({ "cancel_id": "ft-assistant-7" })
    );
    let validated: Validated = read(200, &fixture("validate.json")).unwrap();
    assert!(validated.valid && validated.is_gguf);
    assert_eq!(validated.context_length, Some(262_144));
    let props: Props = read(200, &fixture("props.json")).unwrap();
    assert_eq!(props.total_slots, Some(4));
    let sampling: SamplingDefaults = read(200, &fixture("sampling_defaults.json")).unwrap();
    assert_eq!(sampling.top_k, Some(20));
    let config: ModelConfig = read(200, &fixture("model_config.json")).unwrap();
    assert_eq!(config.max_position_embeddings, Some(262_144));
    let template: ChatTemplate = read(200, &fixture("chat_template.json")).unwrap();
    assert_eq!(template.supports_reasoning, Some(false));
    // The llama.cpp-style load reads its late failure like the main load.
    let managed: Managed = read_settled(200, &fixture("managed_load.json")).unwrap();
    assert!(managed.success);
    assert!(matches!(
        read_settled::<Managed>(200, &fixture("load_deferred_error.json")),
        Err(AnswerError::Refused { status: 409, .. })
    ));
    let models: ModelList = read(200, &fixture("models.json")).unwrap();
    assert!(!models.data.is_empty());
}

#[test]
fn uploads_and_files_ask_for_what_they_are() {
    let c = client();
    let k = full_key();
    let upload = c
        .sandbox_upload(&k, "s1", "C:\\notes\\day one.txt", b"hello", true)
        .unwrap();
    let content_type = header(&upload, "Content-Type").unwrap();
    assert!(content_type.starts_with("multipart/form-data; boundary=flinttrade-file-"));
    let sent = String::from_utf8(upload.body.clone().unwrap()).unwrap();
    assert!(sent.contains("name=\"file\"; filename=\"day_one.txt\""));
    assert_eq!(query_of(&upload), "overwrite=true");
    assert_eq!(
        c.sandbox_upload(&k, "s1", "x.txt", b"", false),
        Err(BuildRefused::BadPart)
    );
    let file = c.sandbox_file(&k, "s1", "out/chart.png", false).unwrap();
    assert_eq!(header(&file, "Accept"), Some("*/*"));
    assert_eq!(
        c.sandbox_file(&k, "s1", "../secret", false),
        Err(BuildRefused::BadPart)
    );
    let frame = c.artifact_frame();
    assert_eq!(header(&frame, "Accept"), Some("text/html"));
    assert_eq!(header(&frame, "Authorization"), None);
    let events = c.chat_run_events(&k, "run-1", Some(12)).unwrap();
    assert_eq!(header(&events, "Accept"), Some("text/event-stream"));
    assert_eq!(query_of(&events), "after=12");
}
