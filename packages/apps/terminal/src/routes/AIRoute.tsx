/**
 * AI now lives in the desk's Studio window.
 *
 * The old AI Centre (advisor chat, signals, suggestions, regime, sentiment and
 * agent panels) was retired. Local AI runs in Unsloth Studio, which the desk
 * runs and opens in its Studio window; cloud AI runs through Codex with the
 * operator's ChatGPT sign-in. See docs/desk-studio.md.
 *
 * The "Open Unsloth Studio" link points only at the local Studio address.
 * The Practice agent panel stays here, so a running Practice agent can still
 * be watched and stopped (square off) until that control moves to the desk.
 */

import { Bot, ExternalLink } from "lucide-react";
import AgentPanel from "@/routes/ai/AgentPanel";
import { useModeStore } from "@/stores/modeStore";

export const UNSLOTH_STUDIO_URL = "http://127.0.0.1:5120";

export default function AIRoute() {
  const mode = useModeStore((state) => state.mode);
  return (
    <main
      aria-labelledby="ai-studio-heading"
      className="flex h-full w-full flex-col items-center justify-center gap-6 overflow-auto p-6"
    >
      <section className="max-w-md space-y-4 text-center">
        <Bot size={32} className="mx-auto text-text-muted" aria-hidden="true" />
        <h1 id="ai-studio-heading" className="text-lg font-semibold text-text-primary">
          AI now lives in the desk&apos;s Studio window
        </h1>
        <p className="text-sm text-text-secondary">
          Chat, knowledge, data recipes and training run in Unsloth Studio on this
          computer. Open the Studio window in the desk, or open Studio here if it is
          already running.
        </p>
        <a
          href={UNSLOTH_STUDIO_URL}
          target="_blank"
          rel="noreferrer noopener"
          className="inline-flex items-center gap-2 rounded border border-border-default px-4 py-2 text-sm font-medium text-text-primary hover:bg-surface-hover"
        >
          Open Unsloth Studio
          <ExternalLink size={14} aria-hidden="true" />
        </a>
      </section>
      {mode === "practice" && (
        <section aria-label="Practice agent" className="w-full max-w-3xl">
          <AgentPanel />
        </section>
      )}
    </main>
  );
}
