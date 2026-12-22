//! Contract tests for Studio's own settings (the seventh coverage PR):
//! loading and keeping models, downloads, limits, the embedder, devices,
//! preview sharing, interface preferences, the translation history, the
//! sandbox and the training presets, against fixtures written by hand from
//! the pinned Unsloth source (see `fixtures/README.md`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use flinttrade_studio::client::{BuildRefused, Client, Method, Request, Route, read};
use flinttrade_studio::hub::HfToken;
use flinttrade_studio::images::Preset;
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::settings::{
    AutoSwitch, AutoSwitchChange, Caches, ChatBackgroundSettings, ChatMemory, ChatPreferences,
    CodingAgents, Deleted, DeveloperMode, Device, DownloadSpeedLimit, DownloadTransport,
    EmbeddingChoice, EmbeddingModel, EmbeddingPlan, FirstTokenTimeout, HelperPrecache, HfCache,
    HubSettings, IgpuNotice, LastLocalModel, LearnedMemory, LlamaCppPath, LoadOverrides, LocalKind,
    ManagedProviderUrls, MlWarmup, ModelAlias, ModelAliases, ModelMemory, MultiModel,
    MultiModelMode, Onboarding, PinnedModels, Prefs, PresetKind, ProjectsHome, Rotated,
    SamplingDefaults, SandboxJob, SandboxStatus, Source, SttDevice, Switch, ToolResultLimit,
    TrainingPresetParams, TrainingPresets, Translation, Translations, Transport, UploadLimit,
    VramBudget, WarmupFeature, XetNotice, needs_the_market_lock,
};
use serde_json::{Value, json};

const BASE: &str = "http://127.0.0.1:8888";

/// The routes the docs and the first six coverage PRs built.
const EARLIER: usize = 541;

