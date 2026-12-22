# Studio contract fixtures

These answers are written by hand from the response models and route code of
Unsloth at the pinned commit (`pin::UNSLOTH_COMMIT`, `01bb3ee8`, Studio
release `v0.1.940-beta`, package 2026.12.14), not
recorded from a running Studio. Ids, times, model names and figures are made
up; the field names, types and fixed texts follow the source:

| Fixture | Source at the pinned commit |
| --- | --- |
| `liveness.json` | `studio/backend/main.py`, `GET /api/liveness` |
| `liveness_other.json` | another program on the port (not Studio) |
| `health.json` | `studio/backend/main.py`, `GET /api/health` |
| `models.json` | `studio/backend/routes/inference.py`, `GET /models` under `/v1` |
| `chat_completion.json` | `studio/backend/models/inference.py`, `ChatCompletion` |
| `chat_stream.txt` | `ChatCompletionChunk` frames and the `data: [DONE]` end |
| `load.json` | `LoadResponse` |
| `inference_status.json` | `InferenceStatusResponse` |
| `train_start.json`, `train_start_refused.json` | `studio/backend/models/training.py`, `TrainingJobResponse`, with the messages `studio/backend/routes/training.py` sends |
| `train_status.json` | `TrainingStatus` |
| `train_start_busy.json` | the 409 `studio/backend/routes/training.py` sends an API-key start while a chat answer is being written |
| `train_start_request.json`, `train_start_request_missing.json` | `TrainingStartRequestStatus` from `GET /api/train/start-requests/{start_request_id}`, and its 404 |
| `train_acknowledged.json`, `train_acknowledge_early.json` | `POST /api/train/start-requests/{start_request_id}/acknowledge`'s answer, and its 409 while still pending |
| `train_metrics.json`, `train_metrics_superseded.json` | `studio/backend/models/responses.py`, `TrainingMetricsResponse`, and the 409 for a superseded job |
| `train_progress.txt` | the `POST /api/train/progress` stream: `retry`, then `id`/`event`/`data` frames of `TrainingProgress` (`progress`, `heartbeat`, `complete`) |
| `train_progress_busy.txt` | its `busy` frame for a run of another account |
| `train_stop.json`, `train_stop_idle.json` | `TrainingStopResponse` with the two messages `POST /api/train/stop` sends |
| `train_hardware.json`, `train_hardware_none.json` | `studio/backend/utils/hardware/hardware.py`, `_gpu_utilization_payload`, from `GET /api/train/hardware` with one GPU and with none |
| `train_runs.json` | `TrainingRunListResponse` from `studio/backend/routes/training_history.py`, `GET /api/train/runs` |
| `dataset_uploaded.json`, `dataset_unsupported.json` | `studio/backend/hub/schemas/datasets.py`, `UploadDatasetResponse`, from `POST /api/hub/datasets/upload`, and its 400 for a file type it does not take |
| `error_unauthorized.json`, `error_validation.json` | FastAPI's `{"detail": ...}` error bodies |
| `train_status_drafter.json`, `train_status_unknown_phase.json` | newer Studio (below): the `training_drafter` phase, and a phase and start state this client does not know, which must still read |
| `train_start_gpu_busy.json` | newer Studio: a start refused with HTTP 200 and `status: "error"` |
| `load_deferred_error.json` | newer Studio: a load that failed after the 200 was sent, padded with spaces, `{"_deferred_error": {...}}` |

## Decision API and keys

The Decision API, its settings and the two kinds of key were first written
from Unsloth's source at `bb96b826`, 25 commits after the pin, then checked
against the pin itself, where none of their files differ
(`studio/backend/routes/systemone.py`, `routes/settings.py`,
`utils/systemone_settings.py`, `core/systemone/catalog.py`,
`core/systemone/laya_runtime.py`, `routes/auth.py`, `models/auth.py`). The
check corrected two things: every Decision API refusal is
`{"detail": {"error_type", "message"}}` (made by `_error` in
`routes/systemone.py`), and a key's `id` is a number. A field Studio does not
take is a 400 `api_usage_error` there, not a 422. The messages of runtime
refusals carry the model's name, which is made up here. Check them against a
real Studio before the order path relies on them.

