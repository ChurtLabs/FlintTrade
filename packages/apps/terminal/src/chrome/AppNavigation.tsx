import { Link, useLocation } from "react-router";
import { useSystemDiagnostics } from "@/hooks/useSystemDiagnostics";
import { appForPath } from "@/layout/appCatalog";
import { useShallow } from "zustand/react/shallow";
import { isConnectedReadBroker } from "@/lib/connectedReadChrome";
import { isBrokerAccountMatch, useBrokerStore } from "@/stores/brokerStore";
import { useLayoutStatusStore } from "@/stores/layoutStatusStore";
import type { BrokerAccount } from "@/types/broker";
import type { SessionMode } from "@/lib/modeClaim";
import { TESTING_STATUS_SCOPE } from "@/lib/executionScopeLine";
import { operatorModeName } from "@/lib/operatorModeLabel";
import { useAuthStore } from "@/stores/authStore";
import { useModeStore } from "@/stores/modeStore";
import { HelpFooterSlot } from "@/components/help/HelpFooter";
import SystemStatusMenu from "./SystemStatusMenu";

function percent(value: unknown, scope: unknown) {
  return scope === "host" && typeof value === "number" && Number.isFinite(value) ? `${value.toFixed(1)}%` : "Unavailable";
}
export function brokerStatusWord(mode: SessionMode, account: BrokerAccount | undefined): string {
  if (mode === "explore" || !account) return "Not connected";
  if (account.status === "token_expired") return "Session expired";
  if (account.status !== "connected") return "Not connected";
  return isConnectedReadBroker(account.broker) ? "Connected (read)" : "Connected";
}
const MODE_TEXT = {
  explore: "text-[var(--color-mode-example)]",
  practice: "text-[var(--color-mode-practice)]",
  live: "text-[var(--color-mode-live)]",
  unavailable: "text-text-muted",
} as const;
export function SystemStatusBar() {
  const authenticated = useAuthStore(s => s.status === "logged-in");
  const mode = useModeStore(s => s.mode);
  const location = useLocation();
  const health = useSystemDiagnostics();
  const layoutSaved = useLayoutStatusStore(s => s.saved);
  const account = useBrokerStore(useShallow(s => s.accounts.find(a => isBrokerAccountMatch(a, s.activeAccountId)) ?? s.accounts.find(a => a.source === "native")));
  const data = authenticated && mode !== "explore" ? health.data?.resources : undefined;
  const metric = (value: unknown): Record<string, unknown> => value && typeof value === "object" ? value as Record<string, unknown> : {};
  const host = "hidden min-[1920px]:inline";
  return <footer className="flex h-[var(--ft-status-h)] shrink-0 flex-nowrap items-center gap-4 overflow-hidden whitespace-nowrap border-t border-border-default bg-surface-base px-2 text-xs text-text-secondary" data-testid="system-status-bar">
    <span data-testid="status-mode" className={`flex shrink-0 items-center gap-1.5 ${MODE_TEXT[mode]}`}><span data-mode-dot aria-hidden="true" className="size-1.5 rounded-full bg-current" />{operatorModeName(mode)}</span>
    {appForPath(location.pathname) === "testing"
      ? <span className="min-w-0 truncate">{TESTING_STATUS_SCOPE}</span>
      : <span className="shrink-0" data-testid="status-broker">Broker {brokerStatusWord(mode, account)}</span>}
    <span className="min-w-0 truncate">Core {data ? health.isError ? "Last known · refresh failed" : String(data.status ?? "Unmeasured") : "Unavailable"}</span>
    <span className={`font-mono ${host}`}>CPU {percent(metric(data?.cpu).used_pct, metric(data?.cpu).scope)}</span>
    <span className={`font-mono ${host}`}>RAM {percent(metric(data?.memory).used_pct, metric(data?.memory).scope)}</span>
    <span className={`font-mono ${host}`}>GPU {percent(metric(data?.gpu).used_pct, metric(data?.gpu).scope)}</span>
    {layoutSaved === null ? null : <span className="ml-auto shrink-0" data-testid="status-layout">{layoutSaved ? "Layout saved" : "Layout not saved"}</span>}
    <Link className={`${layoutSaved === null ? "ml-auto " : ""}shrink-0 font-medium text-accent hover:underline`} to="/system">System</Link>
    <SystemStatusMenu compact />
    <HelpFooterSlot />
  </footer>;
}
