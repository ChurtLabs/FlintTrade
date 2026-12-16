import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import "@testing-library/jest-dom";

const modeState = vi.hoisted(() => ({ mode: "demo" as string }));

vi.mock("@/stores/modeStore", () => ({
  useModeStore: (selector: (state: { mode: string }) => unknown) => selector(modeState),
}));

vi.mock("@/routes/ai/AgentPanel", () => ({
  default: () => <div data-testid="practice-agent-panel" />,
}));

import AIRoute, { UNSLOTH_STUDIO_URL } from "../AIRoute";

beforeEach(() => {
  modeState.mode = "demo";
});

describe("AIRoute", () => {
  it("says AI now lives in the desk's Studio window", () => {
    render(<AIRoute />);

    expect(
      screen.getByRole("heading", { name: "AI now lives in the desk's Studio window" }),
    ).toBeInTheDocument();
  });

  it("links Open Unsloth Studio only to the local Studio address", () => {
    render(<AIRoute />);

    const link = screen.getByRole("link", { name: /Open Unsloth Studio/ });
    expect(UNSLOTH_STUDIO_URL).toBe("http://127.0.0.1:5120");
    expect(link).toHaveAttribute("href", "http://127.0.0.1:5120");
    expect(link).toHaveAttribute("rel", "noreferrer noopener");
    expect(screen.getAllByRole("link")).toHaveLength(1);
  });

  it("offers the Practice agent panel, with its stop control, in Practice only", () => {
    const { unmount } = render(<AIRoute />);
    expect(screen.queryByRole("button", { name: "Agent" })).not.toBeInTheDocument();
    expect(screen.queryByTestId("practice-agent-panel")).not.toBeInTheDocument();
    unmount();

    modeState.mode = "practice";
    render(<AIRoute />);
    // The panel, and so its reads, exist only once the operator opens it.
    expect(screen.queryByTestId("practice-agent-panel")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Agent" }));
    const dialog = screen.getByRole("dialog", { name: "Autonomous Agent" });
    expect(dialog).toContainElement(screen.getByTestId("practice-agent-panel"));

    fireEvent.click(screen.getByRole("button", { name: "Close panel" }));
    expect(screen.queryByRole("dialog", { name: "Autonomous Agent" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Agent" }));
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByTestId("practice-agent-panel")).not.toBeInTheDocument();
  });
});
