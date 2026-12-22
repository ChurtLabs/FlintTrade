//! The rest of Studio's routes: scheduled tasks (read only), usage
//! statistics, the tool sandbox's check, the preview links of fine-tuned
//! runs, characters and personas, computer use, the built-in browser panel,
//! and the web app's own pages and API description.
//!
//! Scheduled tasks are Studio's: a key may only read them, so FlintTrade
//! keeps its own scheduler for market-time jobs. Computer use only ever
//! narrows here: FlintTrade can turn it off, block an app, take an app off
//! the always-allowed list and stop running actions, never the reverse,
//! which Studio leaves to its window. The browser panel fetches through
//! Studio's network, so FlintTrade sends it no address on this computer or
//! the private network (Studio's own, FlintTrade's engine) and none of a
//! broker, an exchange or the market regulator. A preview link's key lets
//! anyone chat with that run's model: it never prints. Every route but the
//! web app's pages goes with the user's full key. Nothing here places,
//! changes or cancels an order.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::key::ApiKey;
use crate::tools::Secret;
use crate::training::PreviewKey;

/// The largest character card Studio imports (40 MB).
pub const CARD_LIMIT: usize = 40 * 1024 * 1024;

/// The largest picture of a character or persona (20 MB).
pub const AVATAR_LIMIT: usize = 20 * 1024 * 1024;

/// The most characters in one chat.
pub const MAX_CAST: usize = 16;

/// Sites FlintTrade never fetches through Studio's browser panel: brokers,
/// exchanges, depositories and the market regulator. A host that is one of
/// these or under one is refused.
pub const NEVER_FETCHED: [&str; 26] = [
    "nseindia.com",
    "bseindia.com",
    "mcxindia.com",
    "ncdex.com",
    "sebi.gov.in",
    "nsdl.co.in",
    "cdslindia.com",
    "upstox.com",
    "zerodha.com",
    "kite.trade",
    "groww.in",
    "dhan.co",
    "indmoney.com",
    "angelone.in",
    "angelbroking.com",
    "fyers.in",
    "icicidirect.com",
    "kotaksecurities.com",
    "5paisa.com",
    "sharekhan.com",
    "motilaloswal.com",
    "aliceblueonline.com",
    "shoonya.com",
    "finvasia.com",
    "paytmmoney.com",
    "hdfcsec.com",
];

/// A scheduled task, as Studio sends it. Times are milliseconds since 1970
/// on Studio's clock.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTask {
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: String,
    /// What it asks.
    pub prompt: String,
    /// When it runs, as sent.
    pub schedule: Value,
    /// Its time zone.
    pub timezone: String,
    /// On.
    pub enabled: bool,
    /// `active`, `paused` or `completed`.
    pub status: String,
    /// The model.
    #[serde(default)]
    pub model: Option<String>,
    /// Next run.
    #[serde(default)]
    pub next_run_at: Option<i64>,
    /// Made.
    pub created_at: i64,
    /// Changed.
    pub updated_at: i64,
    /// Its last run.
    #[serde(default)]
    pub last_run: Option<TaskRun>,
    /// The rest (tools, access, limits), as sent.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

/// A scheduled task's run.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRun {
    /// Its id.
    pub id: String,
    /// The task.
    pub task_id: String,
    /// `schedule` or `manual`.
    pub source: String,
    /// `queued`, `running`, `succeeded` or `failed`.
    pub status: String,
    /// Made.
    pub created_at: i64,
    /// Finished.
    #[serde(default)]
    pub finished_at: Option<i64>,
    /// Its chat.
    #[serde(default)]
    pub thread_id: Option<String>,
    /// Why it failed.
    #[serde(default)]
    pub error_code: Option<String>,
    /// The same in words.
    #[serde(default)]
    pub error: Option<String>,
    /// The task's title, on a finished run.
    #[serde(default)]
    pub task_title: Option<String>,
}

/// `GET /api/scheduled-tasks`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTasks {
    /// The tasks.
    pub tasks: Vec<ScheduledTask>,
    /// Studio's clock now.
    pub now: i64,
    /// Why tasks may not use the computer.
    #[serde(default)]
    pub computer_use_unavailable: Option<String>,
}

/// `GET /api/scheduled-tasks/runs`: oldest first, 200 at most.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskActivity {
    /// Studio's clock now.
    pub now: i64,
    /// Finished runs.
    pub runs: Vec<TaskRun>,
    /// More than were sent.
    #[serde(default)]
    pub more: bool,
    /// Running now.
    pub active_runs: u64,
    /// The next run.
    #[serde(default)]
    pub next_run_at: Option<i64>,
}

