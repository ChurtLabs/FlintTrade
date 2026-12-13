import type { Page } from "@playwright/test";

export async function seedExploreDemoSession(page: Page): Promise<void> {
  await page.addInitScript(() => {
    localStorage.setItem("flinttrade:demo-session", "active");
    localStorage.setItem(
      "flinttrade:mode",
      JSON.stringify({ state: { mode: "explore" }, version: 2 }),
    );
    sessionStorage.setItem("flinttrade:dailyWelcomeDismissed", "true");
    localStorage.setItem("flinttrade:tourComplete", "true");
  });
}

/** Switch apps through the shell bar's app menu. */
export async function openApp(page: Page, name: string): Promise<void> {
  await page.getByTestId("app-menu").click();
  await page.getByRole("menuitemcheckbox", { name, exact: true }).click();
}
