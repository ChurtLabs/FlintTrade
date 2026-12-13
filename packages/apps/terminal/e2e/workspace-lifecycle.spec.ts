import { expect, registerExploreAdvisorStatusProbe, registerOperatorStatusProbes, test } from "./fixture-registry";
import { openApp, seedExploreDemoSession } from "./helpers";

// Fresh app-scoped presentation layouts replace legacy workspace tabs and the
// backend preset editor. The endpoint stays UNREGISTERED: any reuse is fatal.
const LAYOUT_KEY = "flinttrade:app-layouts:v1:terminal";

test("opens, saves, duplicates, renames, switches and restores layout tabs", async ({ page, syntheticApi }) => {
  await seedExploreDemoSession(page);
  // Explore probes advisor status and the Mode menu reads
  // Live-arm status. `useAdvisorLlmStatus` refetches on every mount
  // (staleTime 0). Template create, clone, the Options Desk switch, the
  // switch back, and the reload each remount that probe. This journey
  // makes 12 of those reads.
  registerExploreAdvisorStatusProbe(syntheticApi, {
    expectedCalls: { minimum: 1, maximum: 12 },
  });
  // The Laya chip polls this ping every 1.5 seconds for the whole journey.
  // Remounts plus that interval sit above the shared operator-probe cap.
  registerOperatorStatusProbes(syntheticApi, {
    pingCalls: { minimum: 1, maximum: 16 },
  });
  syntheticApi.register({
    name: "Mode menu Live-arm status",
    method: "GET",
    path: "/ft-api/v1/auth/status",
    expectedCalls: { minimum: 1, maximum: 6 },
    handler: (request) => {
      expect(request.postData()).toBeNull();
      const authorization = request.headers()["authorization"];
      if (authorization !== undefined) {
        expect(authorization.startsWith("Bearer ")).toBe(true);
      }
      return {
        json: {
          status: "success",
          data: {
            is_setup: true,
            is_locked: false,
            has_pin: false,
            totp_enabled: false,
          },
        },
      };
    },
  });
  await page.goto("/trade");
  await expect(page).toHaveURL("http://localhost:5173/terminal");
  const workspace = page.getByRole("region", { name: "Terminal app", exact: true });
  const layouts = page.getByRole("tablist", { name: "Layouts", exact: true });
  const tab = (name: string) => layouts.getByRole("tab", { name, exact: true });
  const layoutMenu = page.getByRole("menu");
  const stored = (name: string) => page.evaluate(([key, layout]) => JSON.parse(localStorage.getItem(key)!)[layout], [LAYOUT_KEY, name] as const);
  const catalogue = page.getByRole("dialog", { name: "Terminal widgets", exact: true });
  await expect(workspace).toBeVisible();
  await expect(tab("Default")).toHaveAttribute("aria-selected", "true");

  // The "+" menu lists every preset and opens the choice as a new tab.
  await page.getByTestId("layout-add").click();
  await expect(layoutMenu.getByRole("menuitem")).toHaveText(["Scalper zone", "Volatility trading", "Classic", "Watchlist first", "Market overview", "Chart focus", "Overview", "Trader", "Market watch", "Option scalper", "Multi chart", "Save layout as…", "Rename", "Duplicate", "Reset to preset", "Import…", "Export"]);
  await layoutMenu.getByRole("menuitem", { name: "Trader", exact: true }).click();
  await expect(tab("Trader")).toHaveAttribute("aria-selected", "true");
  await page.getByTestId("add-widgets").click();
  await catalogue.getByRole("button", { name: "Add Risk", exact: true }).click();
  await expect(workspace.getByText("Risk", { exact: true }).first()).toBeVisible();
  await expect(page.getByTestId("status-layout")).toHaveText("Layout not saved");

  await page.getByTestId("layout-add").click();
  await layoutMenu.getByRole("menuitem", { name: "Save layout as…", exact: true }).click();
  const saveAs = page.getByRole("dialog", { name: "Save layout as", exact: true });
  await saveAs.getByRole("textbox", { name: "Layout name", exact: true }).fill("Trading Desk");
  await saveAs.getByRole("button", { name: "Save", exact: true }).click();
  await expect(workspace.getByRole("status")).toHaveText("Saved Trading Desk");
  await expect(tab("Trading Desk")).toHaveAttribute("aria-selected", "true");
  await expect(page.getByTestId("status-layout")).toHaveText("Layout saved");
  const original = await stored("Trading Desk");

  // Duplicate is the clone owner. Prove identity first, then edit only the copy.
  await tab("Trading Desk").click({ button: "right" });
  await page.getByRole("menu").getByRole("menuitem", { name: "Duplicate", exact: true }).click();
  await expect(tab("Trading Desk copy")).toHaveAttribute("aria-selected", "true");
  expect(await stored("Trading Desk copy")).toEqual(original);
  await page.getByTestId("add-widgets").click();
  await catalogue.getByRole("button", { name: "Add Option Chain", exact: true }).click();
  await expect(workspace.getByText("Option Chain", { exact: true }).first()).toBeVisible();
  await page.getByTestId("layout-add").click();
  await layoutMenu.getByRole("menuitem", { name: "Save layout as…", exact: true }).click();
  await expect(saveAs.getByRole("textbox", { name: "Layout name", exact: true })).toHaveValue("Trading Desk copy");
  await saveAs.getByRole("button", { name: "Save", exact: true }).click();
  const copy = await stored("Trading Desk copy");
  expect(copy).not.toEqual(original);
  expect(await stored("Trading Desk")).toEqual(original);

  await tab("Trading Desk copy").focus();
  await page.keyboard.press("F2");
  const rename = layouts.getByRole("textbox", { name: "Layout name", exact: true });
  await rename.fill("Options Desk");
  await rename.press("Enter");
  await expect(tab("Options Desk")).toHaveAttribute("aria-selected", "true");
  expect(await stored("Options Desk")).toEqual(copy);
  expect(await stored("Trading Desk copy")).toBeUndefined();

  for (const [name, expected, label] of [["Trading Desk", original, "Risk"], ["Options Desk", copy, "Option Chain"], ["Trading Desk", original, "Risk"]] as const) {
    await tab(name).click();
    await expect(tab(name)).toHaveAttribute("aria-selected", "true");
    await expect(workspace.getByText(label, { exact: true }).first()).toBeVisible();
    await expect.poll(() => stored("Current")).toEqual(expected);
  }
  await page.reload();
  await expect(workspace).toBeVisible();
  await expect(layouts.getByRole("tab")).toHaveText(["Default", "Trading Desk", "Options Desk"]);
  await expect(tab("Trading Desk")).toHaveAttribute("aria-selected", "true");
  const persisted = await page.evaluate(key => JSON.parse(localStorage.getItem(key)!), LAYOUT_KEY);
  expect(Object.keys(persisted).sort()).toEqual(["Current", "Default", "Options Desk", "Trader", "Trading Desk"]);
  expect(persisted["Trading Desk"]).toEqual(original);
  expect(persisted["Options Desk"]).toEqual(copy);
  expect(persisted.Current).toEqual(original);

  // Export writes the visible layout; importing it back restores the same panels.
  await page.getByTestId("layout-add").click();
  const [download] = await Promise.all([page.waitForEvent("download"), layoutMenu.getByRole("menuitem", { name: "Export", exact: true }).click()]);
  expect(download.suggestedFilename()).toBe("flinttrade-terminal-layout.json");
  const exported = await download.path();
  await page.getByLabel("Import app layout", { exact: true }).setInputFiles(exported);
  await expect(workspace.getByRole("status")).toHaveText("Layout imported.");
  await expect(workspace.getByText("Risk", { exact: true }).first()).toBeVisible();
  expect(syntheticApi.callCount("GET", "/ft-api/api/v1/presets/")).toBe(0);
});

