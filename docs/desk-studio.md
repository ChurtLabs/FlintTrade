# Desk Studio: the desk runs Unsloth Studio

Phase 8 makes Unsloth Studio FlintTrade's local AI engine. `flinttrade-studio`
holds the pin, the install plan, the launch command, the watchdog and the typed
client as data with no input or output of its own (see the Studio section of
[RUST.md](RUST.md)). This step gives the desk the processes and the loopback
HTTP that bring that crate to life, in a Studio window of its own.

## Where it lives

A window of its own, like the Journal and Automation, opened from the View
menu, the profile menu or Ctrl+Shift+U (Cmd+Shift+U on a Mac); Escape closes
it. It has three tabs, **Engine**, **Assistant** and **Train**. The Datasets
tab comes in a later step of Phase 8. Evaluation is a window of its own, not a
Studio tab, because it reads the engine and the Studio window reaches no engine
route; see [Evaluation](#evaluation). Settings is unchanged. The
React terminal's AI chat (the AI Advisor widget) is frozen by the Assistant
step, and its training form by the Train step: fixes only, as the
[Assistant](#assistant) and [Train](#train) sections list.

The Engine tab shows whether Studio is installed, the pinned version
(2026.10.2 with its short commit), the install profile, whether its packages
are hash-checked against FlintTrade's lock, the engine's state, restarts in
the last 30 minutes, its address, whether the desk holds its keys, and the
paths of the Studio folder and its two logs.

## What it runs

Nothing starts until the user presses a button.

- **Install** runs the pinned install plan for the chosen profile (**Chat and models** or
  **Chat, models and training**) on a background thread: fetch the source
  into `<workspace>/studio/src`, check out the pinned commit, check that the
  commit is the pinned one, then run Unsloth's own installer with its home at
  `<workspace>/studio/home` (`install.sh` on Linux and macOS, `install.ps1`
  through Windows PowerShell on Windows). A source already there is not
  fetched again. Every step's output goes to `<workspace>/studio/install.log`,
  and the tab shows which step is running or which one stopped. The desk
  opened without a workspace (the bench) has nowhere to install and says so.
- **Windows.** On Windows on x86-64 (Intel or AMD) the desk runs the pinned
  `install.ps1` with `powershell.exe -NoLogo -NoProfile -NonInteractive
  -ExecutionPolicy RemoteSigned -File`, as Unsloth's own desktop app does.
  That installer always asks for unsloth-zoo's main branch, so the desk runs
  it with `UV_OVERRIDE` naming a file that holds unsloth-zoo at the pinned
  commit, then installs unsloth-zoo at that commit itself (**Installing
  unsloth-zoo at the pinned version**); the freeze check then requires that
  commit. Windows on Arm is refused before anything runs.
- **The hashed lock.** For **Chat and models** on Linux x86-64, Apple Silicon
  and Windows x86-64, the install is held to FlintTrade's own lock
  (`crates/studio/locks`, see its README): Unsloth's installer runs with
  `UV_EXCLUDE_NEWER` set to the lock's date, the desk checks that Studio's
  Python is 3.13 (the Windows installer can pick another it finds on the
  computer, which stops the install), then the desk writes the lock to
  `studio/home/flinttrade/studio-lock.txt` and reinstalls every locked
  package with `uv pip install --require-hashes --no-deps --reinstall`, with a
  uv cache of its own in `studio/home/flinttrade/uv-cache`, and finally
  compares `uv pip freeze` with the lock. A package missing, extra or at
  another version stops the install, and the install log lists what differs.
  The Packages line says "Hash-checked against FlintTrade's lock". The
  training profile, Linux on Arm and Intel Macs have no lock yet: there the
  install is Unsloth's installer alone, as before, and the Packages line says
  "Not hash-checked" and why. Training on Windows still gets the pinned
  unsloth-zoo. Upstream pins only minimum versions for much of
  the stack and publishes no hashes, which is why the lock is FlintTrade's
  own.
- **Start** first checks whether anything already answers on
  `127.0.0.1:5120`. If something does, the desk starts nothing, stops nothing
  and says another program has the address. Otherwise it runs
  `studio/home/bin/unsloth studio --host 127.0.0.1 --port 5120 --silent
  --no-cloudflare` with its output in `<workspace>/studio/studio.log`. On
  Windows the installer's `unsloth.exe` is an unsigned launcher, so the desk
  runs what it runs: `studio\home\unsloth_studio\Scripts\python.exe -X utf8
  -c <Unsloth's own launcher lines> studio --host 127.0.0.1 --port 5120
  --silent --no-cloudflare`, the same arguments.
- **The watchdog** is `flinttrade_studio::watchdog`, driven every half second
  by a steady clock. It probes `GET /api/liveness` through the desk's own
  loopback transport (the same one the engine link uses), gives Studio two
  minutes to come up, restarts it after three missed probes or an exit with
  waits of 2, 5, 15 and 60 seconds, and gives up after five restarts in 30
  minutes until the user presses Start again. A server on the port that
  answers but is not Studio makes the desk stop its own process and stop
  restarting.
- **Stop** stops only the Studio the desk
  started (its whole process group on Linux and macOS, asked first and forced
  after five seconds; on Windows only its own process, so a helper Studio
  started, such as llama-server, may outlive it), never another program. Quitting the desk stops it too.
- **Open Studio in the browser** opens Studio's own page at its loopback address in the
  system browser, only while Studio is running.

## Keys

Each time Studio comes up, the desk signs in as Studio's owner and mints the
two keys `flinttrade-studio` describes: the Assistant's key and the engine's
key. It writes the desktop secret with Studio's own
`provision-desktop-auth` only when the secret file is missing, reads it, signs
in for a session, revokes keys an earlier run left under FlintTrade's two
names (keys under any other name are the owner's own and never touched), mints
both keys for one day, then drops the session. On an install with several
accounts Studio gives no session and the desk mints nothing, and says so.
**Get new keys** mints them again.

## What it never does

- It places, changes or cancels no order, and does not talk to the engine.
- It binds nothing but `127.0.0.1` and opens no tunnel or public link.
- It never writes a key, the session or the secret down, and never puts one
  in a log; the keys live in memory and are overwritten when dropped.
- It stops no program it did not start.
- It installs or starts nothing on its own.

## Assistant

The Assistant is a chat with a model running on this computer in Studio. It
lives in two places that share **one conversation**: the Studio window's
Assistant tab and the Assistant widget in the Utilities group. A message sent
in one shows in the other, and Stop or New chat in one acts on both.

- **Models.** The tab lists Studio's models (`GET /v1/models`), each shown as
  loaded or not loaded, with **Refresh list**. **Use for chat** picks the
  model the chat talks to. **Load** and **Unload** use the engine's key, since
  Studio keeps those for its owner; listing models and chatting use the
  Assistant's key only.
- **Chat.** A message list, a message box, **Send** (or Enter), **Stop** while
  the answer is being written and **New chat**. The answer streams in as
  Studio writes it, over the desk's loopback transport: `127.0.0.1` only, a
  short connect timeout, two minutes with no new text before it gives up, and
  at most 4 MiB in one answer. Stop closes the connection; the text so far
  stays and is marked stopped.
- **Memory only.** The conversation lives in memory and is gone when the desk
  closes or New chat is pressed. Nothing of it is written to disk or a log.
- **Plain problems.** When Studio is not running, is still signing in, has no
  model chosen, refuses the key, times out, breaks off or sends something the
  desk cannot read, the Assistant says so in everyday words. When Studio
  refuses the key, the desk asks for new keys once and asks you to send again.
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
| Streamed answers | Keep | Assistant, over loopback | Studio streams; the desk reads it piece by piece |
| Fallback to a whole answer | Cut | Not rebuilt | Studio always streams; a broken stream is said in words |
| Conversation shared with the AI tutor pill | Merge | One conversation for tab and widget | The desk has one Assistant in two places |
| Clear chat | Merge | New chat | Same act, one name |
| Model status and the box switched off until ready | Merge | The status line and the model list | Studio's own state replaces the advisor probe |
| Order proposal cards (Approve, Reject) | Later | Stays in React | AI orders come only after Phase 9 |
| Saved chats and their search | Later | Stays in React | The desk keeps chats in memory only for now |
| Voice input | Later | Stays in React | Not part of this step |
| The open symbol as context | Later | Stays in React | Not part of this step |
| Cloud providers and keys | Merge | The Studio | Phase 8 moves AI to Studio; cloud AI only through the owner's own sign-in, decided later |

## Train

The Train tab fine-tunes a model, or a decision model, in Studio on this
computer. It drives Studio only: the Laya sidecar the desk already uses is not
touched, and a trained model is not put to use by this step. Every request goes
with the engine key, FlintTrade's own guard, since Studio has no scopes at the
pinned commit.

- **The form.** A base model (a Hugging Face id or a folder Studio can read),
  a dataset file (the full path of a `.parquet`, `.jsonl`, `.json` or `.csv`
  file on this computer), the method (**LoRA**, **QLoRA** or **Full**), the
  **Decision model** toggle and the settings: epochs, learning rate, batch
  size, gradient accumulation, sequence length, a step limit, and the LoRA
  rank and alpha for LoRA and QLoRA. An empty box leaves the field out of the
  request, so Studio uses its own value, shown in grey: 1 epoch, `2e-4`,
  batch 1, accumulation 1, 2048 tokens, rank 16 and alpha 16 at the pin. The
  desk checks every box against the ranges Studio accepts before it sends
  anything.
- **Methods.** Studio takes `LoRA/QLoRA` and `Full Finetuning` (and
  `Continued Pretraining`, not offered yet). LoRA sends `load_in_4bit` false,
  QLoRA true, and Full false, since a full fine-tune is 16-bit.
- **Decision models.** With the toggle on, QLoRA is not offered and
  `load_in_4bit` is left out: Studio trains decision models in 16-bit, fills
  every field left empty from the checkpoint's own recipe (2.5e-5 as a full
  fine-tune's rate when the recipe has none), and lets only its owner start
  the run. The engine key is minted by the owner, so it counts.
- **Start.** The desk reads the file, refuses one over Studio's 500 MB upload
  limit before reading it, and copies it into Studio with
  `POST /api/hub/datasets/upload`, the route Studio's own pages use; there is
  no training-only upload route at the pin. It then starts the run with the
  stored path under a fresh start request id. When the start's answer is
  lost, it asks `GET /api/train/start-requests/{id}` what became of it rather
  than starting a second run, then acknowledges the request. Studio refuses a
  start over the API while a chat answer is being written; the tab shows
  Studio's words.
- **While it runs.** Progress comes from `POST /api/train/progress`, a stream
  of named events (`progress`, `heartbeat`, `complete`, `error`, `busy`),
  opened again from the last event id when it breaks off. The tab shows the
  phase, a progress bar, the step, loss, epoch and time left, and the loss
  chart, which `GET /api/train/metrics` fills again when the tab opens on a
  run already going. The status and the GPU (name, load, memory, temperature
  and power from `GET /api/train/hardware`) are read every five seconds.
- **Stop** asks Studio to stop that job at its next safe step and keep the
  model so far (`POST /api/train/stop` with the job's id, so a newer run is
  never stopped by mistake).
- **Last runs** lists Studio's ten newest runs with how they ended, when they
  started in IST, how long they took and their final loss, or Studio's words
  when one failed.
- **Never.** It places, changes or cancels no order, talks to no engine
  route, and keeps no key or dataset bytes in a log. One run at a time:
  Start is off while a run goes.

Studio's run phases are `idle`, `loading_model`, `loading_dataset`,
`configuring`, `training`, `finalizing`, `completed`, `error` and `stopped`;
a run ends in `completed`, `error` or `stopped`. Past runs read `running`,
`completed`, `stopped` or `error`. There is no `success`.

### The React training form

The Optional training section of the React terminal's Testing evidence
panel is frozen by a comment in its source: fixes only.

| React feature | Call | Where it goes | Reason |
| --- | --- | --- | --- |
| Start a training run | Merge | Train tab, Start training | The desk drives Studio itself, with a local dataset file |
| Training method and format as free text | Merge | Method buttons; format `auto` | The desk offers only what Studio takes; Studio works the format out |
| Decision training choice | Keep | Decision model toggle | Same choice; the desk also turns QLoRA off for it |
| Request cancellation | Merge | Stop | Stop keeps the model so far and names the job |
| Registered remote (Hugging Face) dataset | Later | Stays in React | The desk takes a local file first; the datasets crate comes later |
| Prepared request with batch and run lineage | Later | Stays in React | Lineage moves with evaluation |
| Reconcile an exact training job | Later | Stays in React | Moves with evaluation |
| Training job evidence reads | Later | Stays in React | Moves with evaluation |
| Delete training data (never enabled) | Cut | Not rebuilt | Studio has no deletion route at the pin |
| Continued pretraining | Later | Not offered yet | Studio takes it, but not for decision models; a later step |

## Evaluation

The Evaluation window reads how the engine judged a model and which model it
put to use. It is a window of its own, opened from the View menu, the profile
menu or Ctrl+Shift+E (Cmd+Shift+E on a Mac); Escape closes it. It reads the
engine on this computer with the session the System section signs in with, and
writes nothing. Without a session (Demo, signed out, engine not running) it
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
  **Ready** (the ONNX copy and a manifest that matches it, with the model's
  kind, feature count and labels), **Missing ONNX copy**, **Missing
  manifest** or **Manifest does not match**, with the engine's reason in
  words: a different model's name, a model kind it does not export, an input
  or output that differs from the export, an ONNX copy changed after the
  manifest was written, a manifest that is not JSON, too large or unreadable.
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
so.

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

## Retire into Studio

The operator's decisions of 15 Dec set what stays:

- Cloud AI runs only through the operator's ChatGPT sign-in, with Codex. Codex
  stays an agent engine on the order path; risk limits, the daily loss cap and
  the kill switch are untouched.
- OpenCode, Gemini CLI and API-key-only providers are dropped.
- No Claude Code bridge, no MCP bridge, no Telegram.
- Local AI (chat, RAG, Data Recipes, training) runs in Unsloth Studio.

Each row is one item and what happens to it. **Keep** stays as it is. **Move
to Studio** means Studio now does the job: the React screen is frozen (fixes
only) and the server code stays while other features import it. **Cut** was
removed in this step, with its routes, settings and tests. **Later** needs a
decision or a step of its own; the reason says why.

### React AI Centre and its catalogue entries

| Item | Where | Decision | Reason |
|---|---|---|---|
| AI Centre route `/ai` | `terminal/src/routes/AIRoute.tsx` | Cut | Replaced by a small screen: "AI now lives in the desk's Studio window", with an **Open Unsloth Studio** link to `http://127.0.0.1:5120` only. The old route's own test went with it. |
| Practice agent panel | `terminal/src/routes/ai/AgentPanel.tsx` | Keep (frozen) | Still shown on `/ai` in Practice, so a running Practice agent can be watched and stopped (square off). Moves to the desk later. |
| Strategy suggestions, regime and sentiment panels | `terminal/src/routes/ai/{AISuggestionsPanel,RegimePanel,SentimentPanel}.tsx` | Later (frozen) | No longer mounted. They are market tools, not chat; whether they move to the desk or go is open. Their tests still run. |
| AI Advisor chat widget | `terminal/src/widgets/utility/AIAdvisor` | Move to Studio | Frozen by the Assistant step (#582). Still in the widget catalogue until the terminal goes. |
| AI tutor pill | `terminal/src/components/help/AITutorPill.tsx` | Move to Studio (frozen) | Chat is Studio's Assistant tab. Shown from the top bar until the terminal goes. |
| Catalogue entry `ai-centre` | `terminal/src/layout/appCatalog.ts`, `appLayouts.ts`, `appWidgetFactory.tsx` | Keep | Renamed "AI in Studio"; it opens the new `/ai` screen. |
| Catalogue entry `knowledge-library` | same files | Move to Studio | Opens the frozen knowledge screen below. |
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
| Managed Ollama runtime | `ollama_runtime.py`, `local_ai_routes.py`, AI settings | Later | Studio replaces it, but the desk's Studio steps are still open (#582, #587). Retire it once they land. |
| Hermes (Nous) provider and agent backend | `llm_provider_profiles.py`, `agent_backends/hermes_session.py` | Later | A local host, not a cloud key; whether it stays beside Studio is the operator's call. |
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
| Knowledge library, selector and version actions | `terminal/src/components/help/KnowledgeSelector.tsx`, `KnowledgeVersionActions.tsx`, `services/knowledgeApi.ts`, `services/knowledgeScope.ts` | Move to Studio (frozen) | Studio does RAG. |
| Learning permissions (training consent) | `terminal/src/components/help/LearningPermissions.tsx` | Move to Studio (frozen) | Training moves to Studio's Train tab (#587). |
| Knowledge ingest, store, runtime, RAG pipeline, memory RAG | `flinttrade_ai/knowledge_*.py`, `rag.py`, `rag_pipeline.py`, `memory_rag.py` | Move to Studio | Server code stays: the autonomous agent, trade reflection and the skill system import it, and the knowledge routes use it. |
| Knowledge routes and task context | `flinttrade_core/knowledge_routes.py`, `knowledge_integration.py`, `knowledge_task_context.py` | Move to Studio | Server code stays: `training_integration` reads the learning-consent ledger from `knowledge_integration`. |

### Other

| Item | Where | Decision | Reason |
|---|---|---|---|
| Telegram | `telegram_routes.py`, `telegram_config.py` and about 70 source files | Later | Dropped by the operator, but it is wired into alerts and settings across the engine; it needs a step of its own. |
| Stored workspace settings that name a retired provider | engine workspace | Cut, no migration | There are no users yet; such a setting fails closed with a clear message. |
