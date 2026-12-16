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
| `desktop_login.json` | `studio/backend/models/users.py`, `Token`, from `POST /api/auth/desktop-login` |
| `desktop_login_accounts.json` | the several-accounts answer `studio/backend/routes/auth.py` sends from the same route |
| `error_desktop.json` | its 401 for a secret Studio does not hold |
| `api_keys.json` | `studio/backend/models/auth.py`, `ApiKeyListResponse` |
| `api_key_created.json` | `CreateApiKeyResponse` |
| `api_key_revoked.json` | `DELETE /api/auth/api-keys/{key_id}`'s answer |
| `error_keys_forbidden.json` | the 403 `studio/backend/routes/auth.py` sends when only keyless access let the caller in |

When the pin moves, check each fixture against the new source in the same
change. A recording from a live Studio replaces these once FlintTrade
installs it on a test machine.
