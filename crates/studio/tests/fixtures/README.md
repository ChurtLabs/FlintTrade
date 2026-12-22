# Studio contract fixtures

These answers are written by hand from the response models and route code of
Unsloth at the pinned commit (`pin::UNSLOTH_COMMIT`, release 2026.10.2), not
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

## Newer than the pin

The Decision API, its settings and the two kinds of key are not in the
pinned commit. These fixtures were written by hand from Unsloth's source at
`decision::SOURCE_COMMIT` (`bb96b826`, release 2026.12.14,
`studio/backend/routes/systemone.py`, `routes/settings.py`,
`utils/systemone_settings.py`, `core/systemone/catalog.py`,
`routes/auth.py`, `models/auth.py`), from research notes, not from a
running Studio. Where the notes give a code but not the exact message
(`model_loading`, `model_unavailable`, `gpu_busy`, the 422 for a too-long
state), the message text is made up around that code. Check them against a
real Studio before the order path relies on them.

| Fixture | What it stands for |
| --- | --- |
| `decision_answer.json`, `decision_answer_other_model.json` | `POST /v1/systemone`: FlintTrade's three A/B questions answered, and the same answer naming another model |
| `decision_answer_kinds.json` | a `noul`, a `score` and an answer type this client does not know |
| `decision_too_long.json`, `decision_unknown_field.json` | its 422s: a state longer than the window, and a field Studio refuses |
| `decision_loading.json`, `decision_unavailable.json`, `decision_gpu_busy.json`, `decision_overloaded.json` | its 503 `model_loading` and `model_unavailable`, 409 `gpu_busy` and 529 |
| `decision_off.json`, `decision_unknown_model.json` | its 404 while the Decision API is off, and 400 for a name Studio does not know |
| `decision_settings.json`, `decision_settings_off.json`, `decision_settings_changed.json` | `GET /api/settings/systemone` with Studio's catalog, two fine-tunes and a kind this client does not know; turned off; and the 409 for a change made meanwhile |
| `decision_resolve.json`, `decision_connections.json` | `GET .../resolve` and `GET .../connections` |
| `key_created.json`, `key_created_full.json` | `POST /api/auth/api-keys`: an inference-only key, and a full one the order path refuses |
| `account.json`, `account_inference_key.json` | `GET /api/auth/account` for the owner's key, and its 403 for an inference-only key |

When the pin moves, check each fixture against the new source in the same
change. A recording from a live Studio, started with its own installer on a
test machine, can replace these later.
