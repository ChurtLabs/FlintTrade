//! Saved chats, chat projects and chat settings (`/api/chat`), and a chat's
//! PDF (`/api/chat-export/pdf`).
//!
//! Studio keeps every chat its window or an API client saves. FlintTrade
//! reads them to show the user's research and the Assistant's past
//! answers, and writes only its own. Two routes need care:
//!
//! - `DELETE /api/chat` deletes every saved chat whatever ids are sent, so
//!   the client never builds it. Chats are deleted by id with
//!   [`Client::chat_threads_delete`].
//! - Linking a real folder to a project needs a folder grant signed by
//!   Unsloth's desktop app (and a key may not name a folder by path), so
//!   the client can unlink a project's folder but not link one.
//!
//! Every route goes with the user's full key.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::key::ApiKey;
use crate::wire::Form;

/// Which model slot a chat uses: one model, a LoRA, or the two sides of a
/// comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelType {
    /// A model.
    Base,
    /// A LoRA on a model.
    Lora,
    /// A comparison's first side.
    Model1,
    /// Its second side.
    Model2,
}

/// A saved chat's record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its model slot.
    pub model_type: ModelType,
    /// Its model.
    #[serde(default)]
    pub model_id: String,
    /// A comparison's pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_id: Option<String>,
    /// Its project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Archived.
    #[serde(default)]
    pub archived: bool,
    /// Made, milliseconds since 1970.
    pub created_at: i64,
    /// Changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    /// The chat it was forked from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from_thread_id: Option<String>,
    /// The scheduled task whose run made it (server-set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_task_id: Option<String>,
    /// Asleep until, milliseconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleep_until: Option<i64>,
    /// Its own chat settings, as saved; absent uses the global ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<Map<String, Value>>,
}

/// `GET /api/chat/threads`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadList {
    /// The chats.
    pub threads: Vec<Thread>,
    /// Studio checks a title change against the title it replaces.
    #[serde(default)]
    pub thread_patch_guards: bool,
}

/// Which chats to list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ThreadFilter<'a> {
    /// One model slot.
    pub model_type: Option<ModelType>,
    /// One comparison.
    pub pair_id: Option<&'a str>,
    /// One project.
    pub project_id: Option<&'a str>,
    /// Leave archived chats out (Studio's default keeps them).
    pub without_archived: bool,
}

/// `PATCH /api/chat/threads/{id}`: only the fields set are changed. A
/// `Some(None)` sends `null`: out of the project, or awake.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadChange {
    /// A new title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Apply the title only while the chat still has this one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_title: Option<String>,
    /// Move to a project, or out of one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Option<String>>,
    /// Archive or bring back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    /// Sleep until, or wake.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sleep_until: Option<Option<i64>>,
    /// Merge these chat settings into the chat's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_patch: Option<Map<String, Value>>,
}

/// A saved message. `content` is the list of parts the chat window writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    /// Its id.
    pub id: String,
    /// Its chat.
    pub thread_id: String,
    /// The message it answers.
    #[serde(default)]
    pub parent_id: Option<String>,
    /// `user`, `assistant` or `system`.
    pub role: String,
    /// Its parts.
    #[serde(default)]
    pub content: Value,
    /// Its attachments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Value>,
    /// Its metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Map<String, Value>>,
    /// Made, milliseconds since 1970.
    pub created_at: i64,
}

impl Message {
    /// The text of its `text` parts, joined.
    #[must_use]
    pub fn text(&self) -> String {
        match &self.content {
            Value::String(text) => text.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(""),
            _ => String::new(),
        }
    }
}

/// `GET /api/chat/threads/{id}/messages` and the saves of many.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MessageList {
    /// Oldest first.
    pub messages: Vec<Message>,
}

/// `POST /api/chat/messages:batch`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagesByThread {
    /// Each chat's messages; unknown chats come back empty.
    pub messages_by_thread_id: BTreeMap<String, Vec<Message>>,
}

/// `POST /api/chat/messages:counts`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageCounts {
    /// Each chat's count.
    pub counts_by_thread_id: BTreeMap<String, u64>,
}

