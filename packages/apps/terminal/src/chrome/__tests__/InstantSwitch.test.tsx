import { describe, it, expect, beforeEach } from "vitest";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import "@testing-library/jest-dom";
import { useModeStore } from "@/stores/modeStore";
import { useInstantOrderStore } from "@/stores/instantOrderStore";
import { terminalCopy } from "@/lib/terminalCopy";
import { UNAVAILABLE_ONE_CLICK_TITLE } from "@/widgets/trading/Scalper/exploreGate";
import InstantSwitch from "../InstantSwitch";

function setMode(mode: "explore" | "practice" | "live" | "unavailable") {
  useModeStore.setState({ mode });
  useInstantOrderStore.setState({ onFor: null });
}

describe("InstantSwitch", () => {
  beforeEach(() => setMode("practice"));

  it("starts Off as a switch", () => {
    render(<InstantSwitch />);
    const control = screen.getByRole("switch", { name: "Instant" });
    expect(control).toHaveAttribute("aria-checked", "false");
    expect(control).toHaveTextContent("Off");
  });

  it("turns on in Practice without a dialog", async () => {
    render(<InstantSwitch />);
    await userEvent.click(screen.getByRole("switch", { name: "Instant" }));
    expect(useInstantOrderStore.getState().onFor).not.toBeNull();
    expect(screen.getByRole("switch", { name: "Instant" })).toHaveTextContent("On");
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("asks before turning on in Live", async () => {
    setMode("live");
    render(<InstantSwitch />);
    await userEvent.click(screen.getByRole("switch", { name: "Instant" }));
    expect(useInstantOrderStore.getState().onFor).toBeNull();
    const dialog = screen.getByRole("alertdialog");
    expect(dialog).toHaveTextContent("Turn on Instant orders?");
    expect(dialog).toHaveTextContent("Orders place on click, without Confirm. Applies to Scalper and Quick trade.");
    await userEvent.click(screen.getByRole("button", { name: "Turn on" }));
    expect(useInstantOrderStore.getState().onFor).not.toBeNull();
  });

  it("keeps Live Off when the dialog is cancelled", async () => {
    setMode("live");
    render(<InstantSwitch />);
    await userEvent.click(screen.getByRole("switch", { name: "Instant" }));
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(useInstantOrderStore.getState().onFor).toBeNull();
  });

  it("is disabled in Example with the core title", () => {
    setMode("explore");
    render(<InstantSwitch />);
    const control = screen.getByRole("switch", { name: "Instant" });
    expect(control).toHaveAttribute("aria-disabled", "true");
    expect(control).toHaveAttribute("title", terminalCopy("chart_one_click_unavailable_example"));
  });

  it("is disabled when the mode is unavailable", async () => {
    setMode("unavailable");
    render(<InstantSwitch />);
    const control = screen.getByRole("switch", { name: "Instant" });
    expect(control).toHaveAttribute("title", UNAVAILABLE_ONE_CLICK_TITLE);
    await userEvent.click(control);
    expect(useInstantOrderStore.getState().onFor).toBeNull();
  });

  it("resets to Off when the mode changes", async () => {
    render(<InstantSwitch />);
    await userEvent.click(screen.getByRole("switch", { name: "Instant" }));
    act(() => useModeStore.setState({ mode: "live" }));
    expect(screen.getByRole("switch", { name: "Instant" })).toHaveAttribute("aria-checked", "false");
    act(() => useModeStore.setState({ mode: "practice" }));
    expect(screen.getByRole("switch", { name: "Instant" })).toHaveAttribute("aria-checked", "false");
    expect(useInstantOrderStore.getState().onFor).toBeNull();
  });
});
