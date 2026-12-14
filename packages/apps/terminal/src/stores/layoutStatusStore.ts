import { create } from "zustand";

/** Whether the visible app's open layout matches its saved copy. Null when no layout app is visible. */
export const useLayoutStatusStore = create<{ app: string | null; saved: boolean | null }>(() => ({ app: null, saved: null }));

/** Clears the status only when this app still owns it, so a hidden app cannot wipe the visible one. */
export function releaseLayoutStatus(app: string): void {
  useLayoutStatusStore.setState((state) => (state.app === app ? { app: null, saved: null } : state));
}
