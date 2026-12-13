/**
 * Instant orders: one shared one-click state for the shell switch and Scalper.
 * The state belongs to the mode it was turned on in. Any other mode reads Off
 * and clears it, so a mode switch always returns to Confirm.
 */

import { useCallback, useEffect } from "react";
import { create } from "zustand";
import type { SessionMode } from "@/lib/modeClaim";

interface InstantOrderState {
  onFor: SessionMode | null;
  setOnFor: (mode: SessionMode | null) => void;
}

export const useInstantOrderStore = create<InstantOrderState>((set) => ({
  onFor: null,
  setOnFor: (onFor) => set({ onFor }),
}));

export function useInstantOrders(mode: SessionMode): { on: boolean; setOn: (on: boolean) => void } {
  const onFor = useInstantOrderStore((s) => s.onFor);
  const setOnFor = useInstantOrderStore((s) => s.setOnFor);
  useEffect(() => {
    if (onFor !== null && onFor !== mode) setOnFor(null);
  }, [mode, onFor, setOnFor]);
  const setOn = useCallback((on: boolean) => setOnFor(on ? mode : null), [mode, setOnFor]);
  return { on: onFor === mode, setOn };
}