/// `GET /api/sandbox/capability`: whether Python and the terminal tools
/// run isolated. `backend` `unknown` means the check is still running.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SandboxCapability {
    /// The computer's system.
    pub platform: String,
    /// Python runs isolated.
    pub python_os_isolated: bool,
    /// The terminal runs isolated.
    pub terminal_os_isolated: bool,
    /// The sandbox in use.
    pub backend: String,
    /// Why not isolated.
    #[serde(default)]
    pub reason: String,
    /// The rest (how to set it up), as sent.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

/// A run's or checkpoint's preview, as `GET /p` lists it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PreviewTarget {
    /// The run.
    pub run: String,
    /// Its checkpoint.
    #[serde(default)]
    pub checkpoint: Option<String>,
    /// What goes in the link.
    #[serde(rename = "ref")]
    pub reference: String,
    /// The run's latest checkpoint.
    #[serde(default)]
    pub is_latest: bool,
    /// Its loss.
    #[serde(default)]
    pub loss: Option<f64>,
    /// Its base model.
    #[serde(default)]
    pub base_model: Option<String>,
    /// Its OpenAI-style address, with Studio's own host.
    pub url: String,
    /// The link's key, when sharing is on: it lets anyone chat with the
    /// model, and never prints.
    #[serde(default)]
    pub key: Option<PreviewKey>,
    /// The shared link, key included: hidden.
    #[serde(default)]
    pub share_url: Option<Secret>,
}

/// `GET /p`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Previews {
    /// The runs and checkpoints.
    pub data: Vec<PreviewTarget>,
    /// Public links work.
    #[serde(default)]
    pub sharing_enabled: bool,
}

/// A character or assistant. The card it came from stays in Studio.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Character {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// A favourite.
    #[serde(default)]
    pub favorite: bool,
    /// It has a picture.
    #[serde(default)]
    pub has_avatar: bool,
    /// Made, milliseconds since 1970.
    pub created_at: i64,
    /// Changed.
    pub updated_at: i64,
    /// Its saved chats.
    #[serde(default)]
    pub chat_count: u64,
    /// Every other field (description, greetings, voice, model, assistant
    /// settings), as sent.
    #[serde(flatten)]
    pub fields: BTreeMap<String, Value>,
}

/// `GET /api/characters`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Characters {
    /// Newest chat first.
    pub characters: Vec<Character>,
}

/// A built-in assistant template.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AssistantTemplate {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its group.
    #[serde(default)]
    pub category: String,
    /// What it is for.
    #[serde(default)]
    pub summary: String,
    /// Its instructions.
    #[serde(default)]
    pub instructions: String,
    /// Its emoji.
    #[serde(default)]
    pub emoji: String,
    /// Opening questions.
    #[serde(default)]
    pub starters: Vec<String>,
}

/// `GET /api/characters/assistant-templates`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AssistantTemplates {
    /// The templates.
    pub templates: Vec<AssistantTemplate>,
}

/// `GET /api/characters/chat-index`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatIndex {
    /// Each character chat's cast, in order.
    pub chats: BTreeMap<String, Vec<String>>,
}

/// One of a character chat's cast.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CastMember {
    /// The character.
    pub character_id: String,
    /// Its place.
    pub position: u32,
    /// Muted.
    #[serde(default)]
    pub muted: bool,
}

/// A character chat's cast and settings; 204 when the chat has none.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scene {
    /// The chat.
    pub thread_id: String,
    /// The user's persona.
    #[serde(default)]
    pub persona_id: Option<String>,
    /// Its settings, as sent.
    #[serde(default)]
    pub settings: BTreeMap<String, Value>,
    /// Its cast.
    #[serde(default)]
    pub cast: Vec<CastMember>,
}

/// `POST /api/characters/chats`: 201.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterChat {
    /// The new chat.
    pub thread_id: String,
    /// Its greetings.
    #[serde(default)]
    pub greeting_ids: Vec<String>,
    /// Its last message.
    #[serde(default)]
    pub head_id: Option<String>,
    /// Its cast.
    #[serde(default)]
    pub scene: Option<Scene>,
}

/// `POST /api/characters/import` and `/{character_id}/replace`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CardImported {
    /// The character.
    pub character: Character,
    /// The card's format, on an import.
    #[serde(default)]
    pub format: Option<String>,
    /// Its specification, on an import.
    #[serde(default)]
    pub spec: Option<String>,
    /// What did not carry over.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// A saved chat with a character.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterChatRow {
    /// The chat.
    pub thread_id: String,
    /// Its title.
    #[serde(default)]
    pub title: Option<String>,
    /// Made.
    pub created_at: i64,
    /// Changed.
    pub updated_at: i64,
    /// Archived.
    #[serde(default)]
    pub archived: bool,
    /// Characters in it.
    #[serde(default)]
    pub cast_size: u32,
    /// Messages.
    #[serde(default)]
    pub message_count: u64,
}

