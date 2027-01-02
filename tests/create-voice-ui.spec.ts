import { expect, test, type Page } from "@playwright/test";
import {
  defaultSettings,
  emitEvent,
  invokeCalls,
  mockTauri,
  setResponse,
} from "./tauri-mock";

const model = (id: string, name: string, supportsCloning: boolean) => ({
  id,
  name,
  description: "",
  filename: "",
  size_mb: 170,
  is_downloaded: true,
  is_downloading: false,
  partial_size: 0,
  engine_type: "Pokka",
  naturalness_score: 0.8,
  speed_score: 0.9,
  is_recommended: false,
  supported_languages: ["en-US", "en-GB", "fr"],
  supports_voice_cloning: supportsCloning,
  components: [],
});

const jane = {
  id: "af_jane",
  name: "Jane",
  language: "en-US",
  gender: "Female",
  is_cloned: false,
};
const mine = {
  id: "cloned-1",
  name: "My voice",
  language: "en-GB",
  gender: null,
  is_cloned: true,
};

/** Opens General with a Pokka model. */
async function openGeneral(
  page: Page,
  overrides: Record<string, unknown> = {},
) {
  await mockTauri(page, {
    get_available_models: [model("pokka-mini", "Pokka Mini", true)],
    get_current_model: "pokka-mini",
    get_voices: [jane],
    wait_for_voice_recording: { __pending: true },
    save_recorded_voice: mine,
    ...overrides,
  });
  await page.goto("/");
}

const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function openDialog(page: Page, overrides = {}) {
  await openGeneral(page, overrides);
  await button(page, "Create a voice").click();
  await expect(
    page.getByRole("dialog", { name: "Create a Voice" }),
  ).toBeVisible();
}

const allowRecording = (page: Page) =>
  page
    .getByRole("group", { name: "This is my voice" })
    .locator("label")
    .click();

const argsOf = async (page: Page, cmd: string) =>
  (await invokeCalls(page))
    .filter((call) => call.cmd === cmd)
    .map((call) => call.args);

test("offers to create a voice only with a model that can", async ({
  page,
}) => {
  await openGeneral(page, {
    get_available_models: [model("kokoro", "Kokoro-82M", false)],
    get_current_model: "kokoro",
  });
  await expect(button(page, "Preview voice")).toBeVisible();
  await expect(button(page, "Create a voice")).toHaveCount(0);
});

const progress = (page: Page, speech_seconds: number, is_recording: boolean) =>
  emitEvent(page, "voice-recording-progress", { speech_seconds, is_recording });

test("says that it records only once the microphone is on", async ({
  page,
}) => {
  await openDialog(page);
  await allowRecording(page);
  await button(page, "Record").click();
  await expect(page.getByText("Turning on the microphone…")).toBeVisible();
  await expect(button(page, "Record")).toBeDisabled();
  await expect(button(page, "Stop recording")).toHaveCount(0);

  // The backend reports progress once the microphone is on.
  await progress(page, 0, true);
  await expect(page.getByText("Recording. It stops by itself")).toBeVisible();
  await expect(button(page, "Stop recording")).toBeEnabled();
});

test("shows how much speech it has recorded", async ({ page }) => {
  await openDialog(page);

  // Only with the permission of the person who speaks.
  await expect(button(page, "Record")).toBeDisabled();
  await allowRecording(page);
  await button(page, "Record").click();
  expect(await argsOf(page, "start_voice_recording")).toEqual([
    { modelId: "pokka-mini" },
  ]);

  await progress(page, 6.4, true);
  await expect(page.getByText("6 of 10 seconds")).toBeVisible();
  await button(page, "Stop recording").click();
  await expect.poll(() => argsOf(page, "stop_voice_recording")).toHaveLength(1);

  await progress(page, 7, false);
  await expect(page.getByText("Creating the voice…")).toBeVisible();
  await expect(button(page, "Record")).toBeDisabled();
});

test("saves the recorded voice and selects it", async ({ page }) => {
  await openDialog(page, {
    get_app_settings: {
      ...defaultSettings,
      selected_language: "en-GB",
      selected_voices: { kokoro: "af_heart" },
    },
    wait_for_voice_recording: null,
    wait_for_voice_preview: null,
  });
  const dialog = page.getByRole("dialog");
  const save = button(page, "Save");
  await allowRecording(page);
  await button(page, "Record").click();
  await expect(page.getByText("Your voice is ready.")).toBeVisible();

  await dialog.getByRole("button", { name: "Preview voice" }).click();
  await expect
    .poll(() => argsOf(page, "preview_recorded_voice"))
    .toEqual([{ language: "en-GB" }]);

  await expect(save).toBeDisabled();
  await page.getByRole("textbox", { name: "Voice Name" }).fill("My voice");
  await save.click();
  await expect(dialog).toHaveCount(0);
  expect(await argsOf(page, "save_recorded_voice")).toEqual([
    { name: "My voice", language: "en-GB" },
  ]);
  await expect(button(page, "My voice (British)")).toBeVisible();
  expect(await argsOf(page, "change_selected_voices_setting")).toEqual([
    { voices: { kokoro: "af_heart", "pokka-mini": "cloned-1" } },
  ]);
});

