//! The MCP servers Studio's chats may call (`/api/mcp/servers`), and
//! importing chats, instructions and MCP servers from other AI apps on
//! Studio's computer (`/api/import`).
//!
//! FlintTrade's own chats never turn Studio's tools on, so these only list
//! and manage what the user set up in Studio. Saved MCP servers carry their
//! headers, bearer tokens included: every header value and every address's
//! query here is a [`Secret`], which never prints and is overwritten when
//! dropped, and nothing in this crate stores one. Studio refuses a key any
//! server that runs a local command, and FlintTrade never asks for one,
//! never approves a tool call for a widget, and never sends an OAuth
//! client secret. Starting a connector sign-in is for Studio's window;
//! watching, cancelling and finishing one by its pasted address work with
//! the user's full key. Nothing here places, changes or cancels an order.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::key::ApiKey;

/// A secret Studio sends or takes: a header value, a token in an address,
/// a sign-in callback. It never prints and is overwritten when dropped.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    /// Takes a value.
    #[must_use]
    pub const fn new(text: String) -> Self {
        Self(text)
    }

    /// The value, to send or show once on the user's request.
    #[must_use]
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(hidden)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

/// An MCP server's address. Its query may carry a token, so it prints
/// without one.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct ServerUrl(Secret);

impl ServerUrl {
    /// Takes an address.
    #[must_use]
    pub const fn new(url: String) -> Self {
        Self(Secret::new(url))
    }

    /// The whole address.
    #[must_use]
    pub fn reveal(&self) -> &str {
        self.0.reveal()
    }

    /// The address without its query or fragment, to show.
    #[must_use]
    pub fn shown(&self) -> &str {
        let url = self.0.reveal();
        url.split(['?', '#']).next().unwrap_or_default()
    }
}

impl Serialize for ServerUrl {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl std::fmt::Debug for ServerUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let url = self.0.reveal();
        let base = self.shown();
        if base.len() == url.len() {
            write!(f, "{base:?}")
        } else {
            write!(f, "\"{base}?(hidden)\"")
        }
    }
}

/// An MCP server's headers: names shown, values hidden.
pub type Headers = BTreeMap<String, Secret>;

/// A saved MCP server, as `GET /api/mcp/servers/` sends it. Its headers
/// can hold a bearer token: never log or keep this.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct McpServer {
    /// Its id.
    pub id: String,
    /// A managed editor integration's id.
    #[serde(default)]
    pub builtin_id: Option<String>,
    /// Its name.
    pub display_name: String,
    /// Its address.
    pub url: ServerUrl,
    /// Its headers, values hidden.
    #[serde(default)]
    pub headers: Headers,
    /// Chats may use it.
    #[serde(default)]
    pub is_enabled: bool,
    /// It signs in with OAuth.
    #[serde(default)]
    pub use_oauth: bool,
    /// Its OAuth client.
    #[serde(default)]
    pub oauth_client_id: Option<String>,
    /// A client secret is saved; Studio never sends it.
    #[serde(default)]
    pub has_oauth_client_secret: bool,
    /// The catalogue connector it came from.
    #[serde(default)]
    pub connector_id: Option<String>,
    /// Tools switched off.
    #[serde(default)]
    pub disabled_tools: Vec<String>,
    /// Every tool is off for chats.
    #[serde(default)]
    pub all_chat_tools_off: bool,
    /// Why the last check failed.
    #[serde(default)]
    pub probe_error: Option<String>,
    /// Made.
    pub created_at: String,
    /// Changed; send it back with a delete to refuse a changed server.
    pub updated_at: String,
    /// The rest (image mappings, Slack permissions), as sent.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

/// An http(s) MCP server to save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpServerDraft {
    /// Its name.
    pub display_name: String,
    /// Its `http` or `https` address.
    pub url: ServerUrl,
    /// Its headers, a bearer token included.
    pub headers: Headers,
    /// Chats may use it.
    pub is_enabled: bool,
    /// Tools switched off.
    pub disabled_tools: Vec<String>,
}

