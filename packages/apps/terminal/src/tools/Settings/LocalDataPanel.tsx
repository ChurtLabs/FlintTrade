/**
 * FROZEN: this panel takes fixes only. Tick capture and the local price
 * store moved to the native desk's Settings > Data (apps/desk), read only.
 * See docs/desk-data.md.
 *
 * LocalDataPanel — local data-store status.
 *
 * Two cards inside Settings → Data:
 *   1. Tick capture — recorder status (enabled/running/count) + capture
 *      watchlist from /api/v1/data/ticks/status. Native capture is unavailable
 *      until a source is supported; retained local stores remain queryable.
 *   2. Local OHLCV store — per-interval row/symbol counts from
 *      /v1/historify/bars/summary (what the downloader has actually saved).
 */

import { useQuery } from "@tanstack/react-query";
import { z } from "zod";
import { Activity, Database, Loader2, AlertTriangle } from "lucide-react";
import { get, getV1 } from "@/services/ftApi.helpers";
import { SectionTitle } from "./shared";

// --- Tick capture status -----------------------------------------------------

const tickInstrumentSchema = z.object({
  exchange: z.string().min(1),
  symbol: z.string().min(1),
});

const tickStatusSchema = z.object({
  enabled: z.boolean(),
  running: z.boolean(),
  connected: z.boolean(),
  tick_count: z.number().int().nonnegative(),
  persisted_tick_count: z.number().int().nonnegative().optional(),
  pending_tick_count: z.number().int().nonnegative().optional(),
  dropped_tick_count: z.number().int().nonnegative().optional(),
  watchlist: z.record(z.string(), z.array(tickInstrumentSchema)),
  hint: z.string().optional(),
  last_error: z.string().optional(),
});

type TickInstrument = z.infer<typeof tickInstrumentSchema>;
type TickStatus = z.infer<typeof tickStatusSchema>;

async function fetchTickStatus(): Promise<TickStatus> {
  const payload = await get<unknown>("data/ticks/status");
  const result = tickStatusSchema.safeParse(payload);
  if (!result.success) throw new Error("Tick capture status response was malformed.");
  return result.data;
}

const CAPTURE_WATCHLIST_MODES = ["ltp", "quote", "depth"] as const;

function getCaptureWatchlist(watchlist?: Record<string, TickInstrument[]>): TickInstrument[] {
  const instruments: TickInstrument[] = [];
  const seen = new Set<string>();

  for (const mode of CAPTURE_WATCHLIST_MODES) {
    for (const instrument of watchlist?.[mode] ?? []) {
      const identity = `${instrument.exchange}:${instrument.symbol}`.toUpperCase();
      if (seen.has(identity)) continue;
      seen.add(identity);
      instruments.push(instrument);
    }
  }
  return instruments;
}

// --- Local OHLCV store summary ----------------------------------------------

const storeTableSchema = z.object({
  rows: z.number().int().nonnegative(),
  symbols: z.number().int().nonnegative(),
  first: z.string().min(1).nullable(),
  last: z.string().min(1).nullable(),
});

const storeSummarySchema = z.object({
  tables: z.record(z.string().min(1), storeTableSchema),
});

type StoreTable = z.infer<typeof storeTableSchema>;

async function fetchStoreSummary(): Promise<Record<string, StoreTable>> {
  const payload = await getV1<unknown>(
    "historify/bars/summary",
  );
  const result = storeSummarySchema.safeParse(payload);
  if (!result.success) throw new Error("OHLCV summary response was malformed.");
  return result.data.tables;
}

// --- Panel --------------------------------------------------------------------