test("says why a recording can't become a voice, and records again", async ({
  page,
}) => {
  await openDialog(page, {
    wait_for_voice_recording: { __error: "Parrot heard only 2.0 seconds." },
  });
  await allowRecording(page);
  await button(page, "Record").click();
  await expect(page.getByRole("alert")).toHaveText(
    "Parrot heard only 2.0 seconds.",
  );
  await expect(button(page, "Save")).toBeDisabled();

  await setResponse(page, "wait_for_voice_recording", null);
  await button(page, "Record").click();
  await expect(page.getByText("Your voice is ready.")).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("closing the dialog ends the recording", async ({ page }) => {
  await openDialog(page);
  await allowRecording(page);
  await button(page, "Record").click();
  await progress(page, 0, true);
  await expect(button(page, "Stop recording")).toBeVisible();
  const before = (await argsOf(page, "discard_voice_recording")).length;

  // Escape first closes only the open list.
  await button(page, "American English").click();
  await expect(page.getByRole("listbox")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("listbox")).toHaveCount(0);
  await expect(page.getByRole("dialog")).toBeVisible();

  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect
    .poll(() => argsOf(page, "discard_voice_recording"))
    .toHaveLength(before + 1);
});

test("starts at the name, and shows tooltips above the dialog", async ({
  page,
}) => {
  await openDialog(page);
  await expect(page.getByRole("textbox", { name: "Voice Name" })).toBeFocused();
  await page
    .getByRole("group", { name: "Voice Name" })
    .getByRole("button", { name: "More information" })
    .hover();
  // Fails if the dialog covers it.
  await page
    .getByText("How the voice appears in the voice list.")
    .click({ trial: true });
});

test("fits in the smallest window", async ({ page }) => {
  await page.setViewportSize({ width: 680, height: 570 });
  await openDialog(page);
  const dialog = page.getByRole("dialog");
  await expect(button(page, "Save")).toBeInViewport({ ratio: 1 });
  expect(
    await dialog.evaluate((d) => d.scrollHeight - d.clientHeight),
  ).toBeLessThanOrEqual(0);
});

test("a long voice name leaves room for the buttons", async ({ page }) => {
  await page.setViewportSize({ width: 680, height: 570 });
  await openGeneral(page, {
    get_app_settings: {
      ...defaultSettings,
      selected_voices: { "pokka-mini": "cloned-1" },
    },
    get_voices: [{ ...mine, name: "My voice recorded in the living room 202" }],
  });
  await expect(button(page, "Delete voice")).toBeInViewport({ ratio: 1 });
  await expect(button(page, "Create a voice")).toBeInViewport({ ratio: 1 });
});

test.describe("the user's own voice", () => {
  const open = (page: Page, confirmed: boolean) =>
    openGeneral(page, {
      get_app_settings: {
        ...defaultSettings,
        selected_voices: { "pokka-mini": "cloned-1" },
      },
      get_voices: [jane, mine],
      // What the native dialog answers.
      "plugin:dialog|message": confirmed ? "Yes" : "No",
    });

  test("is first in the list, without a gender", async ({ page }) => {
    await open(page, true);
    await button(page, "My voice (British)").click();
    await expect(page.getByRole("option")).toHaveText([
      "Auto (By Language)",
      "My voice (British)",
      "Jane (American Female)",
    ]);
  });

  test("is deleted only after a confirmation", async ({ page }) => {
    await open(page, false);
    await button(page, "Delete voice").click();
    await expect(button(page, "My voice (British)")).toBeVisible();
    expect(await argsOf(page, "delete_voice")).toEqual([]);

    await setResponse(page, "plugin:dialog|message", "Yes");
    await button(page, "Delete voice").click();
    await expect(button(page, "Auto (By Language)")).toBeVisible();
    expect(await argsOf(page, "delete_voice")).toEqual([{ id: "cloned-1" }]);
    expect(await argsOf(page, "change_selected_voices_setting")).toEqual([
      { voices: {} },
    ]);
    // Built-in voices can't be deleted.
    await expect(button(page, "Delete voice")).toHaveCount(0);
  });
});