/// `GET /api/characters/{character_id}/chats`: the newest 200.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterChats {
    /// The chats.
    pub chats: Vec<CharacterChatRow>,
    /// Older ones were left out.
    #[serde(default)]
    pub has_more: bool,
}

/// A persona the user speaks as.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Persona {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Who it is.
    #[serde(default)]
    pub description: String,
    /// It has a picture.
    #[serde(default)]
    pub has_avatar: bool,
    /// Used when none is picked.
    #[serde(default)]
    pub is_default: bool,
    /// Made.
    pub created_at: i64,
    /// Changed.
    pub updated_at: i64,
}

/// `GET /api/characters/personas`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Personas {
    /// Default first.
    pub personas: Vec<Persona>,
}

/// A change to a character; a field left out stays, and one named in
/// `clear` is cleared.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CharacterChange {
    /// A new name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Other fields (`description`, `personality`, `favorite`, `tags` and
    /// the rest of Studio's card fields), in Studio's names.
    #[serde(flatten)]
    pub fields: BTreeMap<String, Value>,
    /// Fields to clear: `depthPrompt`, `characterBook`, `voice`,
    /// `assistant` or `model`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clear: Vec<String>,
}

/// A change to a character chat: cast by id, settings merged.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SceneChange {
    /// Characters to add.
    pub add: Vec<String>,
    /// Characters to take out.
    pub remove: Vec<String>,
    /// Characters to mute or unmute.
    pub mute: BTreeMap<String, bool>,
    /// Settings to merge; a `null` clears one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<BTreeMap<String, Value>>,
}

/// A character card's format to download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardFormat {
    /// A PNG with the card inside.
    Png,
    /// JSON.
    Json,
}

/// `GET /api/computer-use/status`. A key always reads `available` false:
/// computer use works only from Studio's window. That does not mean it is
/// off for the user.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ComputerUse {
    /// Usable by this caller.
    pub available: bool,
    /// Why not.
    #[serde(default)]
    pub reason: Option<String>,
    /// Turned on.
    pub enabled: bool,
    /// `auto`, `pixels` or `grid`.
    pub coordinates: String,
    /// Its backend.
    pub platform: String,
    /// The system's grants, as sent.
    #[serde(default)]
    pub permissions: BTreeMap<String, Value>,
    /// Always allowed.
    #[serde(default)]
    pub allowed_apps: Vec<String>,
    /// Blocked.
    #[serde(default)]
    pub blocked_apps: Vec<String>,
    /// Chats the user stopped.
    #[serde(default)]
    pub stopped_chats: u64,
}

/// `POST /api/computer-use/revoke`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Revoked {
    /// What was stopped, as sent.
    pub revoked: Value,
}

/// A page Studio's browser panel fetched: HTML as JSON.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FetchedPage {
    /// Where it ended up.
    pub url: String,
    /// Its base address.
    pub base: String,
    /// The page.
    pub html: String,
    /// A refresh it asks for.
    #[serde(default)]
    pub refresh: Option<Value>,
    /// The rest (cookies, cross-origin marks), as sent.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

/// A request a panel page made to its own site.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageAnswer {
    /// Its status.
    pub status: u16,
    /// Its status text.
    #[serde(default)]
    pub status_text: String,
    /// Where it ended up.
    pub url: String,
    /// Headers a page may read.
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// Its body, base64.
    #[serde(default)]
    pub body: String,
    /// It was redirected.
    #[serde(default)]
    pub redirected: bool,
}

fn bad(why: &'static str) -> BuildRefused {
    BuildRefused::BadSetting(why)
}

fn id_ok(id: &str) -> Result<(), BuildRefused> {
    let ok = (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(BuildRefused::BadPart)
    }
}

fn file_name(name: &str) -> Result<(), BuildRefused> {
    if name.chars().count() > 255 || name.chars().any(char::is_control) {
        Err(bad("a file name of up to 255 characters"))
    } else {
        Ok(())
    }
}

fn card_ok(bytes: &[u8]) -> Result<(), BuildRefused> {
    if bytes.is_empty() || bytes.len() > CARD_LIMIT {
        Err(bad("a card file of up to 40 MB"))
    } else {
        Ok(())
    }
}

