from __future__ import annotations

from flinttrade_core import llm_provider_profiles as profile_module
from flinttrade_core.llm_provider_profiles import (
    LLM_PROVIDER_BY_ID,
    LLM_PROVIDER_PROFILES,
    RETIRED_LLM_PROVIDER_IDS,
    LLMProvider,
)


def test_live_catalogue_has_no_lmstudio_id_and_names_the_custom_host() -> None:
    assert "lmstudio" not in LLM_PROVIDER_BY_ID
    custom = LLM_PROVIDER_BY_ID["custom"]
    assert custom.display_name == "Custom (OpenAI-compatible)"
    assert custom.requires_host is True
    assert LLM_PROVIDER_BY_ID["ollama"].managed_runtime is True


def test_profiles_cover_every_llm_enum_exactly_once() -> None:
    assert tuple(profile.provider_id for profile in LLM_PROVIDER_PROFILES) == tuple(
        provider.value for provider in LLMProvider
    )
    assert set(LLM_PROVIDER_BY_ID) == {provider.value for provider in LLMProvider}


def test_retired_providers_and_claude_oauth_are_gone() -> None:
    for retired in RETIRED_LLM_PROVIDER_IDS:
        assert retired not in LLM_PROVIDER_BY_ID
    assert LLM_PROVIDER_BY_ID["anthropic"].auth_modes == ("api_key",)
    assert "claude-code-oauth" not in LLM_PROVIDER_BY_ID
    assert "chatgpt_oauth" in LLM_PROVIDER_BY_ID["openai"].auth_modes


def test_core_profiles_do_not_publish_a_shadow_service_descriptor_authority() -> None:
    assert not hasattr(profile_module, "llm_provider_descriptors")
