import { test, expect, type Page } from "@playwright/test";
import {
  defaultSettings,
  invokeCalls,
  mockTauri,
  setResponse,
} from "./tauri-mock";

const sections = ["General", "Models", "Advanced", "History", "About"];

/** The shortcut commands the page called, in order. */
const bindingCalls = async (page: Page) =>
  (await invokeCalls(page))
    .map((call) => call.cmd)
    .filter((cmd) => cmd.endsWith("_binding"));

test.describe("Settings UI (mocked Tauri backend)", () => {
  test.beforeEach(async ({ page }) => {
    await mockTauri(page);
  });

  test("main window renders and loads settings from the backend", async ({
    page,
  }) => {
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));

    await page.goto("/");
    for (const section of sections) {
      await expect(
        page.getByText(section, { exact: true }).first(),
      ).toBeVisible();
    }

    const calls = await invokeCalls(page);
    expect(calls.map((c) => c.cmd)).toContain("get_app_settings");
    expect(errors).toEqual([]);
  });

  test("every sidebar section renders without crashing", async ({ page }) => {
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));

    await page.goto("/");
    for (const section of sections) {
      await page.getByText(section, { exact: true }).first().click();
      await expect(page.locator("#root")).not.toBeEmpty();
    }
    expect(errors).toEqual([]);
  });

  test("the speech speed is on the General page", async ({ page }) => {
    await page.goto("/");
    await page
      .getByRole("group", { name: "Speech Speed" })
      .getByRole("button", { name: "1×" })
      .click();
    await page.getByRole("option", { name: "1.5×" }).click();
    await expect
      .poll(() => invokeCalls(page))
      .toContainEqual({
        cmd: "change_tts_speed_setting",
        args: { speed: 1.5 },
      });
  });

  test("leaving the page while recording restores the shortcut", async ({
    page,
  }) => {
    await page.goto("/");
    await page.getByRole("main").getByText("Ctrl + Space").click();
    await expect(page.getByText("Press keys...")).toBeVisible();
    await page.getByRole("button", { name: "Models", exact: true }).click();

    await expect
      .poll(() => bindingCalls(page))
      .toEqual(["suspend_binding", "resume_binding"]);
  });

  test("resetting a shortcut while recording it keeps the default", async ({
    page,
  }) => {
    await mockTauri(page, {
      reset_binding: { success: true, binding: null, error: null },
      change_binding: { success: true, binding: null, error: null },
    });
    await page.goto("/");
    await page.getByRole("main").getByText("Ctrl + Space").click();
    await expect(page.getByText("Press keys...")).toBeVisible();
    await page
      .getByRole("group", { name: "Read Aloud Shortcut" })
      .getByRole("button", { name: "Reset to default" })
      .click();

    await expect(page.getByText("Press keys...")).toHaveCount(0);
    expect(await bindingCalls(page)).toEqual([
      "suspend_binding",
      "reset_binding",
    ]);
  });

  test("a shortcut can't be recorded until its reset finishes", async ({
    page,
  }) => {
    await mockTauri(page, {
      reset_binding: { success: true, binding: null, error: null },
    });
    await page.goto("/");
    const shortcut = page.getByRole("main").getByText("Ctrl + Space");
    await expect(shortcut).toBeVisible();
    // The reset ends by reloading the settings.
    await setResponse(page, "get_app_settings", { __pending: true });
    const reset = page
      .getByRole("group", { name: "Read Aloud Shortcut" })
      .getByRole("button", { name: "Reset to default" });
    await reset.click();
    await expect(reset).toBeDisabled();
    await shortcut.click();

    expect(await bindingCalls(page)).toEqual(["reset_binding"]);
  });
});

test.describe("A change the backend rejects", () => {
  test("shows the setting's old value again", async ({ page }) => {
    await mockTauri(page, {
      change_model_unload_timeout_setting: { __error: "disk full" },
    });
    await page.goto("/");
    await page.getByRole("button", { name: "Advanced", exact: true }).click();
    const setting = page.getByRole("group", { name: "Unload Model" });
    await setting.getByRole("button", { name: "Never" }).click();
    await page.getByRole("option", { name: "After 1 hour" }).click();

    await expect
      .poll(async () => (await invokeCalls(page)).map((call) => call.cmd))
      .toContain("change_model_unload_timeout_setting");
    await expect(setting.getByRole("button", { name: "Never" })).toBeEnabled();
  });

  test("shows the new value if the backend saved it anyway", async ({
    page,
  }) => {
    await mockTauri(page, {
      update_history_retention_period: { __error: "database is locked" },
    });
    await page.goto("/");
    await page.getByRole("button", { name: "Advanced", exact: true }).click();
    const setting = page.getByRole("group", { name: "Keep History" });
    await setting.getByRole("button", { name: "Last 3 entries" }).click();
    // The backend saves the setting, then fails to delete old entries.
    await setResponse(page, "get_app_settings", {
      ...defaultSettings,
      history_retention_period: "never",
    });
    await page.getByRole("option", { name: "Forever" }).click();

    await expect
      .poll(async () => (await invokeCalls(page)).map((call) => call.cmd))
      .toContain("update_history_retention_period");
    await expect(
      setting.getByRole("button", { name: "Forever" }),
    ).toBeEnabled();
  });

  test("says why a shortcut can't be turned on", async ({ page }) => {
    await mockTauri(page, {
      reset_binding: { __error: "alt+p is already used" },
    });
    await page.goto("/");
    await page
      .getByRole("group", { name: "Play/Pause Shortcut" })
      .locator("label")
      .click();

    await expect(page.getByText(/alt\+p is already used/)).toBeVisible();
  });

  test("says that a history entry wasn't deleted", async ({ page }) => {
    await mockTauri(page, {
      get_history_entries: [
        {
          id: 1,
          file_name: "a.wav",
          timestamp: 1,
          saved: false,
          text: "Hello.",
        },
      ],
      delete_history_entry: { __error: "database is locked" },
    });
    await page.goto("/");
    await page.getByRole("button", { name: "History", exact: true }).click();
    await page.getByRole("button", { name: "Delete entry" }).click();

    await expect(page.getByText(/Failed to delete/)).toBeVisible();
  });
});
