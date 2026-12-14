/** The shell bar: one row, app menu, mode chip, tools, Instant, notifications and profile. */

import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import "@testing-library/jest-dom";
import { MemoryRouter, useLocation } from "react-router";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";


const { mockSetConnectionStatus, mockDirectBrokerConnected, mockTimingsQuery, mockHolidayQuery } = vi.hoisted(() => ({
  mockSetConnectionStatus: vi.fn(),
  mockDirectBrokerConnected: { value: false },
  mockTimingsQuery: {
    data: undefined as Array<{ exchange: string; start_time: number; end_time: number }> | undefined,
    dataUpdatedAt: 0,
    isError: false,
    isLoading: false,
  },
  mockHolidayQuery: {
    data: undefined as Array<{
      date: string;
      description: string;
      holiday_type: string;
      closed_exchanges: string[];
      open_exchanges: Array<{ exchange: string; start_time: number; end_time: number }>;
    }> | undefined,
    isSuccess: false,
    isError: false,
    isLoading: true,
  },
}));

// ---------------------------------------------------------------------------
// Framer-motion stub
// ---------------------------------------------------------------------------
vi.mock("framer-motion", async (importOriginal) => {
  const actual = await importOriginal<typeof import("framer-motion")>();
  return {
    ...actual,
    motion: {
    div: ({ children, ...props }: Record<string, unknown>) => (
      <div {...props}>{children as React.ReactNode}</div>
    ),
  },
  };
});

// ---------------------------------------------------------------------------
// Child component stubs
// ---------------------------------------------------------------------------
vi.mock("@/components/NotificationCentre/NotificationCentre", () => ({
  default: () => (
    <button data-testid="notification-bell" aria-label="Notifications">
      <svg aria-hidden="true" />
    </button>
  ),
}));

// ---------------------------------------------------------------------------
// Brand logo stub
// ---------------------------------------------------------------------------
vi.mock("@/components/brand/Logo", () => ({
  LogoIcon: ({ size }: { size: number }) => (
    <svg
      data-testid="logo-icon"
      width={size}
      height={size}
      aria-hidden="true"
    />
  ),
}));

// ---------------------------------------------------------------------------
// Store stubs
// ---------------------------------------------------------------------------
vi.mock("@/stores/connectionStore", () => ({
  useConnectionStore: vi.fn(
    (selector: (state: Record<string, unknown>) => unknown) =>
      selector({
        status: "disconnected",
        setStatus: mockSetConnectionStatus,
      }),
  ),
}));

vi.mock("@/hooks/useBrokerConnected", () => ({
  useDirectBrokerConnected: () => mockDirectBrokerConnected.value,
  useBrokerConnected: () => false,
}));

vi.mock("@/hooks/useMarketStatus", () => ({
  useTimings: vi.fn(() => mockTimingsQuery),
  useHolidays: vi.fn(() => mockHolidayQuery),
  MARKET_TIMINGS_MAX_AGE_MS: 5_000,
}));

vi.mock("@/services/api", () => ({
  ping: vi.fn().mockRejectedValue(new Error("not connected")),
}));

vi.mock("@/hooks/useSkillContent", () => ({
  useSkillContent: () => ({
    availableTools: ["trade-journal", "settings"],
  }),
}));

// ---------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------

import { useSettingsStore } from "@/stores/settingsStore";
import { useModeStore } from "@/stores/modeStore";
import { useBrokerStore } from "@/stores/brokerStore";
import { useSkillStore } from "@/stores/skillStore";
import { TOGGLE_AI_TUTOR_EVENT } from "@/lib/aiTutorEvents";
import type { BrokerAccount } from "@/types/broker";
import TopBarV2 from "../TopBarV2";


function LocationProbe() {
  const location = useLocation();
  return <div data-testid="location">{location.pathname + location.hash}</div>;
}