/// What to do with a saved server's headers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum HeadersChange {
    /// Leave them. A new address on another site drops them anyway.
    #[default]
    Keep,
    /// Drop them all.
    Drop,
    /// Replace them.
    Set(Headers),
}

/// A change to a saved http(s) server; `None` leaves a field as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpServerChange {
    /// A new name.
    pub display_name: Option<String>,
    /// A new address.
    pub url: Option<ServerUrl>,
    /// Its headers.
    pub headers: HeadersChange,
    /// Chats may use it.
    pub is_enabled: Option<bool>,
    /// Tools to switch off, one by one.
    pub disable_tools: Vec<String>,
    /// Tools to switch on, one by one.
    pub enable_tools: Vec<String>,
}

/// A connection check or a refresh; a failure still answers 200 with `ok`
/// false.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Probe {
    /// It answered.
    pub ok: bool,
    /// Its tools.
    #[serde(default)]
    pub tool_count: u64,
    /// Why not.
    #[serde(default)]
    pub error: Option<String>,
    /// It waits for a sign-in.
    #[serde(default)]
    pub sign_in_required: bool,
    /// The server refused the credentials.
    #[serde(default)]
    pub access_refused: bool,
    /// Poll `GET /api/mcp/servers/probes/{probe_id}` for the result.
    #[serde(default)]
    pub probe_id: Option<String>,
}

/// `POST /api/mcp/servers/import`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct McpImport {
    /// Saved.
    #[serde(default)]
    pub created: Vec<McpServer>,
    /// Left out, by name.
    #[serde(default)]
    pub skipped: Vec<String>,
    /// Why some failed.
    #[serde(default)]
    pub errors: Vec<String>,
}

/// A server found in another app's settings; never its address or
/// credentials.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LocalServer {
    /// The settings file.
    pub source: String,
    /// The app.
    pub app: String,
    /// Its name.
    pub name: String,
    /// `remote` or `command`.
    pub kind: String,
    /// What it reaches, shortened.
    pub target: String,
    /// `oauth` or `token`.
    pub auth: String,
    /// Its revision.
    #[serde(default)]
    pub revision: Option<String>,
    /// Off in that app.
    #[serde(default)]
    pub disabled: bool,
}

/// `GET /api/mcp/servers/import/local/scan`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LocalScan {
    /// Found.
    #[serde(default)]
    pub servers: Vec<LocalServer>,
    /// Problems.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// A managed editor integration (Blender, Unity, Godot and others).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Builtin {
    /// Its id.
    pub builtin_id: String,
    /// Its name.
    pub display_name: String,
    /// Its saved server.
    #[serde(default)]
    pub server_id: Option<String>,
    /// On.
    #[serde(default)]
    pub is_enabled: bool,
    /// Usable; a key always reads it as not.
    pub available: bool,
    /// Why not.
    #[serde(default)]
    pub unavailable_reason: Option<String>,
}

/// A catalogue connector (Notion, GitHub, Slack and others).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Connector {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// What it does.
    pub description: String,
    /// Its group.
    pub category: String,
    /// Its address.
    pub url: String,
    /// `oauth`, `token` or `none`.
    pub auth: String,
    /// Where its documents are.
    #[serde(default)]
    pub docs_url: Option<String>,
    /// The header a token goes in.
    #[serde(default)]
    pub token_header: Option<String>,
    /// Where a token is made.
    #[serde(default)]
    pub token_url: Option<String>,
    /// It needs the user's own OAuth client.
    #[serde(default)]
    pub needs_client: bool,
}

/// A server's sign-in state.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AuthState {
    /// The server.
    pub server_id: String,
    /// `signed_in`, `signed_out`, `expired` or `not_applicable`.
    pub state: String,
    /// The account signed in.
    #[serde(default)]
    pub account: Option<String>,
}

