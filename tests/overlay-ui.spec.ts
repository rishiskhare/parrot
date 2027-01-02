import { test, expect, type Page } from "@playwright/test";
import { emitEvent, invokeCalls, mockTauri } from "./tauri-mock";

const overlay = (page: Page) => page.locator(".overlay");
const button = (page: Page, name: string) => page.getByRole("button", { name });

const caption = (text: string, hasNextSentence = true) => ({
  text,
  has_next_sentence: hasNextSentence,
});

/** The calls of one command, in order. */
const argsOf = async (page: Page, cmd: string) =>
  (await invokeCalls(page))
    .filter((call) => call.cmd === cmd)
    .map((call) => call.args);

test.describe("Speaking overlay (mocked Tauri backend)", () => {
  test.beforeEach(async ({ page }) => {
    await mockTauri(page);
    // The size of the overlay's window.
    await page.setViewportSize({ width: 552, height: 200 });
    await page.goto("/src/overlay/index.html");
    await expect
      .poll(async () =>
        (await argsOf(page, "plugin:event|listen")).map(
          (args) => (args as { event: string }).event,
        ),
      )
      .toEqual(expect.arrayContaining(["show-overlay", "overlay-caption"]));
  });

  const speak = (page: Page, text: string, hasNextSentence = true) =>
    emitEvent(page, "show-overlay", {
      state: "speaking",
      caption: caption(text, hasNextSentence),
    });

  test("skips to the previous and the next sentence", async ({ page }) => {
    await speak(page, "The first sentence.");
    await expect(overlay(page)).toContainText("The first sentence.");

    await button(page, "Next sentence").click();
    await button(page, "Previous sentence").click();
    await expect
      .poll(() => argsOf(page, "skip_sentence"))
      .toEqual([{ skip: "next" }, { skip: "previous" }]);

    await emitEvent(page, "overlay-caption", caption("The second sentence."));
    await expect(overlay(page)).toContainText("The second sentence.");
  });

  test("can't skip past the last sentence", async ({ page }) => {
    await speak(page, "The first sentence.");
    await expect(button(page, "Next sentence")).toBeEnabled();
    await emitEvent(
      page,
      "overlay-caption",
      caption("The last sentence.", false),
    );
    await expect(button(page, "Next sentence")).toBeDisabled();
    await expect(button(page, "Previous sentence")).toBeEnabled();
  });

  test("can't skip before the speech starts", async ({ page }) => {
    await speak(page, "An earlier read.");
    await emitEvent(page, "show-overlay", {
      state: "processing",
      caption: null,
    });
    await expect(button(page, "Next sentence")).toBeDisabled();
    await expect(button(page, "Previous sentence")).toBeDisabled();
    await expect(button(page, "Stop")).toBeEnabled();
  });

  test("moves when dragged, except by its buttons", async ({ page }) => {
    await speak(page, "The first sentence.");
    await button(page, "Next sentence").click();
    await overlay(page).click({ button: "right", position: { x: 20, y: 20 } });
    expect(await argsOf(page, "drag_overlay")).toEqual([]);

    await page.getByText("The first sentence.").hover();
    await page.mouse.down();
    await expect.poll(() => argsOf(page, "drag_overlay")).toHaveLength(1);
  });
});
