import { test, expect } from "@playwright/test";
import {
  defaultSettings,
  emitEvent,
  invokeCalls,
  mockTauri,
  setResponse,
} from "./tauri-mock";

const model = (overrides: Record<string, unknown>) => ({
  description: "",
  filename: "",
  url: null,
  size_mb: 115,
  is_downloaded: false,
  is_downloading: false,
  partial_size: 0,
  is_directory: true,
  engine_type: "Kokoro",
  naturalness_score: 0.8,
  speed_score: 0.85,
  is_recommended: false,
  supported_languages: ["en"],
  is_custom: false,
  components: [],
  ...overrides,
});

const models = [
  model({
    id: "kokoro",
    name: "Kokoro-82M",
    description: "Fast and accurate",
    is_downloaded: true,
    is_recommended: true,
  }),
];

const voice = (id: string, name: string, language: string, gender: string) => ({
  id,
  name,
  language,
  gender,
});

async function openModels(page: import("@playwright/test").Page) {
  await page.goto("/");
  await page.getByText("Models", { exact: true }).first().click();
  await expect(page.getByText("Kokoro-82M").first()).toBeVisible();
}

test.describe("Models page", () => {
  test("lists Kokoro without Piper, search or Hugging Face import", async ({
    page,
  }) => {
    await mockTauri(page, {
      get_available_models: models,
      get_current_model: "kokoro",
    });
    await openModels(page);
    await expect(page.getByPlaceholder("Search models")).toHaveCount(0);
    await expect(page.getByTestId("hf-add-form")).toHaveCount(0);
    await expect(page.getByText("Add from Hugging Face")).toHaveCount(0);

    const calls = await invokeCalls(page);
    expect(calls.map((c) => c.cmd)).not.toContain("refresh_model_catalog");
  });

  test("a failed download says so and stops showing progress", async ({
    page,
  }) => {
    await mockTauri(page, {
      get_available_models: [
        ...models,
        model({ id: "phonon", name: "Phonon-31M" }),
      ],
      get_current_model: "kokoro",
      download_model: { __error: "no network" },
    });
    await openModels(page);
    await page.getByText("Phonon-31M").click();

    await expect(page.getByText("Download failed")).toBeVisible();
    await expect(page.getByText(/Downloading/)).toHaveCount(0);
  });

  test("a failed download at startup stops showing progress", async ({
    page,
  }) => {
    await mockTauri(page, {
      get_available_models: [{ ...models[0], is_downloading: true }],
      get_current_model: "kokoro",
    });
    await openModels(page);
    await emitEvent(page, "model-download-progress", {
      model_id: "kokoro",
      downloaded: 95,
      total: 100,
      percentage: 95,
    });
    await expect(page.getByText(/Downloading/).first()).toBeVisible();

    await setResponse(page, "get_available_models", models);
    await emitEvent(page, "model-download-failed", "kokoro");
    await expect(page.getByText(/Downloading/)).toHaveCount(0);
    // The installed model stays in use.
    await expect(page.getByText("Active", { exact: true })).toBeVisible();
  });
});

test.describe("Model settings", () => {
  test("offers languages and voices for a multilingual model", async ({
    page,
  }) => {
    await mockTauri(page, {
      get_available_models: [
        model({
          id: "kokoro",
          name: "Kokoro-82M",
          is_downloaded: true,
          supported_languages: ["en", "en-GB", "pt"],
        }),
      ],
      get_current_model: "kokoro",
      // Each language's default first, as the backend lists them.
      get_voices: [
        voice("af_heart", "Heart", "en-US", "Female"),
        voice("af_alloy", "Alloy", "en-US", "Female"),
        voice("bm_lewis", "Lewis", "en-GB", "Male"),
        voice("pf_dora", "Dora", "pt-BR", "Female"),
      ],
    });
    await page.goto("/");

    await expect(page.getByText("Kokoro-82M Settings")).toBeVisible();
    await expect(page.getByText("Language", { exact: true })).toBeVisible();

    await page.getByRole("button", { name: "Auto (By Language)" }).click();
    await expect(page.getByRole("option")).toHaveText([
      "Auto (By Language)",
      "Alloy (American Female)",
      "Heart (American Female)",
      "Lewis (British Male)",
      "Dora (Portuguese Female)",
    ]);

    await page.getByRole("option", { name: "Lewis (British Male)" }).click();
    await expect
      .poll(() => invokeCalls(page))
      .toContainEqual({
        cmd: "change_selected_voices_setting",
        args: { voices: { kokoro: "bm_lewis" } },
      });
  });

  test("changes one model's voice and keeps the other's", async ({ page }) => {
    await mockTauri(page, {
      get_app_settings: {
        ...defaultSettings,
        selected_voices: { kokoro: "af_heart", english: "v1" },
      },
      get_available_models: [
        model({ id: "kokoro", name: "Kokoro-82M", is_downloaded: true }),
        model({ id: "english", name: "English Model", is_downloaded: true }),
      ],
      get_current_model: "english",
      get_voices: [
        voice("v1", "Robin", "en-US", "Female"),
        voice("v2", "Sam", "en-US", "Male"),
      ],
    });
    await page.goto("/");
    const savedVoices = async () =>
      (await invokeCalls(page))
        .filter((call) => call.cmd === "change_selected_voices_setting")
        .map((call) => call.args);

    await page.getByRole("button", { name: "Robin (American Female)" }).click();
    await page.getByRole("option", { name: "Sam (American Male)" }).click();
    const picker = page.getByRole("button", { name: "Sam (American Male)" });
    await expect(picker).toBeEnabled();

    // The reset button is next to the picker.
    await picker.locator("xpath=../following-sibling::button").click();
    await expect(
      page.getByRole("button", { name: "Auto (By Language)" }),
    ).toBeEnabled();

    expect(await savedVoices()).toEqual([
      { voices: { kokoro: "af_heart", english: "v2" } },
      { voices: { kokoro: "af_heart" } },
    ]);
  });

  test("offers only voices for a model with one language", async ({ page }) => {
    await mockTauri(page, {
      get_available_models: [
        model({ id: "english", name: "English Model", is_downloaded: true }),
      ],
      get_current_model: "english",
      get_voices: [voice("v1", "Robin", "en-US", "Female")],
    });
    await page.goto("/");

    await expect(page.getByText("English Model Settings")).toBeVisible();
    await expect(page.getByText("Language", { exact: true })).toHaveCount(0);

    await page.getByRole("button", { name: "Auto (By Language)" }).click();
    await expect(page.getByRole("option")).toHaveText([
      "Auto (By Language)",
      "Robin (American Female)",
    ]);
  });
});