/// A sign-in waiting for the user, with the address to open.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PendingSignIn {
    /// The server's address.
    pub url: ServerUrl,
    /// Where the user signs in.
    pub authorization_url: String,
}

/// A connector sign-in's progress.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SignInFlow {
    /// Its id.
    pub flow_id: String,
    /// The server.
    pub server_id: String,
    /// `starting`, `waiting`, `finishing`, `connected`, `failed` or
    /// `cancelled`.
    pub status: String,
    /// Where the user signs in.
    #[serde(default)]
    pub authorization_url: Option<String>,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// Tools found once connected.
    #[serde(default)]
    pub tool_count: Option<u64>,
}

/// A search tool Deep Research may use.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchTool {
    /// The server.
    pub server_id: String,
    /// Its name.
    pub server_name: String,
    /// The tool.
    pub tool: String,
    /// What it does.
    #[serde(default)]
    pub description: String,
}

/// A server's cached tool.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpTool {
    /// Its name.
    pub name: String,
    /// What it takes.
    #[serde(default)]
    pub input_schema: Option<Value>,
    /// Its title.
    #[serde(default)]
    pub title: Option<String>,
    /// What it does.
    #[serde(default)]
    pub description: String,
    /// It only reads.
    #[serde(default)]
    pub read_only: bool,
    /// It may destroy something.
    #[serde(default)]
    pub destructive: bool,
}

/// `GET /api/mcp/servers/{server_id}/ui-resource`: an MCP app widget's page.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct UiResource {
    /// Its `ui://` address.
    pub uri: String,
    /// Its type.
    pub mime_type: String,
    /// Its text.
    pub text: String,
    /// Base64, for a resource that is not text.
    #[serde(default)]
    pub blob: Option<String>,
    /// Its display hints.
    #[serde(default)]
    pub ui: BTreeMap<String, Value>,
}

/// `POST /api/mcp/servers/{server_id}/ui-tool-call`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct UiToolResult {
    /// What it answered.
    #[serde(default)]
    pub content: Vec<Value>,
    /// The same as data.
    #[serde(default)]
    pub structured_content: Value,
    /// The tool failed.
    #[serde(default)]
    pub is_error: bool,
}

/// An AI app whose chats Studio can import from its computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportSource {
    /// Cursor.
    Cursor,
    /// Claude.
    Claude,
    /// Codex.
    Codex,
    /// OpenCode.
    Opencode,
    /// DSH.
    Dsh,
    /// LM Studio.
    Lmstudio,
    /// Ollama.
    Ollama,
    /// Jan.
    Jan,
    /// Pi.
    Pi,
    /// Gemini.
    Gemini,
    /// Hermes.
    Hermes,
}

impl ImportSource {
    /// Its name in the path.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cursor => "cursor",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Dsh => "dsh",
            Self::Lmstudio => "lmstudio",
            Self::Ollama => "ollama",
            Self::Jan => "jan",
            Self::Pi => "pi",
            Self::Gemini => "gemini",
            Self::Hermes => "hermes",
        }
    }
}

/// One app's import state.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceState {
    /// Last imported, milliseconds since 1970.
    #[serde(default)]
    pub last_imported_at: Option<i64>,
    /// Projects left out.
    #[serde(default)]
    pub excluded: Vec<String>,
    /// The folder, for another Unsloth.
    #[serde(default)]
    pub path: Option<String>,
}

/// `GET /api/import/overview`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOverview {
    /// Imports run by themselves.
    #[serde(default)]
    pub auto_sync: bool,
    /// How often.
    #[serde(default)]
    pub interval_minutes: u32,
    /// By app.
    #[serde(default)]
    pub sources: BTreeMap<String, SourceState>,
}

/// What an import brought in.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Imported {
    /// Projects.
    #[serde(default)]
    pub projects: u64,
    /// Chats.
    #[serde(default)]
    pub chats: u64,
    /// New chats.
    #[serde(default)]
    pub new_chats: u64,
    /// Messages.
    #[serde(default)]
    pub messages: u64,
    /// Left out.
    #[serde(default)]
    pub skipped: u64,
    /// Problems.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// The app's instructions were added.
    #[serde(default)]
    pub instructions_added: bool,
    /// MCP servers added.
    #[serde(default)]
    pub mcp_servers_added: u64,
}

