import { describe, it, expect } from "vitest";
import {
  LLM_PROVIDERS,
  LOCAL_PROVIDERS,
  providerSelection,
  selectionForLlmSettings,
} from "../llmProviders";
import { LLM_PROVIDER_PROFILES } from "@/generated/serviceProviders";

describe("llmProviders", () => {
  it("uses managed Ollama as the local runtime without an LM Studio dependency", () => {
    const ids = LLM_PROVIDERS.map((p) => p.id);
    const ollama = LLM_PROVIDERS.find((provider) => provider.id === "ollama");
    expect(ids).toContain("ollama");
    expect(ids).not.toContain("lmstudio");
    expect(ollama?.requiresHost).toBe(false);
    expect(ollama?.requiresApiKey).toBe(false);
    expect(ollama?.defaultHost).toBeUndefined();
    expect(LOCAL_PROVIDERS.has("ollama")).toBe(true);
    expect(LOCAL_PROVIDERS.has("lmstudio")).toBe(false);
    const custom = LLM_PROVIDERS.find((provider) => provider.id === "custom");
    expect(custom?.name).toBe("Custom (OpenAI-compatible)");
    expect(custom?.requiresHost).toBe(true);
    expect(LLM_PROVIDER_PROFILES.map((profile) => profile.providerId)).not.toContain("lmstudio");
  });

  it("exposes Hermes as a local, host-based agent-model provider (matches the backend HERMES provider)", () => {
    const hermes = LLM_PROVIDERS.find((p) => p.id === "hermes");
    expect(hermes).toBeDefined();
    expect(hermes?.requiresHost).toBe(true);
    expect(hermes?.requiresApiKey).toBe(false); // local Ollama/vLLM host
    expect(hermes?.defaultHost).toBeUndefined();
    expect(LOCAL_PROVIDERS.has("hermes")).toBe(true);
  });

  it("does not classify an arbitrary Custom endpoint as local", () => {
    expect(LOCAL_PROVIDERS.has("custom")).toBe(false);
  });

  it("every host-less provider declares an API-key requirement", () => {
    for (const p of LLM_PROVIDERS) {
      if (!p.requiresHost) expect(typeof p.requiresApiKey).toBe("boolean");
    }
  });

  it("defines provider-specific nonblank model defaults except for Custom", () => {
    for (const provider of LLM_PROVIDERS) {
      if (provider.id === "custom") {
        expect(provider.defaultModel).toBe("");
      } else {
        expect(provider.defaultModel?.trim()).not.toBe("");
      }
    }
    expect(LLM_PROVIDERS.find((provider) => provider.id === "ollama")?.defaultModel).toBe("qwen3:8b");
    expect(LLM_PROVIDERS.find((provider) => provider.id === "openai")?.defaultModel).toBe("gpt-4o-mini");
  });

  it("projects each backend provider once and lists no retired provider", () => {
    const backendIds = LLM_PROVIDER_PROFILES.map((provider) => provider.providerId);
    expect(backendIds).toHaveLength(7);
    expect(new Set(backendIds)).toHaveLength(7);
    expect(LLM_PROVIDERS.map((provider) => provider.id)).toEqual(backendIds);
    for (const retired of ["claude-code-oauth", "nvidia", "gemini", "cerebras"]) {
      expect(backendIds).not.toContain(retired);
      expect(LLM_PROVIDERS.map((provider) => provider.name)).not.toContain("Claude Code (OAuth)");
    }
  });

  it("maps every selection to its own provider with an API key", () => {
    expect(providerSelection("anthropic")).toEqual({ provider: "anthropic", authMode: "api-key" });
    expect(providerSelection(" OpenAI ")).toEqual({ provider: "openai", authMode: "api-key" });
    expect(selectionForLlmSettings("anthropic", "api-key")).toBe("anthropic");
  });
});