/// `DELETE /api/chat/threads`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ThreadsDeleted {
    /// `deleted`.
    pub status: String,
    /// Tool folders removed.
    #[serde(default)]
    pub sandboxes_removed: u64,
    /// Chats whose tool files were kept.
    #[serde(default)]
    pub sandboxes_kept: Vec<String>,
}

/// `POST /api/chat/threads/{id}/fork`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Forked {
    /// The new chat.
    pub thread: Thread,
    /// Its messages, with new ids.
    pub messages: Vec<Message>,
    /// What did not come along.
    #[serde(default)]
    pub container_snapshot_warning: Option<String>,
}

/// A count of forks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ForkCount {
    /// Forks made at the message.
    pub count: u64,
}

/// Every fork count of a chat.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ForkCounts {
    /// By message id.
    pub counts: BTreeMap<String, u64>,
}

/// A chat project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Instructions every chat in it gets.
    #[serde(default)]
    pub instructions: String,
    /// MCP servers its chats may use; `None` uses the account's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server_ids: Option<Vec<String>>,
    /// The folder linked in Unsloth's desktop app (read only).
    #[serde(default, skip_serializing)]
    pub working_folder: Option<String>,
    /// That folder's state.
    #[serde(default, skip_serializing)]
    pub working_folder_status: Option<String>,
    /// `default`, `project_only` or `off`.
    #[serde(default = "default_memory")]
    pub memory_mode: String,
    /// Archived.
    #[serde(default)]
    pub archived: bool,
    /// Made, milliseconds since 1970.
    pub created_at: i64,
    /// Changed.
    pub updated_at: i64,
}

fn default_memory() -> String {
    "default".to_owned()
}

/// `GET /api/chat/projects`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ProjectList {
    /// The projects.
    pub projects: Vec<Project>,
}

/// `PATCH /api/chat/projects/{id}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectChange {
    /// A new name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// New instructions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// MCP servers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_server_ids: Option<Vec<String>>,
    /// `default`, `project_only` or `off`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mode: Option<String>,
    /// Archive or bring back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

/// A deleted project, and the chat folders that still hold files.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ProjectDeleted {
    /// The project as it was.
    #[serde(flatten)]
    pub project: Project,
    /// Folders kept.
    #[serde(default)]
    pub sandboxes_kept: Vec<String>,
}

/// One entry of a project's folder.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileEntry {
    /// Its name.
    pub name: String,
    /// `dir` or `file`.
    pub kind: String,
    /// A file's size.
    #[serde(default)]
    pub size: Option<u64>,
    /// Hidden.
    #[serde(default)]
    pub hidden: bool,
}

/// `GET /api/chat/projects/{id}/files`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileListing {
    /// The folder, home written as `~`.
    pub root: String,
    /// The level listed.
    pub path: String,
    /// Its entries.
    pub entries: Vec<FileEntry>,
    /// Cut short.
    pub truncated: bool,
    /// It is the folder the user linked.
    pub chosen: bool,
}

/// A file found by name.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileMatch {
    /// Its path in the folder.
    pub path: String,
    /// Its name.
    pub name: String,
}

/// `GET /api/chat/projects/{id}/files/search`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileSearch {
    /// Best first.
    pub results: Vec<FileMatch>,
    /// Cut short.
    pub truncated: bool,
}

/// A changed file in git.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Change {
    /// Its path.
    pub path: String,
    /// `modified`, `added`, `deleted`, `renamed`, `untracked` or
    /// `conflicted`.
    pub status: String,
}

/// `GET /api/chat/projects/{id}/changes`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Changes {
    /// The folder is a git repository.
    pub repo: bool,
    /// Its branch.
    #[serde(default)]
    pub branch: Option<String>,
    /// The changes.
    pub changes: Vec<Change>,
    /// Cut short.
    pub truncated: bool,
}

/// `GET /api/chat/agents-md`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AgentsMd {
    /// The text.
    #[serde(default)]
    pub text: String,
}

/// `GET /api/chat/project-folder-access`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderAccess {
    /// A folder may be named by path; always false for a key.
    #[serde(default)]
    pub server_path: bool,
}