export function LocalDataPanel() {
  const tickQuery = useQuery({
    queryKey: ["tick-capture-status"],
    queryFn: fetchTickStatus,
    refetchInterval: 30_000,
    retry: false,
  });

  const storeQuery = useQuery({
    queryKey: ["local-store-summary"],
    queryFn: fetchStoreSummary,
    staleTime: 60_000,
    retry: false,
  });

  const tick = tickQuery.data;
  const captureWatchlist = getCaptureWatchlist(tick?.watchlist);
  const persistedTickCount = tick?.persisted_tick_count ?? tick?.tick_count ?? 0;
  const pendingTickCount = tick?.pending_tick_count ?? Math.max(0, (tick?.tick_count ?? 0) - persistedTickCount);
  const droppedTickCount = tick?.dropped_tick_count ?? 0;
  const hasStoredTickStats = persistedTickCount > 0 || (tick?.tick_count ?? 0) > 0
    || pendingTickCount > 0 || droppedTickCount > 0 || captureWatchlist.length > 0;
  const nonEmptyTables = Object.entries(storeQuery.data ?? {}).filter(([, t]) => t.rows > 0);
  const tickState = tickQuery.isPending
    ? { label: "checking", className: "bg-surface-hover text-text-muted" }
    : tickQuery.isError
      ? { label: "unavailable", className: "bg-red-500/15 text-loss" }
      : !tick?.enabled
        ? { label: "unavailable", className: "bg-surface-hover text-text-muted" }
        : tick.last_error && tick.running && tick.connected
          ? { label: "degraded", className: "bg-red-500/15 text-loss" }
          : tick.running && tick.connected
            ? { label: "recording", className: "bg-green-500/15 text-green-500" }
            : tick.running
              ? {
                  label: tick.last_error ? "reconnecting" : "connecting",
                  className: "bg-amber-500/15 text-amber-500",
                }
              : tick.last_error
                ? { label: "error", className: "bg-red-500/15 text-loss" }
                : { label: "stopped", className: "bg-amber-500/15 text-amber-500" };

  return (
    <div className="space-y-4">
      <SectionTitle>Local Data</SectionTitle>

      {/* Tick capture status */}
      <div className="p-3 rounded bg-surface-card border border-border-default space-y-2">
        <div className="flex items-center gap-2 text-xs font-semibold text-text-primary">
          <Activity size={13} /> Tick capture
          <span className={`text-[12px] px-1.5 py-0.5 rounded ${tickState.className}`}>{tickState.label}</span>
        </div>
        {tickQuery.isPending ? (
          <div className="text-xs text-text-muted flex items-center gap-1">
            <Loader2 size={11} className="animate-spin" /> Checking tick capture status…
          </div>
        ) : tickQuery.isError ? (
          <div className="text-xs text-loss">Tick capture status unavailable.</div>
        ) : (
          <>
            {!tick?.enabled && (
              <div className="text-xs text-text-muted">
                {tick?.hint ??
                  "Native tick capture is unavailable until a native source is supported. Existing local data and downloads remain available."}
              </div>
            )}
            {tick && (tick.enabled || hasStoredTickStats) && (
              <div className="text-xs text-text-muted">
                {persistedTickCount.toLocaleString("en-IN")} persisted ·{" "}
                {tick.tick_count.toLocaleString("en-IN")} received ·{" "}
                {pendingTickCount.toLocaleString("en-IN")} pending ·{" "}
                {droppedTickCount.toLocaleString("en-IN")} dropped ·{" "}
                {captureWatchlist.map((i) => i.symbol).join(", ") || "no symbols"}
              </div>
            )}
          </>
        )}
        {!tickQuery.isPending && !tickQuery.isError && tick?.last_error && (
          <div className="text-xs text-loss break-words">{tick.last_error}</div>
        )}
      </div>

      {/* Local OHLCV store summary */}
      <div className="p-3 rounded bg-surface-card border border-border-default space-y-2">
        <div className="flex items-center gap-2 text-xs font-semibold text-text-primary">
          <Database size={13} /> Local OHLCV store
        </div>
        {storeQuery.isLoading ? (
          <div className="text-xs text-text-muted flex items-center gap-1">
            <Loader2 size={11} className="animate-spin" /> Loading…
          </div>
        ) : storeQuery.isError ? (
          <div role="alert" className="text-xs text-loss flex items-center gap-1">
            <AlertTriangle size={12} className="shrink-0" />
            {storeQuery.error instanceof Error
              ? storeQuery.error.message
              : "Local OHLCV store unavailable"}
          </div>
        ) : nonEmptyTables.length === 0 ? (
          <div className="text-xs text-text-muted">
            Nothing downloaded yet — use the download button above.
          </div>
        ) : (
          <table className="w-full text-xs">
            <thead>
              <tr className="text-[12px] uppercase tracking-wide text-text-muted">
                <th className="text-left font-medium py-0.5">Table</th>
                <th className="text-right font-medium py-0.5">Rows</th>
                <th className="text-right font-medium py-0.5">Symbols</th>
                <th className="text-right font-medium py-0.5">Last bar</th>
              </tr>
            </thead>
            <tbody>
              {nonEmptyTables.map(([name, t]) => (
                <tr key={name} className="border-t border-border-default/50">
                  <td className="py-0.5 font-mono">{name}</td>
                  <td className="py-0.5 text-right font-mono tabular-nums">{t.rows.toLocaleString("en-IN")}</td>
                  <td className="py-0.5 text-right font-mono tabular-nums">{t.symbols}</td>
                  <td className="py-0.5 text-right font-mono tabular-nums">{t.last ? t.last.slice(0, 10) : "—"}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
