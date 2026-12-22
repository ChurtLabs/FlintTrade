//! Contract tests for the data and RAG routes (the fifth coverage PR):
//! data recipes, document search, deep research, saved chats, the Library,
//! saved prompts and skills, against fixtures written by hand from the
//! pinned Unsloth source (see `fixtures/README.md`).

use std::collections::BTreeSet;

use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::chats::{
    AttachmentPage, Export, Forked, Message, MessageList, ModelType, PdfRequest, ProjectChange,
    ProjectList, Revision, Rewind, Rows, RowsRequest, Settings, Thread, ThreadChange, ThreadFilter,
    ThreadList, ThreadsDeleted,
};
use flinttrade_studio::client::{AnswerError, BuildRefused, Client, Method, Request, Route, read};
use flinttrade_studio::hub::HfToken;
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::library::{ItemChange, Library, Locations, StreamUrl, UploadIds};
use flinttrade_studio::prompts::{
    PromptEntries, PromptEntry, PromptList, PromptLists, Skill, SkillImport,
};
use flinttrade_studio::rag::{
    Document, DocumentState, Documents, ExtractedText, FileUrl, FolderJob, FolderJobAnswer,
    FolderScope, IndexEvent, IndexJob, KnowledgeBaseChange, KnowledgeBaseCreated, KnowledgeBases,
    LinkedFolderChange, LinkedFolders, ReembedAnswer, ReembedStatus, SearchMode, SearchRequest,
    SearchResults, UploadOptions, Uploaded,
};
use flinttrade_studio::recipes::{
    DocumentSeed, DocumentUploaded, DownloadFormat, DownloadLink, ExecutionList, ExecutionType,
    GithubToken, Imported, JobCreated, JobState, McpTools, McpToolsRequest, PublishRequest,
    Published, RecipeEvent, RecipeImport, RecipeJob, RecipeList, RecipePayload, RecipeRows,
    RecipeRun, SaveRecipe, SeedDeleted, SeedInspect, SeedInspectRequest, Validation,
    recipe_refusal,
};
use flinttrade_studio::research::{
    ActiveRuns, McpSource, Plan, PlanStep, ResearchEvent, ResearchRequest, ResearchRun,
    RetryRequest, RunState,
};
use flinttrade_studio::wire::{Done, Frame, FrameReader, SignedLink, read_success};
use serde_json::{Map, Value, json};

const BASE: &str = "http://127.0.0.1:8888";
const JOB: &str = "3f9c2a7e1b4d4e0f9a6c8b2d5e7f1a03";
const KB: &str = "kb_7d2e9f";
const RUN: &str = "5b1c9d2e7f3a4b6c8d0e1f2a3b4c5d6e";
const HASH: &str = "a3f1c09d7e2b4a68f5c1e0d9b8a7f6e5d4c3b2a1908f7e6d5c4b3a2f1e0d9c8b";
const THREAD: &str = "t-research-1";

/// The routes the docs and the first four coverage PRs built.
const EARLIER: usize = 247;

/// This PR's routes.
const THIS_PR: std::ops::Range<usize> = EARLIER..EARLIER + 146;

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

