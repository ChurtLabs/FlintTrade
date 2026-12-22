//! Contract tests for the connection routes: version, health, the two
//! keys and their checks, the computer's readings, Studio's update check
//! and its error bodies, against fixtures written by hand from the pinned
//! Unsloth source (see `fixtures/README.md`).

use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::api::{Health, KeyAccess};
use flinttrade_studio::client::{AnswerError, BuildRefused, Client, Method, Route, read};
use flinttrade_studio::error::{Cause, Envelope, StudioError};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::keys::{
    ApiKeyList, ApiKeyUpdate, KeyCheck, ORDER_KEY_NAME, Revoked, check_full_key, check_order_key,
    stale_order_keys,
};
use flinttrade_studio::pin::{STUDIO_RELEASE, UNSLOTH_VERSION};
use flinttrade_studio::system::{
    AuthStatus, CAPABILITIES_OBJECT, Capabilities, DownloadDisk, Gpus, ModelAccess, PinMatch,
    ReleaseNotes, SystemHardware, SystemInfo, SystemLive, TransportCapabilities, UpdateStatus,
    Version,
};

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn client() -> Client {
    Client::new(StudioAddress::parse("http://127.0.0.1:8888").unwrap())
}

fn full_key() -> ApiKey {
    ApiKey::new("sk-unsloth-fullkey01".to_owned(), Access::Full).unwrap()
}

fn assistant_key() -> ApiKey {
    full_key().for_access(Access::Inference)
}