| Fixture | What it stands for |
| --- | --- |
| `decision_answer.json`, `decision_answer_other_model.json` | `POST /v1/systemone`: FlintTrade's three A/B questions answered, and the same answer naming another model |
| `decision_answer_kinds.json` | a `noul`, a `score` and an answer type this client does not know |
| `decision_too_long.json`, `decision_question_too_long.json` | its 422s: a state longer than the window, and a question longer than 20,000 characters |
| `decision_unknown_field.json` | its 400 for a field Studio does not take |
| `decision_loading.json`, `decision_unavailable.json`, `decision_gpu_busy.json`, `decision_overloaded.json` | its 503 `model_loading` and `model_unavailable`, 409 `gpu_busy` and 529 |
| `decision_off.json`, `decision_unknown_model.json` | its 404 while the Decision API is off, and 400 for a name Studio does not know |
| `decision_settings.json`, `decision_settings_off.json`, `decision_settings_changed.json` | `GET /api/settings/systemone` with Studio's catalog, two fine-tunes and a kind this client does not know; turned off; and the 409 for a change made meanwhile |
| `decision_resolve.json`, `decision_connections.json` | `GET .../resolve` and `GET .../connections` |
| `key_created.json`, `key_created_full.json` | `POST /api/auth/api-keys`: an inference-only key, and a full one the order path refuses |
| `account.json`, `account_inference_key.json` | `GET /api/auth/account` for the owner's key, and its 403 for an inference-only key (`INFERENCE_ONLY_KEY_DETAIL` in `auth/authentication.py`) |

## Connection, version and the computer

Written from the pin for `tests/connection.rs`:

| Fixture | Source at the pinned commit |
| --- | --- |
| `health.json`, `health_keyed.json`, `health_detecting.json` | `main.py`, `GET /api/health`: without a key; with a key (versions, device type, tools); with a key while the hardware is still being detected |
| `version.json` | `routes/llama_compat.py`, `GET /version` |
| `capabilities.json` | `routes/unsloth_instance.py` and `core/inference/remote_unsloth.py`, `build_handshake` |
| `auth_status.json` | `routes/auth.py`, `GET /api/auth/status`, `AuthStatusResponse` |
| `api_keys.json`, `api_key_updated.json`, `api_key_revoked.json`, `api_key_missing.json` | `ApiKeyListResponse`, `ApiKeyResponse`, `DELETE /api/auth/api-keys/{id}` and its 404 |
| `model_access.json` | `POST /api/auth/model-access` |
| `error_bad_key.json`, `error_placeholder_key.json`, `error_inference_only.json`, `error_not_owner.json`, `error_password_change.json` | the fixed texts in `auth/authentication.py` and `auth/policy.py` |
| `error_openai.json`, `error_openai_validation.json`, `error_anthropic.json` | `utils/api_errors.py`: the `/v1` envelopes, and a refused body on `/v1` (400 with `param`) |
| `system.json`, `system_cpu.json`, `system_vram_unknown.json` | `main.py`, `GET /api/system`: an 8 GB card, no card (disk unread, so zeros), and a card whose memory Studio cannot read |
| `system_disk.json`, `system_disk_unknown.json` | `GET /api/system/disk` with a key (path redacted), and the nulls when it cannot tell |
| `gpu_visibility.json` | `GET /api/system/gpu-visibility`, `utils/hardware/nvidia.py` |
| `system_hardware.json` | `GET /api/system/hardware?include_details=true` |
| `system_live.json`, `system_live_first.json` | `routes/system_live.py`, `build_reading`: with rates, and the first reading |
| `update_status.json`, `update_status_offline.json`, `install_source.json` | `utils/update_status.py` |
| `release_notes.json`, `release_notes_bad_version.json` | `utils/release_notes.py`, `_notes_response`, and the route's 422 |
| `transport_capabilities.json` | `hub/schemas/downloads.py`, `TransportCapabilities` |

