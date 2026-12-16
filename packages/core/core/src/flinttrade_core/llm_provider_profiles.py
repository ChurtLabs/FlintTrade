"""Canonical static facts for supported LLM providers.

Cloud AI runs through the operator's ChatGPT sign-in with Codex and local AI
runs in Unsloth Studio, so the API-key-only clouds that nothing else needed
were retired; see ``docs/desk-studio.md``. Their ids stay listed in
:data:`RETIRED_LLM_PROVIDER_IDS` so a stale setting fails with a clear message.
"""

from __future__ import annotations

from dataclasses import dataclass
from enum import StrEnum
from types import MappingProxyType


class LLMProvider(StrEnum):
    """Supported LLM provider identifiers."""

    OLLAMA = "ollama"
    ANTHROPIC = "anthropic"
    OPENAI = "openai"
    GROK = "grok"
    OPENROUTER = "openrouter"
    HERMES = "hermes"
    CUSTOM = "custom"


RETIRED_LLM_PROVIDER_IDS = frozenset(
    {"gemini", "deepseek", "groq", "mistral", "together", "nvidia", "cerebras"}
)
RETIRED_LLM_PROVIDER_ERROR = (
    "This LLM provider was retired; run local AI in Unsloth Studio through a "
    "Custom OpenAI-compatible host, or use Codex with your ChatGPT sign-in"
)


@dataclass(frozen=True, slots=True)
class LLMProviderProfile:
    """One static provider configuration, without connection state or secrets."""

    provider_id: str
    display_name: str
    endpoint_template: str
    auth_modes: tuple[str, ...]
    api_key_env: str = ""
    trust_destination: str = ""
    default_host: str = ""
    default_model: str = ""
    requires_host: bool = False
    managed_runtime: bool = False


LLM_PROVIDER_PROFILES: tuple[LLMProviderProfile, ...] = (
    LLMProviderProfile(
        provider_id=LLMProvider.OLLAMA,
        display_name="Ollama (Managed)",
        endpoint_template="{host}/v1/chat/completions",
        auth_modes=(),
        default_model="qwen3:8b",
        managed_runtime=True,
    ),
    LLMProviderProfile(
        provider_id=LLMProvider.ANTHROPIC,
        display_name="Anthropic",
        endpoint_template="https://api.anthropic.com/v1/messages",
        auth_modes=("api_key",),
        api_key_env="ANTHROPIC_API_KEY",
        trust_destination="https://api.anthropic.com",
        default_model="claude-3-5-haiku-20241022",
    ),
    LLMProviderProfile(
        provider_id=LLMProvider.OPENAI,
        display_name="OpenAI",
        endpoint_template="https://api.openai.com/v1/chat/completions",
        auth_modes=("api_key", "chatgpt_oauth"),
        api_key_env="OPENAI_API_KEY",
        trust_destination="https://api.openai.com",
        default_model="gpt-4o-mini",
    ),
    LLMProviderProfile(
        provider_id=LLMProvider.GROK,
        display_name="Grok (xAI)",
        endpoint_template="https://api.x.ai/v1/chat/completions",
        auth_modes=("api_key",),
        api_key_env="GROK_API_KEY",
        trust_destination="https://api.x.ai",
        default_model="grok-3-mini",
    ),
    LLMProviderProfile(
        provider_id=LLMProvider.OPENROUTER,
        display_name="OpenRouter",
        endpoint_template="https://openrouter.ai/api/v1/chat/completions",
        auth_modes=("api_key",),
        api_key_env="OPENROUTER_API_KEY",
        trust_destination="https://openrouter.ai",
        default_model="openai/gpt-4o-mini",
    ),
    LLMProviderProfile(
        provider_id=LLMProvider.HERMES,
        display_name="Hermes (Nous)",
        endpoint_template="{host}/v1/chat/completions",
        auth_modes=(),
        api_key_env="HERMES_API_KEY",
        default_model="hermes-3",
        requires_host=True,
    ),
    LLMProviderProfile(
        provider_id=LLMProvider.CUSTOM,
        display_name="Custom (OpenAI-compatible)",
        endpoint_template="{host}/v1/chat/completions",
        auth_modes=("api_key",),
        requires_host=True,
    ),
)

LLM_PROVIDER_BY_ID = MappingProxyType({profile.provider_id: profile for profile in LLM_PROVIDER_PROFILES})
LLM_SERVICE_PROVIDER_IDS = tuple(f"llm:{profile.provider_id}" for profile in LLM_PROVIDER_PROFILES)
LLM_SERVICE_PROVIDER_BY_ID = MappingProxyType(dict(zip(LLM_SERVICE_PROVIDER_IDS, LLM_PROVIDER_PROFILES, strict=True)))


def _connection_requirements(profile: LLMProviderProfile) -> tuple[str, ...]:
    if profile.managed_runtime:
        return ("managed_runtime",)
    if profile.requires_host:
        return ("authenticated_endpoint",) if "api_key" in profile.auth_modes else ("operator_endpoint",)
    if profile.provider_id == LLMProvider.ANTHROPIC:
        return ("api_key_or_oauth",)
    return ("api_key",) if "api_key" in profile.auth_modes else ()