function renderShell(path = "/terminal") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[path]}>
        <TopBarV2 />
        <LocationProbe />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("TopBarV2 shell bar", () => {
  beforeEach(() => {
    mockSetConnectionStatus.mockClear();
    mockDirectBrokerConnected.value = false;
    useModeStore.setState({ mode: "practice" });
    useBrokerStore.setState({ accounts: [], activeAccountId: null });
    useSettingsStore.setState({ name: "Asha" });
    useSkillStore.setState((s) => ({ helpPrefs: { ...s.helpPrefs, aiTutor: true } }));
  });

  it("is one fixed-height row that never wraps", () => {
    renderShell();
    const bar = screen.getByTestId("topbar-v2");
    expect(bar.className).toContain("h-[var(--ft-shell-h)]");
    expect(bar.className).toContain("flex-nowrap");
    expect(bar.className).not.toMatch(/\bflex-wrap\b/);
  });

  it("lists the nine apps in the app menu with the current one checked", async () => {
    renderShell("/testing");
    await userEvent.click(screen.getByTestId("app-menu"));
    const items = screen.getAllByRole("menuitemcheckbox");
    expect(items.map((item) => item.textContent)).toEqual(["Terminal", "Testing", "Portfolio", "Automation", "Reports", "Learn", "Brokers", "Settings", "System"]);
    expect(screen.getByRole("menuitemcheckbox", { name: "Testing" })).toHaveAttribute("aria-checked", "true");
    await userEvent.click(screen.getByRole("menuitemcheckbox", { name: "Reports" }));
    expect(screen.getByTestId("location")).toHaveTextContent("/reports");
  });

  it("offers the spec's tools in order", async () => {
    renderShell();
    await userEvent.click(screen.getByRole("button", { name: "Tools" }));
    const names = screen.getAllByRole("menuitem").map((item) => item.textContent?.replace(/(Ctrl\+K|⌘K|Ctrl\+,|⌘,|\?|F11)$/, ""));
    expect(names).toEqual(["Search", "Ask AI", "Watchlist and desk tools", "Linking", "Quick settings", "Keyboard shortcuts", "Fullscreen"]);
  });

  it("opens Ask AI from Tools without changing mode", async () => {
    const listener = vi.fn();
    window.addEventListener(TOGGLE_AI_TUTOR_EVENT, listener);
    renderShell();
    await userEvent.click(screen.getByRole("button", { name: "Tools" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Ask AI" }));
    expect(listener).toHaveBeenCalledTimes(1);
    expect(useModeStore.getState().mode).toBe("practice");
    window.removeEventListener(TOGGLE_AI_TUTOR_EVENT, listener);
  });

  it("renders the notification bell before the profile", () => {
    renderShell();
    const bell = screen.getByTestId("notification-bell");
    const profile = screen.getByRole("button", { name: "Profile" });
    expect(bell.compareDocumentPosition(profile) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("keeps the Instant switch in the bar", () => {
    renderShell();
    expect(screen.getByRole("switch", { name: "Instant" })).toBeInTheDocument();
  });

  it("opens Settings from the profile menu", async () => {
    renderShell();
    await userEvent.click(screen.getByRole("button", { name: "Profile" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Settings" }));
    expect(screen.getByTestId("location")).toHaveTextContent("/settings#profile");
  });

  it("lists broker accounts in the profile menu once one exists", async () => {
    useBrokerStore.setState({ accounts: [{ account_id: "a1", broker: "dhan", label: "Main", status: "connected", connected_at: null, error_message: null, is_primary: true, source: "native" } as BrokerAccount], activeAccountId: null });
    renderShell();
    await userEvent.click(screen.getByRole("button", { name: "Profile" }));
    expect(screen.getByText("DHAN · Main")).toBeInTheDocument();
  });

  it("draws the Live line only in Live", () => {
    const { unmount } = renderShell();
    expect(screen.getByTestId("topbar-v2").style.boxShadow).toBe("");
    unmount();
    useModeStore.setState({ mode: "live" });
    renderShell();
    expect(screen.getByTestId("topbar-v2").style.boxShadow).toContain("--color-mode-live");
  });

  it("keeps the connection indicator dark in Example even with a broker session", () => {
    mockDirectBrokerConnected.value = true;
    useModeStore.setState({ mode: "explore" });
    renderShell();
    expect(mockSetConnectionStatus).toHaveBeenLastCalledWith("disconnected");
  });

  it("shows Connected for a confirmed native session in Practice", () => {
    mockDirectBrokerConnected.value = true;
    renderShell();
    expect(mockSetConnectionStatus).toHaveBeenLastCalledWith("connected");
  });

  it("names the market indices group without putting it in the tab order", () => {
    renderShell();
    const strip = screen.getByRole("group", { name: "Market indices" });
    expect(strip.querySelector("[tabindex], button, a")).toBeNull();
  });

  it("opens quick settings with Ctrl+comma", () => {
    renderShell();
    fireEvent.keyDown(window, { key: ",", ctrlKey: true });
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });
});