fn header<'a>(headers: &'a [(&'static str, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.as_str())
}

#[test]
fn health_without_a_key_says_less_and_a_key_adds_the_versions() {
    let base: Health = read(200, &fixture("health.json")).unwrap();
    assert!(!base.with_key());
    assert!(base.chat_only);
    assert_eq!(PinMatch::of_health(&base), PinMatch::Unknown);

    let keyed: Health = read(200, &fixture("health_keyed.json")).unwrap();
    assert!(keyed.with_key());
    assert!(!keyed.chat_only && !keyed.hardware_detecting);
    assert_eq!(keyed.version.as_deref(), Some(UNSLOTH_VERSION));
    assert_eq!(keyed.studio_version.as_deref(), Some(STUDIO_RELEASE));
    assert_eq!(keyed.device_type.as_deref(), Some("windows"));
    assert_eq!(keyed.tool_calls_paused, Some(false));
    assert_eq!(PinMatch::of_health(&keyed), PinMatch::Same);

    let detecting: Health = read(200, &fixture("health_detecting.json")).unwrap();
    assert!(detecting.hardware_detecting && detecting.chat_only);
    assert_eq!(detecting.device_type, None);
}

#[test]
fn version_and_capabilities_name_the_release() {
    let request = client().version(&assistant_key()).unwrap();
    assert_eq!(
        (request.method, request.url.as_str()),
        (Method::Get, "http://127.0.0.1:8888/version")
    );
    let version: Version = read(200, &fixture("version.json")).unwrap();
    assert_eq!(version.version, STUDIO_RELEASE);

    assert!(matches!(
        client().capabilities(&assistant_key()),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
    let caps: Capabilities = read(200, &fixture("capabilities.json")).unwrap();
    assert_eq!(caps.object, CAPABILITIES_OBJECT);
    assert_eq!(caps.protocol_version, 1);
    assert_eq!(caps.studio_version, STUDIO_RELEASE);
    assert!(caps.capabilities.tools);
}

#[test]
fn the_sign_in_status_needs_no_key() {
    let request = client().auth_status();
    assert_eq!(request.url, "http://127.0.0.1:8888/api/auth/status");
    assert_eq!(header(&request.headers, "Authorization"), None);
    let status: AuthStatus = read(200, &fixture("auth_status.json")).unwrap();
    assert!(status.initialized && !status.requires_password_change);
    assert_eq!(status.login_mode.as_deref(), Some("single"));
    assert_eq!(status.bootstrap_deadline_seconds, None);
}

#[test]
fn the_full_key_is_checked_on_system_not_health() {
    let request = client().system(&full_key(), false).unwrap();
    assert_eq!(request.url, "http://127.0.0.1:8888/api/system");
    assert_eq!(
        header(&request.headers, "Authorization"),
        Some("Bearer sk-unsloth-fullkey01")
    );
    assert!(format!("{request:?}").contains("(hidden)"));
    assert!(!format!("{request:?}").contains("fullkey01"));
    assert_eq!(
        client().system(&full_key(), true).unwrap().url,
        "http://127.0.0.1:8888/api/system?refresh_memory=true"
    );
    // The Assistant's role never reaches the computer's readings.
    assert!(client().system(&assistant_key(), false).is_err());

    assert_eq!(
        check_full_key(200, &fixture("system.json")),
        KeyCheck::Works
    );
    assert_eq!(
        check_full_key(401, &fixture("error_bad_key.json")),
        KeyCheck::Refused
    );
    assert_eq!(
        check_full_key(401, &fixture("error_placeholder_key.json")),
        KeyCheck::Placeholder
    );
    assert_eq!(
        check_full_key(403, &fixture("error_inference_only.json")),
        KeyCheck::InferenceOnly
    );
    assert_eq!(check_full_key(500, b"{}"), KeyCheck::Unsure);
}

#[test]
fn the_order_key_is_checked_on_version() {
    assert_eq!(
        check_order_key(200, &fixture("version.json")),
        KeyCheck::Works
    );
    assert_eq!(
        check_order_key(401, &fixture("error_bad_key.json")),
        KeyCheck::Refused
    );
    assert_eq!(
        check_order_key(403, &fixture("error_inference_only.json")),
        KeyCheck::Unsure
    );
}

#[test]
fn system_reads_the_computer_and_its_card() {
    let system: SystemInfo = read(200, &fixture("system.json")).unwrap();
    assert_eq!(system.device_backend.as_deref(), Some("cuda"));
    assert_eq!(system.cpu.logical_count, Some(16));
    assert!((system.memory.total_gb - 31.9).abs() < 1e-9);
    assert!(system.disk.is_known());
    assert_eq!(system.models_disk, None);
    assert!(system.gpu.available);
    let card = &system.gpu.devices[0];
    assert_eq!(card.name.as_deref(), Some("NVIDIA GeForce RTX 3070"));
    assert_eq!(card.memory_total_gb, Some(8.0));
    assert_eq!(card.vram_used_gb, Some(2.41));
    assert_eq!(card.temperature_c, Some(48.0));
    assert_eq!(
        system.ml_packages.get("torch").map(String::as_str),
        Some("2.9.1+cu128")
    );

    let cpu: SystemInfo = read(200, &fixture("system_cpu.json")).unwrap();
    assert!(!cpu.gpu.available && cpu.gpu.devices.is_empty());
    assert!(!cpu.disk.is_known(), "zeros mean Studio could not read it");
    assert_eq!(cpu.export_supported, Some(false));

    let unknown: SystemInfo = read(200, &fixture("system_vram_unknown.json")).unwrap();
    let card = &unknown.gpu.devices[0];
    assert_eq!((card.vram_used_gb, card.vram_free_gb), (None, None));
    assert_eq!(card.gpu_utilization_pct, None);
}

#[test]
fn the_other_system_readings_read() {
    let key = full_key();
    for (request, url) in [
        (
            client().system_disk(&key).unwrap(),
            "http://127.0.0.1:8888/api/system/disk",
        ),
        (
            client().gpu_visibility(&key).unwrap(),
            "http://127.0.0.1:8888/api/system/gpu-visibility",
        ),
        (
            client().system_hardware(&key, true).unwrap(),
            "http://127.0.0.1:8888/api/system/hardware?include_details=true",
        ),
        (
            client().system_live(&key).unwrap(),
            "http://127.0.0.1:8888/api/system/live",
        ),
    ] {
        assert_eq!((request.method, request.url.as_str()), (Method::Get, url));
    }
    let disk: DownloadDisk = read(200, &fixture("system_disk.json")).unwrap();
    assert!(disk.disk.is_known());
    let unknown: DownloadDisk = read(200, &fixture("system_disk_unknown.json")).unwrap();
    assert!(!unknown.disk.is_known());

    let visible: Gpus = read(200, &fixture("gpu_visibility.json")).unwrap();
    assert_eq!(visible.backend.as_deref(), Some("cuda"));
    assert_eq!(visible.devices[0].memory_total_gb, Some(8.0));

    let hardware: SystemHardware = read(200, &fixture("system_hardware.json")).unwrap();
    assert_eq!(
        hardware.gpu.gpu_name.as_deref(),
        Some("NVIDIA GeForce RTX 3070")
    );
    assert_eq!(
        hardware
            .versions
            .get("unsloth")
            .cloned()
            .flatten()
            .as_deref(),
        Some(UNSLOTH_VERSION)
    );
    assert_eq!(hardware.versions.get("mlx"), Some(&None));
    assert_eq!(hardware.llama_cpp.as_deref(), Some("b7400"));

    let live: SystemLive = read(200, &fixture("system_live.json")).unwrap();
    assert!(live.has_rates());
    let first: SystemLive = read(200, &fixture("system_live_first.json")).unwrap();
    assert!(!first.has_rates());
    assert_eq!(first.cpu.per_core_percent, None);
}

#[test]
fn studios_update_check_is_read_never_acted_on() {
    let key = full_key();
    assert_eq!(
        client().update_status(&key).unwrap().url,
        "http://127.0.0.1:8888/api/studio/update-status"
    );
    assert_eq!(
        client().install_source(&key).unwrap().url,
        "http://127.0.0.1:8888/api/studio/install-source"
    );
    let update: UpdateStatus = read(200, &fixture("update_status.json")).unwrap();
    assert!(update.update_available);
    assert_eq!(update.latest_version.as_deref(), Some("2026.12.16"));
    let offline: UpdateStatus = read(200, &fixture("update_status_offline.json")).unwrap();
    assert!(!offline.update_available);
    assert_eq!(offline.reason.as_deref(), Some("offline"));
    let source: UpdateStatus = read(200, &fixture("install_source.json")).unwrap();
    assert_eq!(source.install_source, "local_repo");

    assert_eq!(
        client().release_notes(&key, "2026.12.16").unwrap().url,
        "http://127.0.0.1:8888/api/studio/release-notes?version=2026.12.16"
    );
    assert_eq!(
        client().release_notes(&key, "1.0+local").unwrap().url,
        "http://127.0.0.1:8888/api/studio/release-notes?version=1.0%2Blocal"
    );
    for bad in ["latest", "../x", "", "1 0"] {
        assert_eq!(
            client().release_notes(&key, bad),
            Err(BuildRefused::BadVersion),
            "{bad:?}"
        );
    }
    let notes: ReleaseNotes = read(200, &fixture("release_notes.json")).unwrap();
    assert!(notes.matched);
    assert_eq!(notes.tag.as_deref(), Some("v0.1.941-beta"));
    assert!(matches!(
        read::<ReleaseNotes>(422, &fixture("release_notes_bad_version.json")),
        Err(AnswerError::Refused { status: 422, .. })
    ));

    assert_eq!(
        client().transport_capabilities(&key, false).unwrap().url,
        "http://127.0.0.1:8888/api/studio/download-transport-capabilities"
    );
    let transport: TransportCapabilities =
        read(200, &fixture("transport_capabilities.json")).unwrap();
    assert!(transport.http.available && !transport.xet.available);
    assert_eq!(transport.auto_resolves_to, "http");
}

#[test]
fn keys_are_listed_narrowed_and_revoked_by_number() {
    let key = full_key();
    let list_request = client().keys(&key).unwrap();
    assert_eq!(list_request.url, "http://127.0.0.1:8888/api/auth/api-keys");
    assert!(client().keys(&assistant_key()).is_err());

    let list: ApiKeyList = read(200, &fixture("api_keys.json")).unwrap();
    assert_eq!(list.api_keys.len(), 5);
    let newest = list.find("44").unwrap();
    assert_eq!(newest.name, ORDER_KEY_NAME);
    assert_eq!(newest.access, KeyAccess::Inference);
    assert_eq!(
        list.find("3").unwrap().purpose.as_deref(),
        Some("unsloth_start")
    );
    // Only FlintTrade's own active order keys, never the user's or the
    // desktop's, and never the one kept.
    assert_eq!(stale_order_keys(&list, Some("44")), ["40"]);
    assert_eq!(stale_order_keys(&list, None), ["44", "40"]);

    let narrow = client()
        .update_key(&key, "44", &ApiKeyUpdate::narrow())
        .unwrap();
    assert_eq!(narrow.method, Method::Patch);
    assert_eq!(narrow.url, "http://127.0.0.1:8888/api/auth/api-keys/44");
    assert_eq!(
        narrow.body.as_deref(),
        Some(br#"{"access":"inference"}"#.as_slice())
    );
    let rename = ApiKeyUpdate {
        name: Some("  FlintTrade orders (old)  ".to_owned()),
        access: None,
    };
    assert_eq!(
        client()
            .update_key(&key, "40", &rename)
            .unwrap()
            .body
            .as_deref(),
        Some(br#"{"name":"FlintTrade orders (old)"}"#.as_slice())
    );
    let widen = ApiKeyUpdate {
        name: None,
        access: Some(KeyAccess::Full),
    };
    assert_eq!(
        client().update_key(&key, "44", &widen),
        Err(BuildRefused::BadKeyChange)
    );
    assert_eq!(
        client().update_key(&key, "44/../1", &ApiKeyUpdate::narrow()),
        Err(BuildRefused::BadKeyChange)
    );
    let updated: flinttrade_studio::api::ApiKeyInfo =
        read(200, &fixture("api_key_updated.json")).unwrap();
    assert_eq!(updated.id, "44");

    let revoke = client().revoke_key(&key, "40").unwrap();
    assert_eq!(revoke.method, Method::Delete);
    assert_eq!(revoke.url, "http://127.0.0.1:8888/api/auth/api-keys/40");
    assert_eq!(revoke.body, None);
    assert_eq!(
        client().revoke_key(&key, "key-40"),
        Err(BuildRefused::BadKeyChange)
    );
    let revoked: Revoked = read(200, &fixture("api_key_revoked.json")).unwrap();
    assert_eq!(revoked.detail, "API key revoked");
    assert_eq!(
        read::<Revoked>(404, &fixture("api_key_missing.json")),
        Err(AnswerError::NotFound("API key not found".to_owned()))
    );
}

#[test]
fn model_access_sends_a_bare_list() {
    let models = vec!["unsloth/Qwen3-4B-GGUF".to_owned()];
    let request = client().model_access(&full_key(), &models).unwrap();
    assert_eq!(request.method, Method::Post);
    assert_eq!(
        request.body.as_deref(),
        Some(br#"["unsloth/Qwen3-4B-GGUF"]"#.as_slice())
    );
    let access: ModelAccess = read(200, &fixture("model_access.json")).unwrap();
    assert_eq!(access.allowed.len(), 2);
}

#[test]
fn every_error_body_reads_as_one_shape() {
    let detail = StudioError::read(401, &fixture("error_bad_key.json"));
    assert_eq!(detail.envelope, Envelope::Detail);
    assert_eq!(detail.message, "Invalid or expired API key");
    assert_eq!(detail.cause(), Cause::BadKey);

    let validation = StudioError::read(422, &fixture("error_validation.json"));
    assert_eq!(validation.cause(), Cause::Invalid);
    assert_eq!(validation.issues.len(), 1);
    assert_eq!(validation.issues[0].loc, ["body", "training_type"]);
    assert_eq!(validation.issues[0].kind, "literal_error");
    assert!(
        validation
            .message
            .starts_with("training_type: Input should be")
    );

    let openai = StudioError::read(401, &fixture("error_openai.json"));
    assert_eq!(openai.envelope, Envelope::OpenAi);
    assert_eq!(openai.kind.as_deref(), Some("authentication_error"));
    assert_eq!(openai.cause(), Cause::BadKey);
    let openai_invalid = StudioError::read(400, &fixture("error_openai_validation.json"));
    assert_eq!(openai_invalid.param.as_deref(), Some("messages"));
    assert_eq!(openai_invalid.cause(), Cause::Invalid);

    let anthropic = StudioError::read(529, &fixture("error_anthropic.json"));
    assert_eq!(anthropic.envelope, Envelope::Anthropic);
    assert_eq!(anthropic.kind.as_deref(), Some("overloaded_error"));
    assert_eq!(anthropic.cause(), Cause::Overloaded);

    for (name, cause) in [
        ("error_inference_only.json", Cause::InferenceOnlyKey),
        ("error_not_owner.json", Cause::NotOwner),
        ("error_password_change.json", Cause::PasswordChangeRequired),
        ("account_inference_key.json", Cause::InferenceOnlyKey),
    ] {
        assert_eq!(
            StudioError::read(403, &fixture(name)).cause(),
            cause,
            "{name}"
        );
    }
    // The Decision API keeps FastAPI's body, with Studio's error inside.
    let decision = StudioError::read(503, &fixture("decision_loading.json"));
    assert_eq!(decision.envelope, Envelope::Detail);
    assert_eq!(decision.cause(), Cause::Unavailable);
    assert!(!decision.message.is_empty());

    // The client's own errors now carry the message whatever the body.
    assert_eq!(
        read::<Version>(404, &fixture("error_openai.json")),
        Err(AnswerError::NotFound(
            "Invalid or expired API key".to_owned()
        ))
    );
}

#[test]
fn new_routes_hold_to_their_key_roles() {
    for route in [
        Route::KeyList,
        Route::KeyUpdate,
        Route::KeyRevoke,
        Route::ModelAccess,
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
    ] {
        assert_eq!(route.needs(), Some(Access::Full), "{route:?}");
    }
    assert_eq!(Route::Version.needs(), Some(Access::Inference));
    assert_eq!(Route::AuthStatus.needs(), None);
}