for (const draftMode of ["new", "edit"] as const) {
  test(`settings shortcuts and workspace views preserve an unsaved ${draftMode} preset draft`, async ({ page, syntheticApi }, testInfo) => {
    await seedExploreDemoSession(page);

    // The shell and the trade route can remount the read-only advisor probes.
    // Leave the provider unconfigured so no local-runtime probe is needed.
    registerExploreAdvisorStatusProbe(syntheticApi, {
      expectedCalls: { minimum: 1, maximum: 8 },
    });
    registerOperatorStatusProbes(syntheticApi, {
      expectedCalls: { minimum: 1, maximum: 8 },
      // A 30-second journey can see twenty 1.5-second ticks, plus mounts.
      pingCalls: { minimum: 1, maximum: 24 },
    });

    syntheticApi.register({
      name: "read synthetic Mode menu status",
      method: "GET",
      path: "/ft-api/v1/auth/status",
      expectedCalls: { minimum: 1, maximum: 4 },
      handler: (request) => {
        expect(request.url()).toBe("http://localhost:5173/ft-api/v1/auth/status");
        expect(request.postData()).toBeNull();
        expect(request.headers()["x-api-key"]).toBeUndefined();
        return {
          json: {
            status: "success",
            data: {
              is_setup: true,
              is_locked: false,
              has_pin: false,
              totp_enabled: false,
            },
          },
        };
      },
    });
    // Seed only a fresh presentation record through the current storage contract.
    // No account, mode, credential or execution authority is stored in layouts.
    await page.addInitScript(() => {
      localStorage.setItem("flinttrade:app-layouts:v1:terminal", JSON.stringify({
        "Synthetic saved layout": {
          global: {}, borders: [], layout: { type: "row", children: [{ type: "tabset", children: [
            { type: "tab", id: "synthetic-watchlist", component: "watchlist", name: "Watchlist" },
          ] }] },
        },
      }));
    });
    // Every registered API response is a GET. The automatic fixture boundary
    // rejects writes, other endpoints, excess calls, and client errors.
    await page.goto("/settings#appearance");
    await expect(page).toHaveURL("http://localhost:5173/settings#appearance");
    const settings = page.getByRole("region", { name: "Settings", exact: true });
    const appearance = settings.getByRole("tabpanel", { name: "Appearance", exact: true });
    await expect(settings.getByRole("heading", { name: "Settings", exact: true })).toBeVisible();
    await expect(settings.getByRole("tab", { name: "Appearance", exact: true })).toHaveAttribute("aria-selected", "true");
    await expect(appearance).toBeVisible();
    await expect(appearance.getByRole("group", { name: "Colour mode", exact: true })).toHaveCount(1);
    await expect(appearance.getByRole("switch", { name: "Toggle glass effects", exact: true })).toHaveCount(1);
    await expect(settings.getByRole("status", { name: "Settings save status" })).toHaveCount(0);
    const appearanceScreenshot = testInfo.outputPath(`settings-appearance-${draftMode}.png`);
    await page.screenshot({ path: appearanceScreenshot });
    await testInfo.attach(`settings-appearance-${draftMode}`, {
      path: appearanceScreenshot,
      contentType: "image/png",
    });

    await page.keyboard.press("Control+,");
    const quickSettings = page.getByRole("dialog", { name: "Quick settings", exact: true });
    await expect(quickSettings).toBeVisible();
    await expect(quickSettings.getByRole("group", { name: "Colour mode", exact: true })).toHaveCount(1);
    await expect(page).toHaveURL("http://localhost:5173/settings#appearance");
    await expect(quickSettings.getByRole("button", { name: "Dark mode", exact: true })).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(quickSettings).not.toBeVisible();
    await expect(appearance).toBeVisible();

    await page.goto("/settings#presets");
    await expect(page).toHaveURL("http://localhost:5173/terminal");
    const workspace = page.getByRole("region", { name: "Terminal app", exact: true });
    const layouts = page.getByRole("tablist", { name: "Layouts", exact: true });
    const layoutMenu = page.getByRole("menu");
    await expect(workspace).toBeVisible();
    await expect(page.getByTestId("layout-add")).toHaveCount(1);
    await page.getByTestId("layout-add").click();
    await expect(layoutMenu.getByRole("menuitem", { name: "Synthetic saved layout", exact: true })).toBeVisible();
    const before = await page.evaluate(key => JSON.parse(localStorage.getItem(key)!)["Synthetic saved layout"], LAYOUT_KEY);
    const draftTab = draftMode === "edit" ? "Synthetic saved layout" : "Trader";
    await layoutMenu.getByRole("menuitem", { name: draftTab, exact: true }).click();
    await expect(layouts.getByRole("tab", { name: draftTab, exact: true })).toHaveAttribute("aria-selected", "true");
    await page.getByTestId("add-widgets").click();
    const catalogue = page.getByRole("dialog", { name: "Terminal widgets", exact: true });
    await catalogue.getByRole("button", { name: "Add Risk", exact: true }).click();
    const expectDraft = async (): Promise<void> => {
      await expect(workspace).toBeVisible();
      await expect(layouts.getByRole("tab", { name: draftTab, exact: true })).toHaveAttribute("aria-selected", "true");
      await expect(page.getByTestId("status-layout")).toHaveText("Layout not saved");
      await expect(workspace.getByText("Risk", { exact: true }).first()).toBeVisible();
      await expect.poll(() => page.evaluate(key => JSON.stringify(JSON.parse(localStorage.getItem(key)!).Current), LAYOUT_KEY)).toContain('"riskdashboard"');
      const saved = await page.evaluate(key => JSON.parse(localStorage.getItem(key)!), LAYOUT_KEY);
      expect(JSON.stringify(saved[draftTab])).not.toContain('"riskdashboard"');
      expect(saved["Synthetic saved layout"]).toEqual(before);
      if (draftMode === "edit") expect(JSON.stringify(saved.Current)).toContain('"watchlist"');
    };
    await expectDraft();

    // A different app and chrome overlay replace the old manager's views.
    // Preserve the unsaved name/composition and the exact saved source bytes.
    await openApp(page, "Learn");
    await expect(workspace).not.toBeVisible();
    await openApp(page, "Terminal");
    await expectDraft();
    await page.keyboard.press("Control+,");
    await expect(quickSettings).toBeVisible();
    await expect(quickSettings.getByRole("button", { name: "Dark mode", exact: true })).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(quickSettings).not.toBeVisible();
    await expectDraft();

    for (const dismissal of ["Close", "Escape"] as const) {
      await page.getByTestId("add-widgets").click();
      await expect(catalogue).toBeVisible();
      await expect(catalogue.getByRole("button", { name: "Add Risk", exact: true })).toBeVisible();
      if (dismissal === "Close") await catalogue.getByRole("button", { name: "Close widget catalogue", exact: true }).click();
      else await page.keyboard.press("Escape");
      await expect(catalogue).not.toBeVisible();
      await expectDraft();
    }
    const draftScreenshot = testInfo.outputPath(`preserved-${draftMode}-preset-draft.png`);
    await page.screenshot({ path: draftScreenshot });
    await testInfo.attach(`preserved-${draftMode}-preset-draft`, { path: draftScreenshot, contentType: "image/png" });
    expect(syntheticApi.callCount("GET", "/ft-api/api/v1/presets/")).toBe(0);
    await expect(page).toHaveURL("http://localhost:5173/terminal");
  });
}
