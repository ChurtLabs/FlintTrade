# Desk Studio: the desk runs Unsloth Studio

Phase 8 makes Unsloth Studio FlintTrade's local AI engine; the desk runs it in
a Studio window of its own. The Engine, Assistant and Train tabs are described
in their own steps of Phase 8. This file starts with the inventory that retires
the old AI Centre into Studio.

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