/// The settings routes of this PR.
const SETTINGS: std::ops::Range<usize> = EARLIER..EARLIER + 85;

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn client() -> Client {
    Client::new(flinttrade_studio::address::StudioAddress::parse(BASE).unwrap())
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

fn map(value: Value) -> BTreeMap<String, Value> {
    serde_json::from_value(value).unwrap()
}

fn translation() -> Translation {
    Translation {
        id: "t-0001".to_owned(),
        at: 1_766_388_000_000,
        source: "Bazaar band hai.".to_owned(),
        output: "The market is closed.".to_owned(),
        target: "en".to_owned(),
        from: Some("hi".to_owned()),
        model: None,
        settings: None,
        clipped: None,
    }
}

fn embedder() -> EmbeddingChoice {
    EmbeddingChoice {
        embedding_model: "unsloth/embeddinggemma-300m".to_owned(),
        gguf_repo: Some("unsloth/embeddinggemma-300m-GGUF".to_owned()),
        backend: Some("llama".to_owned()),
        force: false,
    }
}

#[allow(clippy::too_many_lines)]
fn every_settings_request() -> Vec<Request> {
    let c = client();
    let k = full_key();
    let preset = Preset {
        name: "Desk style".to_owned(),
        params: TrainingPresetParams::default(),
    };
    let alias = ModelAlias {
        name: "desk-chat".to_owned(),
        model: "unsloth/Qwen3-4B-Instruct-2507-GGUF".to_owned(),
        load_settings: None,
    };
    let pins = PinnedModels {
        pinned: Some(vec!["unsloth/Qwen3-4B-Instruct-2507-GGUF".to_owned()]),
        ..PinnedModels::default()
    };
    let load = map(json!({ "max_seq_length": 8192, "gpu_layers": -1 }));
    let sampling = BTreeMap::from([("temperature".to_owned(), Some(0.2))]);
    vec![
        c.training_presets(&k).unwrap(),
        c.training_presets_save(&k, "Default", &TrainingPresetParams::default())
            .unwrap(),
        c.training_preset_save(&k, &preset).unwrap(),
        c.preset_delete(&k, PresetKind::Training, "Desk style")
            .unwrap(),
        c.hf_cache(&k).unwrap(),
        c.hf_cache_move(&k, Some("D:\\models")).unwrap(),
        c.projects_home(&k).unwrap(),
        c.caches(&k).unwrap(),
        c.llama_cpp_path(&k).unwrap(),
        c.multi_model(&k).unwrap(),
        c.multi_model_set(&k, MultiModelMode::Off).unwrap(),
        c.upload_limit(&k).unwrap(),
        c.upload_limit_set(&k, 1024).unwrap(),
        c.first_token_timeout(&k).unwrap(),
        c.first_token_timeout_set(&k, 5).unwrap(),
        c.tool_result_limit(&k).unwrap(),
        c.tool_result_limit_set(&k, 16_000).unwrap(),
        c.ml_warmup(&k).unwrap(),
        c.ml_warmup_set(&k, &[WarmupFeature::Hardware]).unwrap(),
        c.helper_precache(&k).unwrap(),
        c.helper_precache_set(&k, false).unwrap(),
        c.developer_mode(&k).unwrap(),
        c.developer_mode_set(&k, Some(false), None).unwrap(),
        c.download_transport(&k).unwrap(),
        c.download_transport_set(&k, Transport::Http).unwrap(),
        c.download_speed_limit(&k).unwrap(),
        c.download_speed_limit_set(&k, Some(50.0)).unwrap(),
        c.hub_settings(&k).unwrap(),
        c.xet_notice_reserve(&k, 1).unwrap(),
        c.igpu_notice(&k).unwrap(),
        c.igpu_notice_dismiss(&k, Some(2.0)).unwrap(),
        c.igpu_notice_restore(&k).unwrap(),
        c.chat_preferences(&k).unwrap(),
        c.chat_preferences_set(&k, false).unwrap(),
        c.chat_preferences_migrate(&k, Some(true)).unwrap(),
        c.model_memory(&k).unwrap(),
        c.model_memory_set(&k, Some(false), None).unwrap(),
        c.last_local_model(&k).unwrap(),
        c.last_local_model_set(
            &k,
            "unsloth/Qwen3-4B-Instruct-2507-GGUF",
            LocalKind::Gguf,
            Some("Q4_K_M"),
            1_766_388_000_000,
            1_766_388_000_500,
        )
        .unwrap(),
        c.pinned_models(&k).unwrap(),
        c.pinned_models_set(&k, &pins).unwrap(),
        c.vram_budget(&k).unwrap(),
        c.vram_budget_set(&k, Some(0.9)).unwrap(),
        c.coding_agents(&k).unwrap(),
        c.auto_switch(&k).unwrap(),
        c.auto_switch_set(
            &k,
            &AutoSwitchChange {
                auto_unload_idle_seconds: Some(0),
                ..AutoSwitchChange::default()
            },
        )
        .unwrap(),
        c.model_aliases(&k).unwrap(),
        c.model_aliases_set(&k, &[alias], Some("5d41402abc4b2a76"))
            .unwrap(),
        c.load_overrides(&k, Some("unsloth/Qwen3-4B-Instruct-2507-GGUF"), None)
            .unwrap(),
        c.load_override_set(&k, "unsloth/Qwen3-4B-Instruct-2507-GGUF", Some(&load))
            .unwrap(),
        c.model_sampling_defaults(&k, None).unwrap(),
        c.sampling_default_set(&k, "unsloth/Qwen3-4B-Instruct-2507-GGUF", Some(&sampling))
            .unwrap(),
        c.embedding_model(&k).unwrap(),
        c.embedding_model_resolve(&k, "unsloth/embeddinggemma-300m", None)
            .unwrap(),
        c.embedding_model_set(&k, &embedder(), None).unwrap(),
        c.embedding_model_unload(&k).unwrap(),
        c.embedding_device_set(&k, Device::Cpu).unwrap(),
        c.embedding_model_reset(&k).unwrap(),
        c.stt_device(&k).unwrap(),
        c.stt_device_set(&k, Device::Cpu, false).unwrap(),
        c.preview_links_rotate(&k).unwrap(),
        c.preview_sharing(&k).unwrap(),
        c.preview_sharing_set(&k, false).unwrap(),
        c.managed_provider_urls(&k).unwrap(),
        c.current_date_prompt(&k).unwrap(),
        c.current_date_prompt_set(&k, false).unwrap(),
        c.chat_memory(&k).unwrap(),
        c.personalization(&k).unwrap(),
        c.personalization_set(&k, &map(json!({ "appearance": { "theme": "dark" } })))
            .unwrap(),
        c.client_preferences(&k).unwrap(),
        c.client_preferences_set(&k, &map(json!({ "timeFormat": "24h" })))
            .unwrap(),
        c.onboarding(&k).unwrap(),
        c.onboarding_set(&k, &["welcome"], false).unwrap(),
        c.chat_background(&k).unwrap(),
        c.chat_background_adjust(&k, &map(json!({ "blur": 8 })))
            .unwrap(),
        c.chat_background_clear(&k).unwrap(),
        c.translate_history(&k).unwrap(),
        c.translate_history_add(&k, &translation(), &[]).unwrap(),
        c.translate_history_import(&k, &[translation()]).unwrap(),
        c.translate_history_delete(&k, "t-0001").unwrap(),
        c.translate_history_clear(&k).unwrap(),
        c.sandbox_status(&k, false).unwrap(),
        c.sandbox_prepare(&k).unwrap(),
        c.sandbox_setup(&k).unwrap(),
        c.learned_memory(&k, None, Some("t-research-1")).unwrap(),
    ]
}

#[test]
fn every_settings_route_has_a_method_that_builds_its_method_and_path() {
    let requests = every_settings_request();
    let built: BTreeSet<String> = requests.iter().map(|r| format!("{:?}", r.route)).collect();
    let wanted: BTreeSet<String> = Route::ALL[SETTINGS]
        .iter()
        .map(|r| format!("{r:?}"))
        .collect();
    assert_eq!(built, wanted);
    assert_eq!(wanted.len(), 85);
    for request in &requests {
        let route = request.route;
        assert!(route.path().starts_with("/api/settings/"), "{route:?}");
        assert_eq!(request.method, route.method(), "{route:?}");
        assert!(
            fills(route.path(), path_of(request)),
            "{route:?}: {}",
            request.url
        );
        assert_eq!(
            header(request, "Authorization"),
            Some("Bearer sk-unsloth-fullkey01"),
            "{route:?}"
        );
        let shown = format!("{request:?}");
        assert!(!shown.contains("fullkey01"), "{route:?}");
        // A PUT or POST that changes a setting sends JSON; a GET, DELETE or
        // a bare POST sends nothing.
        match request.method {
            Method::Put => assert_eq!(header(request, "Content-Type"), Some("application/json")),
            Method::Get | Method::Delete => assert!(request.body.is_none(), "{route:?}"),
            _ => {}
        }
    }
}

#[test]
fn settings_take_the_full_key_never_the_order_key() {
    let c = client();
    let a = assistant_key();
    for &route in &Route::ALL[SETTINGS] {
        assert_eq!(route.needs(), Some(Access::Full), "{route:?}");
    }
    assert!(matches!(
        c.vram_budget(&a),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::VramBudget
        })
    ));
    assert!(matches!(
        c.multi_model_set(&a, MultiModelMode::Off),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
}

#[test]
fn changes_that_can_unload_a_model_wait_for_the_market_lock() {
    let locked: HashSet<Route> = Route::ALL
        .iter()
        .copied()
        .filter(|&r| needs_the_market_lock(r))
        .collect();
    let wanted = HashSet::from([
        Route::MultiModelSet,
        Route::VramBudgetSet,
        Route::ModelMemorySet,
        Route::AutoSwitchSet,
        Route::LoadOverrideSet,
        Route::EmbeddingModelSet,
        Route::EmbeddingModelUnload,
        Route::EmbeddingDeviceSet,
        Route::EmbeddingModelReset,
        Route::SttDeviceSet,
        Route::HfCacheMove,
    ]);
    assert_eq!(locked, wanted);
    // Reading never needs it, and nothing outside the settings does.
    for route in locked {
        assert_ne!(route.method(), Method::Get, "{route:?}");
        assert!(route.path().starts_with("/api/settings/"), "{route:?}");
    }
    // Aliases never reach the Decision API, and sampling defaults are
    // overridden by every request FlintTrade sends: no lock.
    assert!(!needs_the_market_lock(Route::ModelAliasesSet));
    assert!(!needs_the_market_lock(Route::SamplingDefaultSet));
    assert!(!needs_the_market_lock(Route::DecisionSettings));
}

#[test]
fn requests_are_shaped_as_studio_reads_them() {
    let c = client();
    let k = full_key();
    let r = c.multi_model_set(&k, MultiModelMode::Fit).unwrap();
    assert_eq!(body(&r), json!({ "mode": "fit" }));
    let r = c.vram_budget_set(&k, None).unwrap();
    assert_eq!(body(&r), json!({ "fraction": null }));
    let r = c.preset_delete(&k, PresetKind::Image, " Wide ").unwrap();
    assert_eq!(path_of(&r), "/api/settings/generation-presets/image/custom");
    assert_eq!(query_of(&r), "name=Wide");
    let r = c
        .auto_switch_set(
            &k,
            &AutoSwitchChange {
                enabled: Some(false),
                ..AutoSwitchChange::default()
            },
        )
        .unwrap();
    assert_eq!(body(&r), json!({ "enabled": false }));
    let r = c.model_memory_set(&k, None, Some(true)).unwrap();
    assert_eq!(
        body(&r),
        json!({ "keep_resident": null, "no_ram_reserve": true })
    );
    let r = c.developer_mode_set(&k, None, Some(false)).unwrap();
    assert_eq!(body(&r), json!({ "claude_agent": false }));
    // An override is replaced whole, and removed by name alone.
    let load = map(json!({ "max_seq_length": 8192 }));
    let r = c
        .load_override_set(&k, "unsloth/gemma-3-1b-it", Some(&load))
        .unwrap();
    assert_eq!(
        body(&r),
        json!({ "model_id": "unsloth/gemma-3-1b-it", "max_seq_length": 8192, "remove": false })
    );
    let r = c
        .load_override_set(&k, "unsloth/gemma-3-1b-it", None)
        .unwrap();
    assert_eq!(
        body(&r),
        json!({ "model_id": "unsloth/gemma-3-1b-it", "remove": true })
    );
    let r = c
        .load_overrides(&k, Some("unsloth/gemma-3-1b-it"), Some("Q4_K_M"))
        .unwrap();
    assert_eq!(
        query_of(&r),
        "model_id=unsloth%2Fgemma-3-1b-it&gguf_variant=Q4_K_M"
    );
    let r = c
        .last_local_model_set(&k, "m", LocalKind::Model, None, 5, 6)
        .unwrap();
    assert_eq!(
        body(&r),
        json!({ "id": "m", "kind": "model", "gguf_variant": null, "loaded_at": 5, "client_now": 6 })
    );
    let r = c
        .translate_history_add(&k, &translation(), &["t-0000"])
        .unwrap();
    assert_eq!(body(&r)["entry"]["from"], "hi");
    assert_eq!(body(&r)["removes"], json!(["t-0000"]));
    let r = c.onboarding_set(&k, &["welcome", "models"], true).unwrap();
    assert_eq!(
        body(&r),
        json!({ "pages": ["welcome", "models"], "completed": true })
    );
    let r = c.caches(&k).unwrap();
    assert_eq!(query_of(&r), "", "measuring again is for Studio's window");
}

#[test]
fn a_hugging_face_token_goes_where_each_route_reads_it_and_is_never_printed() {
    let c = client();
    let k = full_key();
    let token = HfToken::new("hf_secrettoken99".to_owned()).unwrap();
    let r = c
        .embedding_model_resolve(&k, "google/embeddinggemma-300m", Some(&token))
        .unwrap();
    assert_eq!(header(&r, "X-Unsloth-HF-Token"), Some("hf_secrettoken99"));
    assert!(!r.url.contains("hf_secret"));
    let r = c
        .embedding_model_set(&k, &embedder(), Some(&token))
        .unwrap();
    assert_eq!(body(&r)["hf_token"], "hf_secrettoken99");
    assert_eq!(body(&r)["force"], false);
    assert!(!format!("{r:?}").contains("hf_secret"));
    let r = c.embedding_model_set(&k, &embedder(), None).unwrap();
    assert!(body(&r).get("hf_token").is_none());
}

#[test]
fn settings_studio_would_refuse_or_flinttrade_never_sends_are_caught_first() {
    let c = client();
    let k = full_key();
    let bad = |r: Result<Request, BuildRefused>| {
        assert!(
            matches!(
                r,
                Err(BuildRefused::BadSetting(_) | BuildRefused::BadMedia(_))
            ),
            "{r:?}"
        );
    };
    bad(c.upload_limit_set(&k, 0));
    bad(c.upload_limit_set(&k, 8193));
    bad(c.tool_result_limit_set(&k, 1999));
    bad(c.tool_result_limit_set(&k, 200_001));
    bad(c.first_token_timeout_set(&k, 10_081));
    bad(c.vram_budget_set(&k, Some(0.05)));
    bad(c.vram_budget_set(&k, Some(1.01)));
    bad(c.download_speed_limit_set(&k, Some(-1.0)));
    bad(c.download_speed_limit_set(&k, Some(f64::NAN)));
    bad(c.developer_mode_set(&k, None, None));
    bad(c.model_memory_set(&k, None, None));
    bad(c.auto_switch_set(&k, &AutoSwitchChange::default()));
    bad(c.hf_cache_move(&k, Some("  ")));
    bad(c.training_preset_save(
        &k,
        &Preset {
            name: "Default".to_owned(),
            params: TrainingPresetParams::default(),
        },
    ));
    bad(c.preset_delete(&k, PresetKind::Video, "Default"));
    bad(c.preset_delete(&k, PresetKind::Video, &"x".repeat(81)));
    bad(c.pinned_models_set(&k, &PinnedModels::default()));
    bad(c.pinned_models_set(
        &k,
        &PinnedModels {
            embedding: Some(vec!["m".to_owned(); 513]),
            ..PinnedModels::default()
        },
    ));
    let alias = |name: &str| ModelAlias {
        name: name.to_owned(),
        model: "unsloth/gemma-3-1b-it".to_owned(),
        load_settings: None,
    };
    bad(c.model_aliases_set(&k, &[alias("desk chat")], None));
    bad(c.model_aliases_set(&k, &vec![alias("a"); 101], None));
    bad(c.onboarding_set(&k, &["Welcome"], false));
    bad(c.chat_background_adjust(&k, &map(json!({ "blur": [1, 2] }))));
    bad(c.personalization_set(&k, &map(json!({ "saved": true }))));
    bad(c.embedding_model_set(
        &k,
        &EmbeddingChoice {
            backend: Some("connection".to_owned()),
            ..embedder()
        },
        None,
    ));
    bad(c.translate_history_import(
        &k,
        &[Translation {
            id: String::new(),
            ..translation()
        }],
    ));
    bad(c.sampling_default_set(
        &k,
        "m",
        Some(&BTreeMap::from([(
            "temperature".to_owned(),
            Some(f64::INFINITY),
        )])),
    ));
    // The global system prompt reaches every chat and scheduled run: Studio
    // takes it from its window only, and FlintTrade never sends it.
    assert_eq!(
        c.client_preferences_set(
            &k,
            &map(json!({ "globalSystemPrompt": { "systemPrompt": "x" } }))
        ),
        Err(BuildRefused::NotSent)
    );
    // Extra llama.cpp arguments are never sent.
    assert_eq!(
        c.load_override_set(
            &k,
            "m",
            Some(&map(
                json!({ "llama_extra_args": ["--rpc", "10.0.0.2:50052"] })
            ))
        ),
        Err(BuildRefused::NotSent)
    );
    assert_eq!(
        c.translate_history_delete(&k, &"t".repeat(65)),
        Err(BuildRefused::BadPart)
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn every_settings_answer_reads() {
    let presets: TrainingPresets = read(200, &fixture("settings_training_presets.json")).unwrap();
    assert_eq!(presets.active_preset, "Desk style");
    assert_eq!(presets.custom_presets[0].params.lr_scheduler, "cosine");
    assert!(presets.saved);
    let saved: flinttrade_studio::images::Saved =
        read(200, &fixture("settings_saved.json")).unwrap();
    assert!(saved.saved);
    let deleted: Deleted = read(200, &fixture("settings_deleted.json")).unwrap();
    assert!(deleted.deleted);
    let cache: HfCache = read(200, &fixture("settings_hf_cache.json")).unwrap();
    assert_eq!(cache.source, Source::Default);
    assert!(cache.writable);
    let home: ProjectsHome = read(200, &fixture("settings_projects_home.json")).unwrap();
    assert!(!home.is_custom);
    let caches: Caches = read(200, &fixture("settings_caches.json")).unwrap();
    assert_eq!(caches.caches.len(), 2);
    assert_eq!(
        caches.caches[1].blocked_reason.as_deref(),
        Some("Nothing to remove.")
    );
    let path: LlamaCppPath = read(200, &fixture("settings_llama_cpp_path.json")).unwrap();
    assert!(path.resolved_binary.is_some());
    let multi: MultiModel = read(200, &fixture("settings_multi_model.json")).unwrap();
    assert_eq!(multi.mode, MultiModelMode::Off);
    let upload: UploadLimit = read(200, &fixture("settings_upload_limit.json")).unwrap();
    assert_eq!(upload.max_upload_size_bytes, 500 * 1024 * 1024);
    let first: FirstTokenTimeout =
        read(200, &fixture("settings_first_token_timeout.json")).unwrap();
    assert_eq!(first.max_minutes, 10_080);
    let tools: ToolResultLimit = read(200, &fixture("settings_tool_result_limit.json")).unwrap();
    assert_eq!(tools.max_chars, 16_000);
    let warm: MlWarmup = read(200, &fixture("settings_ml_warmup.json")).unwrap();
    assert_eq!(
        warm.features,
        [WarmupFeature::Hardware, WarmupFeature::Text]
    );
    let helper: HelperPrecache = read(200, &fixture("settings_helper_precache.json")).unwrap();
    assert!(helper.enabled);
    let dev: DeveloperMode = read(200, &fixture("settings_developer_mode.json")).unwrap();
    assert!(!dev.video_cpu_applicable);
    let transport: DownloadTransport =
        read(200, &fixture("settings_download_transport.json")).unwrap();
    assert_eq!(transport.auto_resolves_to, "xet");
    let speed: DownloadSpeedLimit =
        read(200, &fixture("settings_download_speed_limit.json")).unwrap();
    assert_eq!(speed.mbps, None);
    let hub: HubSettings = read(200, &fixture("settings_hub.json")).unwrap();
    assert_eq!(hub.active_source, "huggingface");
    let xet: XetNotice = read(200, &fixture("settings_xet_notice.json")).unwrap();
    assert_eq!((xet.shown, xet.limit), (1, 3));
    let igpu: IgpuNotice = read(200, &fixture("settings_igpu_notice.json")).unwrap();
    assert_eq!(igpu.dismissed_at_gb, None);
    let chat: ChatPreferences = read(200, &fixture("settings_chat_preferences.json")).unwrap();
    assert!(chat.show_model_disclaimer);
    let memory: ModelMemory = read(200, &fixture("settings_model_memory.json")).unwrap();
    assert_eq!(memory.memlock_limit_bytes, None);
    let last: LastLocalModel = read(200, &fixture("settings_last_local_model.json")).unwrap();
    assert_eq!(last.kind, Some(LocalKind::Gguf));
    let pins: PinnedModels = read(200, &fixture("settings_pinned_models.json")).unwrap();
    assert_eq!(pins.connected, None);
    let vram: VramBudget = read(200, &fixture("settings_vram_budget.json")).unwrap();
    assert!((vram.fraction - 0.97).abs() < 1e-9);
    let agents: CodingAgents = read(200, &fixture("settings_coding_agents.json")).unwrap();
    assert_eq!(agents.detected, ["codex", "vscode"]);
    let switch: AutoSwitch = read(200, &fixture("settings_auto_switch.json")).unwrap();
    assert!(!switch.idle_unload_active);
    let aliases: ModelAliases = read(200, &fixture("settings_model_aliases.json")).unwrap();
    assert_eq!(aliases.aliases[0].name, "desk-chat");
    let overrides: LoadOverrides = read(200, &fixture("settings_load_overrides.json")).unwrap();
    assert_eq!(
        overrides.resolved_key.as_deref(),
        Some("unsloth/Qwen3-4B-Instruct-2507-GGUF")
    );
    let sampling: SamplingDefaults =
        read(200, &fixture("settings_sampling_defaults.json")).unwrap();
    assert_eq!(sampling.defaults.len(), 1);
    let embed: EmbeddingModel = read(200, &fixture("settings_embedding_model.json")).unwrap();
    assert_eq!(embed.embedding_device, Device::Cpu);
    let plan: EmbeddingPlan = read(200, &fixture("settings_embedding_plan.json")).unwrap();
    assert_eq!(plan.size_bytes, Some(328_576_736));
    let stt: SttDevice = read(200, &fixture("settings_stt_device.json")).unwrap();
    assert_eq!(stt.device, Device::Cpu);
    let rotated: Rotated = read(200, &fixture("settings_rotated.json")).unwrap();
    assert!(rotated.rotated);
    let sharing: Switch = read(200, &fixture("settings_preview_sharing.json")).unwrap();
    assert!(!sharing.enabled);
    let urls: ManagedProviderUrls =
        read(200, &fixture("settings_managed_provider_urls.json")).unwrap();
    assert!(!urls.allowed);
    let date: Switch = read(200, &fixture("settings_current_date_prompt.json")).unwrap();
    assert!(date.enabled, "the date reaches chat prompts");
    let notes: ChatMemory = read(200, &fixture("settings_chat_memory.json")).unwrap();
    assert_eq!(notes.max_bytes, 65_536);
    let me: Prefs = read(200, &fixture("settings_personalization.json")).unwrap();
    assert!(me.saved);
    assert!(me.fields.contains_key("appearance"));
    let prefs: Prefs = read(200, &fixture("settings_client_preferences.json")).unwrap();
    assert_eq!(prefs.fields["timeFormat"], "24h");
    let onboarding: Onboarding = read(200, &fixture("settings_onboarding.json")).unwrap();
    assert_eq!(onboarding.pages, ["welcome", "models"]);
    let background: ChatBackgroundSettings =
        read(200, &fixture("settings_chat_background.json")).unwrap();
    assert_eq!(background.image.unwrap().kind, "image/png");
    let history: Translations = read(200, &fixture("settings_translate_history.json")).unwrap();
    assert_eq!(history.entries[0].from.as_deref(), Some("hi"));
    let sandbox: SandboxStatus = read(200, &fixture("settings_sandbox.json")).unwrap();
    assert_eq!(sandbox.platform, "windows");
    assert_eq!(sandbox.python["available"], false);
    assert!(sandbox.more.contains_key("windows"));
    let job: SandboxJob = read(200, &fixture("settings_sandbox_job.json")).unwrap();
    assert_eq!(job.state, "idle");
    let learned: LearnedMemory = read(200, &fixture("settings_learned_memory.json")).unwrap();
    assert_eq!(learned.project_mode, "default");
    assert_eq!(learned.memory["revision"], 4);
    // The JSON a GET answers is what a PUT sends back for the preferences.
    let back = client()
        .personalization_set(&full_key(), &{
            let mut fields = me.fields;
            fields.retain(|k, _| matches!(k.as_str(), "version" | "profile" | "appearance"));
            fields
        })
        .unwrap();
    assert_eq!(body(&back)["appearance"]["theme"], "dark");
}
