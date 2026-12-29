/**
 * Practice exits for the Positions widget: the active list, and a notice for
 * each exit that fires. The prices they fire at are reported to the server by
 * `PracticePriceRelay`, mounted once for the whole app.
 */

import { useEffect, useRef } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { emitNotification } from "@/components/NotificationCentre/useNotificationFeed";
import { firedExitMessage } from "@/lib/practiceExits";
import { listPracticeExits, type PracticeExit } from "@/services/practiceExits";

export const PRACTICE_EXITS_KEY = ["practice", "exits"] as const;
const EMPTY: PracticeExit[] = [];

export function usePracticeExits(enabled: boolean) {
  const query = useQuery<PracticeExit[]>({
    queryKey: PRACTICE_EXITS_KEY,
    queryFn: ({ signal }) => listPracticeExits(signal),
    enabled,
    retry: false,
    staleTime: 2_000,
    refetchInterval: enabled ? 5_000 : false,
  });
  return { ...query, exits: query.data ?? EMPTY };
}

/** Notify once for each exit that fired since the last poll, then refresh. */
export function useFiredExitNotices(enabled: boolean, onFired: () => void): void {
  const queryClient = useQueryClient();
  const seen = useRef<Set<string> | null>(null);
  const history = useQuery<PracticeExit[]>({
    queryKey: [...PRACTICE_EXITS_KEY, "history"],
    queryFn: ({ signal }) => listPracticeExits(signal, true),
    enabled,
    retry: false,
    refetchInterval: enabled ? 5_000 : false,
  });
  useEffect(() => {
    const rows = history.data;
    if (!rows) return;
    const fired = rows.filter((exit) => exit.status === "TRIGGERED");
    if (seen.current === null) {
      seen.current = new Set(fired.map((exit) => exit.exit_id));
      return;
    }
    let any = false;
    for (const exit of fired) {
      if (seen.current.has(exit.exit_id)) continue;
      seen.current.add(exit.exit_id);
      any = true;
      emitNotification({ category: "order", title: "Practice exit filled", body: firedExitMessage(exit) });
    }
    if (any) {
      void queryClient.invalidateQueries({ queryKey: PRACTICE_EXITS_KEY });
      onFired();
    }
  }, [history.data, onFired, queryClient]);
}
