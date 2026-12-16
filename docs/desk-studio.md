# Desk Studio: the desk runs Unsloth Studio

Phase 8 makes Unsloth Studio FlintTrade's local AI engine. `flinttrade-studio`
holds the pin, the install plan, the launch command, the watchdog and the typed
client as data with no input or output of its own (see the Studio section of
[RUST.md](RUST.md)). This step gives the desk the processes and the loopback
HTTP that bring that crate to life, in a Studio window of its own.

## Where it lives

A window of its own, like the Journal and Automation, opened from the View
menu, the profile menu or Ctrl+Shift+U (Cmd+Shift+U on a Mac); Escape closes
it. It has two tabs, **Engine** and **Assistant**. The Datasets, Training and
Evaluation tabs come in later steps of Phase 8. Settings is unchanged. The
React terminal's AI chat (the AI Advisor widget) is frozen by the Assistant
step: fixes only, as the [Assistant](#assistant) section lists.

The Engine tab shows whether Studio is installed, the pinned version
(2026.10.2 with its short commit), the install profile, the engine's state,
restarts in the last 30 minutes, its address, whether the desk holds its keys,
and the paths of the Studio folder and its two logs.

## What it runs

Nothing starts until the user presses a button.

- **Install** runs the pinned install plan for the chosen profile (**Chat and models** or
  **Chat, models and training**) on a background thread: fetch the source
  into `<workspace>/studio/src`, check out the pinned commit, check that the
  commit is the pinned one, then run Unsloth's own installer with its home at
  `<workspace>/studio/home`. A source already there is not fetched again. Every
  step's output goes to `<workspace>/studio/install.log`, and the tab shows
  which step is running or which one stopped. Windows is refused before
  anything runs, since the pinned installer cannot be held to one version
  there. The desk opened without a workspace (the bench) has nowhere to
  install and says so.
- **Start** first checks whether anything already answers on
  `127.0.0.1:5120`. If something does, the desk starts nothing, stops nothing
  and says another program has the address. Otherwise it runs
  `studio/home/bin/unsloth studio --host 127.0.0.1 --port 5120 --silent
  --no-cloudflare` with its output in `<workspace>/studio/studio.log`.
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
  after five seconds), never another program. Quitting the desk stops it too.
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