## Models and chat

The third coverage PR's answers, from the pin's schemas and route code
(`studio/backend` at `01bb3ee8`). A key's answers have folder paths empty
and `ref:` handles in place of model paths, as `hub/utils/host_paths.py`
redacts them.

| Fixture | Source at the pinned commit |
| --- | --- |
| `hub_local.json` | `hub/schemas/inventory.py`, `LocalModelListResponse`, from `GET /api/hub/local` with a key |
| `hub_gguf_variants.json`, `models_gguf_variants.json` | `GgufVariantsResponse` in `hub/schemas/inventory.py` and the older one in `models/models.py` (with `context_length`) |
| `hub_cached_gguf.json` | `CachedGgufResponse`, with `scan_confirmed` false |
| `hub_download_started.json`, `hub_download_not_accepted.json` | `hub/schemas/downloads.py`, `DownloadStartResponse`: started, and a 202 that started nothing |
| `hub_download_status.json`, `hub_download_status_new.json` | `DownloadJobStatus`, and a state this client does not know |
| `hub_download_cancel.json` | `CancelDownloadResponse` |
| `hub_download_progress.json`, `hub_download_progress_unmeasured.json` | `DownloadProgressResponse`, measured and not |
| `hub_active_downloads.json` | `ActiveDownloadsResponse` |
| `hub_delete_impact.json`, `hub_deleted.json` | `DeleteImpactResponse`, `DeleteCachedModelResponse` |
| `hub_scan_folder.json` | `ScanFolderInfo`, path emptied for a key |
| `hub_token_rate_limited.json` | `hub/routes/token.py`, `HfTokenValidationResponse` |
| `kv_cache_estimate.json`, `kv_cache_estimate_unknown.json` | `routes/models.py`, `GET /api/models/kv-cache-estimate`: a 4B Q4_K_M at 16k context, and the all-null answer for a model it cannot size |
| `model_config.json` | `GET /api/models/config/{model_name}` |
| `chat_template.json` | `picker/schemas.py`, `ModelTemplateResponse` |
| `engines.json` | `core/inference/engine_install.py`, `status()`, from `GET /api/engines` |
| `llama_update_status.json`, `llama_update_refused.json`, `llama_backend.json` | `routes/llama.py`: `LlamaUpdateStatusResponse`, `LlamaUpdateActionResponse` (`started` false), `LlamaBackendStatusResponse` |
| `load_progress.json`, `validate.json`, `estimate_memory.json`, `estimate_memory_not_downloaded.json` | `models/inference.py`: `LoadProgressResponse`, `ValidateModelResponse`, `EstimateMemoryResponse` |
| `loaded_models.json`, `active_generations.json`, `cancelled.json`, `cancel_state.json`, `sampling_defaults.json` | `routes/inference.py`: `loaded_inference_models`, `get_active_generations`, `cancel_inference`, `_cancel_id_state`, `get_sampling_defaults` |
| `completion_logprobs.json` | `POST /v1/completions` passed to llama-server, with `logprobs` in the `content` form Studio's own MLX path also writes |
| `embeddings.json`, `token_count.json` | `openai_embeddings`; `_count_response` with `reserve_output_tokens` |
| `tokenize.json`, `detokenize.json`, `props.json`, `managed_load.json` | `routes/llama_compat.py`: llama-server's answers passed through, and `{success, model}` |
| `messages_answer.json`, `messages_count.json`, `responses_answer.json` | the Anthropic and Responses answers of `anthropic_messages`, `anthropic_count_tokens` and `openai_responses` |

## Training and export

Written from `studio/backend` at the pin: `models/training.py`,
`routes/training.py`, `routes/training_history.py`,
`core/training/parallel_plan.py`, `core/training/token_preview_worker.py`,
`routes/preview.py`, `hub/schemas/datasets.py`, `hub/schemas/downloads.py`,
`routes/datasets.py`, `models/export.py`, `routes/export.py`,
`models/models.py` and `routes/openai_fine_tuning.py`. Folder fields that
Studio hides from a key are `ref:` handles here; the dataset, export and
checkpoint routes, which Studio does not hide, carry made-up real paths. The
preview key is a made-up 64-digit HMAC.

