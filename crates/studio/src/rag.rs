//! Document search (RAG): Studio indexes documents into knowledge bases,
//! chat projects or single chats, and searches them (`/api/rag`).
//!
//! FlintTrade's use is a knowledge base of the user's own notes and the
//! exchanges' contract circulars, searched by text. Studio's embedder runs
//! on the processor, so indexing never takes the graphics card from a
//! loaded model. An upload answers at once with an indexing job; its
//! progress streams from [`Client::rag_job_events`] or reads from
//! [`Client::rag_job`].
//!
//! Folders are linked to a knowledge base only in Unsloth's desktop app,
//! which signs a grant for the folder; FlintTrade lists, renames, syncs
//! and unlinks them, but cannot link one. A document's source file opens
//! through a ten-minute link ([`Client::rag_document_file_url`], then
//! [`Client::rag_document_file`]) that takes no key. Every other route
//! goes with the user's full key.

use serde::{Deserialize, Serialize};

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::key::ApiKey;
use crate::wire::{Form, SignedLink};

/// The largest document Studio indexes by default (200 MB).
pub const UPLOAD_LIMIT_BYTES: usize = 200 * 1024 * 1024;

/// The largest file `extract-text` reads (20 MB of text out).
pub const EXTRACT_LIMIT_BYTES: usize = 200 * 1024 * 1024;

/// Studio's default number of search results.
pub const DEFAULT_TOP_K: u32 = 10;

/// Whether RAG can run on Studio's computer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Availability {
    /// The vector index loads.
    #[serde(default = "yes")]
    pub rag_available: bool,
    /// Why not.
    #[serde(default)]
    pub rag_unavailable_reason: Option<String>,
}

const fn yes() -> bool {
    true
}

/// A knowledge base in the list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeBase {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its description.
    #[serde(default)]
    pub description: Option<String>,
    /// Made, as Studio stores it.
    #[serde(default)]
    pub created_at: Option<serde_json::Value>,
    /// Documents.
    #[serde(default)]
    pub document_count: u64,
    /// Documents indexed and searchable.
    #[serde(default)]
    pub indexed_count: u64,
    /// Documents being indexed.
    #[serde(default)]
    pub indexing_count: u64,
}

/// `GET /api/rag/knowledge-bases`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeBases {
    /// The knowledge bases.
    pub knowledge_bases: Vec<KnowledgeBase>,
    /// Whether RAG runs here.
    #[serde(flatten)]
    pub availability: Availability,
}

/// `POST /api/rag/knowledge-bases` and its `PATCH`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct KnowledgeBaseChange {
    /// Its name (1 to 200 characters); `None` keeps it on a change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its description; an empty one clears it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// `POST /api/rag/knowledge-bases`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct KnowledgeBaseCreated {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
}

/// A document's indexing state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentState {
    /// Waiting.
    Pending,
    /// Being indexed.
    Running,
    /// Searchable.
    Completed,
    /// Failed.
    Failed,
    /// Stopped.
    Cancelled,
    /// A state a newer Studio sends.
    #[serde(other)]
    Unknown,
}

/// An indexed document.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    /// Its id.
    pub id: String,
    /// Its name (a linked folder's relative path).
    pub filename: String,
    /// Its state.
    pub status: DocumentState,
    /// Why indexing failed.
    #[serde(default)]
    pub error: Option<String>,
    /// Chunks indexed.
    #[serde(default)]
    pub num_chunks: u64,
    /// Its knowledge base.
    #[serde(default)]
    pub kb_id: Option<String>,
    /// Its chat.
    #[serde(default)]
    pub thread_id: Option<String>,
    /// Its project.
    #[serde(default)]
    pub project_id: Option<String>,
    /// The linked folder that keeps it.
    #[serde(default)]
    pub linked_folder_id: Option<String>,
    /// Kept by a linked folder: it cannot be deleted on its own.
    #[serde(default)]
    pub managed: bool,
    /// Made, as Studio stores it.
    #[serde(default)]
    pub created_at: Option<serde_json::Value>,
    /// Its file's size (the all-documents list only).
    #[serde(default)]
    pub size_bytes: Option<u64>,
    /// Its knowledge base's name (the all-documents list only).
    #[serde(default)]
    pub kb_name: Option<String>,
    /// Its project's name (the all-documents list only).
    #[serde(default)]
    pub project_name: Option<String>,
}

