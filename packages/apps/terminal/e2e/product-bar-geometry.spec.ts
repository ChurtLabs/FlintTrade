import { test, expect } from "@playwright/test";
import { seedExploreDemoSession } from "./helpers";

function geometry(page: import("@playwright/test").Page) {
  return page.evaluate(() => {
    const shell = document.querySelector("[data-testid='topbar-v2']")!.getBoundingClientRect();
    const layout = document.querySelector("[data-testid='app-layout']")!.getBoundingClientRect();
    return {
      token: Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--ft-shell-h")),
      shellH: Math.round(shell.height),
      shellBottom: Math.round(shell.bottom),
      layoutY: Math.round(layout.y),
      layoutH: Math.round(layout.height),
    };
  });
}

test.describe("product bar geometry", () => {
  test("keeps a single shell bar at the core height at 1280x720 and 2560x1440", async ({ page }) => {
    await seedExploreDemoSession(page);
    await page.setViewportSize({ width: 1280, height: 720 });
    await page.goto("/trade");
    await expect(page.getByRole("main", { name: "Terminal", exact: true })).toBeVisible({ timeout: 10_000 });
    await expect(page.getByTestId("topbar-v2")).toBeVisible();
    await expect(page.getByTestId("app-layout")).toBeVisible();

    const at1280 = await geometry(page);
    expect(at1280.shellH).toBe(at1280.token);
    expect(at1280.layoutY).toBeGreaterThanOrEqual(at1280.shellBottom);
    expect(at1280.layoutH).toBeGreaterThanOrEqual(470);

    await page.setViewportSize({ width: 2560, height: 1440 });
    const at2560 = await geometry(page);
    expect(at2560.shellH).toBe(at2560.token);
    expect(at2560.layoutY).toBeGreaterThanOrEqual(at2560.shellBottom);
  });
});