/// Another Unsloth on the computer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UnslothInstall {
    /// Its folder.
    pub path: String,
    /// Its chats.
    pub chats: u64,
}

/// `GET /api/import/{source}/status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ImportStatus {
    /// Something to import.
    #[serde(default)]
    pub available: bool,
    /// Chats.
    #[serde(default)]
    pub chats: u64,
}

/// A project an import would bring in.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SourceProject {
    /// Its key.
    pub key: String,
    /// Its name.
    pub name: String,
    /// Its chats.
    pub chats: u64,
}

/// `GET /api/import/{source}/setup`: the app's instructions and MCP
/// servers, before import.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSetup {
    /// Its instructions.
    #[serde(default)]
    pub instructions: Option<SetupInstructions>,
    /// Its MCP servers.
    #[serde(default)]
    pub mcp_servers: Vec<SetupServer>,
}

/// An app's instructions file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SetupInstructions {
    /// The file.
    pub path: String,
    /// Characters.
    pub chars: u64,
    /// Imported already.
    pub imported: bool,
}

/// An app's MCP server; its address may carry a token.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SetupServer {
    /// Its name.
    pub name: String,
    /// Its address.
    pub address: ServerUrl,
    /// It runs a local command.
    pub local: bool,
    /// Added already.
    pub added: bool,
}

/// What an app's import brings in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportChoice {
    /// Projects to leave out, now and on every sync; `None` keeps the
    /// saved choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excluded: Option<Vec<String>>,
    /// Bring the chats.
    pub chats: bool,
    /// Bring the app's instructions, which every chat then reads.
    pub instructions: bool,
    /// MCP servers to bring, by name.
    #[serde(rename = "mcpServers")]
    pub mcp_servers: Vec<String>,
}

fn bad(why: &'static str) -> BuildRefused {
    BuildRefused::BadSetting(why)
}

fn web_address(url: &ServerUrl) -> Result<(), BuildRefused> {
    let url = url.reveal();
    let lower = url.to_ascii_lowercase();
    let ok = (lower.starts_with("https://") || lower.starts_with("http://"))
        && url.len() <= 8192
        && !url.chars().any(|c| c.is_control() || c.is_whitespace());
    if ok {
        Ok(())
    } else {
        Err(bad(
            "an http or https address; FlintTrade never adds a server that runs a local command",
        ))
    }
}

fn headers_ok(headers: &Headers) -> Result<(), BuildRefused> {
    let ok = headers.iter().all(|(name, value)| {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            && !value.reveal().chars().any(char::is_control)
    });
    if ok {
        Ok(())
    } else {
        Err(bad("header names of letters, digits, '-' and '_'"))
    }
}

fn tools_ok(tools: &[String]) -> Result<(), BuildRefused> {
    if tools.len() > 1024
        || tools
            .iter()
            .any(|t| t.is_empty() || t.chars().count() > 256)
    {
        Err(bad("up to 1024 tool names of 1 to 256 characters"))
    } else {
        Ok(())
    }
}

/// Whether an `mcpServers` entry would run a command or read Studio's
/// environment: FlintTrade never sends one.
fn runs_locally(entry: &Value) -> bool {
    let Some(fields) = entry.as_object() else {
        return true;
    };
    fields.contains_key("command")
        || fields.contains_key("args")
        || fields.contains_key("env")
        || entry.to_string().contains("${")
}