/// A list of documents.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Documents {
    /// The documents.
    pub documents: Vec<Document>,
}

/// An upload's answer: the document and the job indexing it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Uploaded {
    /// The document.
    pub document_id: String,
    /// The indexing job.
    pub job_id: String,
    /// The name Studio kept.
    pub filename: String,
}

/// Reading a scanned page or picture, or describing pictures, while
/// indexing; `None` leaves Studio's own setting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UploadOptions {
    /// Read scanned pages with OCR.
    pub ocr: Option<bool>,
    /// Describe pictures with the loaded vision model.
    pub caption: Option<bool>,
}

/// An indexing job.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexJob {
    /// Its id.
    pub id: String,
    /// Its document.
    pub document_id: String,
    /// Its state.
    pub status: DocumentState,
    /// Its step.
    #[serde(default)]
    pub stage: Option<String>,
    /// 0 to 1.
    #[serde(default)]
    pub progress: f64,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// Chunks indexed.
    #[serde(default)]
    pub num_chunks: u64,
}

/// One event of an indexing job's stream: `progress`, `complete`,
/// `error` or `heartbeat`. The stream ends with `data: [DONE]`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct IndexEvent {
    /// Its kind.
    #[serde(rename = "type")]
    pub kind: String,
    /// The step.
    #[serde(default)]
    pub stage: Option<String>,
    /// 0 to 1.
    #[serde(default)]
    pub progress: Option<f64>,
    /// Chunks, when complete.
    #[serde(default)]
    pub num_chunks: Option<u64>,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// The same file was already indexed.
    #[serde(default)]
    pub deduped: Option<bool>,
}

/// A linked folder.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedFolder {
    /// Its id.
    pub id: String,
    /// Its name.
    pub display_name: String,
    /// `knowledge_base` or `project`.
    pub scope_type: String,
    /// The knowledge base's or project's id.
    pub scope_id: String,
    /// `idle`, `syncing` or `error`.
    pub status: String,
    /// The last error.
    #[serde(default)]
    pub error: Option<String>,
    /// Files indexed.
    #[serde(default)]
    pub document_count: u64,
    /// Files the last sync could not index.
    #[serde(default)]
    pub failure_count: u64,
    /// The sync job running.
    #[serde(default)]
    pub active_job_id: Option<String>,
    /// The knowledge base's or project's name.
    #[serde(default)]
    pub scope_name: Option<String>,
}

/// `GET /api/rag/linked-folders`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedFolders {
    /// The folders.
    pub linked_folders: Vec<LinkedFolder>,
}

/// `PATCH /api/rag/linked-folders/{id}`'s answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedFolderAnswer {
    /// The folder now.
    pub linked_folder: LinkedFolder,
}

/// `PATCH /api/rag/linked-folders/{id}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LinkedFolderChange {
    /// A new name (up to 200 characters).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Sync on its own when files change.
    #[serde(rename = "autoSync", skip_serializing_if = "Option::is_none")]
    pub auto_sync: Option<bool>,
}

/// A folder's scope, for the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderScope<'a> {
    /// A knowledge base's folders.
    KnowledgeBase(&'a str),
    /// A project's folders.
    Project(&'a str),
}

/// A folder sync job.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderJob {
    /// Its id.
    pub id: String,
    /// The folder.
    pub linked_folder_id: String,
    /// `sync` or `rebuild`.
    #[serde(default)]
    pub mode: Option<String>,
    /// Its state.
    pub status: String,
    /// Its step.
    #[serde(default)]
    pub stage: Option<String>,
    /// 0 to 1.
    #[serde(default)]
    pub progress: f64,
    /// Files found.
    #[serde(default)]
    pub discovered_files: u64,
    /// Files changed this pass.
    #[serde(default)]
    pub processed_files: u64,
    /// Files indexed this pass.
    #[serde(default)]
    pub indexed_files: u64,
    /// Files removed.
    #[serde(default)]
    pub removed_files: u64,
    /// Files that failed.
    #[serde(default)]
    pub failed_files: u64,
    /// Files up to date, folder-wide.
    #[serde(default)]
    pub synced_files: u64,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// In a stream: `progress`, `complete`, `error` or `cancelled`.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
}