/// An attached file in the list.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    /// Its id.
    pub id: String,
    /// Its message.
    pub message_id: String,
    /// Its chat.
    pub thread_id: String,
    /// The chat's title.
    #[serde(default)]
    pub thread_title: Option<String>,
    /// Its name.
    #[serde(default)]
    pub name: Option<String>,
    /// Its kind.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// Its media type.
    #[serde(default)]
    pub content_type: Option<String>,
    /// Its size.
    #[serde(default)]
    pub size_bytes: Option<u64>,
}

/// `GET /api/chat/attachments`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentPage {
    /// The page.
    pub attachments: Vec<Attachment>,
    /// The next page's offset; `None` at the end.
    #[serde(default)]
    pub next_offset: Option<u64>,
}

/// `POST /api/chat/attachment-originals`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginalStored {
    /// Its SHA-256, which the message records.
    pub sha256: String,
    /// Its size.
    pub size_bytes: u64,
}

/// `GET /api/chat/count`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Count {
    /// Saved chats.
    pub count: u64,
}

/// `GET /api/chat/export`: one JSON backup.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Export {
    /// When, ISO 8601.
    pub exported_at: String,
    /// The format's version (1).
    pub version: u32,
    /// Chats.
    pub thread_count: u64,
    /// Projects.
    #[serde(default)]
    pub projects: Vec<Project>,
    /// Chats.
    pub threads: Vec<Thread>,
    /// Messages.
    pub messages: Vec<Message>,
}

/// The import ledger: old browser chats already copied to Studio.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportLedger {
    /// Their ids.
    pub thread_ids: Vec<String>,
}

/// Marking them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct LedgerRecorded {
    /// Ids taken.
    pub accepted: u64,
    /// New ones.
    pub inserted: u64,
}

/// `GET /api/chat/pins` and its migrate.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pins {
    /// Pinned chats, in order; absent before any were saved.
    #[serde(default)]
    pub pinned_ids: Option<Vec<String>>,
}

/// `GET /api/chat/revision`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Revision {
    /// The whole history's counter.
    pub revision: u64,
    /// Each chat asked about.
    pub threads: BTreeMap<String, u64>,
}

/// The global chat settings, as Studio keeps them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Settings {
    /// Field to value.
    pub settings: Map<String, Value>,
    /// For a compare-and-set: whether the change was made.
    #[serde(default)]
    pub applied: Option<bool>,
}

/// `POST /api/chat/sidebar/rows`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowsRequest {
    /// Archived chats.
    pub archived: bool,
    /// One project's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// `updated` or `manual`.
    pub sort: String,
    /// Rows a page.
    pub limit: u32,
    /// The previous page's `nextCursor`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

impl Default for RowsRequest {
    fn default() -> Self {
        Self {
            archived: false,
            project_id: None,
            sort: "updated".to_owned(),
            limit: 20,
            cursor: None,
        }
    }
}

/// One row of the chat list.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    /// Its id.
    pub id: String,
    /// `single` or `compare`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Its chats.
    pub thread_ids: Vec<String>,
    /// Its title.
    pub title: String,
    /// Changed, milliseconds since 1970.
    pub updated_at: i64,
}

/// A page of rows.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rows {
    /// The rows.
    pub rows: Vec<Row>,
    /// The next page's cursor.
    #[serde(default)]
    pub next_cursor: Option<String>,
    /// More follow.
    pub has_more: bool,
    /// Rows in all.
    pub total: u64,
}

/// `GET /api/chat/sidebar/thread-rows`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowIds {
    /// Chat id to row id.
    pub row_id_by_thread_id: BTreeMap<String, String>,
}

/// `POST /api/chat/threads/{id}/rewind`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Rewind {
    /// The turns whose file changes to undo (5000 at most).
    pub turn_ids: Vec<String>,
    /// Only say what would change.
    pub dry_run: bool,
    /// Undo even where a file changed since.
    pub force: bool,
}

