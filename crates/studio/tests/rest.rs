//! Contract tests for the rest of the seventh coverage PR: MCP servers and
//! import, outside providers, scheduled tasks, usage, the sandbox check,
//! preview links, characters, computer use, the browser panel and Studio's
//! own pages, against fixtures written by hand from the pinned Unsloth
//! source (see `fixtures/README.md`).

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_studio::client::{BuildRefused, Client, Request, Route, read};
use flinttrade_studio::images::MediaCatalog;
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::misc::{
    AssistantTemplates, CardFormat, CardImported, Character, CharacterChange, CharacterChat,
    CharacterChats, Characters, ChatIndex, ComputerUse, FetchedPage, PageAnswer, Persona, Personas,
    Previews, Revoked, SandboxCapability, Scene, SceneChange, ScheduledTask, ScheduledTasks,
    TaskActivity, may_fetch,
};
use flinttrade_studio::providers::{
    ModelCapability, ModelCatalog, Provider, ProviderCheck, ProviderModel, ProviderTarget,
    ProviderType, PublicKey, ServedWindow,
};
use flinttrade_studio::tools::{
    AuthState, Builtin, Connector, Headers, HeadersChange, ImportChoice, ImportOverview,
    ImportSetup, ImportSource, ImportStatus, Imported, LocalScan, LocalServer, McpImport,
    McpServer, McpServerChange, McpServerDraft, McpTool, PendingSignIn, Probe, ResearchTool,
    Secret, ServerUrl, SignInFlow, SourceProject, SourceState, UiResource, UiToolResult,
    UnslothInstall,
};
use serde_json::{Value, json};

const BASE: &str = "http://127.0.0.1:8888";
const CHAR: &str = "c0ffee00c0ffee00c0ffee00c0ffee00";

/// The routes the docs, the first six coverage PRs and this PR's settings
/// built.
const EARLIER: usize = 541 + 85;

/// The rest of this PR's routes.
const REST: std::ops::Range<usize> = EARLIER..EARLIER + 86;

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

fn bearer_headers() -> Headers {
    BTreeMap::from([(
        "Authorization".to_owned(),
        Secret::new("Bearer mcpbearersecret77".to_owned()),
    )])
}

fn draft() -> McpServerDraft {
    McpServerDraft {
        display_name: "Notes search".to_owned(),
        url: ServerUrl::new("https://mcp.example.net/sse?token=mcpquerysecret42".to_owned()),
        headers: bearer_headers(),
        is_enabled: true,
        disabled_tools: vec![],
    }
}

