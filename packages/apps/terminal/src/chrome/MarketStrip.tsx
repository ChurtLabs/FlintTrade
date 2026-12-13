import { useAtomValue } from "jotai";
import { indicesSummaryAtom } from "@/atoms/marketAtoms";
import { useFeedFreshness } from "@/hooks/useFeedFreshness";
import { useOperatorMarketSession } from "@/hooks/useOperatorMarketSession";
import type { FeedFreshness } from "@/lib/feedFreshness";
import type { MarketSessionInfo } from "@/lib/market";
import { cn } from "@/lib/utils";
import { useModeStore } from "@/stores/modeStore";
import type { WsTick } from "@/types/marketData";
import { withExampleTickerPrices } from "./exampleTickerPrices";

export type StripFreshnessState = "example" | "live" | "delayed" | "stale" | "disconnected" | "unknown" | "closed";

export interface StripFreshness {
  state: StripFreshnessState;
  /** Always shown, including at the narrowest width. */
  word: string;
  /** Clock or age after the word; the clock drops at 1280px, the age never does. */
  detail: string | null;
  detailAlwaysVisible: boolean;
  title?: string;
}

const STRIP_QUOTES = [
  { source: "NIFTY 50", label: "NIFTY 50", hide: "" },
  { source: "SENSEX", label: "SENSEX", hide: "max-[1360px]:hidden" },
  { source: "BANK NIFTY", label: "BANK NIFTY", hide: "max-[1441px]:hidden" },
  { source: "VIX", label: "INDIA VIX", hide: "max-[1441px]:hidden" },
] as const;

export function istClock(at: number): string {
  return new Date(at).toLocaleTimeString("en-GB", {
    timeZone: "Asia/Kolkata",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  });
}

function sessionWord(session: MarketSessionInfo): string {
  if (session.status === "cas") return "Pre-open";
  if (session.status === "closed" || session.status === "post-close") return "Closed";
  return "Open";
}

export function stripFreshness(freshness: FeedFreshness, session: MarketSessionInfo, now: number): StripFreshness {
  const lastTickAt = freshness.ageMs === null ? null : now - freshness.ageMs;
  if (freshness.state === "sample") return { state: "example", word: "Example data", detail: null, detailAlwaysVisible: false };
  if (session.status === "closed") {
    return { state: "closed", word: "Closed", detail: lastTickAt === null ? null : `last ${istClock(lastTickAt)} IST`, detailAlwaysVisible: false };
  }
  if (freshness.state === "live") return { state: "live", word: sessionWord(session), detail: `${istClock(now)} IST`, detailAlwaysVisible: false };
  if (freshness.state === "delayed") {
    return { state: "delayed", word: "Delayed", detail: `${istClock(now)} IST`, detailAlwaysVisible: false, title: "Polling quotes. Stream offline." };
  }
  if (freshness.state === "stale") return { state: "stale", word: "Stale", detail: freshness.ageLabel, detailAlwaysVisible: true };
  if (lastTickAt !== null && freshness.label !== "No live feed (Practice)") {
    return { state: "disconnected", word: "Disconnected", detail: `last ${istClock(lastTickAt)} IST`, detailAlwaysVisible: false };
  }
  return { state: "unknown", word: "Feed unknown", detail: null, detailAlwaysVisible: false };
}

const FRESHNESS_TONE: Record<StripFreshnessState, string> = {
  example: "text-text-muted",
  live: "text-text-muted",
  delayed: "text-[var(--color-warning-text,var(--color-warning))]",
  stale: "text-[var(--color-warning-text,var(--color-warning))]",
  disconnected: "text-loss",
  unknown: "text-text-muted",
  closed: "text-text-muted",
};

function signed(value: number, digits = 2): string {
  const text = Math.abs(value).toLocaleString("en-IN", { minimumFractionDigits: digits, maximumFractionDigits: digits });
  return `${value > 0 ? "+" : value < 0 ? "−" : ""}${text}`;
}

function Quote({ label, tick, dim, plain, className }: { label: string; tick: WsTick | null; dim: boolean; plain: boolean; className: string }) {
  const ltp = tick?.ltp != null && tick.ltp > 0 ? tick.ltp : null;
  const change = tick?.change ?? null;
  const pct = tick?.pct ?? null;
  const tone = plain || change === null || change === 0 ? "" : change > 0 ? "text-profit" : "text-loss";
  const price = ltp === null ? "—" : ltp.toLocaleString("en-IN", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  return (
    <span className={cn("flex shrink-0 items-baseline gap-1.5 whitespace-nowrap", className)} aria-label={`${label}: ${price}`} data-testid="market-strip-quote">
      <span className="text-xs font-medium text-text-secondary">{label}</span>
      <span className={cn("font-mono text-[13px] tabular-nums", dim ? "text-text-muted" : "text-text-primary")}>{price}</span>
      {change !== null ? (
        <span className={cn("font-mono text-[13px] tabular-nums max-[1441px]:hidden", dim ? "text-text-muted" : tone)}>{signed(change)}</span>
      ) : null}
      {pct !== null ? (
        <span className={cn("font-mono text-[13px] tabular-nums", dim ? "text-text-muted" : tone)}>{signed(pct)}%</span>
      ) : null}
    </span>
  );
}

/** Static index quotes with the session and feed freshness, inside the shell bar. */
export default function MarketStrip() {
  const mode = useModeStore((s) => s.mode);
  const indices = withExampleTickerPrices(useAtomValue(indicesSummaryAtom), mode === "explore");
  const freshness = useFeedFreshness();
  const session = useOperatorMarketSession();
  const strip = stripFreshness(freshness, session, Date.now());
  const dim = strip.state === "stale" || strip.state === "disconnected" || strip.state === "unknown";
  return (
    <div role="group" aria-label="Market indices" className="flex min-w-0 shrink items-center gap-4 overflow-hidden" data-testid="market-strip">
      {STRIP_QUOTES.map((quote) => (
        <Quote
          key={quote.source}
          label={quote.label}
          tick={indices.find((index) => index.name === quote.source)?.data ?? null}
          dim={dim}
          plain={strip.state === "disconnected"}
          className={quote.hide}
        />
      ))}
      <span
        className={cn("min-w-[88px] shrink-0 whitespace-nowrap text-xs", FRESHNESS_TONE[strip.state])}
        title={strip.title}
        data-testid="market-strip-freshness"
        data-state={strip.state}
      >
        <span aria-live="polite">{strip.word}</span>
        {strip.detail ? (
          <span className={cn("font-mono tabular-nums", !strip.detailAlwaysVisible && "max-[1281px]:hidden")}> · {strip.detail}</span>
        ) : null}
      </span>
    </div>
  );
}