/// A sync or rebuild's answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FolderJobAnswer {
    /// The job started.
    pub job: FolderJob,
}

/// The re-index job.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReembedJob {
    /// Its id.
    pub id: String,
    /// Its state.
    pub status: String,
    /// Documents done.
    #[serde(default)]
    pub done: u64,
    /// Documents that failed.
    #[serde(default)]
    pub failed: u64,
    /// Documents left.
    #[serde(default)]
    pub remaining: u64,
    /// Chunks cut to fit the new embedder.
    #[serde(default)]
    pub clipped_chunks: u64,
    /// 0 to 1.
    #[serde(default)]
    pub progress: f64,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
}

/// `GET /api/rag/reembed`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReembedStatus {
    /// Documents indexed with an older embedder.
    pub stale_documents: u64,
    /// Archived ones.
    #[serde(default)]
    pub stale_archived: u64,
    /// The job, if any.
    #[serde(default)]
    pub job: Option<ReembedJob>,
}

/// `POST /api/rag/reembed` and its cancel.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ReembedAnswer {
    /// The job.
    pub job: Option<ReembedJob>,
}

/// How to search.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    /// Words and meaning together, Studio's default.
    #[default]
    Hybrid,
    /// Words only.
    Lexical,
    /// Meaning only.
    Dense,
}

/// `POST /api/rag/search`: one of `kb_id`, `project_id` or `thread_id`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SearchRequest {
    /// What to find.
    pub query: String,
    /// A knowledge base.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kb_id: Option<String>,
    /// A chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// A project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Results, 1 to 50.
    pub top_k: u32,
    /// The lowest score kept.
    pub min_score: f64,
    /// How.
    pub mode: SearchMode,
}

impl SearchRequest {
    /// A search of one knowledge base with Studio's defaults.
    #[must_use]
    pub fn knowledge_base(kb: &str, query: &str) -> Self {
        Self {
            query: query.to_owned(),
            kb_id: Some(kb.to_owned()),
            top_k: DEFAULT_TOP_K,
            ..Self::default()
        }
    }
}

/// One search result.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    /// The chunk.
    pub chunk_id: serde_json::Value,
    /// Its document.
    pub document_id: String,
    /// The document's name.
    pub filename: String,
    /// Its page.
    #[serde(default)]
    pub page: Option<u64>,
    /// Its score.
    pub score: f64,
    /// Its text.
    pub text: String,
}

/// `POST /api/rag/search`'s answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchResults {
    /// Best first.
    pub results: Vec<SearchHit>,
}

/// `GET /api/rag/documents/{id}/file-url`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileUrl {
    /// The signed path; take it with [`FileUrl::link`].
    pub url: String,
}

impl FileUrl {
    /// The link, if it is one to a document's file.
    #[must_use]
    pub fn link(&self) -> Option<SignedLink> {
        SignedLink::new(&self.url, "/api/rag/documents/")
            .filter(|link| link.path().ends_with("/file-signed"))
    }
}

/// `POST /api/rag/extract-text`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ExtractedText {
    /// The file's name.
    pub filename: String,
    /// Its text.
    pub text: String,
    /// Cut at Studio's limit.
    #[serde(default)]
    pub truncated: bool,
    /// Pages that could not be read.
    #[serde(default)]
    pub warning: Option<String>,
}

fn upload_form(
    file_name: &str,
    bytes: &[u8],
    options: UploadOptions,
) -> Result<(Vec<u8>, String), BuildRefused> {
    if bytes.is_empty() || bytes.len() > UPLOAD_LIMIT_BYTES {
        return Err(BuildRefused::BadData("a document of 1 byte to 200 MB"));
    }
    if crate::wire::extension(file_name).is_none() {
        return Err(BuildRefused::BadData("a document's name says its type"));
    }
    Ok(Form::new()
        .file("file", file_name, bytes)
        .opt("ocr", options.ocr.map(|b| b.to_string()))
        .opt("caption", options.caption.map(|b| b.to_string()))
        .finish())
}

