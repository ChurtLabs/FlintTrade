# Desk Unsloth Studio: the desk connects to Unsloth Studio

Phase 8 makes Unsloth Studio FlintTrade's AI engine. The user installs and
runs Unsloth Studio with Unsloth Studio's own installer, makes an API key in Unsloth Studio's own
settings, and types Unsloth Studio's address and that key into the desk. FlintTrade
does not install, start, stop or watch Unsloth Studio. `flinttrade-studio` holds the
address rules, the key and the typed client as data with no input or output
of its own (see the Unsloth Studio section of [RUST.md](RUST.md)); the desk brings the
connection, in an Unsloth Studio window of its own.

By the 18 December 2026 decision the desk no longer installs Unsloth Studio (on any
system, Windows included), keeps no hashed lock of Unsloth Studio's packages, starts
no Unsloth Studio process, runs no watchdog and does not sign in as Unsloth Studio's owner to
make keys. Those parts and their tests were removed.

## Where it lives

A window of its own, like the Journal and Automation, opened from the View
menu, the profile menu or Ctrl+Shift+U (Cmd+Shift+U on a Mac); Escape closes
it. It has seven tabs, **Connection**, **Assistant**, **Models**, **Train**,
**Decision model**, **Documents** and **Media**. Datasets
have no tab of their own: they live in the **Train** tab (see
[Train](#train)). Evaluation is a window of its
own, not an Unsloth Studio tab, because it reads the engine and the Unsloth Studio window
reaches no engine route; see [Evaluation](#evaluation). Settings is
unchanged. The React terminal's AI chat (the AI Advisor widget) is frozen by
the Assistant step, and its training form by the Train step: fixes only, as
the [Assistant](#assistant) and [Train](#train) sections list.

## Connection

The Connection tab has two boxes, four buttons and a few lines.

- **Unsloth Studio's address.** Filled with the address saved last time, or
  `http://127.0.0.1:8888` (Unsloth Studio's own default port) the first time.
- **API key.** A masked box. Make a key in Unsloth Studio's own settings and paste
  it here. The box is emptied as soon as **Connect** is pressed.
- **Connect** checks the address first, on this computer, and sends nothing
  if it is refused. Then it asks `GET /api/liveness`, with no key, whether
  the server is Unsloth Studio, and only then `GET /api/system` with the key.
  That route needs a key with full access: Unsloth Studio refuses a wrong,
  revoked or expired key there with 401 and an inference-only key with 403,
  so the tab can say which. `GET /api/health` is never the key's check,
  because it takes a wrong key without a word and only answers less. The
  same answer is the reading of the computer, and `GET /api/health` with the
  key then gives Unsloth Studio's release and whether it is ready. Each
  request is sent once.
- **Read again** reads `/api/system`, `/api/health` and the four settings
  below anew, while connected. A key Unsloth Studio now refuses is dropped.
- **Disconnect** drops the key from memory. The Assistant and Train tabs
  then say the desk is not connected.
- **Open Unsloth Studio in browser** opens Unsloth Studio's own interface at the address,
  while connected.

The status line says one of: **Not connected**, **Connecting**,
**Connected**, **Address refused** with the reason, **Key refused** (the key
was missing, not an Unsloth Studio key, the example's placeholder key, inference
only, or Unsloth Studio did not accept it) or **Unsloth Studio not
reachable** (nothing answered, something answered that is not Unsloth Studio, the
encrypted connection failed, or Unsloth Studio answered with an error). Under it the
tab shows the address and whether it is encrypted, whether the desk holds a
key, and the Unsloth Studio release the desk was written for (2026.12.14 with its
short commit, the commit of Studio release v0.1.940-beta).

While connected, it also shows what it read:

- **Unsloth Studio**: the release Studio reports (`v0.1.940-beta (2026.12.14)`),
  marked as the one the desk was written for, another release, or a build
  from Unsloth's source. Another release still connects; the line says that
  it may answer differently. Studio can say whether a newer release exists,
  but nothing in Studio installs one: update it with its own installer.
- **Health**: ready, not ready, ready for chat but unable to train here
  with Studio's reason (`no_gpu`, ...), or still detecting the graphics card,
  when whether it can train is not known yet.
- **Computer**: the system, its cores and how busy, with memory and disk
  free.
- **Graphics card**, one line for each card Studio can use: its memory in
  use of the total, how busy and how warm. A figure Studio could not read
  says unknown, never zero.
- Three lines from Unsloth Studio's own settings that bear on the decision
  model and on back-tests, read with the key after the health
  (`GET /api/settings/multi-model`, `/vram-budget`, `/openai-auto-switch`
  and `/current-date-prompt`). **Models kept**: one at a time or several,
  and the share of graphics memory models may use. **Unloading**: never, or
  after how long idle, and whether Studio loads the model a request names;
  either can drop the decision model by itself, so the line is a warning
  that says to turn it off in Studio's Settings outside market hours.
  **Date in chats**: when on, Studio puts today's date into chat prompts,
  which a back-test through chat must not see. A setting Studio refuses to
  the key (a managed account, which has no owner's settings) is left out.
  The desk changes none of them; Unsloth Studio's own Settings does.

### What the client covers

`crates/studio/routes.json` lists every route of Unsloth Studio's backend at
the pinned commit (944), from its source. Each route is built by the client
(712), or has a reason: it needs Unsloth's own window (113 routes refuse
keys), Unsloth's desktop app only, AMD NPU only, the user's password, it
signs the user out of Studio everywhere, its proof can be checked only with
Studio's own files, it is Unsloth's MCP server, Studio always refuses it
(the four ModelScope writes, and pausing or resuming a fine-tuning job), it
needs a folder grant signed by Unsloth's desktop app, it deletes every saved
chat whatever ids are sent (`DELETE /api/chat`), it is a file or page for
the browser that only Studio's own pages or a sign-in provider open, it is
for a 3D editor's plugin paired from Unsloth's window, or it stops Studio for
every app and account (`POST /api/shutdown`, the decision model included);
or it is an alias: the same handler under a trailing slash, under the other
of Studio's two inference mounts (`/api/inference` and `/v1` share every
handler, so the client builds one of each pair), or the old GET form of a
stream that is now a POST. 158 routes have a reason and 74 are aliases;
nothing is planned. A test fails when a route has neither, when any entry is
still planned, or when the client builds a route the list does not hold.
`routes.json` names the OpenAPI description's path by the variable the
source uses (`{app.openapi_url}`), with `served_at` giving `/openapi.json`.

The models and chat routes (the third coverage PR) are in four modules of
`flinttrade_studio`:

| Module | What it builds |
| --- | --- |
| `hub` | the models on Studio's computer, GGUF quantisations, downloads with their state and progress, cancel, delete with its impact asked first, scan folders, a Hugging Face token check, and ModelScope through Studio |
| `models` | the older `/api/models` routes, chat templates, and the fit check: `kv-cache-estimate` compared with the card's free memory |
| `inference` | text completion with log-probabilities (`/v1/completions`; chat always refuses them), embeddings, token counts, Anthropic and Responses chat, the model in memory, cancel, the request history, chat runs, sandbox files and the previews of Studio's own window |
| `engines` | llama.cpp's update status, update, changelog and backend, and the optional engines (vLLM, SGLang, Strata, ExLlamaV3) |

Every chat body still carries `"enable_tools": false`, Anthropic's and the
chat runs' included. `ChatRequest::strict_json` builds a repeatable JSON
answer: a schema, a fixed seed, temperature 0 and thinking off. The
Assistant's role on the key reaches chat, counts, model lists and cancel
only; downloads, deletes, loads, engines and llama.cpp updates need the
engine's. A Hugging Face token for a gated repo goes in its own header and
never prints. Three routes return real folder paths even to a key
(`cached-model-path`, `loras`, `checkpoints`); the desk shows none of them.

The training and export routes (the fourth coverage PR) are in four more:

| Module | What it builds |
| --- | --- |
| `training` | the checks before a start (layers kept in system memory, the drafter a model can train, the parallel layout and its memory, every card Studio sees, a token preview of a few rows), cancelling a start, reset, a past run with its saved settings and metrics, rename, delete, resume, and a run's preview link |
| `datasets` | uploaded and recipe-made datasets, deleting an upload, Hugging Face datasets downloaded to Studio's computer with their state and progress, format check with ten rows, configs and splits, the column helper, and Studio's older `/api/datasets` forms |
| `export` | one-call export runs (merged 16-bit, 4-bit or compressed weights, GGUF, the LoRA adapter alone) with their status, log and log stream, the step-by-step routes (load, each export, cleanup), a decision model's GGUF options, a mixture-of-experts model's experts, whether compressed exports are ready, and the checkpoints a run left |
| `finetune` | OpenAI's `/v1/files` and `/v1/fine_tuning/jobs`, with a job's events and checkpoints; a job started while the GPU is busy waits in Studio's queue |

`TrainingStartRequest` covers every training type the key may start: LoRA,
QLoRA, full and continued pretraining, DPO, ORPO, KTO and GRPO with Studio's
built-in rewards, embedding models and decision models. The client refuses
what Studio would refuse before sending: GRPO whose batch times accumulation
does not divide by its generations, KTO with a batch under 2, a preference
or reward method on anything but LoRA, and a decision model resumed or
trained as embeddings. Resume has no route of its own: the client sends the
run's saved settings again with `resume_from_checkpoint` set to its folder,
as Studio's window does. Export takes the checkpoint's real folder from
`GET /api/models/checkpoints` (Studio refuses `ref:` handles there), never
climbs out of a folder with `..`, pushes to Hugging Face only with the user's
own token and a repo, and always names its run when it cancels (Studio stops
whatever export runs otherwise). No route sends an exported file back: on
the same computer it is read from Studio's exports folder, from another one
it goes through a private Hugging Face repo.

Training and export go with the engine's role only; the inference-only
order key reaches none of them. A Hugging Face token sent in a body
(`hf_token`) never prints. A run's preview link takes the run's own preview
key (`preview_sig`), sent in the `Authorization` header and never in the
address; it never prints either. `training::changes_loaded_models` names the
calls that change the models Studio holds in memory: a start or a
fine-tuning job (Studio unloads the chat and decision models when they do
not fit beside the run), every export, a preview chat and the column
helper, which loads a small model.

The data and research routes (the fifth coverage PR) are in six more, with
what they share in `wire` (multipart forms, a reader for Studio's event
streams in any pieces, signed file links):

| Module | What it builds |
| --- | --- |
| `recipes` | data recipe jobs (start a preview or full run, its status, events, profile, a page of rows, download as JSONL or zipped Parquet, publish to a Hugging Face dataset repo, cancel), validation, saved recipes with their run records, seeds from Hugging Face, a file or uploaded documents, and the tools of a recipe's MCP servers |
| `rag` | knowledge bases, uploads into a knowledge base, a chat project or one chat with their indexing jobs and progress, every indexed document, a document's file through its signed link, text taken out of a file without indexing, linked folders (list, rename, sync, rebuild, unlink), re-indexing with a new embedder, and search by words, meaning or both |
| `research` | deep research runs on a saved chat message: start, the plan, editing and approving it (by the revision and hash the user saw), cancel, retry, the run with its steps, sources and report, and its event stream |
| `chats` | saved chats and their messages, forks, rewinding a chat's tool file changes, counts, the backup export, chat projects with their folder listing and git changes, chat settings, pins, the chat list's rows and sections, attachments, the import ledger, a chat's memory facts, and a chat as a PDF |
| `library` | every file Studio holds with folders, favourites and storage places, uploads and notes, downloads, thumbnails, and audio or video through a signed link |
| `prompts` | saved prompts and prompt lists, and agent skills (list, read, create, edit, turn on or off, import and export as a zip) |

Every data route goes with the engine's role; the inference-only order key
reaches none of them. Eight routes of this group are not built. `DELETE
/api/chat` deletes every saved chat whatever ids are sent, so chats are
deleted by id (`DELETE /api/chat/threads`). Linking a real folder to a
project or a knowledge base (three routes) needs a grant that Unsloth's
desktop app signs with its own secret, and a key may not name a folder by
path, so the client unlinks, renames and syncs folders but never links one.
Four GET event streams are the same handlers as their POST forms. The client
refuses before sending a recipe that names a local (`stdio`) MCP server,
which Studio would run as a command, or reads a credential from Studio's
environment (`api_key_env` and the like), and any chat setting that turns
Studio's own web, code, terminal or MCP tools on. Publishing a recipe's
dataset takes the user's own Hugging Face token in the body, which never
prints. A document's file and a media item open through links Studio signs
(ten minutes and six hours); they take no key, only a path under their own
route, and a request's `Debug` hides their token.

The media routes (the sixth coverage PR) are in three more:

| Module | What it builds |
| --- | --- |
| `audio` | speech to text: each engine's state, a model's capabilities, downloads with their cancel, load and unload, checking a Hub repo is Whisper; transcription of base64 audio, a recording's own bytes (whole or as JSON lines, read with `LineReader`), stored audio by id, OpenAI's transcription and translation forms; saved transcripts; text to speech (OpenAI's form, and speaking a chat's last message), audio runs (speak, clone, edit, convert, music, separate) with their cancel, analysis, the audio.cpp catalogue and download plan; uploads, saved voices and kept clips with pins, order, projects and signed links; whisper.cpp's update state; a YouTube video's captions |
| `images` | image models (download plan, load with its progress, status, unload, memory per family), making pictures directly or through the queue, their progress and cancel, OpenAI's form, the gallery with pins, order, projects, thumbnails and signed links, masks and the mask model, the prompt enhancer, web picture search, the image LoRAs, ControlNets and embeddings Studio holds, the chat background and image swap, the accelerator fallback, image presets; image and video LoRA training with its datasets, captions, runs and samples, and exporting a LoRA |
| `video` | video models (download plan, load with its progress, status, unload, the guidance race), making a clip and its queue, progress and cancel, OpenAI's video jobs, the gallery with frames, WebM and GIF exports, sound tracks as audio uploads, pins, order, projects and signed links, restyling a clip (status, preview, start, progress, cancel, unload, its files), video presets |

Every media route goes with the engine's role; the inference-only order key
reaches none of them, and only the signed link to one clip, picture or video
takes no key. Studio's 24 `/v1/audio`, `/v1/images` and `/v1/videos` paths
are the same handlers as their `/api/inference` forms and are aliases; the
six media routes that need Unsloth's own window (restyle's 30 GB setup and
its cancel, the Cosmos safety filter, a saved connection's speech models and
voices) are not built. FlintTrade never generates on a saved outside
connection: a request carrying `provider_id` or a credential in its body is
refused before sending, and the speech requests have no such fields. A
Hugging Face token goes in the header each route reads, or in the body for
the image and video loads and the LoRA start, which read it only there; it
never prints. `images::takes_the_graphics_card` names the calls that load or
swap a model on the graphics card (image and video loads and generation,
LoRA training, audio runs and speech, restyle, the races, masks and the
prompt enhancer). The speech engines run beside the chat model, and
`TranscribeOptions::dictation` holds the speech model on the processor.

The rest of the routes (the seventh coverage PR) are in four more:

| Module | What it builds |
| --- | --- |
| `settings` | Studio's own settings: models kept and the graphics memory share, keeping models in RAM, idle unloading and loading by request, each model's load settings, sampling defaults, API model aliases, the model cache folder, download transport and speed, upload, first-token and tool-result limits, the warm-up and the helper model, developer switches, the document search embedder and the speech device, preview sharing, the date in chat prompts, interface preferences, the translation history, the tool sandbox's state, and the image LoRA training presets |
| `tools` | the MCP servers Studio's chats call (list, add, change, delete, check, refresh, cached tools, sign-in progress and finishing one by its pasted address, MCP app widgets), and importing chats, instructions and MCP servers from other AI apps or another Unsloth |
| `providers` | Studio's saved connections to outside AI providers, the provider types it knows, the models.dev catalogue and prices, and model lists and checks for providers that take no key |
| `misc` | scheduled tasks (read only), usage statistics and their CSV, the sandbox check, the preview links of fine-tuned runs, characters, assistants and personas, computer use, the built-in browser panel, and Studio's web app (the address **Open Unsloth Studio in browser** opens), API pages and API description |

Every one of them goes with the engine's role, except Studio's web app, its
two API pages and `/openapi.json`, which take no key. Settings that only
Studio's window may change (keyless, LAN and remote access, CORS, the
Hugging Face token, the notes every chat reads, the global system prompt,
the hub address) are refused to keys and are not built; the client never
sends the global system prompt or extra llama.cpp arguments.
`settings::needs_the_market_lock` names the changes that can unload, move or
swap a model Studio holds: models kept, the graphics memory share, keeping
models in RAM, idle unloading, a model's load settings, the embedder and its
device, the speech device and moving the model cache. The desk sends them
only when the decision model's market-hours lock allows, as it does a
decision model switch.

A saved MCP server's headers carry bearer tokens: every header value, every
server address's query, a sign-in callback and a preview link's key are
types that never print and are overwritten when dropped, and nothing in the
crate stores one. FlintTrade never adds an MCP server that runs a local
command (Studio refuses a key one anyway), never imports an `mcpServers`
entry with `command`, `args`, `env` or a `${...}` value, and never approves
an MCP app widget's tool call ahead of the user. It sends no provider key:
its provider requests have no field for one, a saved connection's id or
extra headers. Computer use is only narrowed (turn off, block an app, take
an app off the always-allowed list, stop running actions); turning it on,
allowing or unblocking an app, resuming and the system's grants are left to
Studio's window. The browser panel fetches through Studio's network, so the
client sends it only public `http(s)` addresses: never this computer, the
private network or Tailscale (where Studio and FlintTrade's engine run),
and never a broker, an exchange, a depository or the market regulator
(`misc::may_fetch`). `GET /api/inference/media/catalog`, built with the
models routes, is read as `images::MediaCatalog`.

Unsloth Studio answers errors in three bodies, by path: FastAPI's `detail`
outside `/v1` and on `/v1/systemone`, OpenAI's `error` envelope on the other
`/v1` paths, and Anthropic's on `/v1/messages`. The client reads all three
as one (`flinttrade_studio::error`), with the `X-Unsloth-Problem` and
`Retry-After` headers.

### Which addresses are taken

An address is a scheme, a host and a port, and nothing else: a name or
password before an `@`, a path other than `/`, a query or a fragment is
refused. Plain `http` is taken only for:

- this computer: `127.0.0.0/8`, `::1` and the name `localhost`;
- private networks: `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` and IPv6
  unique local addresses `fc00::/7`;
- Tailscale: `100.64.0.0/10`.

Over plain `http` a machine name other than `localhost` is refused, because
a name could point anywhere; type the machine's IP address instead. `https`
is taken for any host, and the desk checks Unsloth Studio's certificate against the
computer's own trusted certificates (through rustls), with no way to skip
the check.

### Unsloth Studio on another machine

Start Unsloth Studio there with its own `--host` set to that machine's address on a
private network, such as its Tailscale address, and connect to
`http://<that address>:8888`. For a machine reached over the internet, put
Unsloth Studio behind `https`.

### The key

The key is held in memory only. It is wiped when dropped, it is never
written to disk or to a log, and it never shows in debug output. The desk
drops it on Disconnect, when it quits, and when Unsloth Studio refuses it later
(answers 401); then connect again with a key made in Unsloth Studio. Until the desk
opens FlintTrade's vault the key is typed again after each start; the key
moves to the vault once the desk opens the vault. The vault is not changed
by this step. The address is saved with the desk's other settings
(`studio_url` in `desk-settings.json`); an address that would be refused is not
kept.

The key typed here must have full access. Unsloth Studio has two kinds of key,
full and inference only; an inference-only key is refused at Connect with
its own reason. FlintTrade also gives the one key two roles of its own: the
Assistant's role reaches health, models, chat and inference status only, and
the engine's role also loading, unloading, training and the readings of the
computer. The Assistant's code path cannot build a loading or training
request. The order path uses neither: it holds a separate inference-only
key, `FlintTrade orders`, that FlintTrade makes with the full key (see
[Decision model](#decision-model)), checked on `GET /version`, which such a
key reaches. The client can list, rename, narrow and revoke keys and revokes
only FlintTrade's own stale `FlintTrade orders` keys, never one the user made;
it never widens a key to full access. The desk does not send those changes
yet.

## What it never does

- It places, changes or cancels no order, and does not talk to the engine.
- It installs, starts, stops and watches nothing; Unsloth Studio is the user's own.
- It sends the key only after the address passed its rules and the server
  answered as Unsloth Studio.
- It never writes the key down, and never puts it in a log; the key lives in
  memory and is overwritten when dropped.
- It opens no tunnel or public link.

## Assistant

The Assistant is a chat with a model running in the Unsloth Studio the desk is
connected to. It
lives in two places that share **one conversation**: the Unsloth Studio window's
Assistant tab and the Assistant widget in the Utilities group. A message sent
in one shows in the other, and Stop or New chat in one acts on both. The
chat is the same NSH screen in both: it reads each answer as Markdown (no
HTML, images or links), and as an answer streams in only its words change,
while the message box keeps what is being typed.

- **Models.** The tab lists Unsloth Studio's models (`GET /v1/models`), each shown as
  loaded or not loaded, with **Refresh list**. **Use for chat** picks the
  model the chat talks to. **Load** and **Unload** use the engine's role of
  the key; listing models and chatting use the Assistant's role only.
- **Chat.** A message list, a message box, **Send** (or Enter), **Stop** while
  the answer is being written and **New chat**. The answer streams in as
  Unsloth Studio writes it, over the desk's own small transport to the connected
  address: a short connect timeout, two minutes with no new text before it gives up, and
  at most 4 MiB in one answer. Stop closes the connection; the text so far
  stays and is marked stopped.
- **Memory only.** The conversation lives in memory and is gone when the desk
  closes or New chat is pressed. Nothing of it is written to disk or a log.
- **Plain problems.** When the desk is not connected, Unsloth Studio does not answer,
  has no model chosen, refuses the key, times out, breaks off or sends
  something the desk cannot read, the Assistant says so in everyday words.
  When Unsloth Studio refuses the key, the desk drops it and asks you to connect
  again with a key made in Unsloth Studio.
- **No tools, no orders.** The Assistant has no tools and cannot place,
  change or cancel an order, or read the account. Its system prompt says so,
  and the code gives it no path to the order gate. AI order placement comes
  only after Phase 9, by the 15 December decision.

### The React AI chat

The React terminal's AI Advisor widget is frozen by a comment in its source:
fixes only. Its features are listed below with the same words as
[Desk Automation](desk-automation.md): **Keep** has a native home, **Merge**
joins something the desk already has, **Cut** is not rebuilt, and **Later**
stays in the React terminal until a later step or phase.

| React feature | Call | Where it goes | Reason |
| --- | --- | --- | --- |
| Chat with conversation memory | Keep | Assistant tab and widget | The desk sends the whole conversation each time, as the widget did |
| Streamed answers | Keep | Assistant | Unsloth Studio streams; the desk reads it piece by piece |
| Fallback to a whole answer | Cut | Not rebuilt | Unsloth Studio always streams; a broken stream is said in words |
| Conversation shared with the AI tutor pill | Merge | One conversation for tab and widget | The desk has one Assistant in two places |
| Clear chat | Merge | New chat | Same act, one name |
| Model status and the box switched off until ready | Merge | The status line and the model list | Unsloth Studio's own state replaces the advisor probe |
| Order proposal cards (Approve, Reject) | Later | Stays in React | AI orders come only after Phase 9 |
| Saved chats and their search | Later | Stays in React | The desk keeps chats in memory only for now |
| Voice input | Later | Stays in React | Not part of this step |
| The open symbol as context | Later | Stays in React | Not part of this step |
| Cloud providers and keys | Merge | The Unsloth Studio | Phase 8 moves AI to Unsloth Studio; cloud AI only through the operator's ChatGPT sign-in, with Codex (see [Retire into Unsloth Studio](#retire-into-unsloth-studio)) |

## Train

The Train tab fine-tunes a model, or a decision model, in the Unsloth Studio the desk
is connected to. It drives Unsloth Studio only: the Laya sidecar the desk already uses is not
touched, and a trained model is not put to use by this step. Every request goes
with the engine's role of the key, FlintTrade's own guard, on top of the full
access the key needs in Unsloth Studio.

- **The form.** A base model (a Hugging Face id or a folder Unsloth Studio can read),
  a dataset file (the full path of a `.parquet`, `.jsonl`, `.json` or `.csv`
  file on this computer), the method (**LoRA**, **QLoRA** or **Full**), the
  **Decision model** toggle and the settings: epochs, learning rate, batch
  size, gradient accumulation, sequence length, a step limit, and the LoRA
  rank and alpha for LoRA and QLoRA. An empty box leaves the field out of the
  request, so Unsloth Studio uses its own value, shown in grey: 1 epoch, `2e-4`,
  batch 1, accumulation 1, 2048 tokens, rank 16 and alpha 16 at the pin. The
  desk checks every box against the ranges Unsloth Studio accepts before it sends
  anything.
- **Methods.** Unsloth Studio takes `LoRA/QLoRA` and `Full Finetuning` (and
  `Continued Pretraining`, not offered yet). LoRA sends `load_in_4bit` false,
  QLoRA true, and Full false, since a full fine-tune is 16-bit.
- **Decision models.** With the toggle on, QLoRA is not offered and
  `load_in_4bit` is left out: Unsloth Studio trains decision models in 16-bit, fills
  every field left empty from the checkpoint's own recipe (2.5e-5 as a full
  fine-tune's rate when the recipe has none), and lets only its owner start
  the run. A key made by Unsloth Studio's owner account counts; with another
  account's key the tab shows Unsloth Studio's refusal.
- **Start.** The desk reads the file, refuses one over Unsloth Studio's 500 MB upload
  limit before reading it, and copies it into Unsloth Studio with
  `POST /api/hub/datasets/upload`, the route Unsloth Studio's own pages use; there is
  no training-only upload route at the pin. It then starts the run with the
  stored path under a fresh start request id. When the start's answer is
  lost, it asks `GET /api/train/start-requests/{id}` what became of it rather
  than starting a second run, then acknowledges the request. Unsloth Studio refuses a
  start over the API while a chat answer is being written; the tab shows
  Unsloth Studio's words.
- **While it runs.** Progress comes from `POST /api/train/progress`, a stream
  of named events (`progress`, `heartbeat`, `complete`, `error`, `busy`),
  opened again from the last event id when it breaks off. The tab shows the
  phase, a progress bar, the step, loss, epoch and time left, and the loss
  chart, which `GET /api/train/metrics` fills again when the tab opens on a
  run already going. The status and the GPU (name, load, memory, temperature
  and power from `GET /api/train/hardware`) are read every five seconds.
- **Stop** asks Unsloth Studio to stop that job at its next safe step and keep the
  model so far (`POST /api/train/stop` with the job's id, so a newer run is
  never stopped by mistake).
- **Datasets in Unsloth Studio** lists the datasets Unsloth Studio already
  holds (`GET /api/hub/datasets/local`): files uploaded before and datasets
  a recipe made, with their rows when known. **Use** trains on one without
  uploading again (its path on Unsloth Studio's computer goes straight into
  the start); **Use a file instead** goes back to the file box. **Delete**
  removes an uploaded file (`DELETE /api/hub/datasets/local/upload`, with
  the id in the body); a recipe's dataset has no delete route.
- **Last runs** lists Unsloth Studio's ten newest runs with how they ended, when they
  started in IST, how long they took and their final loss, or Unsloth Studio's words
  when one failed. Each has three buttons:
  - **Resume**, when Unsloth Studio says the run can go on (stopped with
    steps left, or failed; never a decision model): the desk reads the run
    (`GET /api/train/runs/{id}`) and starts again from its saved settings
    with `resume_from_checkpoint`, under a fresh start request id. The
    resumed run gets a new id and is followed like a new one.
  - **Export GGUF**, for a finished or stopped run whose files are still
    there: the desk finds its final checkpoint (`GET /api/models/checkpoints`)
    and asks Unsloth Studio to load it, write one Q4_K_M GGUF file to
    `<run id>-gguf` in its exports folder and free the worker, in one call
    (`POST /api/export/run`). It reads `GET /api/export/status` for that run
    every three seconds until it ends, and shows the folder's name, never
    its path on Unsloth Studio's computer. **Cancel export** stops that
    export only. Load it in the **Models** tab or through the Decision API;
    a decision model writes to its run's `gguf` folder instead.
  - **Delete** takes the run off Unsloth Studio's list and keeps its files
    (`DELETE /api/train/runs/{id}` without `delete_artifacts`).
- **The lock.** A start, a resume and an export unload or load models in
  Unsloth Studio, so the decision model may be unloaded while the order path
  needs it. None of them begins in market hours or the half hour before (the
  decision model's lock, as for llama.cpp updates); the status line says so,
  and a run that is already going is followed and can be stopped as usual.
- **Never.** It places, changes or cancels no order, talks to no engine
  route, and keeps no key, Hugging Face token, preview key or dataset bytes
  in a log. One run at a time: Start, Resume and Export are off while a run
  goes, and Resume and Export while an export goes.

Unsloth Studio's run phases are `idle`, `loading_model`, `loading_dataset`,
`configuring`, `training`, `training_drafter`, `finalizing`, `completed`,
`error` and `stopped`;
a run ends in `completed`, `error` or `stopped`. Past runs read `running`,
`completed`, `stopped` or `error`. There is no `success`.

### The React training form

The Optional training section of the React terminal's Testing evidence
panel is frozen by a comment in its source: fixes only.

| React feature | Call | Where it goes | Reason |
| --- | --- | --- | --- |
| Start a training run | Merge | Train tab, Start training | The desk drives Unsloth Studio itself, with a local dataset file |
| Training method and format as free text | Merge | Method buttons; format `auto` | The desk offers only what Unsloth Studio takes; Unsloth Studio works the format out |
| Decision training choice | Keep | Decision model toggle | Same choice; the desk also turns QLoRA off for it |
| Request cancellation | Merge | Stop | Stop keeps the model so far and names the job |
| Registered remote (Hugging Face) dataset | Later | Stays in React | The desk takes a local file first; the datasets crate (`crates/datasets`) is not wired in yet |
| Prepared request with batch and run lineage | Later | Stays in React | Lineage moves with evaluation |
| Reconcile an exact training job | Later | Stays in React | Moves with evaluation |
| Training job evidence reads | Later | Stays in React | Moves with evaluation |
| Delete training data (never enabled) | Merge | Datasets in Unsloth Studio, Delete | Unsloth Studio deletes an uploaded file; a recipe's dataset has no delete route |
| Continued pretraining | Later | Not offered yet | Unsloth Studio takes it, but not for decision models; a later step |

## Models

The **Models** tab downloads a GGUF model into Unsloth Studio and loads it
for the Assistant (`crate::studio::models`):

- Type a Hugging Face repo, such as `unsloth/Qwen3-4B-Instruct-2507-GGUF`,
  and press **Show quantisations**. Studio has no Hugging Face search
  route, so the tab takes the repo's name.
- Each quantisation shows its size, whether it is on disk, and whether it
  fits the graphics card: a downloaded one sized by Studio at an
  8,192-token context (`GET /api/models/kv-cache-estimate`), one not yet
  downloaded by Studio's own estimate, each against the card's free memory
  now with a tenth kept spare. **Fits**, **Partly on the processor,
  slower** or **Too big for this card**; too big is never loaded.
- **Download** starts Studio's download (`POST /api/hub/download`; a 202
  that says `accepted: false` started nothing, and the tab says so). The tab
  reads its state and bytes every two seconds until it ends; **Cancel**
  stops it with the job's generation, so a late cancel cannot stop a newer
  download.
- **Load** loads a downloaded quantisation (`POST /api/inference/load`, a
  failure after Studio's 200 read as a failure), then the Assistant's list
  is read again. Nothing loads during a training run.
- llama.cpp's line shows its release and whether a newer one exists.
  **Update llama.cpp** unloads the chat model and loads it again, so it is
  live only outside market hours and the half hour before (the decision
  model's lock) and with no training run.

Everything goes with the engine key. Deleting models, the optional engines
and gated repos stay in Unsloth Studio's own screens. The tab places no
order.

## Documents

The **Documents** tab searches what Unsloth Studio has indexed
(`crate::studio::documents`):

- **Refresh** reads Studio's knowledge bases (`GET /api/rag/knowledge-bases`)
  with their documents, how many are indexed and how many are still being
  indexed, and Studio's latest data recipe run
  (`GET /api/data-recipe/jobs/current`; a 404 means none since Studio
  started). Where Studio cannot run document search, the tab says Studio's
  reason and the list is empty.
- **Search this** chooses a knowledge base. Type in **Search** and press
  **Search**: Studio searches by words and meaning together
  (`POST /api/rag/search`, ten passages) and the tab lists each passage with
  its file, page and score, best first.
- The recipe line says whether the latest run is going (rows done of rows in
  all), done, failed with Studio's words, cancelled, or another Studio
  account's.

Everything goes with the engine key. Studio embeds on the processor, so a
search leaves the graphics card to the loaded model. Adding documents,
linking folders and building recipes stay in Unsloth Studio's own screens;
the tab deletes nothing and places no order.

## Media

The **Media** tab turns a recorded journal note into text
(`crate::studio::media`):

- **Refresh** reads Studio's speech engines
  (`GET /api/inference/audio/stt/status`) and its image and video models
  (`GET /api/inference/images/status`, `GET /api/inference/video/status`).
  The **What Studio holds** lines say which speech model is loaded and
  where, and which image and video models hold the graphics card and how
  much of it.
- The speech models Studio has downloaded are listed with their engine
  (Transformers, whisper.cpp, llama.cpp or audio.cpp). **Load on processor**
  loads one with `device: cpu` (`POST /api/inference/audio/stt/load`), so
  the graphics card stays with the decision model.
- Type the path of a recording on this computer in **Recording** and press
  **Transcribe**. The desk reads the file (up to Studio's 25 MB), sends its
  own bytes to `POST /api/inference/audio/transcribe/raw` with the loaded
  model on the processor, and shows the text with how long the speech was.
  Studio saves nothing; copy the text into the journal.

Everything goes with the engine key. Downloading speech models, making
pictures, video and other audio, and unloading Studio's image and video
models stay in Unsloth Studio's own screens; the tab deletes nothing and
places no order.

## Decision model

The decision model reads each new order's note and answers typed questions
about it through Unsloth Studio's Decision API (`POST /v1/systemone`). By the
22 December 2026 decision ("Yes, use the API") FlintTrade builds it around
"the decision model", not Laya: any model the API serves can be chosen,
including the user's own fine-tuned ones, which Unsloth Studio lists beside
its catalogue (`GET /api/settings/systemone`, `models[]`). Laya is only the
starting choice: the Laya folder FlintTrade hashed itself when Unsloth Studio
lists it, then Laya English, then Laya Multilingual. The note limit, the
device and the pin belong to the chosen model.

The **Decision model** tab lists every model with its size, whether it fits
an 8 GB graphics card, where it would run (Laya on the processor, any other
model on the graphics card when there is one) and whether a training run or
a chat model holds the graphics card now, its licence and its state. The two
models Unsloth's catalogue marks non-commercial, `bespoke-nimble-9b-v3` and
`openjev` (CC BY-NC 4.0), show their licence and are never chosen for the
user. **Use this model** changes the model in Unsloth Studio with the engine
key (`PUT /api/settings/systemone`, only the values that differ, guarded by
`expected_enabled` and `expected_model` so a change made meanwhile in Unsloth
Studio is refused, not overwritten). It is offered only outside market hours
(NSE, BSE, NFO and BFO sessions, square-off included, and the half hour
before one opens), because any change unloads the model and needs the Live
qualification again. The desk never changes the model by itself.

The rules are `flinttrade_core::safety::decision_model`, as pure functions;
they only make the order path stricter. The Rust order routes run them (see
[The order path's connection](#the-order-paths-connection)); the Python
engine and its Laya sidecar are unchanged:

- Exits, reduce-only orders, the square-off and the kill switch never ask
  the decision model.
- A new order from AI, in Practice as in Live, is refused (one of your own
  only carries a warning) with a code per cause
  when Unsloth Studio is down, the Decision API is off, the key is refused,
  the model is not ready, loading, another model, on a busy graphics card or
  failed, when its files do not match the pinned digest, and when its note
  is longer than the chosen model's window (this order only; the model
  stays up).
- Live is closed on a model whose files FlintTrade could not hash itself,
  on a model whose window is not known, and without a Live qualification
  for exactly that model, digest, device, runtime, Unsloth Studio release
  and policy version.
- Each answer must name the pinned model exactly.

What the API does not give, so Live stays closed: no route or answer carries
the model file's revision or digest, so only a folder FlintTrade hashed and
handed to Unsloth Studio on the same computer can ever be checked; and the
settings carry a context window only for a model on llama.cpp (`native_ctx`),
none for Laya on PyTorch. In Practice, Unsloth Studio itself refuses a note
longer than the window (422), which refuses that order only.

The client (`crates/studio/src/decision.rs`) was written from Unsloth's
source at `bb96b826` and checked against the pin (v0.1.940-beta, 2026.12.14),
where its files are the same; its fixtures are written by hand from that
source, and every refusal is `{"detail": {"error_type", "message"}}`. It has
not been run against a live Unsloth Studio. The order path uses its own key: one Unsloth Studio
itself made inference-only (`POST /api/auth/api-keys` with `access:
"inference"`), minted with the user's full key and the only key the Decision
API route takes, so it can never load a model, train or change a setting.

### The order path's connection

The Rust order routes, which the host serves unless
`FLINTTRADE_RUST_ORDER_ROUTES` is off (as on Windows), ask the model through
`flinttrade_engine::decision` and `flinttrade_host::engine::studio`. The host
answers `/api/v1/decision-model/studio` for a full sign-in session from a
screen, never for the REST API key:

- `PUT` with `address`, `model` (the exact name) and `created_key` (Unsloth
  Studio's own answer to making the `FlintTrade orders` key) connects it. The
  user's full key is never sent there, and a key Unsloth Studio did not make
  inference-only is refused. With `folder`, the full path of the pinned Laya
  folder on this computer, the host hashes the model's files before it asks
  the model anything. It is taken only for that model, in an Unsloth Studio
  on this computer.
- `GET` says whether one is connected, its model, its state and its `files`:
  `unchecked` (no folder given), `checking`, `pinned`, or why not: `missing`,
  `extra`, `wrong` or `changed`.
- `DELETE` takes it back.

No answer holds the key. It lives in the host's memory only, so after a
restart new AI orders are refused until it is handed over again. A model is
ready once a warm-up decision came back; until then the host asks again every
5 seconds. An order waits at most 3 seconds, and an answer that shows the
model down takes it out of use at once. So do files that are not the pinned
ones, or that change later, until it is handed over again; the files are
compared at every order. `GET /api/v1/operator/status` says whether the model
is ready, and if not, why. The desk hands
it over by itself while it is connected to Unsloth Studio, signed in to the
engine and a decision model is chosen: after each **Connect**, after another
model is chosen and after the engine started again. It then revokes the
`FlintTrade orders` keys made before, and no other key. **Disconnect** takes
the connection back from the engine; closing the desk leaves it. The Decision
model tab says under **For AI's orders** whether the model answers, and a
notice says so when a model that was ready stops answering. For the pinned
Laya model in an Unsloth Studio on this computer the tab also has a box for
the model's folder. **Check the files** saves its path with the desk's
settings and hands the connection over again with it, and the line **The
model's files** says what the engine found. A key Unsloth
Studio refuses is not made again until the next **Connect**, so two computers
sharing one Studio do not take the connection from each other without end.
On the Rust order routes the model stops AI orders only. It warns on
the user's own order, which goes on, and is not asked about one with no note.
An AI order with no note is uncertain, which Practice allows and Live refuses.
The model sets no size limit: the engine's own is 5 lots per order.
The desk's order ticket, Scalper and basket each have a **Note for the
decision model** field, and its text goes with the order as `note`; the desk
never writes one itself.

## Evaluation

The Evaluation window reads how the engine judged a model and which model it
put to use. It is a window of its own, opened from the Tools menu, the profile
menu or Ctrl+Shift+E (Cmd+Shift+E on a Mac); Escape closes it. It reads the
engine on this computer with the session the System section signs in with, and
writes nothing. Without a session (signed out, engine not running) it
says so and shows nothing read.

- **Decision model**, read on every refresh and every 30 seconds from
  `GET /api/v1/ping`: the Practice model's state, the Live model's state,
  whether a Live qualification record exists (**On record** or **None**), the
  engine's reason when a model is not ready, and when it was read. Under it,
  **Live qualification** from `GET /api/v1/backtest/evaluation/live-qualification`:
  whether a qualification suite is set up, its cases and how long a record
  counts, the record held (**Qualified**, **Did not qualify** or **None
  held**) with the cases it ran, its model and policy revisions, and
  **Counts until** in IST or **Ran out**. The engine reads this record
  without checking it again; whether Live is admitted now is ping's line.
  Live stays locked whatever this shows.
- **Runs**, from `GET /api/v1/backtest/experiments?limit=20&offset=`: the
  model runs this session may read, newest first, 20 at a time with **More**
  for the next 20. Each row gives the model (or the strategy, for a plain
  backtest) and role, what made it, the instrument and bar interval, the
  days, the starting capital in rupees with Indian grouping, the data and
  its provenance, the trial count and the newest trial's state. **Show** on
  a row reads it in full below, as typing its id does.
- **Model run**, read by its exact id from
  `GET /api/v1/backtest/experiments/<id>`, then each of its trials (at most 12)
  from `GET /api/v1/backtest/trials/<id>`. The run's model, role, maker,
  strategy, data and grader come first, then the backtest and the forward test
  (held out, graded) side by side: state, whether it qualifies, each figure the
  engine gave, the suite, the receipt and the engine's reason. Rupees and
  percentages are worked from the engine's own decimal text.
- **Adoptions**, from `GET /api/v1/backtest/adoptions?limit=20&offset=`: the
  adoptions this session may read, newest first, 20 at a time with **More**.
  Each row gives the model and the run it binds, what was asked, the
  generation expected, the last step, the engine's reason and the outcome.
  **Show** reads it in full below.
- **Adoption**, read by its exact id from `GET /api/v1/backtest/adoptions/<id>`:
  the candidate, role, kind, run, outcome and step, the model before and after,
  the model adopted for Practice when the adoption bound one, and the
  qualification evidence it rested on (qualified, independent, policy, receipt
  and valid until, in IST).
- **Model files**, from `GET /api/v1/backtest/evaluation/model-files`: each
  saved model and retrained signal bundle in the engine's model folders, by
  file name, with when it was written (IST) and how many are ready. Each is
  **Ready** (the model copy, Perpetual for the signal model or ONNX for the
  advisor and the forest, and a manifest that matches it, with the model's
  kind, feature count and labels), **Missing model copy**, **Missing
  manifest** or **Manifest does not match**, with the engine's reason in
  words: a different model's name, a model kind it does not write, an input
  or output that differs from the export, a training record it does not
  write, a copy changed after the manifest was written, a manifest that is
  not JSON, too large or unreadable.
  The engine gives no path.
- **Retraining**, from `GET /api/v1/backtest/evaluation/retraining`: the
  signal model retraining attempts the engine holds since it started, newest
  first: the instrument, when (IST), test and training accuracy, the drift,
  how long it took, the engine's reason, and **Accepted**, **Old model kept**
  or **Did not finish**. Older attempts are only in the engine's retraining
  log, which this route does not read.

The lists, model files, retraining and the Live qualification record are read
when the window opens, on Refresh and when the session changes; a list that
this session may not read (an API key, or a session without the operator's
read scope), a part the engine is not keeping, and an answer the desk cannot
read each get their own words. A wrong id, a run this session may not read and
adoptions that are not open get their own words too.

Adopting a model for Practice stays in the terminal for now; the window says
so. Once the engine has adopted a signal model and written its Perpetual copy
and manifest, the chart and the option chain show that model's calls; see
[Model signals](../apps/desk/README.md#model-signals).

A test in `apps/desk/core/src/signals/tests/journey.rs` walks the whole path
with no Studio or engine running: the Train tab's routes against Studio's
hand-written fixtures (start, progress to `complete`, the run listed as
completed), the Evaluation window's reads against the engine's recorded
answers on loopback (the signal model's run, the adoption that bound it for
Practice, its model file ready with a Perpetual copy), then the adopted
Perpetual copy and manifest written into a workspace (the scorer's test
signal model, `crates/models/tests/vectors/signal_perpetual.*`). It checks that the calls the desk works out are
that model's own, that a later adoption replaces them, and that a
half-written adoption scores nothing.

Not shown: walk-forward results. The engine computes them on a POST and stores
none.

### The React evaluation screens

The evidence reads of the React terminal's Testing evidence panel, and
`readEvaluationEvidence` for experiments, trials and adoptions, are frozen by
comments in their source: fixes only.

| React feature | Call | Where it goes | Reason |
| --- | --- | --- | --- |
| Read an experiment by id | Keep | Evaluation, Model run | Same route, same exact id |
| Read a trial by id | Merge | Evaluation, Model run | The desk reads a run's trials together and shows them side by side |
| Read an adoption by id | Keep | Evaluation, Adoption | Same route, same exact id |
| Qualification evidence on an adoption | Keep | Evaluation, Adoption | Shown under the adoption it belongs to |
| Live qualification probe | Merge | Evaluation, Decision model | One line from ping, beside the Practice and Live state |
| Evidence notice text | Merge | Each section's own words | The desk says found, unknown, refused and not open apart |
| Read a training job by id | Later | Stays in React | Moves with lineage and reconcile |
| Run a backtest | Later | Stays in React | The desk writes nothing yet |
| Score a trial against a suite | Later | Stays in React | A write; the desk writes nothing yet |
| Adopt a model | Later | Stays in React | A write that changes what Practice trades with |
| Reconcile an adoption | Later | Stays in React | A write; moves with adopting |
| Walk-forward card in the Lab | Later | Stays in React | The engine computes it on a POST and keeps no result to read |
| Lists of runs and adoptions | Merge | Evaluation, Runs and Adoptions | React has none; the desk lists them from the engine's list routes, and a picked row is read by id as React reads one |

## Retire into Unsloth Studio

The operator's decisions of 15 Dec set what stays:

- Cloud AI runs only through the operator's ChatGPT sign-in, with Codex. Codex
  stays an agent engine on the order path; risk limits, the daily loss cap and
  the kill switch are untouched.
- OpenCode, Gemini CLI and API-key-only providers are dropped.
- No Claude Code bridge, no MCP bridge, no Telegram.
- Local AI (chat, RAG, Data Recipes, training) runs in Unsloth Studio.

Each row is one item and what happens to it. **Keep** stays as it is. **Move
to Unsloth Studio** means Unsloth Studio now does the job: the React screen is frozen (fixes
only) and the server code stays while other features import it. **Cut** was
removed in this step, with its routes, settings and tests. **Later** needs a
decision or a step of its own; the reason says why.

### React AI Centre and its catalogue entries

| Item | Where | Decision | Reason |
|---|---|---|---|
| AI Centre route `/ai` | `terminal/src/routes/AIRoute.tsx` | Cut | Replaced by a small screen: "AI now lives in the desk's Studio window", with an **Open Unsloth Studio** link to `http://127.0.0.1:8888` (Unsloth Studio's own default port) only. The old route's own test went with it. |
| Practice agent panel | `terminal/src/routes/ai/AgentPanel.tsx` | Keep (frozen) | Still shown on `/ai` in Practice, so a running Practice agent can be watched and stopped (square off). The desk's **Agent** widget now does the same. |
| Strategy suggestions, regime and sentiment panels | `terminal/src/routes/ai/{AISuggestionsPanel,RegimePanel,SentimentPanel}.tsx` | Later (frozen) | No longer mounted. They are market tools, not chat; whether they move to the desk or go is open. Their tests still run. |
| AI Advisor chat widget | `terminal/src/widgets/utility/AIAdvisor` | Move to Unsloth Studio | Frozen by the Assistant step (#582). Still in the widget catalogue until the terminal goes. |
| AI tutor pill | `terminal/src/components/help/AITutorPill.tsx` | Move to Unsloth Studio (frozen) | Chat is Unsloth Studio's Assistant tab. Shown from the top bar until the terminal goes. |
| Catalogue entry `ai-centre` | `terminal/src/layout/appCatalog.ts`, `appLayouts.ts`, `appWidgetFactory.tsx` | Keep | Renamed "AI in Studio"; it opens the new `/ai` screen. |
| Catalogue entry `knowledge-library` | same files | Move to Unsloth Studio | Opens the frozen knowledge screen below. |
| Model routing panel | `terminal/src/components/help/ModelRoutingPanel.tsx` | Later | Drives the service-task router, which still uses the cloud providers in the Later rows below. |
| AI backends widget | `terminal/src/widgets/utility/AIBackends` | Keep | Now lists Codex and Hermes only. |

### Python provider layer

| Item | Where | Decision | Reason |
|---|---|---|---|
| OpenAI with ChatGPT sign-in (`chatgpt_oauth`) | `llm_provider_profiles.py`, `service_oauth.py`, `chatgpt_responses` protocol | Keep | The one cloud path the operator chose. |
| Gemini, DeepSeek, Groq, Mistral, Together, NVIDIA, Cerebras | `llm_provider_profiles.py`, `llm_client.py`, `serviceProviders.ts`, `serviceConnectionControls.ts` | Cut | API-key-only clouds with no service-task route. A stale setting naming one now fails with "This LLM provider was retired". |
| Anthropic `oauth` auth mode and Claude Code OAuth tokens | `llm_provider_profiles.py`, `llm_client.py`, terminal AI settings and setup step | Cut | No Claude Code. Anthropic keys are always sent as `x-api-key`; the terminal's settings store (v12) drops a stored OAuth choice. |
| Anthropic, OpenRouter and Grok with an API key, and OpenAI with an API key | `llm_provider_profiles.py`, `service_task_protocols.py`, `service_task_dispatch.py` | Later | They feed the service-task router that agents on the order path use, and signed receipt fixtures name `openrouter_chat`. Removing them needs its own change and its own tests. |
| Custom OpenAI-compatible host | `llm_provider_profiles.py` (`custom`), `unsloth_chat` protocol | Keep | This is how the engine reaches Unsloth Studio. |
| Managed Ollama runtime | `ollama_runtime.py`, `local_ai_routes.py`, AI settings | Later | Unsloth Studio replaces it, and the desk's Assistant and Train steps have landed (#582, #587); its removal needs a change of its own. |
| Hermes (Nous) provider and agent backend | `llm_provider_profiles.py`, `agent_backends/hermes_session.py` | Later | A local host, not a cloud key; whether it stays beside Unsloth Studio is the operator's call. |
| Service provider catalogue | `service_providers.py`, `service_profiles.py`, `service_provider_routes.py` | Keep | Derived from the profiles, so it shrank with them (17 AI descriptors). |

### Agent backends

| Item | Where | Decision | Reason |
|---|---|---|---|
| Codex | `agent_backends/codex_session.py` | Keep | The chosen agent engine on the order path. |
| Claude Code (API key and OAuth) | `agent_backends/profiles.py` | Cut | No Claude Code bridge. |
| Cerebras agent backend | `agent_backends/profiles.py` | Cut | API-key provider dropped. |
| Antigravity | `agent_backends/antigravity_session.py` | Cut | Not on the operator's list; removed with its tests. |
| OpenCode | `flinttrade_gateway/adapter.py`, `crates/view/tests/vectors/engine/broker_catalogue.json` | Later | Exists only as a client-config hint in the broker catalogue for a broker's hosted service, pinned by Rust golden vectors. Goes with the broker MCP hints. |
| Gemini CLI | none | Cut | Nothing in the code base. |
| Broker MCP hints and leftovers | broker connect UI, native account routes, `order_rules.py`, `order_routes.py` | Later | On the order path or in the broker catalogue; MCP was dropped, but these need their own careful change. |
| `mcp_bridge.py` | `flinttrade_ai/mcp_bridge.py` | Later | Not an MCP server: a read-only intent parser that order-outcome tests use. Rename it when it is next touched. |
| Agent routes `/ai/agents/backends`, `/ai/agents/run` | `operations_routes.py` | Keep | Serve Codex and Hermes. |

### RAG and knowledge

| Item | Where | Decision | Reason |
|---|---|---|---|
| Knowledge library, selector and version actions | `terminal/src/components/help/KnowledgeSelector.tsx`, `KnowledgeVersionActions.tsx`, `services/knowledgeApi.ts`, `services/knowledgeScope.ts` | Move to Unsloth Studio (frozen) | Unsloth Studio does RAG. |
| Learning permissions (training consent) | `terminal/src/components/help/LearningPermissions.tsx` | Move to Unsloth Studio (frozen) | Training moves to Unsloth Studio's Train tab (#587). |
| Knowledge ingest, store, runtime, RAG pipeline, memory RAG | `flinttrade_ai/knowledge_*.py`, `rag.py`, `rag_pipeline.py`, `memory_rag.py` | Move to Unsloth Studio | Server code stays: the autonomous agent, trade reflection and the skill system import it, and the knowledge routes use it. |
| Knowledge routes and task context | `flinttrade_core/knowledge_routes.py`, `knowledge_integration.py`, `knowledge_task_context.py` | Move to Unsloth Studio | Server code stays: `training_integration` reads the learning-consent ledger from `knowledge_integration`. |

### Other

| Item | Where | Decision | Reason |
|---|---|---|---|
| Telegram | `telegram_routes.py`, `telegram_config.py` and about 40 source files besides tests | Later | Dropped by the operator, but it is wired into alerts and settings across the engine; it needs a step of its own. |
| Stored workspace settings that name a retired provider | engine workspace | Cut, no migration | There are no users yet; such a setting fails closed with a clear message. |