| Fixture | Source at the pinned commit |
| --- | --- |
| `train_run_detail.json`, `train_run_decision.json`, `train_run_renamed.json`, `train_run_deleted.json` | `TrainingRunDetailResponse` (a stopped LoRA run that can resume and has a preview, and a decision run), `TrainingRunSummary`, `TrainingRunDeleteResponse` with the files kept for a resumed run |
| `train_reset.json`, `train_reset_running.json` | `POST /api/train/reset`'s answer, and its 409 while a run goes |
| `train_offload.json`, `train_offload_off.json` | `GET /api/train/offload` with and without offloading |
| `train_drafter.json` | `drafter_capability` in `core/training/drafter.py` |
| `train_parallel_capabilities.json`, `train_parallel_plan.json` | `parallel_plan.capabilities` and `plan_for_request` with a refused mode answered in `error` (one RTX 3070 on Windows) |
| `train_hardware_visible.json` | `get_visible_gpu_utilization` in `utils/hardware/nvidia.py` |
| `train_token_preview.json` | the worker's answer: `[id, text, trained]` tokens |
| `train_start_cancelled.json` | `TrainingStartRequestStatus` from the cancel route |
| `preview_models.json`, `preview_missing.json` | `_models_response`, and the 404 every failed preview check gives |
| `datasets_local.json`, `datasets_local_old.json`, `datasets_cached.json` | `LocalDatasetsResponse` (an upload and a recipe dataset), the older route's recipe-only list, `CachedDatasetsResponse` |
| `dataset_check_format.json`, `dataset_ai_assist.json`, `dataset_options.json` | `CheckFormatResponse`, `AiAssistMappingResponse` with `success` false, `LocalDatasetOptionsResponse` |
| `dataset_download_started.json`, `dataset_cancel.json`, `dataset_upload_deleted.json`, `dataset_cached_deleted.json` | `DatasetDownloadStartResponse`, `CancelDatasetDownloadResponse`, `delete_uploaded_dataset_response`, `DeleteCachedDatasetResponse` |
| `export_run.json`, `export_status.json`, `export_status_running.json` | `ExportRunStatus`, `ExportStatusResponse` after a run and during one (with a field this client does not know) |
| `export_answer.json`, `export_cancelled.json`, `export_failed.json`, `export_push_without_token.json` | `ExportOperationResponse`, and the 400s for a failed export and a push by a key without a token |
| `export_decision_info.json`, `export_moe_info.json`, `export_compressor_probe.json`, `export_logs.json` | `ExportDecisionInfoResponse` for a Laya run, `MoeInfoResponse` of a dense model, `LlmCompressorExportProbeResponse`, `GET /api/export/logs` |
| `export_logs_stream.txt` | the `POST /api/export/logs/stream` frames: `retry`, `log` with the line's number as id, `heartbeat`, `complete` |
| `models_checkpoints.json` | `CheckpointListResponse` from `GET /api/models/checkpoints` |
| `ft_file.json`, `ft_files.json`, `ft_job.json`, `ft_jobs.json`, `ft_events.json`, `ft_checkpoints.json`, `ft_pause_refused.json` | `_file_object`, `_paged`, `_job_object` (a finished and a queued job), `_events`, `_checkpoints`, and the OpenAI-envelope 400 pause and resume always give |

## Data and RAG

