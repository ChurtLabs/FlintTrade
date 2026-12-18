/**
 * AI now lives in the desk's Studio window.
 *
 * The old AI Centre (advisor chat, signals, suggestions, regime, sentiment and
 * agent panels) was retired. Local AI runs in Unsloth Studio, which the user
 * installs and runs with Studio's own installer and the desk connects to in
 * its Studio window; cloud AI runs through Codex with the operator's ChatGPT
 * sign-in. See docs/desk-studio.md.
 *
 * The "Open Unsloth Studio" link points only at Studio's own default address
 * on this computer (port 8888).
 * In Practice the Agent button stays here and opens the Autonomous Agent
 * panel, so a running Practice agent can still be watched and stopped (square
 * off) until that control moves to the desk. The panel and its reads exist
 * only while it is open in Practice; any other mode removes both.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { Bot, ExternalLink, X } from "lucide-react";
import AgentPanel from "@/routes/ai/AgentPanel";
import { useModeStore } from "@/stores/modeStore";

export const UNSLOTH_STUDIO_URL = "http://127.0.0.1:8888";

const AGENT_PANEL_TITLE = "Autonomous Agent";

function PracticeAgentDialog({ onClose }: { onClose: () => void }) {
  const closeButtonRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    closeButtonRef.current?.focus();
  }, []);

  useEffect(() => {
    function handleKeyDown(event: KeyboardEvent) {
      if (event.key === "Escape") onClose();
    }
    document.addEventListener("keydown", handleKeyDown);
    return () => document.removeEventListener("keydown", handleKeyDown);
  }, [onClose]);

  return (
    <div
      role="dialog"
      aria-label={AGENT_PANEL_TITLE}
      className="absolute inset-y-0 right-0 z-20 flex w-full max-w-lg flex-col border-l border-glass-l1 bg-glass-chrome shadow-2xl backdrop-blur-md"
    >
      <div className="flex shrink-0 items-center gap-3 border-b border-glass-l1 bg-glass-l2 px-5 py-4">
        <Bot className="h-4 w-4 text-accent" aria-hidden="true" />
        <h2 className="flex-1 font-heading text-sm font-semibold text-text-primary">
          {AGENT_PANEL_TITLE}
        </h2>
        <button
          ref={closeButtonRef}
          type="button"
          onClick={onClose}
          aria-label="Close panel"
          className="flex h-7 w-7 items-center justify-center rounded-full text-text-muted transition-colors hover:bg-surface-hover hover:text-text-primary"
        >
          <X className="h-4 w-4" aria-hidden="true" />
        </button>
      </div>
      <div className="min-h-0 flex-1 overflow-auto p-5 pb-24">
        <AgentPanel />
      </div>
    </div>
  );
}

export default function AIRoute() {
  const mode = useModeStore((state) => state.mode);
  const [agentOpen, setAgentOpen] = useState(false);
  const closeAgent = useCallback(() => setAgentOpen(false), []);
  const practice = mode === "practice";

  return (
    <main
      aria-labelledby="ai-studio-heading"
      className="relative flex h-full w-full flex-col items-center justify-center gap-6 overflow-auto p-6"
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
        <div className="flex flex-wrap items-center justify-center gap-3">
          <a
            href={UNSLOTH_STUDIO_URL}
            target="_blank"
            rel="noreferrer noopener"
            className="inline-flex items-center gap-2 rounded border border-border-default px-4 py-2 text-sm font-medium text-text-primary hover:bg-surface-hover"
          >
            Open Unsloth Studio
            <ExternalLink size={14} aria-hidden="true" />
          </a>
          {practice && (
            <button
              type="button"
              onClick={() => setAgentOpen(true)}
              aria-pressed={agentOpen}
              className="inline-flex items-center gap-2 rounded border border-border-default px-4 py-2 text-sm font-medium text-text-primary hover:bg-surface-hover"
            >
              <Bot size={14} aria-hidden="true" />
              Agent
            </button>
          )}
        </div>
      </section>
      {practice && agentOpen && <PracticeAgentDialog onClose={closeAgent} />}
    </main>
  );
}
