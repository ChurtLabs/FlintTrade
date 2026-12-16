/** Shared UI projections of generated, canonical LLM provider profiles. */

import { LLM_PROVIDER_PROFILES } from "@/generated/serviceProviders";
import type { LlmProviderId } from "@/generated/serviceProviders";

export type { LlmProviderId } from "@/generated/serviceProviders";

export interface LLMProviderConfig {
  id: LlmProviderId;
  name: string;
  requiresApiKey: boolean;
  requiresHost: boolean;
  defaultHost?: string;
  defaultModel: string;
}

/** The only frontend auth mode. The Claude Code OAuth choice was retired
 * (cloud AI runs through Codex with a ChatGPT sign-in; see docs/desk-studio.md). */
export type LlmAuthMode = "api-key";

function requiresApiKey(profile: (typeof LLM_PROVIDER_PROFILES)[number]): boolean {
  return (profile.authModes as readonly string[]).includes("api_key");
}

export const LLM_PROVIDERS: readonly LLMProviderConfig[] = [
  ...LLM_PROVIDER_PROFILES.map((profile) => ({
    id: profile.providerId,
    name: profile.displayName,
    requiresApiKey: requiresApiKey(profile),
    requiresHost: profile.requiresHost,
    defaultHost: profile.defaultHost || undefined,
    defaultModel: profile.defaultModel,
  })),
];

export const LOCAL_PROVIDERS = new Set<string>(
  LLM_PROVIDER_PROFILES
    .filter((profile) => profile.managedRuntime || (profile.requiresHost && !requiresApiKey(profile)))
    .map((profile) => profile.providerId),
);

export function normaliseLlmHost(provider: string, host: string | null | undefined): string {
  return provider.trim().toLowerCase() === "ollama" ? "" : String(host ?? "");
}

export function providerSelection(selection: string): { provider: string; authMode: LlmAuthMode } {
  return { provider: selection.trim().toLowerCase(), authMode: "api-key" };
}

export function selectionForLlmSettings(provider: string, _authMode?: LlmAuthMode): string {
  return provider.trim().toLowerCase();
}
