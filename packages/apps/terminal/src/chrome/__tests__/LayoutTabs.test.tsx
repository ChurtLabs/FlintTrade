import { describe, it, expect, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import "@testing-library/jest-dom";
import LayoutTabs, { LAYOUT_CAP_TITLE, type LayoutTabsProps } from "../LayoutTabs";

function setup(overrides: Partial<LayoutTabsProps> = {}) {
  const props: LayoutTabsProps = {
    tabs: ["Default", "Scalper zone", "Classic"],
    selected: "Default",
    presets: [{ id: "classic", name: "Classic" }],
    saved: ["Evening"],
    onSelect: vi.fn(), onClose: vi.fn(), onRename: vi.fn(), onDuplicate: vi.fn(),
    onOpenPreset: vi.fn(), onOpenSaved: vi.fn(), onSaveAs: vi.fn(), onResetToPreset: vi.fn(),
    onImport: vi.fn(), onExport: vi.fn(), onAddWidgets: vi.fn(),
    ...overrides,
  };
  render(<LayoutTabs {...props} />);
  return props;
}

describe("LayoutTabs", () => {
  it("is one tab stop labelled Layouts", () => {
    setup();
    const tabs = screen.getAllByRole("tab");
    expect(screen.getByRole("tablist", { name: "Layouts" })).toBeInTheDocument();
    expect(tabs.filter((tab) => tab.tabIndex === 0)).toHaveLength(1);
    expect(screen.getByRole("tab", { name: "Default" })).toHaveAttribute("aria-selected", "true");
  });

  it("moves with arrows, Home and End, and opens with Enter", async () => {
    const props = setup();
    screen.getByRole("tab", { name: "Default" }).focus();
    await userEvent.keyboard("{ArrowRight}");
    expect(screen.getByRole("tab", { name: "Scalper zone" })).toHaveFocus();
    await userEvent.keyboard("{End}");
    expect(screen.getByRole("tab", { name: "Classic" })).toHaveFocus();
    await userEvent.keyboard("{Home}{ArrowLeft}");
    expect(screen.getByRole("tab", { name: "Classic" })).toHaveFocus();
    await userEvent.keyboard("{Enter}");
    expect(props.onSelect).toHaveBeenCalledWith("Classic");
  });

  it("renames inline with F2", async () => {
    const props = setup();
    screen.getByRole("tab", { name: "Default" }).focus();
    await userEvent.keyboard("{F2}");
    const input = screen.getByRole("textbox", { name: "Layout name" });
    await userEvent.clear(input);
    await userEvent.type(input, "Morning{Enter}");
    expect(props.onRename).toHaveBeenCalledWith("Default", "Morning");
  });

  it("cancels an inline rename with Escape", async () => {
    const props = setup();
    screen.getByRole("tab", { name: "Default" }).focus();
    await userEvent.keyboard("{F2}x{Escape}");
    expect(props.onRename).not.toHaveBeenCalled();
  });

  it("opens Rename, Duplicate and Close with Shift+F10", async () => {
    setup();
    screen.getByRole("tab", { name: "Default" }).focus();
    await userEvent.keyboard("{Shift>}{F10}{/Shift}");
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["Rename", "Duplicate", "Close"]);
  });

  it("hides the close button on the last tab", () => {
    setup({ tabs: ["Default"] });
    expect(screen.queryByRole("button", { name: "Close Default" })).not.toBeInTheDocument();
  });

  it("shows the open count and lists the layout menu", async () => {
    setup();
    await userEvent.click(screen.getByRole("button", { name: "Layouts 3/5" }));
    const names = screen.getAllByRole("menuitem").map((item) => item.textContent);
    expect(names).toEqual(["Classic", "Evening", "Save layout as…", "Rename", "Duplicate", "Reset to preset", "Import…", "Export"]);
  });

  it("blocks a sixth layout at 5/5", async () => {
    setup({ tabs: ["A", "B", "C", "D", "E"], selected: "A" });
    const add = screen.getByRole("button", { name: "Layouts 5/5" });
    expect(add).toHaveAttribute("aria-disabled", "true");
    expect(add).toHaveAttribute("title", LAYOUT_CAP_TITLE);
    await userEvent.click(add);
    expect(screen.getByRole("menuitem", { name: "Classic" })).toHaveAttribute("aria-disabled", "true");
    expect(screen.getByRole("menuitem", { name: "Evening" })).toHaveAttribute("aria-disabled", "true");
  });

  it("opens Add widgets", async () => {
    const props = setup();
    await userEvent.click(screen.getByRole("button", { name: "Add widgets (Shift+W)" }));
    expect(props.onAddWidgets).toHaveBeenCalled();
  });
});