fn picture_ok(bytes: &[u8]) -> Result<(), BuildRefused> {
    let known = bytes.starts_with(b"\x89PNG")
        || bytes.starts_with(b"\xFF\xD8\xFF")
        || bytes.starts_with(b"GIF8")
        || (bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP");
    if known && bytes.len() <= AVATAR_LIMIT {
        Ok(())
    } else {
        Err(bad("a PNG, JPEG, WebP or GIF picture of up to 20 MB"))
    }
}

fn app_name(name: &str) -> Result<(), BuildRefused> {
    if name.trim().is_empty() || name.chars().count() > 80 {
        Err(bad("an app name of 1 to 80 characters"))
    } else {
        Ok(())
    }
}

/// The host of an http(s) address, lower case, without a port; `None` for
/// any other address.
fn host_of(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        v6.split(']').next()?.to_owned()
    } else {
        host_port.split(':').next()?.to_owned()
    };
    let host = host.trim_end_matches('.').to_owned();
    (!host.is_empty()).then_some(host)
}

fn private_host(host: &str) -> bool {
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".lan")
        || host.ends_with(".home.arpa")
        || host.ends_with(".ts.net")
        || !host.contains('.') && !host.contains(':')
    {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                let [a, b, ..] = v4.octets();
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || (a == 100 && (64..=127).contains(&b))
            }
            std::net::IpAddr::V6(v6) => {
                let first = v6.segments()[0];
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (first & 0xfe00) == 0xfc00
                    || (first & 0xffc0) == 0xfe80
                    || v6.to_ipv4_mapped().is_some()
            }
        };
    }
    // A number that is not a dotted address (2130706433, 0x7f.1) can still
    // reach this computer.
    host.split('.')
        .all(|part| part.as_bytes().first().is_some_and(u8::is_ascii_digit))
}

/// Whether FlintTrade sends `url` to Studio's browser panel: an http(s)
/// address on the public internet, not of a broker, an exchange, a
/// depository or the market regulator.
#[must_use]
pub fn may_fetch(url: &str) -> bool {
    let Some(host) = host_of(url) else {
        return false;
    };
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) || url.len() > 8192 {
        return false;
    }
    !private_host(&host)
        && !NEVER_FETCHED
            .iter()
            .any(|site| host == *site || host.ends_with(&format!(".{site}")))
}

