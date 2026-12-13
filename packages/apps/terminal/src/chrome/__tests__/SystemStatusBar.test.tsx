import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen } from "@testing-library/react";
import "@testing-library/jest-dom";
import { MemoryRouter } from "react-router";
import { useAuthStore } from "@/stores/authStore";
import { useModeStore } from "@/stores/modeStore";
import { useBrokerStore } from "@/stores/brokerStore";
import { useLayoutStatusStore } from "@/stores/layoutStatusStore";
import type { BrokerAccount } from "@/types/broker";

const diagnostics = vi.hoisted(() => ({ value: {} as Record<string, unknown> }));
vi.mock("@/hooks/useSystemDiagnostics", () => ({ useSystemDiagnostics: () => diagnostics.value }));
vi.mock("../SystemStatusMenu", () => ({ default: () => null }));
vi.mock("@/components/help/HelpFooter", () => ({ HelpFooterSlot: () => <button type="button">Help</button> }));

import { SystemStatusBar } from "../AppNavigation";

function renderAt(path = "/terminal") {
  return render(<MemoryRouter initialEntries={[path]}><SystemStatusBar /></MemoryRouter>);
}

describe("SystemStatusBar", () => {
  beforeEach(() => {
    useAuthStore.setState({ status: "logged-in" });
    useModeStore.setState({ mode: "practice" });
    useBrokerStore.setState({ accounts: [], activeAccountId: null });
    useLayoutStatusStore.setState({ saved: null });
    diagnostics.value = {
      isError: false,
      dataUpdatedAt: 1,
      data: { resources: { status: "OK", cpu: { used_pct: 12.44, scope: "host" }, memory: { used_pct: 41, scope: "host" }, gpu: { used_pct: 3.1, scope: "host" } } },
    };
  });

  it("is one fixed-height row that never wraps", () => {
    renderAt();
    const bar = screen.getByTestId("system-status-bar");
    expect(bar.className).toContain("h-[var(--ft-status-h)]");
    expect(bar.className).toContain("flex-nowrap");
    expect(bar.className).toContain("overflow-hidden");
    expect(bar.className).not.toContain("flex-wrap ");
  });

  it("names the mode with its dot", () => {
    renderAt();
    const mode = screen.getByTestId("status-mode");
    expect(mode).toHaveTextContent("Practice");
    expect(mode.querySelector("[data-mode-dot]")).not.toBeNull();
  });

  it("shows core and host metrics in the short form", () => {
    renderAt();
    const bar = screen.getByTestId("system-status-bar");
    expect(bar).toHaveTextContent("Core OK");
    expect(bar).toHaveTextContent("CPU 12.4%");
    expect(bar).toHaveTextContent("RAM 41.0%");
    expect(bar).toHaveTextContent("GPU 3.1%");
    expect(screen.getByText("CPU 12.4%").className).toContain("min-[1920px]:inline");
  });

  it("drops the unmeasured browser timing", () => {
    renderAt();
    expect(screen.getByTestId("system-status-bar")).not.toHaveTextContent("Browser RTT");
  });

  it("shows the Testing scope in the Testing app", () => {
    renderAt("/testing");
    expect(screen.getByTestId("system-status-bar")).toHaveTextContent("Testing · Practice research scope only.");
  });

  it("keeps the System link and Help on the right", () => {
    renderAt();
    expect(screen.getByRole("link", { name: "System" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Help" })).toBeInTheDocument();
  });

  it.each([
    [undefined, "Broker Not connected"],
    ["token_expired", "Broker Session expired"],
    ["connected", "Broker Connected"],
  ] as const)("names the broker state for %s", (status, text) => {
    if (status) useBrokerStore.setState({ accounts: [{ account_id: "a1", broker: "dhan", label: "Main", status, connected_at: null, error_message: null, is_primary: true, source: "native" } as BrokerAccount], activeAccountId: null });
    renderAt();
    expect(screen.getByTestId("status-broker")).toHaveTextContent(text);
  });

  it("says whether the open layout is saved", () => {
    useLayoutStatusStore.setState({ saved: false });
    const { unmount } = renderAt();
    expect(screen.getByTestId("status-layout")).toHaveTextContent("Layout not saved");
    unmount();
    useLayoutStatusStore.setState({ saved: true });
    renderAt();
    expect(screen.getByTestId("status-layout")).toHaveTextContent("Layout saved");
  });
});