fn body_text(request: &Request) -> String {
    String::from_utf8_lossy(request.body.as_deref().expect("a body")).into_owned()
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

fn recipe() -> Value {
    json!({
        "columns": [
            {"name": "note", "column_type": "seed"},
            {"name": "label", "column_type": "llm-text", "model_alias": "labeller",
             "prompt": "Label the setup in {{ note }} as A or B."}
        ],
        "model_configs": [{"alias": "labeller", "model": "unsloth/Qwen3-4B-GGUF",
                           "provider": "local"}]
    })
}

fn payload(kind: ExecutionType) -> RecipePayload {
    RecipePayload {
        recipe: recipe(),
        run: Some(RecipeRun {
            execution_type: kind,
            rows: Some(1000),
            run_name: Some("journal-labels".to_owned()),
            ..RecipeRun::default()
        }),
    }
}

fn saved_recipe() -> flinttrade_studio::recipes::SavedRecipe {
    read::<RecipeList>(200, &fixture("recipe_list.json"))
        .unwrap()
        .recipes
        .remove(0)
}

fn thread() -> Thread {
    read::<ThreadList>(200, &fixture("chat_threads.json"))
        .unwrap()
        .threads
        .remove(0)
}

fn message() -> Message {
    read::<MessageList>(200, &fixture("chat_messages.json"))
        .unwrap()
        .messages
        .remove(0)
}

fn plan() -> Plan {
    Plan {
        title: "Weekly expiry changes".to_owned(),
        steps: vec![PlanStep {
            title: "Exchange circulars".to_owned(),
            query: "weekly index options expiry day change circular".to_owned(),
        }],
    }
}

fn file_link() -> SignedLink {
    read::<FileUrl>(200, &fixture("rag_file_url.json"))
        .unwrap()
        .link()
        .expect("a document link")
}

fn stream_link() -> SignedLink {
    read::<StreamUrl>(200, &fixture("library_stream_url.json"))
        .unwrap()
        .link()
        .expect("a stream link")
}

fn entry() -> PromptEntry {
    read::<PromptEntries>(200, &fixture("prompt_entries.json"))
        .unwrap()
        .entries
        .remove(0)
}

fn list() -> PromptList {
    read::<PromptLists>(200, &fixture("prompt_lists.json"))
        .unwrap()
        .lists
        .remove(0)
}

#[allow(clippy::too_many_lines)]
fn every_new_request() -> Vec<Request> {
    let c = client();
    let k = full_key();
    let ids = vec![THREAD.to_owned()];
    let mut settings = Map::new();
    settings.insert("autoTitle".to_owned(), Value::Bool(false));
    let record =
        json!({"id": "x-1", "recipeId": "r-journal-labels", "createdAt": 1_766_388_300_000_u64});
    let record = record.as_object().unwrap().clone();
    let mut edit = Map::new();
    edit.insert("operationId".to_owned(), json!("op-1"));
    edit.insert("base".to_owned(), json!(null));
    edit.insert("layout".to_owned(), json!({"sections": {}}));
    vec![
        // Data recipes.
        c.recipe_job_create(&k, &payload(ExecutionType::Preview))
            .unwrap(),
        c.recipe_job_current(&k).unwrap(),
        c.recipe_job_analysis(&k, JOB).unwrap(),
        c.recipe_job_cancel(&k, JOB).unwrap(),
        c.recipe_job_dataset(&k, JOB, 2, 0).unwrap(),
        c.recipe_job_download(&k, JOB, DownloadFormat::Parquet)
            .unwrap(),
        c.recipe_job_download_url(&k, JOB, DownloadFormat::Jsonl)
            .unwrap(),
        c.recipe_job_events(&k, JOB, Some(2)).unwrap(),
        c.recipe_job_publish(
            &k,
            JOB,
            &PublishRequest {
                repo_id: "trader/journal-labels".to_owned(),
                description: "Labelled journal notes".to_owned(),
                private: true,
            },
            &token(),
        )
        .unwrap(),
        c.recipe_job_status(&k, JOB).unwrap(),
        c.recipe_mcp_tools(
            &k,
            &McpToolsRequest {
                mcp_providers: vec![json!({"name": "docs", "provider_type": "streamable_http",
                                           "endpoint": "https://docs.example.net/mcp"})],
                timeout_sec: Some(10.0),
            },
        )
        .unwrap(),
        c.recipes(&k).unwrap(),
        c.recipes_import(
            &k,
            &RecipeImport {
                recipes: vec![saved_recipe()],
                executions: vec![record.clone()],
            },
        )
        .unwrap(),
        c.recipe_delete(&k, "r-journal-labels").unwrap(),
        c.recipe(&k, "r-journal-labels").unwrap(),
        c.recipe_save(
            &k,
            &SaveRecipe {
                recipe: saved_recipe(),
                base_updated_at: Some(1_766_388_000_000),
            },
        )
        .unwrap(),
        c.recipe_executions(&k, "r-journal-labels").unwrap(),
        c.recipe_execution_save(&k, "r-journal-labels", &record)
            .unwrap(),
        c.recipe_github_token(&k).unwrap(),
        c.recipe_seed_inspect(
            &k,
            &SeedInspectRequest {
                dataset_name: "trader/journal-notes".to_owned(),
                subset: None,
                split: Some("train".to_owned()),
                preview_size: 10,
            },
            None,
        )
        .unwrap(),
        c.recipe_seed_inspect_file(&k, "notes.jsonl", b"{\"note\":\"a\"}\n", 5)
            .unwrap(),
        c.recipe_seed_block_delete(&k, "f0a1b2c3d4e5f60718293a4b5c6d7e8f")
            .unwrap(),
        c.recipe_seed_file_delete(&k, "blk_1", "f0a1b2c3d4e5f60718293a4b5c6d7e8f")
            .unwrap(),
        c.recipe_seed_upload(&k, "blk_1", "lot-size-circular.pdf", b"%PDF-1.7")
            .unwrap(),
        c.recipe_validate(&k, &payload(ExecutionType::Full))
            .unwrap(),
        // Document search.
        c.rag_documents(&k).unwrap(),
        c.rag_document_delete(&k, "doc_a1").unwrap(),
        c.rag_document_file(&file_link()).unwrap(),
        c.rag_document_file_url(&k, "doc_a1").unwrap(),
        c.rag_extract_text(&k, "margin-framework.pdf", b"%PDF-1.7", Some(20_000))
            .unwrap(),
        c.rag_job(&k, "job_9e8d7c").unwrap(),
        c.rag_job_events(&k, "job_9e8d7c").unwrap(),
        c.rag_knowledge_bases(&k).unwrap(),
        c.rag_knowledge_base_create(&k, "Contract circulars", Some("Lot sizes"))
            .unwrap(),
        c.rag_knowledge_base_delete(&k, KB).unwrap(),
        c.rag_knowledge_base_update(
            &k,
            KB,
            &KnowledgeBaseChange {
                name: Some("Circulars".to_owned()),
                description: None,
            },
        )
        .unwrap(),
        c.rag_knowledge_base_documents(&k, KB).unwrap(),
        c.rag_knowledge_base_upload(
            &k,
            KB,
            "margin-framework.pdf",
            b"%PDF-1.7",
            UploadOptions::default(),
        )
        .unwrap(),
        c.rag_folder_job(&k, "fj_77").unwrap(),
        c.rag_folder_job_events(&k, "fj_77").unwrap(),
        c.rag_linked_folders(&k, None).unwrap(),
        c.rag_linked_folder_delete(&k, "lf_31", true).unwrap(),
        c.rag_linked_folder_update(
            &k,
            "lf_31",
            &LinkedFolderChange {
                name: None,
                auto_sync: Some(false),
            },
        )
        .unwrap(),
        c.rag_linked_folder_rebuild(&k, "lf_31").unwrap(),
        c.rag_linked_folder_sync(&k, "lf_31").unwrap(),
        c.rag_project_documents(&k, "p-desk").unwrap(),
        c.rag_project_upload(
            &k,
            "p-desk",
            "notes.md",
            b"# Notes",
            UploadOptions::default(),
        )
        .unwrap(),
        c.rag_reembed_status(&k).unwrap(),
        c.rag_reembed_start(&k).unwrap(),
        c.rag_reembed_cancel(&k).unwrap(),
        c.rag_search(
            &k,
            &SearchRequest::knowledge_base(KB, "lot size from next expiry"),
        )
        .unwrap(),
        c.rag_thread_documents(&k, THREAD).unwrap(),
        c.rag_thread_upload(
            &k,
            THREAD,
            "circular.pdf",
            b"%PDF-1.7",
            UploadOptions::default(),
        )
        .unwrap(),
        // Deep research.
        c.research_create(
            &k,
            &ResearchRequest {
                thread_id: THREAD.to_owned(),
                user_message_id: "m-user-1".to_owned(),
                ..ResearchRequest::default()
            },
        )
        .unwrap(),
        c.research_active(&k, THREAD).unwrap(),
        c.research_run(&k, RUN).unwrap(),
        c.research_approve(&k, RUN, 2, HASH).unwrap(),
        c.research_cancel(&k, RUN, Some(0)).unwrap(),
        c.research_events(&k, RUN, Some(3)).unwrap(),
        c.research_plan(&k, RUN, &plan(), 2).unwrap(),
        c.research_retry(&k, RUN, &RetryRequest::default()).unwrap(),
        // Saved chats.
        c.chat_pdf(
            &k,
            &PdfRequest {
                model: None,
                title: "Expiry changes".to_owned(),
                html: "<p>Two circulars</p>".to_owned(),
            },
        )
        .unwrap(),
        c.chat_agents_md(&k, Some("p-desk")).unwrap(),
        c.chat_attachment_original(&k, "circular.pdf", b"%PDF-1.7")
            .unwrap(),
        c.chat_attachments(&k, 50, 0).unwrap(),
        c.chat_attachment_delete(&k, "m-user-1", "att-1").unwrap(),
        c.chat_attachment_file(&k, "m-user-1", "att-1").unwrap(),
        c.chat_count(&k).unwrap(),
        c.chat_export(&k, false).unwrap(),
        c.chat_import_ledger(&k).unwrap(),
        c.chat_import_ledger_record(&k, &ids).unwrap(),
        c.chat_memory_context(&k, THREAD, Some(8192)).unwrap(),
        c.chat_messages_batch(&k, &ids).unwrap(),
        c.chat_message_counts(&k, &ids).unwrap(),
        c.chat_pins(&k).unwrap(),
        c.chat_pins_migrate(&k, &ids).unwrap(),
        c.chat_project_folder_access(&k).unwrap(),
        c.chat_projects(&k, true).unwrap(),
        c.chat_project_save(
            &k,
            &read::<ProjectList>(200, &fixture("chat_projects.json"))
                .unwrap()
                .projects
                .remove(0),
        )
        .unwrap(),
        c.chat_project_delete(&k, "p-desk", false).unwrap(),
        c.chat_project(&k, "p-desk").unwrap(),
        c.chat_project_update(
            &k,
            "p-desk",
            &ProjectChange {
                memory_mode: Some("off".to_owned()),
                ..ProjectChange::default()
            },
        )
        .unwrap(),
        c.chat_project_changes(&k, "p-desk").unwrap(),
        c.chat_project_files(&k, "p-desk", Some("notes")).unwrap(),
        c.chat_project_file_search(&k, "p-desk", "review").unwrap(),
        c.chat_project_folder_unlink(&k, "p-desk").unwrap(),
        c.chat_revision(&k, &ids).unwrap(),
        c.chat_settings(&k).unwrap(),
        c.chat_settings_save(&k, &settings).unwrap(),
        c.chat_settings_compare_and_set(&k, &Map::new(), &settings)
            .unwrap(),
        c.chat_sidebar_sections(&k).unwrap(),
        c.chat_sidebar_sections_save(&k, &edit).unwrap(),
        c.chat_sidebar_rows(&k, &RowsRequest::default()).unwrap(),
        c.chat_sidebar_thread_rows(&k, &ids).unwrap(),
        c.chat_threads_delete(&k, &ids, false).unwrap(),
        c.chat_threads(&k, ThreadFilter::default()).unwrap(),
        c.chat_thread_save(&k, &thread()).unwrap(),
        c.chat_thread(&k, THREAD).unwrap(),
        c.chat_thread_update(
            &k,
            THREAD,
            &ThreadChange {
                title: Some("Expiry day changes".to_owned()),
                ..ThreadChange::default()
            },
        )
        .unwrap(),
        c.chat_thread_fork(&k, THREAD, Some("m-user-1"), "t-fork-1", 1_766_388_700_000)
            .unwrap(),
        c.chat_thread_forks(&k, THREAD).unwrap(),
        c.chat_messages(&k, THREAD).unwrap(),
        c.chat_messages_save(&k, THREAD, &[message()], false)
            .unwrap(),
        c.chat_message(&k, THREAD, "m-user-1").unwrap(),
        c.chat_message_save(&k, &message()).unwrap(),
        c.chat_message_forks(&k, THREAD, "m-user-1").unwrap(),
        c.chat_thread_rewind(
            &k,
            THREAD,
            &Rewind {
                turn_ids: vec!["turn-1".to_owned()],
                dry_run: true,
                force: false,
            },
        )
        .unwrap(),
        // The Library.
        c.library(&k).unwrap(),
        c.library_favorites(&k).unwrap(),
        c.library_folder_create(&k, "Reviews", None).unwrap(),
        c.library_folder_delete(&k, "fld-1").unwrap(),
        c.library_folder_update(&k, "fld-1", Some("Weekly reviews"), Some(None))
            .unwrap(),
        c.library_item_update(
            &k,
            &ItemChange {
                id: "upload:9c1d".to_owned(),
                favorite: Some(false),
                ..ItemChange::default()
            },
        )
        .unwrap(),
        c.library_item_delete(&k, "upload:9c1d", None).unwrap(),
        c.library_item_download(&k, "upload:9c1d").unwrap(),
        c.library_item_download_head(&k, "upload:9c1d").unwrap(),
        c.library_item_opened(&k, "upload:9c1d").unwrap(),
        c.library_item_to_project(&k, "upload:9c1d", "p-desk")
            .unwrap(),
        c.library_item_reveal(&k, "upload:9c1d").unwrap(),
        c.library_item_stream(&stream_link(), Some((0, None)))
            .unwrap(),
        c.library_item_stream_head(&stream_link()).unwrap(),
        c.library_item_stream_url(&k, "upload:a71f").unwrap(),
        c.library_item_thumbnail(&k, "upload:a71f").unwrap(),
        c.library_locations(&k).unwrap(),
        c.library_location_move(&k, "uploads", None).unwrap(),
        c.library_location_reveal(&k, "uploads").unwrap(),
        c.library_upload(
            &k,
            &[("weekly-review.md", b"# Week".as_slice())],
            Some("fld-1"),
        )
        .unwrap(),
        c.library_upload_file(&k, "9c1d").unwrap(),
        c.library_upload_text(&k, "9c1d", "# Week 51").unwrap(),
        // Prompts and skills.
        c.prompt_entries(&k).unwrap(),
        c.prompt_entries_bulk(&k, &[entry()]).unwrap(),
        c.prompt_entry_delete(&k, "pe-review").unwrap(),
        c.prompt_entry_save(&k, &entry()).unwrap(),
        c.prompt_lists(&k).unwrap(),
        c.prompt_lists_bulk(&k, &[list()]).unwrap(),
        c.prompt_list_delete(&k, "pl-1").unwrap(),
        c.prompt_list_save(&k, &list()).unwrap(),
        c.skills(&k).unwrap(),
        c.skill_create(&k, "pdf-notes", "Summarise a PDF", "Read it page by page.")
            .unwrap(),
        c.skills_enable_all(&k, Some(false)).unwrap(),
        c.skill_import(&k, "pdf-notes.zip", b"PK\x03\x04zip")
            .unwrap(),
        c.skill_delete(&k, "pdf-notes").unwrap(),
        c.skill(&k, "pdf-notes").unwrap(),
        c.skill_update(&k, "pdf-notes", "Summarise a PDF", "Shorter notes.")
            .unwrap(),
        c.skill_enabled(&k, "pdf-notes", false).unwrap(),
        c.skill_export(&k, "pdf-notes").unwrap(),
    ]
}

#[test]
fn every_new_route_has_a_method_that_builds_its_method_and_path() {
    let requests = every_new_request();
    let built: BTreeSet<String> = requests.iter().map(|r| format!("{:?}", r.route)).collect();
    let wanted: BTreeSet<String> = Route::ALL[THIS_PR]
        .iter()
        .map(|r| format!("{r:?}"))
        .collect();
    assert_eq!(built, wanted);
    assert_eq!(wanted.len(), 146);
    for request in &requests {
        let route = request.route;
        assert_eq!(request.method, route.method(), "{route:?}");
        assert!(
            fills(route.path(), path_of(request)),
            "{route:?}: {}",
            request.url
        );
        // The full key goes where the route takes one; a signed link takes
        // none. No secret is in the address or printed, and a signed
        // link's token is in the address but never printed.
        let bearer = header(request, "Authorization");
        if route.needs().is_some() {
            assert_eq!(bearer, Some("Bearer sk-unsloth-fullkey01"), "{route:?}");
        } else {
            assert_eq!(bearer, None, "{route:?}");
            assert!(query_of(request).contains("token="), "{route:?}");
        }
        let shown = format!("{request:?}");
        for secret in ["sk-unsloth", "hf_secret", "4f1e9c0a7b2d", "6f2c9b"] {
            assert!(!shown.contains(secret), "{route:?}: {shown}");
        }
        for secret in ["sk-unsloth", "hf_secret"] {
            assert!(!request.url.contains(secret), "{route:?}");
        }
    }
}

#[test]
fn the_assistants_key_reaches_none_of_it() {
    let c = client();
    let a = assistant_key();
    for &route in &Route::ALL[THIS_PR] {
        // Every data route takes the user's full key, never the
        // inference-only one; only Studio's signed links take none.
        match route.needs() {
            Some(access) => assert_eq!(access, Access::Full, "{route:?}"),
            None => assert!(
                matches!(
                    route,
                    Route::RagDocumentFileSigned
                        | Route::LibraryItemStream
                        | Route::LibraryItemStreamHead
                ),
                "{route:?}"
            ),
        }
    }
    assert!(matches!(
        c.recipe_job_create(&a, &payload(ExecutionType::Full)),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::RecipeJobCreate
        })
    ));
    assert!(matches!(
        c.rag_search(&a, &SearchRequest::knowledge_base(KB, "lot size")),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
    assert!(matches!(
        c.chat_threads(&a, ThreadFilter::default()),
        Err(BuildRefused::KeyTooNarrow { .. })
    ));
}

#[test]
fn delete_every_chat_is_never_built() {
    // `DELETE /api/chat` deletes every saved chat whatever ids are sent:
    // no route of the client is it, and chats go by id.
    assert!(
        !Route::ALL
            .iter()
            .any(|r| r.method() == Method::Delete && r.path() == "/api/chat")
    );
    let request = client()
        .chat_threads_delete(&full_key(), &[THREAD.to_owned()], false)
        .unwrap();
    assert_eq!(request.method, Method::Delete);
    assert_eq!(path_of(&request), "/api/chat/threads");
    assert_eq!(
        body(&request),
        json!({"ids": [THREAD], "delete_files": false})
    );
    assert!(matches!(
        client().chat_threads_delete(&full_key(), &[], false),
        Err(BuildRefused::BadData(_))
    ));
    let deleted: ThreadsDeleted = read(200, &fixture("chat_threads_deleted.json")).unwrap();
    assert_eq!(deleted.status, "deleted");
}

#[test]
fn recipes_a_key_may_not_send_are_refused_before_sending() {
    let c = client();
    let k = full_key();
    assert_eq!(recipe_refusal(&recipe()), None);
    assert_eq!(
        recipe_refusal(&json!({"columns": []})),
        Some("Recipe must include columns.")
    );
    let mut stdio = recipe();
    stdio["mcp_providers"] = json!([{"name": "local", "provider_type": "stdio", "command": "npx"}]);
    let mut env = recipe();
    env["model_configs"][0]["api_key_env"] = json!("OPENAI_API_KEY");
    for bad in [stdio, env, json!({"columns": []}), json!([1])] {
        let payload = RecipePayload {
            recipe: bad,
            run: None,
        };
        assert!(matches!(
            c.recipe_job_create(&k, &payload),
            Err(BuildRefused::BadData(_))
        ));
        assert!(matches!(
            c.recipe_validate(&k, &payload),
            Err(BuildRefused::BadData(_))
        ));
    }
    assert!(matches!(
        c.recipe_mcp_tools(
            &k,
            &McpToolsRequest {
                mcp_providers: vec![json!({"provider_type": "stdio", "command": "sh"})],
                timeout_sec: None,
            }
        ),
        Err(BuildRefused::BadData(_))
    ));
}

#[test]
fn recipe_requests_carry_what_studio_reads() {
    let c = client();
    let k = full_key();
    let job = c
        .recipe_job_create(&k, &payload(ExecutionType::Preview))
        .unwrap();
    assert_eq!(
        body(&job)["run"],
        json!({"execution_type": "preview", "rows": 1000, "run_name": "journal-labels"})
    );
    assert_eq!(body(&job)["recipe"], recipe());
    // Publishing needs the user's own token in the body; it never prints.
    let publish = c
        .recipe_job_publish(
            &k,
            JOB,
            &PublishRequest {
                repo_id: "trader/journal-labels".to_owned(),
                description: "Labelled journal notes".to_owned(),
                private: true,
            },
            &token(),
        )
        .unwrap();
    assert_eq!(body(&publish)["hf_token"], "hf_secrettoken99");
    assert!(!format!("{publish:?}").contains("hf_secret"));
    for bad in ["journal", ""] {
        assert!(matches!(
            c.recipe_job_publish(
                &k,
                JOB,
                &PublishRequest {
                    repo_id: bad.to_owned(),
                    description: "x".to_owned(),
                    private: false,
                },
                &token()
            ),
            Err(BuildRefused::BadData(_))
        ));
    }
    // A download goes with the key, not a signed link.
    let download = c
        .recipe_job_download(&k, JOB, DownloadFormat::Parquet)
        .unwrap();
    assert_eq!(query_of(&download), "format=parquet");
    assert_eq!(
        header(&download, "Accept"),
        Some("application/octet-stream")
    );
    assert_eq!(
        query_of(&c.recipe_job_dataset(&k, JOB, 500, 1000).unwrap()),
        "limit=500&offset=1000"
    );
    assert!(c.recipe_job_dataset(&k, JOB, 501, 0).is_err());
    assert!(c.recipe_job_dataset(&k, JOB, 0, 0).is_err());
    assert_eq!(
        query_of(&c.recipe_job_events(&k, JOB, Some(2)).unwrap()),
        "after=2"
    );
    // Seed files go as base64; documents as a form with their block.
    let seed = c
        .recipe_seed_inspect_file(&k, "C:\\data\\notes.jsonl", b"foo", 5)
        .unwrap();
    assert_eq!(
        body(&seed),
        json!({"filename": "notes.jsonl", "content_base64": "Zm9v", "preview_size": 5})
    );
    let upload = c
        .recipe_seed_upload(&k, "blk_1", "lot-size-circular.pdf", b"%PDF-1.7")
        .unwrap();
    let text = body_text(&upload);
    assert!(text.contains("name=\"block_id\"\r\n\r\nblk_1\r\n"));
    assert!(text.contains("filename=\"lot-size-circular.pdf\""));
    assert!(
        c.recipe_seed_upload(&k, "blk_1", "trades.csv", b"a,b")
            .is_err()
    );
    assert!(
        c.recipe_seed_upload(&k, "../blk", "a.pdf", b"%PDF")
            .is_err()
    );
    assert!(c.recipe_seed_file_delete(&k, "blk_1", "a/b").is_err());
    let docs = c
        .recipe_seed_inspect_documents(
            &k,
            &DocumentSeed {
                block_id: "blk_1".to_owned(),
                file_ids: vec!["f0a1".to_owned()],
                file_names: vec!["lot-size-circular.pdf".to_owned()],
                preview_size: 10,
                seed_source_type: Some("unstructured".to_owned()),
                unstructured_chunk_size: Some(1200),
                unstructured_chunk_overlap: None,
            },
        )
        .unwrap();
    assert_eq!(body(&docs)["file_ids"], json!(["f0a1"]));
    assert!(
        c.recipe_seed_inspect_documents(&k, &DocumentSeed::default())
            .is_err()
    );
    // A run record must name its recipe.
    let other = json!({"id": "x-1", "recipeId": "other", "createdAt": 1})
        .as_object()
        .unwrap()
        .clone();
    assert!(
        c.recipe_execution_save(&k, "r-journal-labels", &other)
            .is_err()
    );
    // A save sends the version it was read at.
    let save = c
        .recipe_save(
            &k,
            &SaveRecipe {
                recipe: saved_recipe(),
                base_updated_at: Some(1_766_388_000_000),
            },
        )
        .unwrap();
    assert_eq!(body(&save)["baseUpdatedAt"], 1_766_388_000_000_u64);
    assert_eq!(body(&save)["id"], "r-journal-labels");
}

#[test]
fn recipe_answers_read() {
    let created: JobCreated = read(200, &fixture("recipe_job_created.json")).unwrap();
    assert_eq!(created.job_id, JOB);
    let busy = read::<JobCreated>(409, &fixture("recipe_job_running.json")).unwrap_err();
    assert!(matches!(busy, AnswerError::Refused { status: 409, .. }));
    let job: RecipeJob = read(200, &fixture("recipe_job_status.json")).unwrap();
    assert_eq!(job.status, JobState::Active);
    assert!(!job.status.is_over());
    assert_eq!(job.progress.as_ref().unwrap().done, Some(250));
    assert_eq!(job.model_usage.len(), 1);
    let done: RecipeJob = read(200, &fixture("recipe_job_done.json")).unwrap();
    assert!(done.status.is_over() && done.has_analysis);
    assert_eq!(done.execution_type, Some(ExecutionType::Full));
    assert!(done.artifact_path.is_some());
    // Another account's job reads as only busy.
    let other: RecipeJob = read(200, &fixture("recipe_job_busy.json")).unwrap();
    assert_eq!((other.status, other.job_id), (JobState::Busy, None));
    let rows: RecipeRows = read(200, &fixture("recipe_rows.json")).unwrap();
    assert_eq!((rows.dataset.len(), rows.total), (2, 1000));
    assert_eq!(rows.dataset[1]["label"], "A");
    let valid: Validation = read(200, &fixture("recipe_validate.json")).unwrap();
    assert!(!valid.valid);
    assert_eq!(valid.errors[0].code.as_deref(), Some("unknown_model_alias"));
    let link: DownloadLink = read(200, &fixture("recipe_download_url.json")).unwrap();
    assert_eq!(link.filename, "journal-labels.jsonl");
    let published: Published = read(200, &fixture("recipe_published.json")).unwrap();
    assert!(published.url.ends_with("journal-labels"));
    assert_eq!(
        read::<RecipeList>(200, &fixture("recipe_list.json"))
            .unwrap()
            .recipes
            .len(),
        1
    );
    let executions: ExecutionList = read(200, &fixture("recipe_executions.json")).unwrap();
    assert_eq!(executions.executions[0]["status"], "completed");
    let imported: Imported = read(200, &fixture("recipe_imported.json")).unwrap();
    assert_eq!((imported.recipes, imported.executions), (1, 1));
    let tools: McpTools = read(200, &fixture("recipe_mcp_tools.json")).unwrap();
    assert_eq!(
        tools.providers[1].error.as_deref(),
        Some("Connection refused")
    );
    let seed: SeedInspect = read(200, &fixture("recipe_seed_inspect.json")).unwrap();
    assert_eq!((seed.columns.len(), seed.total_rows), (3, Some(412)));
    let uploaded: DocumentUploaded = read(200, &fixture("recipe_document_uploaded.json")).unwrap();
    assert_eq!(uploaded.status, "ok");
    // A failed extraction still answers 200.
    let failed: DocumentUploaded = read(200, &fixture("recipe_document_failed.json")).unwrap();
    assert_eq!(failed.status, "error");
    assert!(failed.error.is_some());
    assert!(
        !read::<GithubToken>(200, &fixture("recipe_github_token.json"))
            .unwrap()
            .has_token
    );
    assert_eq!(
        read::<SeedDeleted>(200, &fixture("recipe_seed_block_deleted.json"))
            .unwrap()
            .deleted,
        Some(true)
    );
    // A delete answers 204 with no body.
    assert!(read_success(204, b"").is_ok());
    assert!(read_success(404, br#"{"detail":"Recipe not found"}"#).is_err());
}

#[test]
fn recipe_events_read_in_any_pieces() {
    let stream = fixture("recipe_events.txt");
    for size in [1, 7, stream.len()] {
        let mut reader = FrameReader::new();
        let mut frames: Vec<Frame> = Vec::new();
        for piece in stream.chunks(size) {
            frames.extend(reader.feed(piece).unwrap());
        }
        assert_eq!(frames.len(), 4, "{size}");
        assert_eq!(reader.last_id(), Some(4));
        let events: Vec<RecipeEvent> = frames.iter().map(|f| f.parse().unwrap()).collect();
        assert_eq!(events[1].kind, "job.started");
        assert_eq!(
            events[2].message.as_deref(),
            Some("Generating column 'label'")
        );
        assert_eq!(frames[3].event.as_deref(), Some("job.completed"));
    }
}

#[test]
fn rag_requests_carry_what_studio_reads() {
    let c = client();
    let k = full_key();
    let search = c
        .rag_search(
            &k,
            &SearchRequest::knowledge_base(KB, "lot size from next expiry"),
        )
        .unwrap();
    assert_eq!(
        body(&search),
        json!({"query": "lot size from next expiry", "kb_id": KB, "top_k": 10,
               "min_score": 0.0, "mode": "hybrid"})
    );
    let lexical = SearchRequest {
        mode: SearchMode::Lexical,
        top_k: 50,
        ..SearchRequest::knowledge_base(KB, "margin")
    };
    assert_eq!(
        body(&c.rag_search(&k, &lexical).unwrap())["mode"],
        "lexical"
    );
    for bad in [
        SearchRequest::knowledge_base(KB, " "),
        SearchRequest {
            kb_id: None,
            ..SearchRequest::knowledge_base(KB, "x")
        },
        SearchRequest {
            top_k: 51,
            ..SearchRequest::knowledge_base(KB, "x")
        },
    ] {
        assert!(matches!(
            c.rag_search(&k, &bad),
            Err(BuildRefused::BadData(_))
        ));
    }
    let upload = c
        .rag_knowledge_base_upload(
            &k,
            KB,
            "/home/u/Circular 12.pdf",
            b"%PDF-1.7",
            UploadOptions {
                ocr: Some(true),
                caption: None,
            },
        )
        .unwrap();
    let text = body_text(&upload);
    assert!(text.contains("filename=\"Circular_12.pdf\""));
    assert!(text.contains("name=\"ocr\"\r\n\r\ntrue\r\n"));
    assert!(!text.contains("caption"));
    assert!(
        header(&upload, "Content-Type")
            .unwrap()
            .starts_with("multipart/form-data; boundary=")
    );
    assert!(
        c.rag_knowledge_base_upload(&k, KB, "notes", b"x", UploadOptions::default())
            .is_err()
    );
    assert!(
        c.rag_knowledge_base_upload(&k, KB, "a.pdf", b"", UploadOptions::default())
            .is_err()
    );
    assert!(c.rag_knowledge_base_create(&k, " ", None).is_err());
    assert!(
        c.rag_knowledge_base_create(&k, &"x".repeat(201), None)
            .is_err()
    );
    assert_eq!(
        query_of(
            &c.rag_linked_folders(&k, Some(FolderScope::KnowledgeBase(KB)))
                .unwrap()
        ),
        "scope_type=knowledge_base&scope_id=kb_7d2e9f"
    );
    assert_eq!(
        query_of(
            &c.rag_linked_folders(&k, Some(FolderScope::Project("p-desk")))
                .unwrap()
        ),
        "scope_type=project&scope_id=p-desk"
    );
    // Unlinking removes the index unless asked to keep it.
    assert_eq!(
        query_of(&c.rag_linked_folder_delete(&k, "lf_31", false).unwrap()),
        ""
    );
    assert_eq!(
        query_of(&c.rag_linked_folder_delete(&k, "lf_31", true).unwrap()),
        "remove_index=false"
    );
    assert_eq!(
        body(
            &c.rag_linked_folder_update(
                &k,
                "lf_31",
                &LinkedFolderChange {
                    name: Some("Notes".to_owned()),
                    auto_sync: Some(true)
                }
            )
            .unwrap()
        ),
        json!({"name": "Notes", "autoSync": true})
    );
    assert_eq!(
        header(&c.rag_job_events(&k, "job_9e8d7c").unwrap(), "Accept"),
        Some("text/event-stream")
    );
}

#[test]
fn a_documents_file_opens_through_its_signed_link_without_a_key() {
    let c = client();
    let answer: FileUrl = read(200, &fixture("rag_file_url.json")).unwrap();
    let link = answer.link().unwrap();
    assert!(!format!("{link:?}").contains("4f1e9c0a7b2d"));
    let request = c.rag_document_file(&link).unwrap();
    assert_eq!(request.route, Route::RagDocumentFileSigned);
    assert_eq!(
        request.url,
        "http://127.0.0.1:8888/api/rag/documents/doc_a1/file-signed?token=1766389000..4f1e9c0a7b2d"
    );
    assert_eq!(header(&request, "Authorization"), None);
    assert!(format!("{request:?}").contains("token=(hidden)"));
    // A link to anything else is not one.
    for url in [
        "/api/rag/documents/doc_a1?token=1",
        "https://elsewhere.example/api/rag/documents/doc_a1/file-signed?token=1",
        "/api/library/items/stream?id=a&token=1",
    ] {
        let answer = FileUrl {
            url: url.to_owned(),
        };
        assert!(answer.link().is_none(), "{url}");
    }
    let stream = stream_link();
    assert!(c.rag_document_file(&stream).is_err());
    let play = c
        .library_item_stream(&stream, Some((1024, Some(2047))))
        .unwrap();
    assert_eq!(header(&play, "Range"), Some("bytes=1024-2047"));
    assert_eq!(header(&play, "Authorization"), None);
    assert!(c.library_item_stream(&link, None).is_err());
}

#[test]
fn rag_answers_read() {
    let kbs: KnowledgeBases = read(200, &fixture("rag_knowledge_bases.json")).unwrap();
    assert!(kbs.availability.rag_available);
    assert_eq!(kbs.knowledge_bases[0].indexing_count, 1);
    let none: KnowledgeBases = read(200, &fixture("rag_knowledge_bases_unavailable.json")).unwrap();
    assert!(!none.availability.rag_available);
    assert!(none.availability.rag_unavailable_reason.is_some());
    let created: KnowledgeBaseCreated = read(200, &fixture("rag_kb_created.json")).unwrap();
    assert_eq!(created.id, KB);
    let docs: Documents = read(200, &fixture("rag_documents.json")).unwrap();
    let [first, second]: [Document; 2] = docs.documents.try_into().unwrap();
    assert_eq!(
        (first.status, first.num_chunks),
        (DocumentState::Completed, 42)
    );
    assert_eq!(first.kb_name.as_deref(), Some("Contract circulars"));
    assert!(second.managed && second.status == DocumentState::Running);
    let uploaded: Uploaded = read(200, &fixture("rag_uploaded.json")).unwrap();
    assert_eq!(uploaded.job_id, "job_9e8d7c");
    let job: IndexJob = read(200, &fixture("rag_job.json")).unwrap();
    assert!((job.progress - 0.6).abs() < 1e-9);
    let found: SearchResults = read(200, &fixture("rag_search.json")).unwrap();
    assert_eq!(found.results.len(), 2);
    assert_eq!(found.results[0].page, Some(2));
    assert!(found.results[0].score > found.results[1].score);
    let folders: LinkedFolders = read(200, &fixture("rag_linked_folders.json")).unwrap();
    assert_eq!(folders.linked_folders[0].document_count, 58);
    let sync: FolderJobAnswer = read(200, &fixture("rag_folder_job.json")).unwrap();
    assert_eq!(sync.job.synced_files, 12);
    let stale: ReembedStatus = read(200, &fixture("rag_reembed.json")).unwrap();
    assert_eq!((stale.stale_documents, stale.job), (4, None));
    let started: ReembedAnswer = read(200, &fixture("rag_reembed_started.json")).unwrap();
    assert_eq!(started.job.unwrap().remaining, 4);
    let text: ExtractedText = read(200, &fixture("rag_extracted.json")).unwrap();
    assert!(text.warning.is_some() && !text.truncated);
    let ok: Done = read(200, br#"{"ok": true}"#).unwrap();
    assert!(ok.ok);
    // Linked-folder documents are the folder's to delete.
    let refused = read::<Done>(
        409,
        br#"{"detail":"Linked-folder documents are managed by folder synchronization"}"#,
    )
    .unwrap_err();
    assert!(matches!(refused, AnswerError::Refused { status: 409, .. }));
}

#[test]
fn rag_streams_end_at_done() {
    let mut reader = FrameReader::new();
    let frames = reader.feed(&fixture("rag_job_events.txt")).unwrap();
    assert!(frames.last().unwrap().is_done());
    let events: Vec<IndexEvent> = frames
        .iter()
        .filter(|f| !f.is_done())
        .map(|f| f.parse().unwrap())
        .collect();
    assert_eq!(events.len(), 4);
    assert_eq!(events[3].kind, "complete");
    assert_eq!(events[3].num_chunks, Some(42));
    let mut reader = FrameReader::new();
    let frames = reader.feed(&fixture("rag_folder_job_events.txt")).unwrap();
    let jobs: Vec<FolderJob> = frames
        .iter()
        .filter(|f| !f.is_done())
        .map(|f| f.parse().unwrap())
        .collect();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[1].kind.as_deref(), Some("complete"));
    assert_eq!(jobs[1].synced_files, 58);
}

#[test]
fn research_needs_the_plan_the_user_saw() {
    let c = client();
    let k = full_key();
    let approve = c.research_approve(&k, RUN, 2, HASH).unwrap();
    assert_eq!(body(&approve), json!({"planRevision": 2, "planHash": HASH}));
    assert!(c.research_approve(&k, RUN, 0, HASH).is_err());
    assert!(c.research_approve(&k, RUN, 2, "short").is_err());
    let edit = c.research_plan(&k, RUN, &plan(), 2).unwrap();
    assert_eq!(body(&edit)["expectedRevision"], 2);
    let empty = Plan {
        title: "x".to_owned(),
        steps: vec![],
    };
    assert!(c.research_plan(&k, RUN, &empty, 2).is_err());
    let start = c
        .research_create(
            &k,
            &ResearchRequest {
                thread_id: THREAD.to_owned(),
                user_message_id: "m-user-1".to_owned(),
                mcp_sources: vec![McpSource {
                    server_id: "docs".to_owned(),
                    tool: "search".to_owned(),
                }],
                ..ResearchRequest::default()
            },
        )
        .unwrap();
    assert_eq!(
        body(&start),
        json!({"threadId": THREAD, "userMessageId": "m-user-1", "inferenceRequest": {},
               "mcpSources": [{"serverId": "docs", "tool": "search"}]})
    );
    assert!(c.research_create(&k, &ResearchRequest::default()).is_err());
    assert_eq!(
        query_of(&c.research_active(&k, THREAD).unwrap()),
        "threadId=t-research-1"
    );
    assert_eq!(
        query_of(&c.research_cancel(&k, RUN, Some(1)).unwrap()),
        "expected_attempt=1"
    );
    let run: ResearchRun = read(200, &fixture("research_run.json")).unwrap();
    assert_eq!(run.status, RunState::AwaitingApproval);
    assert_eq!(
        (run.plan_revision, run.plan_hash.as_deref()),
        (2, Some(HASH))
    );
    assert_eq!(run.plan.unwrap().steps.len(), 2);
    let active: ActiveRuns = read(200, &fixture("research_active.json")).unwrap();
    assert!(active.has_run && active.runs.len() == 1);
    let mut reader = FrameReader::new();
    let frames = reader.feed(&fixture("research_events.txt")).unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].event.as_deref(), Some("plan.ready"));
    let ready: ResearchEvent = frames[0].parse().unwrap();
    assert_eq!(ready.run.unwrap().status, RunState::AwaitingApproval);
    let delta: ResearchEvent = frames[1].parse().unwrap();
    assert!(delta.run.is_none());
    assert_eq!(delta.rest["delta"], "Two circulars changed ");
    assert_eq!(reader.last_id(), Some(4));
}

#[test]
fn chat_requests_never_turn_studios_tools_on() {
    let c = client();
    let k = full_key();
    let mut on = Map::new();
    on.insert("toolsEnabled".to_owned(), Value::Bool(true));
    assert!(matches!(
        c.chat_settings_save(&k, &on),
        Err(BuildRefused::NotSent)
    ));
    assert!(matches!(
        c.chat_settings_compare_and_set(&k, &Map::new(), &on),
        Err(BuildRefused::NotSent)
    ));
    let mut thread = thread();
    thread.settings = Some(on.clone());
    assert!(matches!(
        c.chat_thread_save(&k, &thread),
        Err(BuildRefused::NotSent)
    ));
    let change = ThreadChange {
        settings_patch: Some(on),
        ..ThreadChange::default()
    };
    assert!(matches!(
        c.chat_thread_update(&k, THREAD, &change),
        Err(BuildRefused::NotSent)
    ));
    let mut off = Map::new();
    off.insert("toolsEnabled".to_owned(), Value::Bool(false));
    assert!(c.chat_settings_save(&k, &off).is_ok());
}

#[test]
fn chat_requests_carry_what_studio_reads() {
    let c = client();
    let k = full_key();
    let filter = ThreadFilter {
        model_type: Some(ModelType::Base),
        project_id: Some("p-desk"),
        without_archived: true,
        ..ThreadFilter::default()
    };
    assert_eq!(
        query_of(&c.chat_threads(&k, filter).unwrap()),
        "model_type=base&project_id=p-desk&include_archived=false"
    );
    let unfile = ThreadChange {
        project_id: Some(None),
        ..ThreadChange::default()
    };
    assert_eq!(
        body(&c.chat_thread_update(&k, THREAD, &unfile).unwrap()),
        json!({"projectId": null})
    );
    let ids = vec!["a".to_owned(), "b".to_owned()];
    assert_eq!(
        query_of(&c.chat_revision(&k, &ids).unwrap()),
        "threadId=a&threadId=b"
    );
    assert!(c.chat_revision(&k, &vec!["x".to_owned(); 51]).is_err());
    assert_eq!(
        query_of(&c.chat_sidebar_thread_rows(&k, &ids).unwrap()),
        "thread_ids=a&thread_ids=b"
    );
    assert!(
        c.chat_pins_migrate(&k, &["a".to_owned(), "a".to_owned()])
            .is_err()
    );
    let mut other = message();
    other.thread_id = "t-other".to_owned();
    assert!(c.chat_messages_save(&k, THREAD, &[other], false).is_err());
    let save = c.chat_message_save(&k, &message()).unwrap();
    assert_eq!(
        path_of(&save),
        "/api/chat/threads/t-research-1/messages/m-user-1"
    );
    let fork = c
        .chat_thread_fork(&k, THREAD, None, "t-fork-1", 1_766_388_700_000)
        .unwrap();
    assert_eq!(
        body(&fork),
        json!({"messageId": null, "newThreadId": "t-fork-1", "createdAt": 1_766_388_700_000_u64})
    );
    assert_eq!(
        query_of(&c.chat_memory_context(&k, THREAD, None).unwrap()),
        "thread_id=t-research-1"
    );
    assert_eq!(query_of(&c.chat_export(&k, true).unwrap()), "archived=true");
    assert_eq!(
        query_of(&c.chat_project_delete(&k, "p-desk", true).unwrap()),
        "delete_files=true"
    );
    assert!(
        c.chat_project_update(
            &k,
            "p-desk",
            &ProjectChange {
                memory_mode: Some("all".to_owned()),
                ..ProjectChange::default()
            }
        )
        .is_err()
    );
    assert!(c.chat_attachments(&k, 101, 0).is_err());
    let pdf = c
        .chat_pdf(
            &k,
            &PdfRequest {
                model: None,
                title: String::new(),
                html: "<p>x</p>".to_owned(),
            },
        )
        .unwrap();
    assert_eq!(header(&pdf, "Accept"), Some("application/pdf"));
    assert!(
        c.chat_thread_rewind(&k, THREAD, &Rewind::default())
            .is_err()
    );
    // A project's record never carries a folder: the folder is linked only
    // in Unsloth's desktop app.
    let projects: ProjectList = read(200, &fixture("chat_projects.json")).unwrap();
    let saved = body(&c.chat_project_save(&k, &projects.projects[0]).unwrap());
    assert!(saved.get("workingFolder").is_none());
    assert_eq!(saved["memoryMode"], "project_only");
}

#[test]
fn chat_answers_read() {
    let list: ThreadList = read(200, &fixture("chat_threads.json")).unwrap();
    assert!(list.thread_patch_guards);
    assert_eq!(list.threads[0].model_type, ModelType::Base);
    let messages: MessageList = read(200, &fixture("chat_messages.json")).unwrap();
    assert_eq!(
        messages.messages[1].text(),
        "Two circulars changed the expiry day."
    );
    let settings: Settings = read(200, &fixture("chat_settings.json")).unwrap();
    assert_eq!(settings.settings["toolsEnabled"], false);
    assert_eq!(settings.applied, None);
    let cas: Settings = read(200, &fixture("chat_settings_cas.json")).unwrap();
    assert_eq!(cas.applied, Some(true));
    let export: Export = read(200, &fixture("chat_export.json")).unwrap();
    assert_eq!(
        (export.version, export.thread_count, export.messages.len()),
        (1, 1, 2)
    );
    let rows: Rows = read(200, &fixture("chat_rows.json")).unwrap();
    assert_eq!((rows.total, rows.has_more), (1, false));
    let revision: Revision = read(200, &fixture("chat_revision.json")).unwrap();
    assert_eq!(revision.threads[THREAD], 12);
    let page: AttachmentPage = read(200, &fixture("chat_attachments.json")).unwrap();
    assert_eq!(page.next_offset, None);
    assert_eq!(page.attachments[0].size_bytes, Some(184_220));
    let forked: Forked = read(200, &fixture("chat_forked.json")).unwrap();
    assert_eq!(forked.thread.forked_from_thread_id.as_deref(), Some(THREAD));
}

#[test]
fn library_requests_and_answers() {
    let c = client();
    let k = full_key();
    let library: Library = read(200, &fixture("library.json")).unwrap();
    assert_eq!(library.items.len(), 2);
    assert!(library.items[0].favorite);
    // A key sees a model folder as a handle.
    assert!(library.items[1].id.starts_with("ref:"));
    assert_eq!(library.folders[0].name, "Reviews");
    let locations: Locations = read(200, &fixture("library_locations.json")).unwrap();
    assert_eq!(locations.locations[0].path, "");
    let ids: UploadIds = read(200, &fixture("library_uploaded.json")).unwrap();
    assert_eq!(ids.ids.len(), 2);
    let download = c.library_item_download(&k, "upload:9c1d").unwrap();
    assert_eq!(query_of(&download), "id=upload%3A9c1d");
    let head = c.library_item_download_head(&k, "upload:9c1d").unwrap();
    assert_eq!(head.method, Method::Head);
    let out = ItemChange {
        id: "upload:9c1d".to_owned(),
        folder_id: Some(None),
        ..ItemChange::default()
    };
    assert_eq!(
        body(&c.library_item_update(&k, &out).unwrap()),
        json!({"id": "upload:9c1d", "folderId": null})
    );
    let upload = c
        .library_upload(
            &k,
            &[("a.md", b"# A".as_slice()), ("b.md", b"# B".as_slice())],
            None,
        )
        .unwrap();
    assert_eq!(body_text(&upload).matches("name=\"files\"").count(), 2);
    assert!(c.library_upload(&k, &[], None).is_err());
    assert!(c.library_folder_create(&k, " ", None).is_err());
    assert_eq!(
        body(&c.library_upload_text(&k, "9c1d", "# Week").unwrap()),
        json!({"text": "# Week", "encoding": "utf-8"})
    );
}

#[test]
fn prompts_and_skills() {
    let c = client();
    let k = full_key();
    assert_eq!(
        read::<PromptEntries>(200, &fixture("prompt_entries.json"))
            .unwrap()
            .entries
            .len(),
        1
    );
    let skills: Vec<Skill> = read(200, &fixture("skills.json")).unwrap();
    assert!(!skills[0].enabled);
    let one: Skill = read(200, &fixture("skill.json")).unwrap();
    assert!(one.instructions.is_some());
    let imported: SkillImport = read(200, &fixture("skill_import.json")).unwrap();
    assert_eq!((imported.imported.len(), imported.failed.len()), (1, 1));
    let save = c.prompt_entry_save(&k, &entry()).unwrap();
    assert_eq!(path_of(&save), "/api/prompts/entries/pe-review");
    let mut long = entry();
    long.text = "x".repeat(100_001);
    assert!(c.prompt_entry_save(&k, &long).is_err());
    assert_eq!(
        body(&c.skills_enable_all(&k, None).unwrap()),
        json!({"enabled": null})
    );
    for bad in ["PDF", "a/b", "", "a b"] {
        assert!(c.skill(&k, bad).is_err(), "{bad}");
    }
    assert!(c.skill_import(&k, "notes.txt", b"not a zip").is_err());
}
