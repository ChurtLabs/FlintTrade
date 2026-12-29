/**
 * PracticePriceRelay — reports the terminal's own live prices to the Practice
 * book for every instrument a resting order or an active exit needs, so limit
 * and stop orders fill and exits fire while the terminal is open, whichever
 * widgets are on screen.
 *
 * The server says which instruments to price. The relay reads the same tick
 * atoms the Order Pad fills at. It never sends the Practice book's own mark
 * back: that price comes from the server and would prove nothing.
 */

import { useCallback, useEffect, useRef } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useAtomValue } from "jotai";
import { tickAtomFamily } from "@/atoms/marketAtoms";
import { PRACTICE_EXITS_KEY } from "@/hooks/usePracticeExits";
import { useTickSubscription } from "@/hooks/useWsBridge";
import { tickKeyFor } from "@/lib/market";
import { listPracticeWatched, postPracticeMarks, type PracticeInstrument } from "@/services/practiceExits";
import { queryKeys } from "@/services/queryKeys";

/** One report per instrument at most this often. */
const RELAY_INTERVAL_MS = 1_000;
const WATCHED_KEY = ["practice", "watched"] as const;

function MarkSource({ exchange, symbol, onChanged }: PracticeInstrument & { onChanged: () => void }) {
  useTickSubscription(symbol, exchange, "ltp");
  const tick = useAtomValue(tickAtomFamily(tickKeyFor(symbol, exchange)));
  const lastSent = useRef(0);
  useEffect(() => {
    const ltp = tick?.ltp ?? 0;
    if (!Number.isFinite(ltp) || ltp <= 0) return;
    const now = Date.now();
    if (now - lastSent.current < RELAY_INTERVAL_MS) return;
    lastSent.current = now;
    postPracticeMarks({ [`${exchange}:${symbol}`]: ltp })
      .then((orderIds) => {
        if (orderIds.length > 0) onChanged();
      })
      .catch(() => {
        // The next tick retries. A refusal here changes nothing on the server.
      });
  }, [exchange, symbol, tick, onChanged]);
  return null;
}

/** One invisible price source per watched instrument. Mount it once, in Practice only. */
export function PracticePriceRelay() {
  const queryClient = useQueryClient();
  const { data } = useQuery<PracticeInstrument[]>({
    queryKey: WATCHED_KEY,
    queryFn: ({ signal }) => listPracticeWatched(signal),
    retry: false,
    refetchInterval: 5_000,
  });
  const onChanged = useCallback(() => {
    for (const queryKey of [
      WATCHED_KEY,
      PRACTICE_EXITS_KEY,
      queryKeys.orders.all,
      queryKeys.positions.all,
      queryKeys.tradebook.all,
      queryKeys.funds.all,
    ]) {
      void queryClient.invalidateQueries({ queryKey });
    }
  }, [queryClient]);
  return (
    <>
      {(data ?? []).map((item) => (
        <MarkSource key={`${item.exchange}:${item.symbol}`} {...item} onChanged={onChanged} />
      ))}
    </>
  );
}