impl Client {
    /// `GET /api/scheduled-tasks`: read only; changing a task is for
    /// Studio's window.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, as for
    /// every keyed call here.
    pub fn scheduled_tasks(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ScheduledTasks, key, &[], Query::new())
    }

    /// `GET /api/scheduled-tasks/runs?since=`: runs finished since `since`
    /// (milliseconds on Studio's clock). Pass the last `finished_at` next
    /// time and drop the repeat.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`].
    pub fn scheduled_runs(
        &self,
        key: &ApiKey,
        since: Option<u64>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().num("since", since);
        self.read_at(Route::ScheduledRuns, key, &[], query)
    }

    /// `GET /api/scheduled-tasks/{task_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`], and [`BuildRefused::BadPart`] for
    /// an id that cannot be a path part.
    pub fn scheduled_task(&self, key: &ApiKey, task: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ScheduledTask,
            key,
            &[("task_id", task)],
            Query::new(),
        )
    }

    /// `GET /api/profile/stats`: usage by day for the last `days` (1 to
    /// 366), in the IANA time zone `zone`.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`], and [`BuildRefused::BadSetting`]
    /// for days out of range or a zone over 64 characters.
    pub fn profile_stats(
        &self,
        key: &ApiKey,
        days: u16,
        zone: &str,
    ) -> Result<Request, BuildRefused> {
        if !(1..=366).contains(&days) || zone.chars().count() > 64 {
            return Err(bad("1 to 366 days and a time zone name"));
        }
        let query = Query::new().num("days", Some(days)).text("tz", zone);
        self.read_at(Route::ProfileStats, key, &[], query)
    }

    /// `GET /api/profile/stats/export`: token usage as CSV.
    ///
    /// # Errors
    ///
    /// As [`Client::profile_stats`].
    pub fn profile_usage_csv(&self, key: &ApiKey, zone: &str) -> Result<Request, BuildRefused> {
        if zone.chars().count() > 64 {
            return Err(bad("a time zone name"));
        }
        let query = Query::new().text("tz", zone);
        Ok(self
            .read_at(Route::ProfileUsageCsv, key, &[], query)?
            .accepting("text/csv"))
    }

    /// `GET /api/sandbox/capability`; `refresh` checks again (the owner
    /// only).
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`].
    pub fn sandbox_capability(&self, key: &ApiKey, refresh: bool) -> Result<Request, BuildRefused> {
        let query = Query::new().flag("refresh", refresh);
        self.read_at(Route::SandboxCapability, key, &[], query)
    }

    /// `GET /p`: fine-tuned runs and checkpoints, with their preview links
    /// when sharing is on.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`].
    pub fn previews(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Previews, key, &[], Query::new())
    }

    /// `GET /api/characters`: the first call adds Studio's starter set.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`].
    pub fn characters(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Characters, key, &[], Query::new())
    }

    /// `POST /api/characters`: 201 with the character.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`], and [`BuildRefused::BadSetting`]
    /// for an empty name.
    pub fn character_create(
        &self,
        key: &ApiKey,
        name: &str,
        fields: &BTreeMap<String, Value>,
    ) -> Result<Request, BuildRefused> {
        if name.trim().is_empty() || fields.contains_key("name") || fields.contains_key("clear") {
            return Err(bad("a name, and the other fields apart"));
        }
        let mut body: serde_json::Map<String, Value> =
            fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        body.insert("name".to_owned(), name.into());
        self.send_json(Route::CharacterCreate, key, &[], &body)
    }

    /// `GET /api/characters/assistant-templates`.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`].
    pub fn assistant_templates(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::AssistantTemplates, key, &[], Query::new())
    }

    /// `POST /api/characters/assistant-templates/{template_id}`: 201 with
    /// the new assistant.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_task`].
    pub fn assistant_from_template(
        &self,
        key: &ApiKey,
        template: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::AssistantFromTemplate,
            key,
            &[("template_id", template)],
            Query::new(),
        )
    }

    /// `GET /api/characters/chat-index`.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`].
    pub fn character_chat_index(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::CharacterChatIndex, key, &[], Query::new())
    }

    /// `POST /api/characters/chats`: a new chat with up to 16 characters.
    /// Its greetings are written by Studio.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`], [`BuildRefused::BadPart`] for an id
    /// Studio refuses, and [`BuildRefused::BadSetting`] for no character or
    /// more than 16.
    pub fn character_chat_create(
        &self,
        key: &ApiKey,
        characters: &[&str],
        persona: Option<&str>,
        project: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        if characters.is_empty() || characters.len() > MAX_CAST {
            return Err(bad("1 to 16 characters"));
        }
        characters.iter().try_for_each(|c| id_ok(c))?;
        persona.map_or(Ok(()), id_ok)?;
        let body = serde_json::json!({
            "characterIds": characters,
            "personaId": persona,
            "projectId": project,
        });
        self.send_json(Route::CharacterChatCreate, key, &[], &body)
    }

    /// `GET /api/characters/chats/{thread_id}`: 204 when the chat has no
    /// cast.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_task`].
    pub fn character_scene(&self, key: &ApiKey, thread: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::CharacterScene,
            key,
            &[("thread_id", thread)],
            Query::new(),
        )
    }

    /// `PUT /api/characters/chats/{thread_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::character_chat_create`], and for no change.
    pub fn character_scene_update(
        &self,
        key: &ApiKey,
        thread: &str,
        change: &SceneChange,
    ) -> Result<Request, BuildRefused> {
        if *change == SceneChange::default() {
            return Err(bad("a change"));
        }
        change
            .add
            .iter()
            .chain(&change.remove)
            .chain(change.mute.keys())
            .try_for_each(|c| id_ok(c))?;
        self.send_json(
            Route::CharacterSceneUpdate,
            key,
            &[("thread_id", thread)],
            change,
        )
    }

    /// `POST /api/characters/import?filename=`: a character card file
    /// (PNG, JSON, CHARX) as the raw body; 201.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`], and [`BuildRefused::BadSetting`]
    /// for an empty file, one over 40 MB, or a name Studio refuses.
    pub fn character_import(
        &self,
        key: &ApiKey,
        name: &str,
        card: &[u8],
    ) -> Result<Request, BuildRefused> {
        card_ok(card)?;
        file_name(name)?;
        let query = Query::new().opt("filename", (!name.is_empty()).then_some(name));
        self.call(
            Route::CharacterImport,
            Some(key),
            &[],
            query,
            Some((card.to_vec(), "application/octet-stream".to_owned())),
        )
    }

    /// `GET /api/characters/personas`.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`].
    pub fn personas(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Personas, key, &[], Query::new())
    }

    /// `POST /api/characters/personas`: 201.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`], and [`BuildRefused::BadSetting`]
    /// for an empty name.
    pub fn persona_create(
        &self,
        key: &ApiKey,
        name: &str,
        description: &str,
        is_default: bool,
    ) -> Result<Request, BuildRefused> {
        if name.trim().is_empty() {
            return Err(bad("a name"));
        }
        let body = serde_json::json!({
            "name": name,
            "description": description,
            "isDefault": is_default,
        });
        self.send_json(Route::PersonaCreate, key, &[], &body)
    }

    /// `PATCH /api/characters/personas/{persona_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_create`], [`BuildRefused::BadPart`] for an id
    /// Studio refuses, and for no change.
    pub fn persona_update(
        &self,
        key: &ApiKey,
        persona: &str,
        name: Option<&str>,
        description: Option<&str>,
        is_default: Option<bool>,
    ) -> Result<Request, BuildRefused> {
        id_ok(persona)?;
        if name.is_some_and(|n| n.trim().is_empty())
            || (name.is_none() && description.is_none() && is_default.is_none())
        {
            return Err(bad("a change, and a name that is not empty"));
        }
        let mut body = serde_json::Map::new();
        if let Some(name) = name {
            body.insert("name".to_owned(), name.into());
        }
        if let Some(text) = description {
            body.insert("description".to_owned(), text.into());
        }
        if let Some(on) = is_default {
            body.insert("isDefault".to_owned(), on.into());
        }
        self.send_json(Route::PersonaUpdate, key, &[("persona_id", persona)], &body)
    }

    /// `DELETE /api/characters/personas/{persona_id}`: 204.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`], and [`BuildRefused::BadPart`] for an
    /// id Studio refuses.
    pub fn persona_delete(&self, key: &ApiKey, persona: &str) -> Result<Request, BuildRefused> {
        id_ok(persona)?;
        self.read_at(
            Route::PersonaDelete,
            key,
            &[("persona_id", persona)],
            Query::new(),
        )
    }

    /// `GET /api/characters/personas/{persona_id}/avatar`: the picture.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`].
    pub fn persona_avatar(&self, key: &ApiKey, persona: &str) -> Result<Request, BuildRefused> {
        id_ok(persona)?;
        Ok(self
            .read_at(
                Route::PersonaAvatar,
                key,
                &[("persona_id", persona)],
                Query::new(),
            )?
            .accepting("image/*"))
    }

    /// `PUT /api/characters/personas/{persona_id}/avatar`: raw picture
    /// bytes.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`], and [`BuildRefused::BadSetting`] for
    /// a picture Studio does not take.
    pub fn persona_avatar_set(
        &self,
        key: &ApiKey,
        persona: &str,
        picture: &[u8],
    ) -> Result<Request, BuildRefused> {
        id_ok(persona)?;
        picture_ok(picture)?;
        self.call(
            Route::PersonaAvatarSet,
            Some(key),
            &[("persona_id", persona)],
            Query::new(),
            Some((picture.to_vec(), "application/octet-stream".to_owned())),
        )
    }

    /// `DELETE /api/characters/personas/{persona_id}/avatar`.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`].
    pub fn persona_avatar_remove(
        &self,
        key: &ApiKey,
        persona: &str,
    ) -> Result<Request, BuildRefused> {
        id_ok(persona)?;
        self.read_at(
            Route::PersonaAvatarRemove,
            key,
            &[("persona_id", persona)],
            Query::new(),
        )
    }

    /// `GET /api/characters/{character_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`].
    pub fn character(&self, key: &ApiKey, character: &str) -> Result<Request, BuildRefused> {
        id_ok(character)?;
        self.read_at(
            Route::Character,
            key,
            &[("character_id", character)],
            Query::new(),
        )
    }

    /// `PATCH /api/characters/{character_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`], and [`BuildRefused::BadSetting`] for
    /// no change, an empty name or a field cleared Studio does not clear.
    pub fn character_update(
        &self,
        key: &ApiKey,
        character: &str,
        change: &CharacterChange,
    ) -> Result<Request, BuildRefused> {
        id_ok(character)?;
        let clear_ok = change.clear.iter().all(|f| {
            matches!(
                f.as_str(),
                "depthPrompt" | "characterBook" | "voice" | "assistant" | "model"
            )
        });
        if *change == CharacterChange::default()
            || change.name.as_deref().is_some_and(|n| n.trim().is_empty())
            || change.fields.contains_key("name")
            || change.fields.contains_key("clear")
            || !clear_ok
        {
            return Err(bad("a change Studio makes"));
        }
        self.send_json(
            Route::CharacterUpdate,
            key,
            &[("character_id", character)],
            change,
        )
    }

    /// `DELETE /api/characters/{character_id}`: 204.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`].
    pub fn character_delete(&self, key: &ApiKey, character: &str) -> Result<Request, BuildRefused> {
        id_ok(character)?;
        self.read_at(
            Route::CharacterDelete,
            key,
            &[("character_id", character)],
            Query::new(),
        )
    }

    /// `GET /api/characters/{character_id}/avatar`: the picture.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`].
    pub fn character_avatar(&self, key: &ApiKey, character: &str) -> Result<Request, BuildRefused> {
        id_ok(character)?;
        Ok(self
            .read_at(
                Route::CharacterAvatar,
                key,
                &[("character_id", character)],
                Query::new(),
            )?
            .accepting("image/*"))
    }

    /// `PUT /api/characters/{character_id}/avatar`: raw picture bytes.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_avatar_set`].
    pub fn character_avatar_set(
        &self,
        key: &ApiKey,
        character: &str,
        picture: &[u8],
    ) -> Result<Request, BuildRefused> {
        id_ok(character)?;
        picture_ok(picture)?;
        self.call(
            Route::CharacterAvatarSet,
            Some(key),
            &[("character_id", character)],
            Query::new(),
            Some((picture.to_vec(), "application/octet-stream".to_owned())),
        )
    }

    /// `DELETE /api/characters/{character_id}/avatar`.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`].
    pub fn character_avatar_remove(
        &self,
        key: &ApiKey,
        character: &str,
    ) -> Result<Request, BuildRefused> {
        id_ok(character)?;
        self.read_at(
            Route::CharacterAvatarRemove,
            key,
            &[("character_id", character)],
            Query::new(),
        )
    }

    /// `GET /api/characters/{character_id}/chats`.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`].
    pub fn character_chats(&self, key: &ApiKey, character: &str) -> Result<Request, BuildRefused> {
        id_ok(character)?;
        self.read_at(
            Route::CharacterChats,
            key,
            &[("character_id", character)],
            Query::new(),
        )
    }

    /// `POST /api/characters/{character_id}/duplicate`: 201 with the copy.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`].
    pub fn character_duplicate(
        &self,
        key: &ApiKey,
        character: &str,
    ) -> Result<Request, BuildRefused> {
        id_ok(character)?;
        self.read_at(
            Route::CharacterDuplicate,
            key,
            &[("character_id", character)],
            Query::new(),
        )
    }

    /// `GET /api/characters/{character_id}/export?format=`: the card.
    ///
    /// # Errors
    ///
    /// As [`Client::persona_delete`].
    pub fn character_export(
        &self,
        key: &ApiKey,
        character: &str,
        format: CardFormat,
    ) -> Result<Request, BuildRefused> {
        id_ok(character)?;
        let (name, accept) = match format {
            CardFormat::Png => ("png", "image/png"),
            CardFormat::Json => ("json", "application/json"),
        };
        Ok(self
            .read_at(
                Route::CharacterExport,
                key,
                &[("character_id", character)],
                Query::new().text("format", name),
            )?
            .accepting(accept))
    }

    /// `POST /api/characters/{character_id}/replace?filename=`: overwrite
    /// a character from a card file, keeping its id, chats, voice and
    /// model.
    ///
    /// # Errors
    ///
    /// As [`Client::character_import`], and [`BuildRefused::BadPart`] for
    /// an id Studio refuses.
    pub fn character_replace(
        &self,
        key: &ApiKey,
        character: &str,
        name: &str,
        card: &[u8],
    ) -> Result<Request, BuildRefused> {
        id_ok(character)?;
        card_ok(card)?;
        file_name(name)?;
        let query = Query::new().opt("filename", (!name.is_empty()).then_some(name));
        self.call(
            Route::CharacterReplace,
            Some(key),
            &[("character_id", character)],
            query,
            Some((card.to_vec(), "application/octet-stream".to_owned())),
        )
    }

    /// `GET /api/computer-use/status`.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`].
    pub fn computer_use(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ComputerUseStatus, key, &[], Query::new())
    }

    /// `PUT /api/computer-use/settings`: turn computer use off, or pick
    /// how the model names places on the screen. Turning it on is for
    /// Studio's window.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`], [`BuildRefused::NotSent`] for
    /// turning it on, and [`BuildRefused::BadSetting`] for no change or a
    /// style Studio does not know.
    pub fn computer_use_set(
        &self,
        key: &ApiKey,
        enabled: Option<bool>,
        coordinates: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        if enabled == Some(true) {
            return Err(BuildRefused::NotSent);
        }
        if (enabled.is_none() && coordinates.is_none())
            || coordinates.is_some_and(|c| !matches!(c, "auto" | "pixels" | "grid"))
        {
            return Err(bad("off, or auto, pixels or grid"));
        }
        let mut body = serde_json::Map::new();
        if let Some(on) = enabled {
            body.insert("enabled".to_owned(), on.into());
        }
        if let Some(style) = coordinates {
            body.insert("coordinates".to_owned(), style.into());
        }
        self.send_json(Route::ComputerUseSettings, key, &[], &body)
    }

    /// `POST /api/computer-use/revoke`: stop running actions; every chat
    /// asks again.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`].
    pub fn computer_use_revoke(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ComputerUseRevoke, key, &[], Query::new())
    }

    /// `POST /api/computer-use/blocked-apps`: no model acts in this app.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`], and [`BuildRefused::BadSetting`]
    /// for a name of more than 80 characters or none.
    pub fn computer_use_block(&self, key: &ApiKey, app: &str) -> Result<Request, BuildRefused> {
        app_name(app)?;
        let body = serde_json::json!({ "name": app });
        self.send_json(Route::ComputerUseBlock, key, &[], &body)
    }

    /// `DELETE /api/computer-use/allowed-apps?name=`: the model asks again
    /// before acting in this app.
    ///
    /// # Errors
    ///
    /// As [`Client::computer_use_block`].
    pub fn computer_use_disallow(&self, key: &ApiKey, app: &str) -> Result<Request, BuildRefused> {
        app_name(app)?;
        self.read_at(
            Route::ComputerUseDisallow,
            key,
            &[],
            Query::new().text("name", app),
        )
    }

    /// `POST /api/browser/fetch`: a page through Studio's network, HTML as
    /// JSON and anything else raw. Only public addresses, never a broker's
    /// or an exchange's ([`may_fetch`]).
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`], and [`BuildRefused::NotSent`] for an
    /// address [`may_fetch`] refuses.
    pub fn browser_fetch(&self, key: &ApiKey, url: &str) -> Result<Request, BuildRefused> {
        if !may_fetch(url) {
            return Err(BuildRefused::NotSent);
        }
        let body = serde_json::json!({ "url": url, "method": "GET", "credentials": "omit" });
        self.send_json(Route::BrowserFetch, key, &[], &body)
    }

    /// `POST /api/browser/request`: a panel page's GET to its own site,
    /// without cookies.
    ///
    /// # Errors
    ///
    /// As [`Client::browser_fetch`], for the page and the address both.
    pub fn browser_request(
        &self,
        key: &ApiKey,
        page: &str,
        url: &str,
    ) -> Result<Request, BuildRefused> {
        if !may_fetch(page) || !may_fetch(url) {
            return Err(BuildRefused::NotSent);
        }
        let body = serde_json::json!({
            "page": page,
            "url": url,
            "method": "GET",
            "credentials": "omit",
        });
        self.send_json(Route::BrowserRequest, key, &[], &body)
    }

    /// `POST /api/browser/cookie`: forget a cookie a panel page set (sent
    /// with no value); 204. FlintTrade never writes one.
    ///
    /// # Errors
    ///
    /// As [`Client::browser_fetch`], and [`BuildRefused::BadSetting`] for
    /// a cookie name Studio refuses.
    pub fn browser_cookie_forget(
        &self,
        key: &ApiKey,
        page: &str,
        name: &str,
    ) -> Result<Request, BuildRefused> {
        if !may_fetch(page) {
            return Err(BuildRefused::NotSent);
        }
        if !(2..=4096).contains(&name.len()) {
            return Err(bad("a cookie name of 2 to 4096 characters"));
        }
        let body = serde_json::json!({ "page": page, "key": name, "value": null });
        self.send_json(Route::BrowserCookie, key, &[], &body)
    }

    /// `POST /api/browser/clear-cookies`: every cookie the panel kept for
    /// this account; 204.
    ///
    /// # Errors
    ///
    /// As [`Client::scheduled_tasks`].
    pub fn browser_clear_cookies(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::BrowserClearCookies, key, &[], Query::new())
    }

    /// `GET /`: Studio's web app, the address "Open in Unsloth" opens in
    /// the user's browser. 404 when Studio runs only its API.
    #[must_use]
    pub fn web_app(&self) -> Request {
        self.page(Route::WebApp)
    }

    /// `GET /docs`: Studio's interactive API page.
    #[must_use]
    pub fn api_docs(&self) -> Request {
        self.page(Route::ApiDocs)
    }

    /// `GET /redoc`: Studio's read-only API page.
    #[must_use]
    pub fn api_reference(&self) -> Request {
        self.page(Route::ApiReference)
    }

    /// `GET /openapi.json`: Studio's machine-readable API description, to
    /// compare with `routes.json` when the pin moves.
    #[must_use]
    pub fn openapi(&self) -> Request {
        match self.call(Route::OpenApi, None, &[], Query::new(), None) {
            Ok(request) => request,
            Err(_) => unreachable!("the API description needs no key"),
        }
    }

    fn page(&self, route: Route) -> Request {
        match self.call(route, None, &[], Query::new(), None) {
            Ok(request) => request.accepting("text/html"),
            Err(_) => unreachable!("Studio's pages need no key"),
        }
    }
}
