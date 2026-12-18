"""Tests for LLM client backends: core profile projection and Anthropic auth.

Claude Code OAuth tokens and the API-key-only clouds (Cerebras and others) were
retired (see ``docs/desk-studio.md``). Anthropic credentials are always sent as
``x-api-key``; OpenAI-compatible hosts use Bearer auth.
"""

from __future__ import annotations

from unittest.mock import MagicMock

import pytest

from flinttrade_ai.llm_client import (
    _PROVIDER_API_KEY_ENV,
    _PROVIDER_URLS,
    LLMClient,
    LLMConfig,
    LLMMessage,
    LLMProvider,
    resolve_endpoint,
)
from flinttrade_core.llm_provider_profiles import LLM_PROVIDER_PROFILES, LLMProvider as CoreLLMProvider

pytestmark = pytest.mark.unit

_OPENAI_PAYLOAD = {
    "choices": [{"message": {"content": "ok"}, "finish_reason": "stop"}],
    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
    "model": "echo",
}
_ANTHROPIC_PAYLOAD = {
    "content": [{"type": "text", "text": "ok"}],
    "usage": {"input_tokens": 1, "output_tokens": 1},
    "model": "echo",
    "stop_reason": "end_turn",
}
_MSGS = [LLMMessage(role="user", content="hi")]


def _fake_response(payload: dict) -> MagicMock:
    resp = MagicMock()
    resp.status_code = 200
    resp.json.return_value = payload
    resp.text = ""
    return resp


class _FakeStream:
    """Minimal context-manager stand-in for ``httpx.Client.stream``."""

    def __init__(self, lines: list[str]) -> None:
        self._lines = lines

    def __enter__(self) -> MagicMock:
        resp = MagicMock()
        resp.iter_lines.return_value = iter(self._lines)
        return resp

    def __exit__(self, *_args: object) -> bool:
        return False


# ---------------------------------------------------------------------------
# Core profile projection and retired providers.
# ---------------------------------------------------------------------------



def test_llm_client_backend_maps_are_core_profile_projections() -> None:
    assert LLMProvider is CoreLLMProvider
    assert _PROVIDER_URLS == {
        profile.provider_id: profile.endpoint_template for profile in LLM_PROVIDER_PROFILES
    }
    assert _PROVIDER_API_KEY_ENV == {
        profile.provider_id: profile.api_key_env
        for profile in LLM_PROVIDER_PROFILES
        if profile.api_key_env
    }


@pytest.mark.parametrize(
    "provider", ["gemini", "deepseek", "groq", "mistral", "together", "nvidia", "cerebras"]
)
def test_retired_provider_is_refused_with_a_clear_message(provider: str) -> None:
    assert provider not in _PROVIDER_URLS
    with pytest.raises(ValueError, match="retired"):
        LLMClient(config=LLMConfig(provider=provider, host="", model="m", api_key="k"))


def test_resolve_endpoint_keeps_the_fixed_cloud_endpoint() -> None:
    assert resolve_endpoint("openrouter", "ignored") == _PROVIDER_URLS["openrouter"]


# ---------------------------------------------------------------------------
# Anthropic auth — the credential is always a Console API key.
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("token", ["sk-ant-api03-key", "sk-ant-oat01-tok", "cc-oauth-tok"])
def test_anthropic_credential_always_uses_x_api_key(token: str) -> None:
    cfg = LLMConfig(provider="anthropic", host="", model="claude-sonnet-4", api_key=token)
    client = LLMClient(config=cfg)
    client._http.post = MagicMock(return_value=_fake_response(_ANTHROPIC_PAYLOAD))

    resp = client.chat(_MSGS)

    assert resp.success, resp.error
    headers = client._http.post.call_args.kwargs["headers"]
    assert headers["x-api-key"] == token
    assert headers["anthropic-version"] == "2023-06-01"
    assert "Authorization" not in headers
    assert "anthropic-beta" not in headers
    assert "x-app" not in headers
    client.close()


def test_anthropic_stream_api_key_uses_x_api_key() -> None:
    cfg = LLMConfig(provider="anthropic", host="", model="claude-sonnet-4", api_key="sk-ant-api03-key")
    client = LLMClient(config=cfg)
    client._http.stream = MagicMock(return_value=_FakeStream([]))

    list(client.chat_stream(_MSGS))

    headers = client._http.stream.call_args.kwargs["headers"]
    assert headers["x-api-key"] == "sk-ant-api03-key"
    assert "Authorization" not in headers
    assert "anthropic-beta" not in headers
    client.close()


# ---------------------------------------------------------------------------
# Credential hygiene — a whitespace-wrapped token must be trimmed before send
# so auth doesn't break on a stray newline from a copy-paste or config file.
# ---------------------------------------------------------------------------


def test_anthropic_api_key_is_trimmed_before_send() -> None:
    cfg = LLMConfig(provider="anthropic", host="", model="claude-sonnet-4", api_key="  sk-ant-api03-key\n")
    client = LLMClient(config=cfg)
    client._http.post = MagicMock(return_value=_fake_response(_ANTHROPIC_PAYLOAD))

    assert client.chat(_MSGS).success
    headers = client._http.post.call_args.kwargs["headers"]
    assert headers["x-api-key"] == "sk-ant-api03-key"
    assert "Authorization" not in headers
    client.close()


def test_openai_compat_token_is_trimmed_before_send() -> None:
    cfg = LLMConfig(provider="openrouter", host="", model="some/model", api_key="  or-secret  ")
    client = LLMClient(config=cfg)
    client._http.post = MagicMock(return_value=_fake_response(_OPENAI_PAYLOAD))

    assert client.chat(_MSGS).success
    headers = client._http.post.call_args.kwargs["headers"]
    assert headers["Authorization"] == "Bearer or-secret"
    client.close()