impl Client {
    /// `GET /api/mcp/servers/`: the saved http(s) servers, with their
    /// headers. Their values are bearer tokens: never log or keep them.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, as for
    /// every call here.
    pub fn mcp_servers(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpServers, key, &[], Query::new())
    }

    /// `POST /api/mcp/servers/`: 201 with the saved server.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`], and [`BuildRefused::BadSetting`] for an
    /// address that is not http(s), an empty name, or a header Studio
    /// refuses.
    pub fn mcp_server_create(
        &self,
        key: &ApiKey,
        draft: &McpServerDraft,
    ) -> Result<Request, BuildRefused> {
        web_address(&draft.url)?;
        headers_ok(&draft.headers)?;
        tools_ok(&draft.disabled_tools)?;
        if draft.display_name.trim().is_empty() {
            return Err(bad("a name"));
        }
        self.send_json(Route::McpServerCreate, key, &[], draft)
    }

    /// `PUT /api/mcp/servers/{server_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_server_create`], [`BuildRefused::BadPart`] for an
    /// id that cannot be a path part, and [`BuildRefused::BadSetting`] for
    /// no change.
    pub fn mcp_server_update(
        &self,
        key: &ApiKey,
        server: &str,
        change: &McpServerChange,
    ) -> Result<Request, BuildRefused> {
        if *change == McpServerChange::default() {
            return Err(bad("a change"));
        }
        let mut body = serde_json::Map::new();
        if let Some(name) = &change.display_name {
            if name.trim().is_empty() {
                return Err(bad("a name"));
            }
            body.insert("display_name".to_owned(), name.clone().into());
        }
        if let Some(url) = &change.url {
            web_address(url)?;
            body.insert("url".to_owned(), url.reveal().into());
        }
        match &change.headers {
            HeadersChange::Keep => {}
            HeadersChange::Drop => {
                body.insert("headers".to_owned(), Value::Null);
            }
            HeadersChange::Set(headers) => {
                headers_ok(headers)?;
                body.insert(
                    "headers".to_owned(),
                    serde_json::to_value(headers).unwrap_or_default(),
                );
            }
        }
        if let Some(on) = change.is_enabled {
            body.insert("is_enabled".to_owned(), on.into());
        }
        tools_ok(&change.disable_tools)?;
        tools_ok(&change.enable_tools)?;
        body.insert(
            "disable_tools".to_owned(),
            serde_json::to_value(&change.disable_tools).unwrap_or_default(),
        );
        body.insert(
            "enable_tools".to_owned(),
            serde_json::to_value(&change.enable_tools).unwrap_or_default(),
        );
        self.send_json(Route::McpServerUpdate, key, &[("server_id", server)], &body)
    }

    /// `DELETE /api/mcp/servers/{server_id}`: 204. With `updated_at`, 412
    /// when the server changed since it was read.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`], and [`BuildRefused::BadPart`] for an id
    /// that cannot be a path part.
    pub fn mcp_server_delete(
        &self,
        key: &ApiKey,
        server: &str,
        updated_at: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().opt("if_updated_at", updated_at);
        self.read_at(Route::McpServerDelete, key, &[("server_id", server)], query)
    }

    /// `GET /api/mcp/servers/auth-state`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn mcp_auth_state(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpAuthState, key, &[], Query::new())
    }

    /// `GET /api/mcp/servers/builtins`: a key reads every one as not
    /// available.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn mcp_builtins(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpBuiltins, key, &[], Query::new())
    }

    /// `GET /api/mcp/servers/connectors`: the catalogue.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn mcp_connectors(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpConnectors, key, &[], Query::new())
    }

    /// `POST /api/mcp/servers/import`: servers from a standard
    /// `mcpServers` JSON. Entries that run a command or read Studio's
    /// environment are never sent.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`], and [`BuildRefused::BadSetting`] for no
    /// `mcpServers` object or an entry that would run locally.
    pub fn mcp_import(&self, key: &ApiKey, config: &Value) -> Result<Request, BuildRefused> {
        let Some(servers) = config.get("mcpServers").and_then(Value::as_object) else {
            return Err(bad("an mcpServers object"));
        };
        if servers.is_empty() || servers.values().any(runs_locally) {
            return Err(bad(
                "http(s) servers only; FlintTrade never adds one that runs a local command",
            ));
        }
        let body = serde_json::json!({ "config": { "mcpServers": servers } });
        self.send_json(Route::McpImport, key, &[], &body)
    }

    /// `GET /api/mcp/servers/import/local`: always empty for a key.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn mcp_local(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpLocal, key, &[], Query::new())
    }

    /// `GET /api/mcp/servers/import/local/scan`: always empty for a key.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn mcp_local_scan(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpLocalScan, key, &[], Query::new())
    }

    /// `POST /api/mcp/servers/oauth/complete`: finish a waiting sign-in
    /// with the address the provider sent the browser back to; 204.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`], and [`BuildRefused::BadSetting`] for an
    /// address that is not http(s) or over 8192 characters.
    pub fn mcp_oauth_complete(
        &self,
        key: &ApiKey,
        callback: &Secret,
    ) -> Result<Request, BuildRefused> {
        web_address(&ServerUrl::new(callback.reveal().to_owned()))?;
        let body = serde_json::json!({ "callback_url": callback.reveal() });
        self.send_json(Route::McpOauthComplete, key, &[], &body)
    }

    /// `GET /api/mcp/servers/oauth/flows/{flow_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_server_delete`].
    pub fn mcp_oauth_flow(&self, key: &ApiKey, flow: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpOauthFlow, key, &[("flow_id", flow)], Query::new())
    }

    /// `DELETE /api/mcp/servers/oauth/flows/{flow_id}`: 204.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_server_delete`].
    pub fn mcp_oauth_flow_cancel(&self, key: &ApiKey, flow: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::McpOauthFlowCancel,
            key,
            &[("flow_id", flow)],
            Query::new(),
        )
    }

    /// `GET /api/mcp/servers/oauth/pending`: sign-ins waiting for the user.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn mcp_oauth_pending(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpOauthPending, key, &[], Query::new())
    }

    /// `GET /api/mcp/servers/probes/{probe_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_server_delete`].
    pub fn mcp_probe(&self, key: &ApiKey, probe: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpProbe, key, &[("probe_id", probe)], Query::new())
    }

    /// `GET /api/mcp/servers/research-tools`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn mcp_research_tools(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpResearchTools, key, &[], Query::new())
    }

    /// `POST /api/mcp/servers/test`: check an address before saving it,
    /// or a saved server's (`server`) with new headers.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_server_create`].
    pub fn mcp_test(
        &self,
        key: &ApiKey,
        url: &ServerUrl,
        headers: &Headers,
        server: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        web_address(url)?;
        headers_ok(headers)?;
        let body = serde_json::json!({ "url": url, "headers": headers, "server_id": server });
        self.send_json(Route::McpTest, key, &[], &body)
    }

    /// `POST /api/mcp/servers/{server_id}/oauth/sign-out`: drop its grant.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_server_delete`].
    pub fn mcp_sign_out(&self, key: &ApiKey, server: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::McpSignOut,
            key,
            &[("server_id", server)],
            Query::new(),
        )
    }

    /// `POST /api/mcp/servers/{server_id}/refresh`: reconnect and reload
    /// its tools.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_server_delete`].
    pub fn mcp_refresh(&self, key: &ApiKey, server: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::McpRefresh,
            key,
            &[("server_id", server)],
            Query::new(),
        )
    }

    /// `GET /api/mcp/servers/{server_id}/tools`: the cached tools; 409
    /// until a refresh.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_server_delete`].
    pub fn mcp_tools(&self, key: &ApiKey, server: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::McpTools, key, &[("server_id", server)], Query::new())
    }

    /// `GET /api/mcp/servers/{server_id}/ui-resource`: an MCP app widget's
    /// `ui://` page.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_server_delete`], and [`BuildRefused::BadSetting`]
    /// for an address that is not `ui://`.
    pub fn mcp_ui_resource(
        &self,
        key: &ApiKey,
        server: &str,
        uri: &str,
        thread: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        if !uri.starts_with("ui://") {
            return Err(bad("a ui:// address"));
        }
        let query = Query::new().text("uri", uri).opt("thread_id", thread);
        self.read_at(Route::McpUiResource, key, &[("server_id", server)], query)
    }

    /// `POST /api/mcp/servers/{server_id}/ui-tool-call`: run a tool for an
    /// MCP app widget. FlintTrade never approves it ahead: Studio answers
    /// 409 `approval_required` and asks the user in its window.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_server_delete`], and [`BuildRefused::NotSent`] for
    /// arguments that carry an approval.
    pub fn mcp_ui_tool_call(
        &self,
        key: &ApiKey,
        server: &str,
        tool: &str,
        arguments: &BTreeMap<String, Value>,
        thread: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        if tool.is_empty() {
            return Err(bad("a tool name"));
        }
        if arguments.contains_key("approved") || arguments.contains_key("permission_mode") {
            return Err(BuildRefused::NotSent);
        }
        let body = serde_json::json!({
            "tool_name": tool,
            "arguments": arguments,
            "thread_id": thread,
            "approved": false,
        });
        self.send_json(Route::McpUiToolCall, key, &[("server_id", server)], &body)
    }

    /// `GET /api/import/overview`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn import_overview(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ImportOverview, key, &[], Query::new())
    }

    /// `PUT /api/import/settings`: automatic import, which runs at once
    /// when turned on.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn import_auto_sync(&self, key: &ApiKey, on: bool) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "autoSync": on });
        self.send_json(Route::ImportSettings, key, &[], &body)
    }

    /// `POST /api/import/unsloth`: chats from another Unsloth's folder.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`], and [`BuildRefused::BadSetting`] for an
    /// empty folder.
    pub fn import_unsloth(&self, key: &ApiKey, folder: &str) -> Result<Request, BuildRefused> {
        if folder.trim().is_empty() || folder.chars().count() > 4096 {
            return Err(bad("the folder's full path"));
        }
        let body = serde_json::json!({ "path": folder });
        self.send_json(Route::ImportUnsloth, key, &[], &body)
    }

    /// `GET /api/import/unsloth/candidates`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn import_unsloth_candidates(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ImportUnslothCandidates, key, &[], Query::new())
    }

    /// `POST /api/import/{source}`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`], and [`BuildRefused::BadSetting`] for
    /// nothing to bring.
    pub fn import_source(
        &self,
        key: &ApiKey,
        source: ImportSource,
        choice: &ImportChoice,
    ) -> Result<Request, BuildRefused> {
        if !choice.chats && !choice.instructions && choice.mcp_servers.is_empty() {
            return Err(bad("something to bring"));
        }
        self.send_json(
            Route::ImportSource,
            key,
            &[("source", source.as_str())],
            choice,
        )
    }

    /// `GET /api/import/{source}/projects`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn import_projects(
        &self,
        key: &ApiKey,
        source: ImportSource,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ImportProjects,
            key,
            &[("source", source.as_str())],
            Query::new(),
        )
    }

    /// `PUT /api/import/{source}/selection`: the projects sync leaves out.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn import_selection(
        &self,
        key: &ApiKey,
        source: ImportSource,
        excluded: &[String],
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "excluded": excluded });
        self.send_json(
            Route::ImportSelection,
            key,
            &[("source", source.as_str())],
            &body,
        )
    }

    /// `GET /api/import/{source}/setup`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn import_setup(
        &self,
        key: &ApiKey,
        source: ImportSource,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ImportSetup,
            key,
            &[("source", source.as_str())],
            Query::new(),
        )
    }

    /// `GET /api/import/{source}/status`.
    ///
    /// # Errors
    ///
    /// As [`Client::mcp_servers`].
    pub fn import_status(
        &self,
        key: &ApiKey,
        source: ImportSource,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ImportStatus,
            key,
            &[("source", source.as_str())],
            Query::new(),
        )
    }
}