impl Client {
    /// `GET /api/rag/knowledge-bases`. Where RAG cannot run, the list is
    /// empty and says why.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn rag_knowledge_bases(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::RagKnowledgeBases, key, &[], Query::new())
    }

    /// `POST /api/rag/knowledge-bases`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_bases`], and [`BuildRefused::BadData`]
    /// for a name that is empty or over 200 characters.
    pub fn rag_knowledge_base_create(
        &self,
        key: &ApiKey,
        name: &str,
        description: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 200 {
            return Err(BuildRefused::BadData("a name of 1 to 200 characters"));
        }
        let body = KnowledgeBaseChange {
            name: Some(name.to_owned()),
            description: description.map(str::to_owned),
        };
        self.send_json(Route::RagKnowledgeBaseCreate, key, &[], &body)
    }

    /// `PATCH /api/rag/knowledge-bases/{kb_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_create`].
    pub fn rag_knowledge_base_update(
        &self,
        key: &ApiKey,
        kb: &str,
        change: &KnowledgeBaseChange,
    ) -> Result<Request, BuildRefused> {
        if change
            .name
            .as_deref()
            .is_some_and(|n| n.trim().is_empty() || n.chars().count() > 200)
        {
            return Err(BuildRefused::BadData("a name of 1 to 200 characters"));
        }
        self.send_json(Route::RagKnowledgeBaseUpdate, key, &[("kb_id", kb)], change)
    }

    /// `DELETE /api/rag/knowledge-bases/{kb_id}`: it and every document in
    /// it.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_bases`], and [`BuildRefused::BadPart`]
    /// for an id that cannot be a path part.
    pub fn rag_knowledge_base_delete(
        &self,
        key: &ApiKey,
        kb: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::RagKnowledgeBaseDelete,
            key,
            &[("kb_id", kb)],
            Query::new(),
        )
    }

    /// `GET /api/rag/knowledge-bases/{kb_id}/documents`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_knowledge_base_documents(
        &self,
        key: &ApiKey,
        kb: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::RagKnowledgeBaseDocuments,
            key,
            &[("kb_id", kb)],
            Query::new(),
        )
    }

    /// `POST /api/rag/knowledge-bases/{kb_id}/documents`: upload and index.
    /// Studio checks the type; picture and video types index only here.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`], and
    /// [`BuildRefused::BadData`] for an empty file, one over 200 MB, or a
    /// name without a type.
    pub fn rag_knowledge_base_upload(
        &self,
        key: &ApiKey,
        kb: &str,
        file_name: &str,
        bytes: &[u8],
        options: UploadOptions,
    ) -> Result<Request, BuildRefused> {
        let form = upload_form(file_name, bytes, options)?;
        self.call(
            Route::RagKnowledgeBaseUpload,
            Some(key),
            &[("kb_id", kb)],
            Query::new(),
            Some(form),
        )
    }

    /// `GET /api/rag/projects/{project_id}/documents`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_project_documents(
        &self,
        key: &ApiKey,
        project: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::RagProjectDocuments,
            key,
            &[("project_id", project)],
            Query::new(),
        )
    }

    /// `POST /api/rag/projects/{project_id}/documents`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_upload`].
    pub fn rag_project_upload(
        &self,
        key: &ApiKey,
        project: &str,
        file_name: &str,
        bytes: &[u8],
        options: UploadOptions,
    ) -> Result<Request, BuildRefused> {
        let form = upload_form(file_name, bytes, options)?;
        self.call(
            Route::RagProjectUpload,
            Some(key),
            &[("project_id", project)],
            Query::new(),
            Some(form),
        )
    }

    /// `GET /api/rag/threads/{thread_id}/documents`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_thread_documents(
        &self,
        key: &ApiKey,
        thread: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::RagThreadDocuments,
            key,
            &[("thread_id", thread)],
            Query::new(),
        )
    }

    /// `POST /api/rag/threads/{thread_id}/documents`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_upload`].
    pub fn rag_thread_upload(
        &self,
        key: &ApiKey,
        thread: &str,
        file_name: &str,
        bytes: &[u8],
        options: UploadOptions,
    ) -> Result<Request, BuildRefused> {
        let form = upload_form(file_name, bytes, options)?;
        self.call(
            Route::RagThreadUpload,
            Some(key),
            &[("thread_id", thread)],
            Query::new(),
            Some(form),
        )
    }

    /// `GET /api/rag/documents`: every indexed document, with its size and
    /// where it belongs.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_bases`].
    pub fn rag_documents(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::RagDocuments, key, &[], Query::new())
    }

    /// `DELETE /api/rag/documents/{document_id}`: the document and its
    /// file. A linked folder's documents answer 409.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_document_delete(
        &self,
        key: &ApiKey,
        document: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::RagDocumentDelete,
            key,
            &[("document_id", document)],
            Query::new(),
        )
    }

    /// `GET /api/rag/documents/{document_id}/file-url`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_document_file_url(
        &self,
        key: &ApiKey,
        document: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::RagDocumentFileUrl,
            key,
            &[("document_id", document)],
            Query::new(),
        )
    }

    /// `GET /api/rag/documents/{document_id}/file-signed?token=`: the
    /// source file, through the link Studio signed. No key goes with it.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadData`] for a link that is not a document file's.
    pub fn rag_document_file(&self, link: &SignedLink) -> Result<Request, BuildRefused> {
        if !link.path().starts_with("/api/rag/documents/") || !link.path().ends_with("/file-signed")
        {
            return Err(BuildRefused::BadData("a link to another route"));
        }
        Ok(self
            .build_at(
                Route::RagDocumentFileSigned,
                None,
                link.as_str().to_owned(),
                None,
            )?
            .accepting("application/octet-stream"))
    }

    /// `POST /api/rag/extract-text`: a document's or picture's text,
    /// without indexing it.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_bases`], and [`BuildRefused::BadData`]
    /// for an empty file or a name without a type.
    pub fn rag_extract_text(
        &self,
        key: &ApiKey,
        file_name: &str,
        bytes: &[u8],
        max_chars: Option<u32>,
    ) -> Result<Request, BuildRefused> {
        if bytes.is_empty() || bytes.len() > EXTRACT_LIMIT_BYTES {
            return Err(BuildRefused::BadData("a file of 1 byte to 200 MB"));
        }
        if crate::wire::extension(file_name).is_none() || max_chars == Some(0) {
            return Err(BuildRefused::BadData("a file's name says its type"));
        }
        let form = Form::new()
            .file("file", file_name, bytes)
            .opt("max_chars", max_chars.map(|n| n.to_string()))
            .finish();
        self.call(
            Route::RagExtractText,
            Some(key),
            &[],
            Query::new(),
            Some(form),
        )
    }

    /// `GET /api/rag/jobs/{job_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_job(&self, key: &ApiKey, job: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::RagJob, key, &[("job_id", job)], Query::new())
    }

    /// `POST /api/rag/jobs/{job_id}/events`: [`IndexEvent`]s, then
    /// `data: [DONE]`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_job_events(&self, key: &ApiKey, job: &str) -> Result<Request, BuildRefused> {
        Ok(self
            .call(
                Route::RagJobEvents,
                Some(key),
                &[("job_id", job)],
                Query::new(),
                None,
            )?
            .accepting("text/event-stream"))
    }

    /// `GET /api/rag/linked-folders`, all or one scope's.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_bases`], and [`BuildRefused::BadPart`]
    /// for an empty scope id.
    pub fn rag_linked_folders(
        &self,
        key: &ApiKey,
        scope: Option<FolderScope<'_>>,
    ) -> Result<Request, BuildRefused> {
        let query = match scope {
            None => Query::new(),
            Some(FolderScope::KnowledgeBase(id)) => Query::new()
                .text("scope_type", "knowledge_base")
                .text("scope_id", id),
            Some(FolderScope::Project(id)) => Query::new()
                .text("scope_type", "project")
                .text("scope_id", id),
        };
        self.read_at(Route::RagLinkedFolders, key, &[], query)
    }

    /// `PATCH /api/rag/linked-folders/{folder_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`], and
    /// [`BuildRefused::BadData`] for a name over 200 characters.
    pub fn rag_linked_folder_update(
        &self,
        key: &ApiKey,
        folder: &str,
        change: &LinkedFolderChange,
    ) -> Result<Request, BuildRefused> {
        if change
            .name
            .as_deref()
            .is_some_and(|n| n.chars().count() > 200)
        {
            return Err(BuildRefused::BadData("a name of up to 200 characters"));
        }
        self.send_json(
            Route::RagLinkedFolderUpdate,
            key,
            &[("folder_id", folder)],
            change,
        )
    }

    /// `DELETE /api/rag/linked-folders/{folder_id}?remove_index=`: unlink
    /// it; the folder on disk stays. Its index goes too unless
    /// `keep_index`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_linked_folder_delete(
        &self,
        key: &ApiKey,
        folder: &str,
        keep_index: bool,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().boolean("remove_index", keep_index.then_some(false));
        self.read_at(
            Route::RagLinkedFolderDelete,
            key,
            &[("folder_id", folder)],
            query,
        )
    }

    /// `POST /api/rag/linked-folders/{folder_id}/sync`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_linked_folder_sync(
        &self,
        key: &ApiKey,
        folder: &str,
    ) -> Result<Request, BuildRefused> {
        self.call(
            Route::RagLinkedFolderSync,
            Some(key),
            &[("folder_id", folder)],
            Query::new(),
            None,
        )
    }

    /// `POST /api/rag/linked-folders/{folder_id}/rebuild`: index it again
    /// from scratch.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_linked_folder_rebuild(
        &self,
        key: &ApiKey,
        folder: &str,
    ) -> Result<Request, BuildRefused> {
        self.call(
            Route::RagLinkedFolderRebuild,
            Some(key),
            &[("folder_id", folder)],
            Query::new(),
            None,
        )
    }

    /// `GET /api/rag/linked-folder-jobs/{job_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_folder_job(&self, key: &ApiKey, job: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::RagFolderJob, key, &[("job_id", job)], Query::new())
    }

    /// `POST /api/rag/linked-folder-jobs/{job_id}/events`: [`FolderJob`]s
    /// with their `type`, then `data: [DONE]`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_base_delete`].
    pub fn rag_folder_job_events(&self, key: &ApiKey, job: &str) -> Result<Request, BuildRefused> {
        Ok(self
            .call(
                Route::RagFolderJobEvents,
                Some(key),
                &[("job_id", job)],
                Query::new(),
                None,
            )?
            .accepting("text/event-stream"))
    }

    /// `GET /api/rag/reembed`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_bases`].
    pub fn rag_reembed_status(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::RagReembedStatus, key, &[], Query::new())
    }

    /// `POST /api/rag/reembed`: index the old documents again with the
    /// current embedder.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_bases`].
    pub fn rag_reembed_start(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.call(Route::RagReembedStart, Some(key), &[], Query::new(), None)
    }

    /// `POST /api/rag/reembed/cancel`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_bases`].
    pub fn rag_reembed_cancel(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.call(Route::RagReembedCancel, Some(key), &[], Query::new(), None)
    }

    /// `POST /api/rag/search`.
    ///
    /// # Errors
    ///
    /// As [`Client::rag_knowledge_bases`], and [`BuildRefused::BadData`]
    /// for an empty query, no scope, more than one way to name a knowledge
    /// base, or results outside 1 to 50.
    pub fn rag_search(
        &self,
        key: &ApiKey,
        search: &SearchRequest,
    ) -> Result<Request, BuildRefused> {
        if search.query.trim().is_empty() {
            return Err(BuildRefused::BadData("a search needs words"));
        }
        if search.kb_id.is_none() && search.project_id.is_none() && search.thread_id.is_none() {
            return Err(BuildRefused::BadData(
                "a search names a knowledge base, project or chat",
            ));
        }
        if !(1..=50).contains(&search.top_k) || !search.min_score.is_finite() {
            return Err(BuildRefused::BadData("1 to 50 results"));
        }
        self.send_json(Route::RagSearch, key, &[], search)
    }
}