/// `POST /api/chat-export/pdf`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PdfRequest {
    /// The model to name on the page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The title.
    pub title: String,
    /// The chat as HTML (64 MiB at most).
    pub html: String,
}

/// The memory facts a chat would send, as Studio reports them.
pub type MemoryContext = Value;

/// The most chats one revision or row-id read takes.
pub const MAX_REVISION_THREADS: usize = 50;

fn ids_ok(ids: &[String], most: usize) -> Result<(), BuildRefused> {
    if ids.is_empty() || ids.len() > most || ids.iter().any(String::is_empty) {
        Err(BuildRefused::BadData("a list of ids Studio takes"))
    } else {
        Ok(())
    }
}

impl Client {
    /// `GET /api/chat/threads` with a filter.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn chat_threads(
        &self,
        key: &ApiKey,
        filter: ThreadFilter<'_>,
    ) -> Result<Request, BuildRefused> {
        let model = filter.model_type.map(|m| match m {
            ModelType::Base => "base",
            ModelType::Lora => "lora",
            ModelType::Model1 => "model1",
            ModelType::Model2 => "model2",
        });
        let query = Query::new()
            .opt("model_type", model)
            .opt("pair_id", filter.pair_id)
            .opt("project_id", filter.project_id)
            .boolean("include_archived", filter.without_archived.then_some(false));
        self.read_at(Route::ChatThreads, key, &[], query)
    }

    /// `POST /api/chat/threads`: create or replace a chat's record.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, and
    /// [`BuildRefused::NotSent`] for settings that turn Studio's own tools
    /// on.
    pub fn chat_thread_save(&self, key: &ApiKey, thread: &Thread) -> Result<Request, BuildRefused> {
        if let Some(settings) = &thread.settings {
            turns_no_tools_on(settings)?;
        }
        self.send_json(Route::ChatThreadSave, key, &[], thread)
    }

    /// `GET /api/chat/threads/{thread_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadPart`] for
    /// an id that cannot be a path part.
    pub fn chat_thread(&self, key: &ApiKey, thread: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatThread,
            key,
            &[("thread_id", thread)],
            Query::new(),
        )
    }

    /// `PATCH /api/chat/threads/{thread_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_thread_update(
        &self,
        key: &ApiKey,
        thread: &str,
        change: &ThreadChange,
    ) -> Result<Request, BuildRefused> {
        if let Some(settings) = &change.settings_patch {
            turns_no_tools_on(settings)?;
        }
        self.send_json(
            Route::ChatThreadUpdate,
            key,
            &[("thread_id", thread)],
            change,
        )
    }

    /// `DELETE /api/chat/threads`: the chats listed and only those, and
    /// their tool files if `delete_files`. The one way FlintTrade deletes
    /// chats.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for
    /// an empty list.
    pub fn chat_threads_delete(
        &self,
        key: &ApiKey,
        ids: &[String],
        delete_files: bool,
    ) -> Result<Request, BuildRefused> {
        ids_ok(ids, 10_000)?;
        let body = serde_json::json!({ "ids": ids, "delete_files": delete_files });
        self.send_json(Route::ChatThreadsDelete, key, &[], &body)
    }

    /// `GET /api/chat/threads/{thread_id}/messages`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_messages(&self, key: &ApiKey, thread: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatMessages,
            key,
            &[("thread_id", thread)],
            Query::new(),
        )
    }

    /// `PUT /api/chat/threads/{thread_id}/messages`: save many; with
    /// `prune`, messages not sent are removed.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`], and [`BuildRefused::BadData`] for a
    /// message of another chat.
    pub fn chat_messages_save(
        &self,
        key: &ApiKey,
        thread: &str,
        messages: &[Message],
        prune: bool,
    ) -> Result<Request, BuildRefused> {
        if messages.iter().any(|m| m.thread_id != thread) {
            return Err(BuildRefused::BadData("a message of another chat"));
        }
        let body = serde_json::json!({ "messages": messages, "pruneMissing": prune });
        self.send_json(
            Route::ChatMessagesSave,
            key,
            &[("thread_id", thread)],
            &body,
        )
    }

    /// `GET /api/chat/threads/{thread_id}/messages/{message_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_message(
        &self,
        key: &ApiKey,
        thread: &str,
        message: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatMessage,
            key,
            &[("thread_id", thread), ("message_id", message)],
            Query::new(),
        )
    }

    /// `PUT /api/chat/threads/{thread_id}/messages/{message_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_message_save(
        &self,
        key: &ApiKey,
        message: &Message,
    ) -> Result<Request, BuildRefused> {
        self.send_json(
            Route::ChatMessageSave,
            key,
            &[
                ("thread_id", &message.thread_id),
                ("message_id", &message.id),
            ],
            message,
        )
    }

    /// `GET /api/chat/threads/{thread_id}/messages/{message_id}/forks`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_message_forks(
        &self,
        key: &ApiKey,
        thread: &str,
        message: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatMessageForks,
            key,
            &[("thread_id", thread), ("message_id", message)],
            Query::new(),
        )
    }

    /// `GET /api/chat/threads/{thread_id}/forks`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_thread_forks(&self, key: &ApiKey, thread: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatThreadForks,
            key,
            &[("thread_id", thread)],
            Query::new(),
        )
    }

    /// `POST /api/chat/threads/{thread_id}/fork`: a new chat `new_thread`
    /// with the messages up to `at` (all when `None`).
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_thread_fork(
        &self,
        key: &ApiKey,
        thread: &str,
        at: Option<&str>,
        new_thread: &str,
        created_at: i64,
    ) -> Result<Request, BuildRefused> {
        if new_thread.is_empty() {
            return Err(BuildRefused::BadData("the new chat needs an id"));
        }
        let body = serde_json::json!({
            "messageId": at,
            "newThreadId": new_thread,
            "createdAt": created_at,
        });
        self.send_json(Route::ChatThreadFork, key, &[("thread_id", thread)], &body)
    }

    /// `POST /api/chat/threads/{thread_id}/rewind`: put back the files the
    /// chat's tool calls changed in those turns.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`], and [`BuildRefused::BadData`] for no
    /// turns or more than 5000.
    pub fn chat_thread_rewind(
        &self,
        key: &ApiKey,
        thread: &str,
        rewind: &Rewind,
    ) -> Result<Request, BuildRefused> {
        ids_ok(&rewind.turn_ids, 5000)?;
        self.send_json(
            Route::ChatThreadRewind,
            key,
            &[("thread_id", thread)],
            rewind,
        )
    }

    /// `POST /api/chat/messages:batch`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for
    /// no chats.
    pub fn chat_messages_batch(
        &self,
        key: &ApiKey,
        threads: &[String],
    ) -> Result<Request, BuildRefused> {
        ids_ok(threads, 10_000)?;
        let body = serde_json::json!({ "threadIds": threads, "view": "full" });
        self.send_json(Route::ChatMessagesBatch, key, &[], &body)
    }

    /// `POST /api/chat/messages:counts`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_messages_batch`].
    pub fn chat_message_counts(
        &self,
        key: &ApiKey,
        threads: &[String],
    ) -> Result<Request, BuildRefused> {
        ids_ok(threads, 10_000)?;
        let body = serde_json::json!({ "threadIds": threads });
        self.send_json(Route::ChatMessageCounts, key, &[], &body)
    }

    /// `GET /api/chat/count`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`].
    pub fn chat_count(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ChatCount, key, &[], Query::new())
    }

    /// `GET /api/chat/export?archived=`: every project, chat and message as
    /// one backup, or only the archived ones.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`].
    pub fn chat_export(&self, key: &ApiKey, archived_only: bool) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatExport,
            key,
            &[],
            Query::new().flag("archived", archived_only),
        )
    }

    /// `POST /api/chat-export/pdf`: a PDF of the chat (429 while 16 wait).
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for
    /// empty HTML or more than 64 MiB.
    pub fn chat_pdf(&self, key: &ApiKey, pdf: &PdfRequest) -> Result<Request, BuildRefused> {
        if pdf.html.is_empty() || pdf.html.chars().count() > 64 * 1024 * 1024 {
            return Err(BuildRefused::BadData("HTML of 1 character to 64 MiB"));
        }
        Ok(self
            .send_json(Route::ChatPdf, key, &[], pdf)?
            .accepting("application/pdf"))
    }

    /// `GET /api/chat/revision?threadId=`: change counters, for polling.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for
    /// more than 50 chats.
    pub fn chat_revision(&self, key: &ApiKey, threads: &[String]) -> Result<Request, BuildRefused> {
        if threads.len() > MAX_REVISION_THREADS {
            return Err(BuildRefused::BadData("at most 50 chats"));
        }
        let query = threads
            .iter()
            .fold(Query::new(), |q, id| q.text("threadId", id));
        self.read_at(Route::ChatRevision, key, &[], query)
    }

    /// `GET /api/chat/memory-context?thread_id=`: the memory facts the chat
    /// would send.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadPart`] for
    /// an empty chat id.
    pub fn chat_memory_context(
        &self,
        key: &ApiKey,
        thread: &str,
        context_length: Option<u32>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .text("thread_id", thread)
            .num("context_length", context_length);
        self.read_at(Route::ChatMemoryContext, key, &[], query)
    }

    /// `GET /api/chat/agents-md?project_id=`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`].
    pub fn chat_agents_md(
        &self,
        key: &ApiKey,
        project: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatAgentsMd,
            key,
            &[],
            Query::new().opt("project_id", project),
        )
    }

    /// `GET /api/chat/attachments?limit=&offset=`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadPart`] for
    /// a page outside 1 to 100.
    pub fn chat_attachments(
        &self,
        key: &ApiKey,
        limit: u32,
        offset: u64,
    ) -> Result<Request, BuildRefused> {
        if !(1..=100).contains(&limit) {
            return Err(BuildRefused::BadPart);
        }
        let query = Query::new()
            .num("limit", Some(limit))
            .num("offset", Some(offset));
        self.read_at(Route::ChatAttachments, key, &[], query)
    }

    /// `GET /api/chat/attachments/{message_id}/{attachment_id}/file`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_attachment_file(
        &self,
        key: &ApiKey,
        message: &str,
        attachment: &str,
    ) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(
                Route::ChatAttachmentFile,
                key,
                &[("message_id", message), ("attachment_id", attachment)],
                Query::new(),
            )?
            .accepting("application/octet-stream"))
    }

    /// `DELETE /api/chat/attachments/{message_id}/{attachment_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_attachment_delete(
        &self,
        key: &ApiKey,
        message: &str,
        attachment: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatAttachmentDelete,
            key,
            &[("message_id", message), ("attachment_id", attachment)],
            Query::new(),
        )
    }

    /// `POST /api/chat/attachment-originals`: store a file; its hash goes
    /// into the message.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for
    /// an empty file.
    pub fn chat_attachment_original(
        &self,
        key: &ApiKey,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Request, BuildRefused> {
        if bytes.is_empty() {
            return Err(BuildRefused::BadData("an empty file"));
        }
        let form = Form::new().file("file", file_name, bytes).finish();
        self.call(
            Route::ChatAttachmentOriginal,
            Some(key),
            &[],
            Query::new(),
            Some(form),
        )
    }

    /// `GET /api/chat/import-ledger`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`].
    pub fn chat_import_ledger(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ChatImportLedger, key, &[], Query::new())
    }

    /// `POST /api/chat/import-ledger`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for
    /// no ids or more than 10,000.
    pub fn chat_import_ledger_record(
        &self,
        key: &ApiKey,
        threads: &[String],
    ) -> Result<Request, BuildRefused> {
        ids_ok(threads, 10_000)?;
        let body = serde_json::json!({ "threadIds": threads });
        self.send_json(Route::ChatImportLedgerRecord, key, &[], &body)
    }

    /// `GET /api/chat/pins`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`].
    pub fn chat_pins(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ChatPins, key, &[], Query::new())
    }

    /// `POST /api/chat/pins/migrate`: a browser's old pins, once.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for
    /// repeated or empty ids.
    pub fn chat_pins_migrate(&self, key: &ApiKey, ids: &[String]) -> Result<Request, BuildRefused> {
        let unique: std::collections::BTreeSet<&String> = ids.iter().collect();
        if unique.len() != ids.len() || ids.iter().any(String::is_empty) {
            return Err(BuildRefused::BadData("each pinned chat once"));
        }
        let body = serde_json::json!({ "ids": ids });
        self.send_json(Route::ChatPinsMigrate, key, &[], &body)
    }

    /// `GET /api/chat/settings`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`].
    pub fn chat_settings(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ChatSettings, key, &[], Query::new())
    }

    /// `PUT /api/chat/settings`: merge `changes` into the saved settings.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::NotSent`] for a
    /// change that turns Studio's own tools on: FlintTrade never does.
    pub fn chat_settings_save(
        &self,
        key: &ApiKey,
        changes: &Map<String, Value>,
    ) -> Result<Request, BuildRefused> {
        turns_no_tools_on(changes)?;
        self.send_json(Route::ChatSettingsSave, key, &[], changes)
    }

    /// `POST /api/chat/settings/compare-and-set`: merge `patch` only while
    /// the saved settings still hold `expected`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_settings_save`].
    pub fn chat_settings_compare_and_set(
        &self,
        key: &ApiKey,
        expected: &Map<String, Value>,
        patch: &Map<String, Value>,
    ) -> Result<Request, BuildRefused> {
        turns_no_tools_on(patch)?;
        let body = serde_json::json!({ "expected": expected, "patch": patch });
        self.send_json(Route::ChatSettingsCompareAndSet, key, &[], &body)
    }

    /// `GET /api/chat/sidebar-sections`: the chat list's sections, as
    /// Studio keeps them.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`].
    pub fn chat_sidebar_sections(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ChatSidebarSections, key, &[], Query::new())
    }

    /// `POST /api/chat/sidebar-sections`: merge an edit of the sections
    /// (`operationId`, `base`, `layout`, `orderMoves`, as Studio's window
    /// sends it).
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for
    /// an edit without an operation id or a layout.
    pub fn chat_sidebar_sections_save(
        &self,
        key: &ApiKey,
        edit: &Map<String, Value>,
    ) -> Result<Request, BuildRefused> {
        let op = edit
            .get("operationId")
            .and_then(Value::as_str)
            .unwrap_or("");
        if op.is_empty()
            || op.len() > 128
            || !edit.contains_key("layout")
            || !edit.contains_key("base")
        {
            return Err(BuildRefused::BadData(
                "an edit names its operation, base and layout",
            ));
        }
        self.send_json(Route::ChatSidebarSectionsSave, key, &[], edit)
    }

    /// `POST /api/chat/sidebar/rows`: a page of the chat list.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for a
    /// page of 0 rows or a sort Studio does not know.
    pub fn chat_sidebar_rows(
        &self,
        key: &ApiKey,
        rows: &RowsRequest,
    ) -> Result<Request, BuildRefused> {
        if rows.limit == 0 || !matches!(rows.sort.as_str(), "updated" | "manual") {
            return Err(BuildRefused::BadData(
                "a page of rows sorted by update or by hand",
            ));
        }
        self.send_json(Route::ChatSidebarRows, key, &[], rows)
    }

    /// `GET /api/chat/sidebar/thread-rows?thread_ids=`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for
    /// no chats or more than 500.
    pub fn chat_sidebar_thread_rows(
        &self,
        key: &ApiKey,
        threads: &[String],
    ) -> Result<Request, BuildRefused> {
        ids_ok(threads, 500)?;
        let query = threads
            .iter()
            .fold(Query::new(), |q, id| q.text("thread_ids", id));
        self.read_at(Route::ChatSidebarThreadRows, key, &[], query)
    }

    /// `GET /api/chat/projects?include_archived=`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`].
    pub fn chat_projects(&self, key: &ApiKey, archived_too: bool) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatProjects,
            key,
            &[],
            Query::new().flag("include_archived", archived_too),
        )
    }

    /// `POST /api/chat/projects`: create or update a project, without a
    /// folder.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`], and [`BuildRefused::BadData`] for
    /// an empty name.
    pub fn chat_project_save(
        &self,
        key: &ApiKey,
        project: &Project,
    ) -> Result<Request, BuildRefused> {
        if project.name.trim().is_empty() || project.id.is_empty() {
            return Err(BuildRefused::BadData("a project needs an id and a name"));
        }
        self.send_json(Route::ChatProjectSave, key, &[], project)
    }

    /// `GET /api/chat/projects/{project_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_project(&self, key: &ApiKey, project: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatProject,
            key,
            &[("project_id", project)],
            Query::new(),
        )
    }

    /// `PATCH /api/chat/projects/{project_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`], and [`BuildRefused::BadData`] for an
    /// empty name or a memory mode Studio does not know.
    pub fn chat_project_update(
        &self,
        key: &ApiKey,
        project: &str,
        change: &ProjectChange,
    ) -> Result<Request, BuildRefused> {
        if change.name.as_deref().is_some_and(|n| n.trim().is_empty())
            || change
                .memory_mode
                .as_deref()
                .is_some_and(|m| !matches!(m, "default" | "project_only" | "off"))
        {
            return Err(BuildRefused::BadData(
                "a name, and memory default, project_only or off",
            ));
        }
        self.send_json(
            Route::ChatProjectUpdate,
            key,
            &[("project_id", project)],
            change,
        )
    }

    /// `DELETE /api/chat/projects/{project_id}?delete_files=`: the project
    /// and its chats; its chats' tool files too if `delete_files`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_project_delete(
        &self,
        key: &ApiKey,
        project: &str,
        delete_files: bool,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatProjectDelete,
            key,
            &[("project_id", project)],
            Query::new().flag("delete_files", delete_files),
        )
    }

    /// `DELETE /api/chat/projects/{project_id}/working-folder`: unlink the
    /// folder; the folder and its files stay.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_project_folder_unlink(
        &self,
        key: &ApiKey,
        project: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatProjectFolderUnlink,
            key,
            &[("project_id", project)],
            Query::new(),
        )
    }

    /// `GET /api/chat/project-folder-access`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread_save`].
    pub fn chat_project_folder_access(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ChatProjectFolderAccess, key, &[], Query::new())
    }

    /// `GET /api/chat/projects/{project_id}/files?path=`: one level of the
    /// project's folder.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_project_files(
        &self,
        key: &ApiKey,
        project: &str,
        path: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatProjectFiles,
            key,
            &[("project_id", project)],
            Query::new().opt("path", path),
        )
    }

    /// `GET /api/chat/projects/{project_id}/files/search?q=`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`], and [`BuildRefused::BadPart`] for an
    /// empty or overlong search.
    pub fn chat_project_file_search(
        &self,
        key: &ApiKey,
        project: &str,
        text: &str,
    ) -> Result<Request, BuildRefused> {
        if text.chars().count() > 512 {
            return Err(BuildRefused::BadPart);
        }
        self.read_at(
            Route::ChatProjectFileSearch,
            key,
            &[("project_id", project)],
            Query::new().text("q", text),
        )
    }

    /// `GET /api/chat/projects/{project_id}/changes`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_thread`].
    pub fn chat_project_changes(
        &self,
        key: &ApiKey,
        project: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatProjectChanges,
            key,
            &[("project_id", project)],
            Query::new(),
        )
    }
}

/// The chat settings that turn Studio's own web, code, terminal or MCP
/// tools on, which FlintTrade never sets to true.
pub const TOOL_SETTINGS: [&str; 7] = [
    "toolsEnabled",
    "codeToolsEnabled",
    "webFetchToolsEnabled",
    "mcpEnabledForChat",
    "deepResearchEnabled",
    "fullAccess",
    "artifactsEnabled",
];

fn turns_no_tools_on(changes: &Map<String, Value>) -> Result<(), BuildRefused> {
    if TOOL_SETTINGS
        .iter()
        .any(|name| changes.get(*name) == Some(&Value::Bool(true)))
    {
        Err(BuildRefused::NotSent)
    } else {
        Ok(())
    }
}
