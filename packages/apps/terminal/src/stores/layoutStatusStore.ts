import { create } from "zustand";

/** Whether the visible app's open layout matches its saved copy. Null when no layout app is visible. */
export const useLayoutStatusStore = create<{ saved: boolean | null }>(() => ({ saved: null }));
