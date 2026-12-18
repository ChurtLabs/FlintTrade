"""Declarative catalogue of supported agent backends.

Layer 1 of the agent-backend stack. An :class:`AgentBackendProfile` is a
pure, frozen description of one backend — how to recognise it (an LLM
provider config, or a CLI binary on ``PATH``), how to invoke it, and which
auth model it uses. The registry (layer 2) turns these descriptions into
detection + session-construction behaviour.

Two agent runtimes are catalogued. Both are subprocess/entrypoint agents
detected by whether their CLI is on ``PATH``: ``codex`` (``cli_agent``) and
``hermes`` (``acp_agent``). Cloud AI runs only through the operator's ChatGPT
sign-in with Codex; local chat, RAG and training live in Unsloth Studio. The
Claude Code, Cerebras and Antigravity (Gemini) backends were retired into
Studio, see ``docs/desk-studio.md``. The ``llm`` kind stays so a registered
chat backend is still described honestly, but none is catalogued.
"""

from __future__ import annotations

from dataclasses import dataclass
from enum import StrEnum
from typing import Any


class AgentBackendKind(StrEnum):
    """The three backend categories.

    * ``llm`` — an OpenAI/Anthropic-compatible chat provider driven through
      ``LLMClient``; no subprocess of its own.
    * ``cli_agent`` — a stand-alone agent CLI spawned as a subprocess.
    * ``acp_agent`` — an agent bridged over its ACP stdio entrypoint.
    """

    LLM = "llm"
    CLI_AGENT = "cli_agent"
    ACP_AGENT = "acp_agent"


class AgentAuthMode(StrEnum):
    """How a backend authenticates.

    * ``api_key`` — an operator-supplied API key (file-backed LLM secret).
    * ``cli_managed`` — the CLI/entrypoint owns its own login (``codex
      login``, Hermes' own auth); FlintTrade never touches those credentials.
    * ``none`` — no auth required.
    """

    API_KEY = "api_key"
    CLI_MANAGED = "cli_managed"
    NONE = "none"


@dataclass(frozen=True)
class AgentBackendProfile:
    """A declarative description of one agent backend.

    Attributes:
        id: Stable catalogue identifier (e.g. ``"codex"``).
        display_name: Human-readable, British-English label for the UI.
        kind: The :class:`AgentBackendKind` category.
        auth_mode: The :class:`AgentAuthMode` this backend uses.
        description: Short British-English summary shown in the backends UI.
        llm_provider: For ``kind == llm`` only — the ``LLMProvider`` value
            whose configured provider + key gates readiness. ``None`` for
            agent runtimes.
        detect_binaries: For agent runtimes — candidate binary names probed
            on ``PATH`` (first found wins). Empty for LLM backends.
        invocation: For agent runtimes — the full argv used to launch a
            streaming session (e.g. ``("codex", "app-server")``).
        version_args: For agent runtimes — args appended to the binary to
            read its version during detection (never runs a task).
    """

    id: str
    display_name: str
    kind: AgentBackendKind
    auth_mode: AgentAuthMode
    description: str = ""
    llm_provider: str | None = None
    detect_binaries: tuple[str, ...] = ()
    invocation: tuple[str, ...] = ()
    version_args: tuple[str, ...] = ("--version",)

    @property
    def is_llm(self) -> bool:
        """Whether this is an LLM chat/completion backend."""
        return self.kind == AgentBackendKind.LLM

    @property
    def is_cli_agent(self) -> bool:
        """Whether this is a stand-alone CLI agent runtime."""
        return self.kind == AgentBackendKind.CLI_AGENT

    @property
    def is_acp_agent(self) -> bool:
        """Whether this is an ACP-bridged agent runtime."""
        return self.kind == AgentBackendKind.ACP_AGENT

    @property
    def requires_binary(self) -> bool:
        """Whether detection is by a CLI/entrypoint on ``PATH``."""
        return self.kind in (AgentBackendKind.CLI_AGENT, AgentBackendKind.ACP_AGENT)

    def to_dict(self) -> dict[str, Any]:
        """Return a JSON-friendly dict for the backends route/UI."""
        return {
            "id": self.id,
            "display_name": self.display_name,
            "kind": str(self.kind),
            "auth_mode": str(self.auth_mode),
            "description": self.description,
            "llm_provider": self.llm_provider,
            "detect_binaries": list(self.detect_binaries),
            "invocation": list(self.invocation),
            "requires_binary": self.requires_binary,
        }


# --- Agent runtimes (subprocess / ACP entrypoints) ------------------------

CODEX = AgentBackendProfile(
    id="codex",
    display_name="Codex CLI",
    kind=AgentBackendKind.CLI_AGENT,
    auth_mode=AgentAuthMode.CLI_MANAGED,
    description="OpenAI Codex CLI app-server — newline-delimited JSON-RPC over stdio.",
    detect_binaries=("codex",),
    invocation=("codex", "app-server"),
)

HERMES = AgentBackendProfile(
    id="hermes",
    display_name="Hermes Agent (ACP)",
    kind=AgentBackendKind.ACP_AGENT,
    auth_mode=AgentAuthMode.CLI_MANAGED,
    description="Nous Hermes agent bridged over its ACP stdio entrypoint.",
    detect_binaries=("hermes", "hermes-acp"),
    invocation=("hermes", "acp"),
)


# Ordered catalogue of every supported backend. The registry seeds itself
# from this tuple; ``list_backends`` preserves this order.
AGENT_BACKEND_CATALOGUE: tuple[AgentBackendProfile, ...] = (
    CODEX,
    HERMES,
)

# Convenience id → profile map over the catalogue (registry is the mutable one).
CATALOGUE_BY_ID: dict[str, AgentBackendProfile] = {p.id: p for p in AGENT_BACKEND_CATALOGUE}

# The canonical list of catalogue ids, in declaration order.
CATALOGUE_IDS: tuple[str, ...] = tuple(p.id for p in AGENT_BACKEND_CATALOGUE)