fn ollama() -> ProviderTarget {
    ProviderTarget {
        provider_type: "ollama".to_owned(),
        base_url: Some("http://127.0.0.1:11434/v1".to_owned()),
        api_type: "chat_completions".to_owned(),
    }
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

#[allow(clippy::too_many_lines)]
fn every_rest_request() -> Vec<Request> {
    let c = client();
    let k = full_key();
    let change = McpServerChange {
        is_enabled: Some(false),
        ..McpServerChange::default()
    };
    let config = json!({ "mcpServers": { "notes": { "url": "https://mcp.example.net/sse" } } });
    let callback = Secret::new(
        "https://localhost:8888/api/mcp/servers/oauth/callback?code=c0de&state=s".to_owned(),
    );
    let choice = ImportChoice {
        chats: true,
        ..ImportChoice::default()
    };
    vec![
        // MCP servers.
        c.mcp_servers(&k).unwrap(),
        c.mcp_server_create(&k, &draft()).unwrap(),
        c.mcp_auth_state(&k).unwrap(),
        c.mcp_builtins(&k).unwrap(),
        c.mcp_connectors(&k).unwrap(),
        c.mcp_import(&k, &config).unwrap(),
        c.mcp_local(&k).unwrap(),
        c.mcp_local_scan(&k).unwrap(),
        c.mcp_oauth_complete(&k, &callback).unwrap(),
        c.mcp_oauth_flow(&k, "flow_51").unwrap(),
        c.mcp_oauth_flow_cancel(&k, "flow_51").unwrap(),
        c.mcp_oauth_pending(&k).unwrap(),
        c.mcp_probe(&k, "probe_3f2e").unwrap(),
        c.mcp_research_tools(&k).unwrap(),
        c.mcp_test(&k, &draft().url, &bearer_headers(), None)
            .unwrap(),
        c.mcp_server_delete(&k, "mcp_7a1c", Some("2026-12-21T18:30:00+00:00"))
            .unwrap(),
        c.mcp_server_update(&k, "mcp_7a1c", &change).unwrap(),
        c.mcp_sign_out(&k, "mcp_9b2d").unwrap(),
        c.mcp_refresh(&k, "mcp_7a1c").unwrap(),
        c.mcp_tools(&k, "mcp_7a1c").unwrap(),
        c.mcp_ui_resource(&k, "mcp_7a1c", "ui://notes/view", None)
            .unwrap(),
        c.mcp_ui_tool_call(
            &k,
            "mcp_7a1c",
            "search_notes",
            &map(json!({ "query": "stop" })),
            None,
        )
        .unwrap(),
        // Import.
        c.import_overview(&k).unwrap(),
        c.import_auto_sync(&k, false).unwrap(),
        c.import_unsloth(&k, "D:\\old\\.unsloth").unwrap(),
        c.import_unsloth_candidates(&k).unwrap(),
        c.import_source(&k, ImportSource::Codex, &choice).unwrap(),
        c.import_projects(&k, ImportSource::Codex).unwrap(),
        c.import_selection(&k, ImportSource::Codex, &["scratch".to_owned()])
            .unwrap(),
        c.import_setup(&k, ImportSource::Codex).unwrap(),
        c.import_status(&k, ImportSource::Ollama).unwrap(),
        // Providers.
        c.providers(&k).unwrap(),
        c.provider_capabilities(&k, &ollama()).unwrap(),
        c.provider_catalog(&k).unwrap(),
        c.provider_models(&k, &ollama()).unwrap(),
        c.provider_pricing(&k).unwrap(),
        c.provider_public_key(&k).unwrap(),
        c.provider_registry(&k, false).unwrap(),
        c.provider_test(&k, &ollama(), Some("qwen3:4b")).unwrap(),
        c.provider_served_window(&k, "prov_ollama", "qwen3:4b")
            .unwrap(),
        // Scheduled tasks, usage, the sandbox check, previews.
        c.scheduled_tasks(&k).unwrap(),
        c.scheduled_runs(&k, Some(1_766_379_660_000)).unwrap(),
        c.scheduled_task(&k, "task_1").unwrap(),
        c.profile_stats(&k, 30, "Asia/Kolkata").unwrap(),
        c.profile_usage_csv(&k, "Asia/Kolkata").unwrap(),
        c.sandbox_capability(&k, false).unwrap(),
        c.previews(&k).unwrap(),
        // Characters and personas.
        c.characters(&k).unwrap(),
        c.character_create(
            &k,
            "Risk coach",
            &map(json!({ "description": "Asks for the stop." })),
        )
        .unwrap(),
        c.assistant_templates(&k).unwrap(),
        c.assistant_from_template(&k, "editor").unwrap(),
        c.character_chat_index(&k).unwrap(),
        c.character_chat_create(&k, &[CHAR], None, None).unwrap(),
        c.character_scene(&k, "t-char-1").unwrap(),
        c.character_scene_update(
            &k,
            "t-char-1",
            &SceneChange {
                mute: BTreeMap::from([(CHAR.to_owned(), true)]),
                ..SceneChange::default()
            },
        )
        .unwrap(),
        c.character_import(&k, "coach.png", PNG).unwrap(),
        c.personas(&k).unwrap(),
        c.persona_create(&k, "Desk", "An options trader.", true)
            .unwrap(),
        c.persona_delete(&k, "p00d").unwrap(),
        c.persona_update(&k, "p00d", None, Some("A scalper."), None)
            .unwrap(),
        c.persona_avatar_remove(&k, "p00d").unwrap(),
        c.persona_avatar(&k, "p00d").unwrap(),
        c.persona_avatar_set(&k, "p00d", PNG).unwrap(),
        c.character_delete(&k, CHAR).unwrap(),
        c.character(&k, CHAR).unwrap(),
        c.character_update(
            &k,
            CHAR,
            &CharacterChange {
                clear: vec!["voice".to_owned()],
                ..CharacterChange::default()
            },
        )
        .unwrap(),
        c.character_avatar_remove(&k, CHAR).unwrap(),
        c.character_avatar(&k, CHAR).unwrap(),
        c.character_avatar_set(&k, CHAR, PNG).unwrap(),
        c.character_chats(&k, CHAR).unwrap(),
        c.character_duplicate(&k, CHAR).unwrap(),
        c.character_export(&k, CHAR, CardFormat::Json).unwrap(),
        c.character_replace(&k, CHAR, "coach.json", b"{}").unwrap(),
        // Computer use.
        c.computer_use_disallow(&k, "Terminal").unwrap(),
        c.computer_use_block(&k, "Upstox Pro").unwrap(),
        c.computer_use_revoke(&k).unwrap(),
        c.computer_use_set(&k, Some(false), None).unwrap(),
        c.computer_use(&k).unwrap(),
        // The browser panel.
        c.browser_clear_cookies(&k).unwrap(),
        c.browser_cookie_forget(&k, "https://example.com/", "sid")
            .unwrap(),
        c.browser_fetch(&k, "https://example.com/").unwrap(),
        c.browser_request(&k, "https://example.com/", "https://example.com/data.json")
            .unwrap(),
        // Studio's pages.
        c.web_app(),
        c.api_docs(),
        c.api_reference(),
        c.openapi(),
    ]
}

#[test]
fn every_rest_route_has_a_method_that_builds_its_method_and_path() {
    let requests = every_rest_request();
    let built: BTreeSet<String> = requests.iter().map(|r| format!("{:?}", r.route)).collect();
    let wanted: BTreeSet<String> = Route::ALL[REST].iter().map(|r| format!("{r:?}")).collect();
    assert_eq!(built, wanted);
    assert_eq!(wanted.len(), 86);
    assert_eq!(
        Route::ALL.len(),
        REST.end,
        "the last coverage PR's routes are the last"
    );
    for request in &requests {
        let route = request.route;
        assert_eq!(request.method, route.method(), "{route:?}");
        assert!(
            fills(route.path(), path_of(request)),
            "{route:?}: {}",
            request.url
        );
        let bearer = header(request, "Authorization");
        if route.needs().is_some() {
            assert_eq!(bearer, Some("Bearer sk-unsloth-fullkey01"), "{route:?}");
        } else {
            assert_eq!(bearer, None, "{route:?}");
        }
        let shown = format!("{request:?}");
        assert!(!shown.contains("fullkey01"), "{route:?}");
        assert!(!shown.contains("mcpbearersecret77"), "{route:?}");
    }
}

#[test]
fn only_studios_own_pages_take_no_key_and_the_rest_take_the_full_key() {
    let c = client();
    let a = assistant_key();
    for &route in &Route::ALL[REST] {
        match route.needs() {
            None => assert!(
                matches!(
                    route,
                    Route::WebApp | Route::ApiDocs | Route::ApiReference | Route::OpenApi
                ),
                "{route:?}"
            ),
            Some(access) => assert_eq!(access, Access::Full, "{route:?}"),
        }
    }
    assert!(matches!(
        c.mcp_servers(&a),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::McpServers
        })
    ));
    assert!(matches!(
        c.scheduled_tasks(&a),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
    assert!(matches!(
        c.computer_use_revoke(&a),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
    assert_eq!(c.web_app().url, format!("{BASE}/"));
    assert_eq!(header(&c.web_app(), "Accept"), Some("text/html"));
    assert_eq!(c.openapi().url, format!("{BASE}/openapi.json"));
}

#[test]
fn mcp_tokens_never_print() {
    let servers: Vec<McpServer> = read(200, &fixture("mcp_servers.json")).unwrap();
    let server = &servers[0];
    assert_eq!(
        server.headers["Authorization"].reveal(),
        "Bearer mcpbearersecret77"
    );
    assert_eq!(server.url.shown(), "https://mcp.example.net/sse");
    let shown = format!("{servers:?}");
    assert!(!shown.contains("mcpbearersecret77"), "{shown}");
    assert!(!shown.contains("mcpquerysecret42"), "{shown}");
    assert!(shown.contains("Authorization"), "header names still show");
    assert!(shown.contains("https://mcp.example.net/sse?(hidden)"));
    let setup: ImportSetup = read(200, &fixture("import_setup.json")).unwrap();
    assert!(!format!("{setup:?}").contains("setupquerysecret"));
    // A draft and a change print without their tokens too, and the token
    // still goes in the body, where Studio reads it.
    assert!(!format!("{:?}", draft()).contains("mcpbearersecret77"));
    let r = client().mcp_server_create(&full_key(), &draft()).unwrap();
    assert_eq!(
        body(&r)["headers"]["Authorization"],
        "Bearer mcpbearersecret77"
    );
    assert_eq!(
        body(&r)["url"],
        "https://mcp.example.net/sse?token=mcpquerysecret42"
    );
    let change = McpServerChange {
        headers: HeadersChange::Set(bearer_headers()),
        ..McpServerChange::default()
    };
    assert!(!format!("{change:?}").contains("mcpbearersecret77"));
    let callback = Secret::new("https://localhost/cb?code=authcode99".to_owned());
    assert_eq!(format!("{callback:?}"), "(hidden)");
}

#[test]
fn mcp_requests_are_shaped_as_studio_reads_them() {
    let c = client();
    let k = full_key();
    // Only what changes is sent; single tool switches always go as lists.
    let r = c
        .mcp_server_update(
            &k,
            "mcp_7a1c",
            &McpServerChange {
                headers: HeadersChange::Drop,
                disable_tools: vec!["delete_note".to_owned()],
                ..McpServerChange::default()
            },
        )
        .unwrap();
    assert_eq!(
        body(&r),
        json!({ "headers": null, "disable_tools": ["delete_note"], "enable_tools": [] })
    );
    let r = c.mcp_server_delete(&k, "mcp_7a1c", None).unwrap();
    assert_eq!(query_of(&r), "");
    let r = c
        .mcp_ui_tool_call(
            &k,
            "mcp_7a1c",
            "search_notes",
            &BTreeMap::new(),
            Some("t-1"),
        )
        .unwrap();
    assert_eq!(body(&r)["approved"], false);
    assert!(body(&r).get("permission_mode").is_none());
    let r = c
        .mcp_ui_resource(&k, "mcp_7a1c", "ui://notes/view", Some("t-1"))
        .unwrap();
    assert_eq!(query_of(&r), "uri=ui%3A%2F%2Fnotes%2Fview&thread_id=t-1");
    let r = c
        .import_source(
            &k,
            ImportSource::Claude,
            &ImportChoice {
                chats: false,
                instructions: true,
                ..ImportChoice::default()
            },
        )
        .unwrap();
    assert_eq!(path_of(&r), "/api/import/claude");
    assert_eq!(
        body(&r),
        json!({ "chats": false, "instructions": true, "mcpServers": [] })
    );
}

#[test]
fn flinttrade_never_adds_a_local_command_or_approves_a_tool() {
    let c = client();
    let k = full_key();
    for config in [
        json!({ "mcpServers": { "files": { "command": "npx", "args": ["files-server"] } } }),
        json!({ "mcpServers": { "notes": { "url": "https://x.example/sse", "headers": { "Authorization": "Bearer ${NOTES_TOKEN}" } } } }),
        json!({ "mcpServers": {} }),
        json!({ "servers": {} }),
    ] {
        assert!(
            matches!(c.mcp_import(&k, &config), Err(BuildRefused::BadSetting(_))),
            "{config}"
        );
    }
    for url in ["npx files-server", "file:///etc/passwd", "stdio://cmd", ""] {
        let bad = McpServerDraft {
            url: ServerUrl::new(url.to_owned()),
            ..draft()
        };
        assert!(
            matches!(
                c.mcp_server_create(&k, &bad),
                Err(BuildRefused::BadSetting(_))
            ),
            "{url}"
        );
    }
    assert_eq!(
        c.mcp_ui_tool_call(&k, "s", "t", &map(json!({ "approved": true })), None),
        Err(BuildRefused::NotSent)
    );
    assert!(matches!(
        c.mcp_ui_resource(&k, "s", "https://x.example/", None),
        Err(BuildRefused::BadSetting(_))
    ));
    assert!(matches!(
        c.mcp_server_update(&k, "s", &McpServerChange::default()),
        Err(BuildRefused::BadSetting(_))
    ));
    assert!(matches!(
        c.import_source(&k, ImportSource::Jan, &ImportChoice::default()),
        Err(BuildRefused::BadSetting(_))
    ));
}

#[test]
fn providers_are_reached_without_a_provider_key() {
    let c = client();
    let k = full_key();
    let r = c.provider_models(&k, &ollama()).unwrap();
    let sent = body(&r);
    assert_eq!(sent["provider_type"], "ollama");
    assert!(sent.get("encrypted_api_key").is_none());
    assert!(sent.get("provider_id").is_none());
    assert!(sent.get("extra_headers").is_none());
    let r = c.provider_test(&k, &ollama(), Some("qwen3:4b")).unwrap();
    assert_eq!(body(&r)["model_id"], "qwen3:4b");
    let r = c.provider_registry(&k, true).unwrap();
    assert_eq!(query_of(&r), "include_hidden=true");
    let r = c
        .provider_served_window(&k, "prov_ollama", "qwen3:4b")
        .unwrap();
    assert_eq!(path_of(&r), "/api/providers/prov_ollama/served-window");
    assert_eq!(query_of(&r), "model=qwen3%3A4b");
    for bad in [
        ProviderTarget {
            provider_type: String::new(),
            ..ollama()
        },
        ProviderTarget {
            base_url: Some("ftp://10.0.0.2/".to_owned()),
            ..ollama()
        },
    ] {
        assert!(matches!(
            c.provider_models(&k, &bad),
            Err(BuildRefused::BadSetting(_))
        ));
    }
}

#[test]
fn computer_use_is_only_ever_narrowed() {
    let c = client();
    let k = full_key();
    assert_eq!(
        c.computer_use_set(&k, Some(true), None),
        Err(BuildRefused::NotSent)
    );
    assert!(matches!(
        c.computer_use_set(&k, None, None),
        Err(BuildRefused::BadSetting(_))
    ));
    assert!(matches!(
        c.computer_use_set(&k, None, Some("free")),
        Err(BuildRefused::BadSetting(_))
    ));
    let r = c.computer_use_set(&k, Some(false), Some("grid")).unwrap();
    assert_eq!(body(&r), json!({ "enabled": false, "coordinates": "grid" }));
    let r = c.computer_use_disallow(&k, "Upstox Pro").unwrap();
    assert_eq!(query_of(&r), "name=Upstox%20Pro");
    // Allowing an app, unblocking one, resuming stopped chats and asking
    // for the system's grants are Studio's window's: no route here does it.
    for route in Route::ALL {
        let p = route.path();
        if p.starts_with("/api/computer-use/") {
            assert!(
                !matches!(
                    (route.method().as_str(), p),
                    ("POST", "/api/computer-use/allowed-apps")
                        | ("DELETE", "/api/computer-use/blocked-apps")
                        | ("POST", "/api/computer-use/resume")
                ) && !p.starts_with("/api/computer-use/permissions"),
                "{route:?}"
            );
        }
    }
}

#[test]
fn the_browser_panel_never_reaches_this_computer_a_broker_or_an_exchange() {
    let c = client();
    let k = full_key();
    for url in [
        "https://example.com/",
        "http://news.example.org/markets?d=1",
        "https://en.wikipedia.org/wiki/Option_(finance)",
    ] {
        assert!(may_fetch(url), "{url}");
    }
    for url in [
        "http://127.0.0.1:5100/api/v1/orders",
        "http://localhost:8888/api/auth/api-keys",
        "http://[::1]:5100/",
        "http://10.0.0.5/",
        "http://192.168.1.20:8888/",
        "http://172.20.0.1/",
        "http://100.101.102.103:8888/",
        "http://pc2.tail1234.ts.net:8888/",
        "http://pc2/",
        "http://pc2.local/",
        "http://2130706433/",
        "http://0x7f.1/",
        "http://169.254.169.254/latest/meta-data/",
        "http://[fd7a:115c:a1e0::1]/",
        "http://[::ffff:127.0.0.1]/",
        "https://www.nseindia.com/option-chain",
        "https://api.upstox.com/v2/order/place",
        "https://kite.zerodha.com/",
        "https://groww.in/",
        "https://www.sebi.gov.in/",
        "https://NSEINDIA.COM./",
        "ftp://example.com/",
        "file:///C:/Users/trader/.unsloth",
        "https://exa mple.com/",
    ] {
        assert!(!may_fetch(url), "{url}");
        assert_eq!(
            c.browser_fetch(&k, url),
            Err(BuildRefused::NotSent),
            "{url}"
        );
    }
    assert_eq!(
        c.browser_request(&k, "https://example.com/", "http://127.0.0.1:5100/"),
        Err(BuildRefused::NotSent)
    );
    let r = c.browser_fetch(&k, "https://example.com/").unwrap();
    assert_eq!(
        body(&r),
        json!({ "url": "https://example.com/", "method": "GET", "credentials": "omit" })
    );
    let r = c
        .browser_cookie_forget(&k, "https://example.com/", "sid")
        .unwrap();
    assert_eq!(body(&r)["value"], Value::Null);
}

#[test]
fn characters_studio_would_refuse_are_caught_first() {
    let c = client();
    let k = full_key();
    let bad = |r: Result<Request, BuildRefused>| {
        assert!(
            matches!(r, Err(BuildRefused::BadSetting(_) | BuildRefused::BadPart)),
            "{r:?}"
        );
    };
    bad(c.character(&k, "../../api/shutdown"));
    bad(c.character_avatar_set(&k, CHAR, b"not a picture"));
    bad(c.character_avatar_set(&k, CHAR, &vec![0x89; 21 * 1024 * 1024]));
    bad(c.character_import(&k, "c.png", b""));
    bad(c.character_chat_create(&k, &[], None, None));
    bad(c.character_chat_create(&k, &[CHAR; 17], None, None));
    bad(c.character_update(&k, CHAR, &CharacterChange::default()));
    bad(c.character_update(
        &k,
        CHAR,
        &CharacterChange {
            clear: vec!["name".to_owned()],
            ..CharacterChange::default()
        },
    ));
    bad(c.persona_create(&k, " ", "", false));
    bad(c.persona_update(&k, "p00d", None, None, None));
    bad(c.character_create(&k, "", &BTreeMap::new()));
    bad(c.character_scene_update(&k, "t-char-1", &SceneChange::default()));
    bad(c.profile_stats(&k, 0, "Asia/Kolkata"));
    bad(c.profile_stats(&k, 367, "Asia/Kolkata"));
    // Raw bodies go as Studio reads them.
    let r = c.character_import(&k, "coach.png", PNG).unwrap();
    assert_eq!(query_of(&r), "filename=coach.png");
    assert_eq!(r.body.as_deref(), Some(PNG));
    assert_eq!(header(&r, "Content-Type"), Some("application/octet-stream"));
    let r = c.character_export(&k, CHAR, CardFormat::Png).unwrap();
    assert_eq!(query_of(&r), "format=png");
    assert_eq!(header(&r, "Accept"), Some("image/png"));
    let r = c
        .character_update(
            &k,
            CHAR,
            &CharacterChange {
                name: Some("Coach".to_owned()),
                fields: map(json!({ "favorite": false })),
                clear: vec![],
            },
        )
        .unwrap();
    assert_eq!(body(&r), json!({ "name": "Coach", "favorite": false }));
    let r = c.scheduled_runs(&k, None).unwrap();
    assert_eq!(query_of(&r), "");
}

#[test]
fn the_media_catalog_reads_with_the_route_pr_3_built() {
    // Built in the third coverage PR, read here: the sixth PR's media list
    // did not name it.
    let c = client();
    let r = c.media_catalog(&full_key()).unwrap();
    assert_eq!(path_of(&r), "/api/inference/media/catalog");
    let catalog: MediaCatalog = read(200, &fixture("media_catalog.json")).unwrap();
    assert_eq!(catalog.models.len(), 3);
    assert!(catalog.models[1].low_vram);
    assert_eq!(catalog.models[1].size_bytes, None);
    assert_eq!(catalog.models[2].kind, "video");
    let empty: MediaCatalog = read(200, b"{}").unwrap();
    assert!(empty.models.is_empty());
}

#[test]
fn a_preview_links_key_never_prints() {
    let previews: Previews = read(200, &fixture("previews.json")).unwrap();
    assert!(previews.sharing_enabled);
    let shown = format!("{previews:?}");
    assert!(!shown.contains("pvkeysecret0001"), "{shown}");
    assert_eq!(previews.data[0].reference, "laya-desk-1");
}

#[test]
#[allow(clippy::too_many_lines)]
fn every_rest_answer_reads() {
    let server: McpServer = read(201, &fixture("mcp_server.json")).unwrap();
    assert_eq!(server.disabled_tools, ["delete_note"]);
    let probe: Probe = read(200, &fixture("mcp_probe.json")).unwrap();
    assert!(!probe.ok && probe.sign_in_required);
    assert_eq!(probe.probe_id.as_deref(), Some("probe_3f2e"));
    let import: McpImport = read(200, &fixture("mcp_import.json")).unwrap();
    assert_eq!(import.skipped, ["filesystem"]);
    let local: Vec<LocalServer> = read(200, &fixture("mcp_local.json")).unwrap();
    assert!(local.is_empty());
    let scan: LocalScan = read(200, &fixture("mcp_local_scan.json")).unwrap();
    assert!(scan.servers.is_empty());
    let builtins: Vec<Builtin> = read(200, &fixture("mcp_builtins.json")).unwrap();
    assert!(!builtins[0].available);
    let connectors: Vec<Connector> = read(200, &fixture("mcp_connectors.json")).unwrap();
    assert_eq!(connectors[0].auth, "token");
    let states: Vec<AuthState> = read(200, &fixture("mcp_auth_state.json")).unwrap();
    assert_eq!(states[1].state, "expired");
    let pending: Vec<PendingSignIn> = read(200, &fixture("mcp_oauth_pending.json")).unwrap();
    assert!(pending[0].authorization_url.starts_with("https://"));
    let flow: SignInFlow = read(200, &fixture("mcp_oauth_flow.json")).unwrap();
    assert_eq!(flow.status, "waiting");
    let research: Vec<ResearchTool> = read(200, &fixture("mcp_research_tools.json")).unwrap();
    assert_eq!(research[0].tool, "search_notes");
    let tools: Vec<McpTool> = read(200, &fixture("mcp_tools.json")).unwrap();
    assert!(tools[0].read_only);
    let page: UiResource = read(200, &fixture("mcp_ui_resource.json")).unwrap();
    assert_eq!(page.uri, "ui://notes/view");
    let result: UiToolResult = read(200, &fixture("mcp_ui_tool_result.json")).unwrap();
    assert_eq!(result.structured_content["count"], 3);
    let overview: ImportOverview = read(200, &fixture("import_overview.json")).unwrap();
    assert_eq!(overview.sources["codex"].excluded, ["scratch"]);
    let imported: Imported = read(200, &fixture("import_result.json")).unwrap();
    assert_eq!(imported.new_chats, 3);
    let installs: Vec<UnslothInstall> = read(200, &fixture("import_candidates.json")).unwrap();
    assert_eq!(installs[0].chats, 41);
    let status: ImportStatus = read(200, &fixture("import_status.json")).unwrap();
    assert!(status.available);
    let projects: Vec<SourceProject> = read(200, &fixture("import_projects.json")).unwrap();
    assert_eq!(projects.len(), 2);
    let state: SourceState = read(200, &fixture("import_source_state.json")).unwrap();
    assert_eq!(state.excluded, ["scratch"]);
    let setup: ImportSetup = read(200, &fixture("import_setup.json")).unwrap();
    assert!(setup.mcp_servers[1].local);
    let providers: Vec<Provider> = read(200, &fixture("providers.json")).unwrap();
    assert!(!providers[0].has_api_key);
    assert_eq!(providers[0].more["extra_headers"], json!({}));
    let registry: Vec<ProviderType> = read(200, &fixture("provider_registry.json")).unwrap();
    assert_eq!(registry[0].provider_type, "ollama");
    let models: Vec<ProviderModel> = read(200, &fixture("provider_models.json")).unwrap();
    assert_eq!(models[0].context_length, Some(40_960));
    let caps: Vec<ModelCapability> = read(200, &fixture("provider_capabilities.json")).unwrap();
    assert_eq!(
        caps[0].input_modalities.as_deref(),
        Some(&["text".to_owned()][..])
    );
    let catalog: ModelCatalog = read(200, &fixture("provider_catalog.json")).unwrap();
    assert!(catalog.providers.contains_key("openai"));
    let public: PublicKey = read(200, &fixture("provider_public_key.json")).unwrap();
    assert!(public.public_key.starts_with("-----BEGIN PUBLIC KEY-----"));
    let check: ProviderCheck = read(200, &fixture("provider_test.json")).unwrap();
    assert!(!check.success, "a failed check still answers 200");
    assert_eq!(check.error_kind.as_deref(), Some("unreachable"));
    let window: ServedWindow = read(200, &fixture("provider_served_window.json")).unwrap();
    assert_eq!(window.context_length, Some(40_960));
    let pricing: Value = read(200, &fixture("provider_pricing.json")).unwrap();
    assert!(pricing.get("anthropic").is_some());
    let tasks: ScheduledTasks = read(200, &fixture("scheduled_tasks.json")).unwrap();
    assert_eq!(tasks.tasks[0].timezone, "Asia/Kolkata");
    assert_eq!(
        tasks.tasks[0].last_run.as_ref().map(|r| r.status.as_str()),
        Some("succeeded")
    );
    let task: ScheduledTask = read(200, &fixture("scheduled_task.json")).unwrap();
    assert_eq!(task.status, "active");
    let activity: TaskActivity = read(200, &fixture("scheduled_runs.json")).unwrap();
    assert_eq!(
        activity.runs[0].task_title.as_deref(),
        Some("Evening journal summary")
    );
    let stats: BTreeMap<String, Value> = read(200, &fixture("profile_stats.json")).unwrap();
    assert!(stats.contains_key("streak"));
    let sandbox: SandboxCapability = read(200, &fixture("sandbox_capability.json")).unwrap();
    assert!(!sandbox.python_os_isolated);
    let characters: Characters = read(200, &fixture("characters.json")).unwrap();
    assert!(characters.characters[0].favorite);
    let one: Character = read(200, &fixture("character.json")).unwrap();
    assert!(one.fields.contains_key("groupOnlyGreetings"));
    let templates: AssistantTemplates = read(200, &fixture("assistant_templates.json")).unwrap();
    assert_eq!(templates.templates[0].id, "editor");
    let index: ChatIndex = read(200, &fixture("character_chat_index.json")).unwrap();
    assert!(index.chats["t-char-2"].is_empty());
    let scene: Scene = read(200, &fixture("character_scene.json")).unwrap();
    assert_eq!(scene.cast[0].character_id, CHAR);
    let chat: CharacterChat = read(201, &fixture("character_chat.json")).unwrap();
    assert_eq!(chat.head_id.as_deref(), Some("m1"));
    let card: CardImported = read(201, &fixture("card_imported.json")).unwrap();
    assert_eq!(card.spec.as_deref(), Some("chara_card_v3"));
    let chats: CharacterChats = read(200, &fixture("character_chats.json")).unwrap();
    assert_eq!(chats.chats[0].message_count, 6);
    let personas: Personas = read(200, &fixture("personas.json")).unwrap();
    assert!(personas.personas[0].is_default);
    let persona: Persona = read(201, &fixture("persona.json")).unwrap();
    assert_eq!(persona.name, "Desk");
    let computer: ComputerUse = read(200, &fixture("computer_use.json")).unwrap();
    assert!(
        !computer.available,
        "a key always reads it as not available"
    );
    assert_eq!(computer.blocked_apps, ["Upstox Pro"]);
    let revoked: Revoked = read(200, &fixture("computer_use_revoked.json")).unwrap();
    assert_eq!(revoked.revoked, 0);
    let fetched: FetchedPage = read(200, &fixture("browser_page.json")).unwrap();
    assert!(fetched.html.contains("Example"));
    let answer: PageAnswer = read(200, &fixture("browser_answer.json")).unwrap();
    assert_eq!(answer.headers[0].0, "content-type");
}