The fifth coverage PR's fixtures (`tests/data_rag.rs`) were written from
`routes/data_recipe/` (`jobs.py`, `library.py`, `seed.py`, `validate.py`,
`mcp.py`), `models/data_recipe.py`, `core/data_recipe/jobs/manager.py` and
`types.py`, `routes/rag.py` and `core/rag/ingestion.py`,
`routes/research_runs.py` and `storage/research_runs_db.py`,
`routes/chat_history.py`, `routes/sidebar_sections.py`,
`routes/chat_export.py`, `routes/library.py` with `core/library.py` and
`storage/library_db.py`, `routes/prompts.py` and `routes/skills.py`. Model
folders a key sees are `ref:` handles, storage paths are empty, and the signed
tokens of a document link and a media link are made up in Studio's shapes
(`expiry..mac` for the owner's document, `v1.owner.mac` for media).

| Fixture | Source at the pinned commit |
| --- | --- |
| `recipe_job_created.json`, `recipe_job_running.json` | `JobCreateResponse`, and the 409 while another job runs |
| `recipe_job_status.json`, `recipe_job_done.json`, `recipe_job_busy.json` | `get_status` while generating and after a full run, and the `busy` that `job_read` answers for another account's job |
| `recipe_rows.json`, `recipe_validate.json`, `recipe_download_url.json`, `recipe_published.json` | `GET .../dataset`'s page, `ValidateResponse` with one error, the download link's `{path, filename}`, `PublishDatasetResponse` |
| `recipe_list.json`, `recipe_executions.json`, `recipe_imported.json` | `RecipeRecord` list, run records as the editor writes them, `import_legacy`'s counts |
| `recipe_mcp_tools.json`, `recipe_seed_inspect.json`, `recipe_github_token.json`, `recipe_seed_block_deleted.json` | `McpToolsListResponse` with one server failing, `SeedInspectResponse`, the env-token answer, the block delete |
| `recipe_document_uploaded.json`, `recipe_document_failed.json` | `UnstructuredFileUploadResponse`, and its 200 with `status: "error"` |
| `recipe_events.txt` | `Subscription.format_sse`: `id`/`event`/`data` frames and a `: keepalive` comment |
| `rag_knowledge_bases.json`, `rag_knowledge_bases_unavailable.json`, `rag_kb_created.json` | the knowledge-base list with `_availability`, the list where the vector index cannot load, the create answer |
| `rag_documents.json`, `rag_uploaded.json`, `rag_job.json` | `_doc_view` with the all-documents fields (one linked-folder document), an upload's answer, `job_status` |
| `rag_search.json`, `rag_linked_folders.json`, `rag_folder_job.json`, `rag_reembed.json`, `rag_reembed_started.json` | `search`'s results, `_folder_view`, `_folder_job_view`, `reembed_status`, `_reembed_view` |
| `rag_file_url.json`, `rag_extracted.json` | `document_file_url`'s signed path, `extract_text` with a warning |
| `rag_job_events.txt`, `rag_folder_job_events.txt` | the `data:` frames of `job_events` and `folder_job_events`, each ending `data: [DONE]` |
| `research_run.json`, `research_active.json`, `research_events.txt` | `_row_to_run` with steps and sources awaiting approval, `active_research_runs`, `research_events` frames (`plan.ready` with the run, `report.updated` without) |
| `chat_threads.json`, `chat_messages.json`, `chat_threads_deleted.json`, `chat_forked.json` | `ChatThreadListResponse`, `ChatMessageListResponse`, `delete_threads`' answer, `ChatForkResponse` |
| `chat_projects.json`, `chat_settings.json`, `chat_settings_cas.json`, `chat_export.json` | `ChatProjectListResponse`, `ChatSettingsResponse`, `ConditionalChatSettingsResponse`, `ChatExportResponse` |
| `chat_rows.json`, `chat_revision.json`, `chat_attachments.json` | `ChatSidebarRowsResponse`, `ChatHistoryRevisionResponse`, `list_attachments` |
| `library.json`, `library_locations.json`, `library_stream_url.json`, `library_uploaded.json` | `get_library` as a key sees it, `get_locations`, `get_item_stream_url`, `upload_files` |
| `prompt_entries.json`, `prompt_lists.json`, `skills.json`, `skill.json`, `skill_import.json` | the prompt lists, `SkillRecord`, `SkillManifest`, `SkillImportResult` |

## Media

The sixth coverage PR's fixtures (`tests/media.rs`) were written from
`routes/inference.py` (the `/audio`, `/images` and `/search-images` routes),
`routes/video.py`, `routes/video_restyle.py`, `routes/whisper.py`,
`routes/youtube.py`, the media parts of `routes/settings.py`,
`routes/models.py` and `routes/training.py`, `routes/export.py`, the
response models in `models/inference.py`, `models/training.py` and
`models/export.py`, and `core/inference/stt_sidecar.py`,
`stt_capabilities.py`, `transcript_gallery.py`, `transcript_stream.py` and
`video_restyle.py`. Paths a key sees are empty, and the signed audio token is
made up in Studio's `target.expiry.mac` shape.

| Fixture | Source at the pinned commit |
| --- | --- |
| `stt_status.json`, `stt_capabilities.json`, `stt_loaded.json`, `stt_unloaded.json`, `stt_download.json`, `stt_validated.json` | `stt_status` with its four engines, `capabilities_for`, the load and unload answers, `download_status` with the download's id, `validate_remote_model` |
| `transcription.json`, `transcript_stream.ndjson`, `openai_transcription.json` | the sidecar's `transcribe` result, `stream_transcript`'s lines (`progress`, `heartbeat`, `complete` with the saved row), the `verbose_json` form |
| `transcripts.json`, `transcript.json` | `list_transcripts` with its cursor, one transcript with segments |
| `audio_gallery.json`, `audio_signed_url.json`, `audio_input.json`, `input_transcript.json`, `voices.json` | `AudioGalleryListResponse`, the signed-url answer, `AudioInputRecord`, `AudioInputTranscript`, `AudioVoiceListResponse` |
| `audio_run.json`, `spoken_reply.json`, `audio_analysis.json`, `audio_catalog.json` | `AudioRunResponse` with an ignored option, `/audio/generate`'s chat-style answer, `AudioAnalyzeResponse`, `AudioCatalogResponse` |
| `whisper_update.json`, `youtube_transcript.json` | `WhisperUpdateStatusResponse`, `TranscriptResponse` |
| `image_status.json`, `image_load_progress.json`, `download_plan.json`, `media_unloaded.json` | `DiffusionStatusResponse` (a few of its fields), `DiffusionLoadProgressResponse`, `DiffusionDownloadPlanResponse`, `MediaUnloadOutcome` |
| `image_generated.json`, `image_gallery.json`, `generate_progress.json`, `openai_images.json`, `image_info.json`, `image_queue.json`, `helper_status.json` | `DiffusionGenerateResponse`, `GalleryListResponse`, `DiffusionGenerateProgressResponse`, `ImageGenerationResponse`, `DiffusionInferenceInfoResponse`, `ImageQueueResponse`, a helper model's status |
| `diffusion_loras.json`, `diffusion_controlnets.json`, `diffusion_embeddings.json` | the three `/api/models/diffusion-*` lists |
| `chat_background.json`, `chat_image_swap.json`, `accelerator_fallback.json`, `image_presets.json`, `video_presets.json` | `ChatBackgroundResponse`, `ChatImageSwapSettingResponse`, `DiffusionAcceleratorFallbackResponse`, `ImageGenerationPresetSettings`, `VideoGenerationPresetSettings` |
| `diffusion_status.json`, `diffusion_runs.json`, `diffusion_run.json`, `diffusion_dataset.json`, `dataset_examples.json`, `dataset_images.json`, `diffusion_info.json`, `diffusion_exported.json` | `DiffusionTrainingStatusResponse`, `DiffusionTrainingRunsResponse`, `DiffusionTrainingRunDetail`, `DiffusionDatasetUploadResponse`, `DiffusionDatasetExamplesResponse`, `DiffusionDatasetImagesResponse`, `DiffusionTrainingInfoResponse`, `ExportOperationResponse` |
| `video_gallery.json`, `video_started.json`, `video_queue.json`, `video_progress.json`, `video_load_progress.json` | `VideoGalleryListResponse`, `VideoGenerateResponse` (queued), `VideoQueueResponse`, `VideoGenerateProgressResponse` (finished), `VideoLoadProgressResponse` |
| `video_job.json`, `video_jobs.json`, `video_job_deleted.json` | `VideoJob`, `VideoJobListResponse`, `VideoJobDeleteResponse` |
| `restyle_status.json`, `restyle_preview.json`, `restyle_progress.json` | `availability` as a key sees it, `preview`, the runner's `progress` |

## Everything else: settings

The seventh coverage PR's settings fixtures (`tests/settings.rs`) were
written from `routes/settings.py` and the helpers its answers come from
(`core/chat_memory.py` for learned memory, `utils/coding_agents.py`). Paths
are made up as a Windows owner's would be.

| Fixture | Source at the pinned commit |
| --- | --- |
| `settings_training_presets.json`, `settings_saved.json`, `settings_deleted.json` | `TrainingPresetSettings`, `{"saved": true}`, `delete_custom_generation_preset`'s `{"deleted": true}` |
| `settings_hf_cache.json`, `settings_projects_home.json`, `settings_caches.json`, `settings_llama_cpp_path.json` | `HuggingFaceCacheResponse`, `ProjectsHomeResponse`, `CacheInventoryResponse`, `LlamaCppPathResponse` |
| `settings_multi_model.json`, `settings_upload_limit.json`, `settings_first_token_timeout.json`, `settings_tool_result_limit.json` | `MultiModelResponse`, `UploadLimitResponse`, `FirstTokenTimeoutResponse`, `ToolResultLimitResponse` |
| `settings_ml_warmup.json`, `settings_helper_precache.json`, `settings_developer_mode.json` | `MlWarmupResponse`, `HelperPrecacheResponse`, `DeveloperModeResponse` |
| `settings_download_transport.json`, `settings_download_speed_limit.json`, `settings_hub.json`, `settings_xet_notice.json`, `settings_igpu_notice.json` | `DownloadTransportResponse`, `DownloadSpeedLimitResponse`, `HubSettingsResponse`, `XetNoticeResponse`, `IgpuCarveoutNoticeStateResponse` |
| `settings_chat_preferences.json`, `settings_model_memory.json`, `settings_last_local_model.json`, `settings_pinned_models.json`, `settings_vram_budget.json`, `settings_coding_agents.json` | `ChatPreferencesResponse`, `ModelMemoryResponse`, `LastLocalModelResponse`, `PinnedModelsResponse`, `VramBudgetResponse`, `CodingAgentsResponse` with `CODING_AGENTS` |
| `settings_auto_switch.json`, `settings_model_aliases.json`, `settings_load_overrides.json`, `settings_sampling_defaults.json` | `OpenAIAutoSwitchResponse`, `ModelAliasesResponse`, `ModelOverridesResponse`, `ModelSamplingDefaultsResponse` |
| `settings_embedding_model.json`, `settings_embedding_plan.json`, `settings_stt_device.json` | `EmbeddingModelResponse`, `EmbeddingModelResolveResponse`, `SttDeviceResponse` |
| `settings_rotated.json`, `settings_preview_sharing.json`, `settings_managed_provider_urls.json`, `settings_current_date_prompt.json`, `settings_chat_memory.json` | `PreviewLinkRotateResponse`, `PreviewSharingResponse`, `ManagedProviderUrlsResponse`, `CurrentDatePromptResponse`, `ChatMemoryResponse` |
| `settings_personalization.json`, `settings_client_preferences.json`, `settings_onboarding.json`, `settings_chat_background.json`, `settings_translate_history.json` | `PersonalizationResponse`, `ClientPreferencesResponse`, `OnboardingResponse`, `ChatBackgroundResponse`, `TranslateHistoryResponse` |
| `settings_sandbox.json`, `settings_sandbox_job.json`, `settings_learned_memory.json` | `SandboxStatusResponse` on Windows without the sandbox, `SandboxSetupJob` while idle, `get_learned_memory` (`chat_memory.read` with the switches) |

## Everything else: the rest

The rest of the seventh coverage PR's fixtures (`tests/rest.rs`) were written
from `routes/mcp_servers.py` with `models/mcp_servers.py`,
`routes/external_import.py`, `routes/providers.py` with
`models/providers.py`, `routes/scheduled_tasks.py`,
`routes/profile_stats.py`, `routes/sandbox_capability.py`,
`routes/preview.py`, `routes/characters.py` with `storage/characters_db.py`
and `core/characters/assistants.py`, `routes/computer_use.py` and
`routes/browser.py`. Tokens in them (`mcpbearersecret77`,
`mcpquerysecret42`, `setupquerysecret`, `pvkeysecret0001`) are made up, so
the tests can show that none of them ever prints.

| Fixture | Source at the pinned commit |
| --- | --- |
| `mcp_servers.json`, `mcp_server.json`, `mcp_probe.json`, `mcp_import.json` | `McpServerResponse` with a bearer header and a token in the query, `McpServerProbeResult` waiting for a sign-in, `McpServerImportResult` |
| `mcp_local.json`, `mcp_local_scan.json`, `mcp_builtins.json`, `mcp_connectors.json`, `mcp_auth_state.json` | the empty lists a key gets, `McpBuiltinResponse` as a key sees it, `McpConnectorResponse`, `McpAuthState` |
| `mcp_oauth_pending.json`, `mcp_oauth_flow.json`, `mcp_research_tools.json`, `mcp_tools.json`, `mcp_ui_resource.json`, `mcp_ui_tool_result.json` | `McpOauthSignin`, `McpOAuthFlowResponse`, `list_research_search_tools`, `list_mcp_server_tools` with `_tool_summary`, `McpUiResourceResponse`, `McpUiToolCallResult` |
| `import_overview.json`, `import_result.json`, `import_candidates.json`, `import_status.json`, `import_projects.json`, `import_source_state.json`, `import_setup.json` | `ImportOverview`, `ExternalImportResult`, `UnslothInstall`, `ExternalImportStatus`, `SourceProjectPreview`, `ImportSourceState`, `SetupPreview` |
| `providers.json`, `provider_registry.json`, `provider_models.json`, `provider_capabilities.json` | `ProviderResponse` as a key sees it (empty extra headers), `ProviderRegistryEntry`, `ProviderModelInfo`, `ProviderModelCapabilityInfo` |
| `provider_catalog.json`, `provider_public_key.json`, `provider_test.json`, `provider_served_window.json`, `provider_pricing.json` | `ModelCatalogResponse`, `get_public_key`, `ProviderTestResult` failing with 200, `load_served_window`, a cut-down `pricing_snapshot` |
| `scheduled_tasks.json`, `scheduled_task.json`, `scheduled_runs.json`, `profile_stats.json`, `sandbox_capability.json`, `previews.json` | `ScheduledTaskList`, `ScheduledTask`, `ScheduledTaskActivity` with `FinishedScheduledTaskRun`, a cut-down `compute_profile_stats`, `SandboxCapabilityResponse`, `list_previews` with sharing on |
| `characters.json`, `character.json`, `assistant_templates.json`, `character_chat_index.json`, `character_scene.json`, `character_chat.json` | `_without_card` over `_character_from_row` (list and single), `list_templates`, `chat_index`, `_scene_from_rows`, `create_character_chat` with its scene |
| `card_imported.json`, `character_chats.json`, `personas.json`, `persona.json` | `import_character`'s answer, `chats_for_character`, `_persona_from_row` |
| `media_catalog.json` | `core/inference/media_catalog.py`, `MediaCatalogResponse` (the route came with the third coverage PR; its answer is read here) |
| `computer_use.json`, `computer_use_revoked.json`, `browser_page.json`, `browser_answer.json` | `ComputerUseStatus` as a key sees it, `revoke_computer_use`, `_fetch_and_build`'s HTML answer, `_page_request`'s answer |

When the pin moves, check each fixture against the new source in the same
change. A recording from a live Studio, started with its own installer on a
test machine, can replace these later.
