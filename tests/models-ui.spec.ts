import { test, expect } from "@playwright/test";
import { mockTauri, invokeCalls } from "./tauri-mock";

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
  accuracy_score: 0.8,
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
        cmd: "change_kokoro_voice_setting",
        args: { voice: "bm_lewis" },
      });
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
