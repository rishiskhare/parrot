// Checks the real app the way a user uses it. Each check makes the reads it
// needs, so it can run alone. After a failure, Playwright starts a new copy of
// the app for the next check.
import { expect, test } from "@playwright/test";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  CAN_DRAG,
  cleanup,
  click,
  closeWindow,
  confirm,
  control,
  currentSession,
  DATA,
  drag,
  finishedLoads,
  finishedPreviews,
  finishedReads,
  HAS_MICROPHONE,
  historyEntries,
  lastRead,
  launch,
  mainWindow,
  menu,
  microphone,
  modelLoaded,
  MODELS,
  open,
  overlayPosition,
  PAUSE_KEY,
  read,
  READ_KEY,
  readRestarts,
  restart,
  set,
  skip,
  startedPlaybacks,
  state,
  TAURI,
  type,
} from "./control";

const SHORT_TEXT = "Parrot reads this short sentence.";
const LONG_TEXT =
  "This is the first sentence of the text. Here comes the second sentence of the text. The third sentence follows right after it. The fourth sentence ends the text.";
const NO_PAUSE_SHORTCUT = "Parrot has no pause shortcut on Linux";
const PAUSE_SECONDS = 4;
/** An RMS level that silence stays below. */
const SILENCE = 0.005;

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
const readCount = () => finishedReads(currentSession()).length;

test.beforeAll(async () => {
  // The first run compiles the app.
  test.setTimeout(30 * 60_000);
  await launch("kokoro", MODELS);
});

test.afterAll(cleanup);

async function waitForRead(countBefore: number) {
  await expect
    .poll(readCount, { message: "the read finishes", timeout: 60_000 })
    .toBeGreaterThan(countBefore);
}

/** Reads `text` to its end and returns the read that Parrot saved. */
async function readToEnd(text: string) {
  const before = readCount();
  await read(text);
  await waitForRead(before);
  const saved = await lastRead(currentSession());
  expect(saved?.text, "the text in the history").toBe(text);
  expect(saved!.loudness, "loudness").toBeGreaterThan(SILENCE);
  return saved!;
}

test("settings: every page opens", async () => {
  const { version } = JSON.parse(
    readFileSync(join(TAURI, "tauri.conf.json"), "utf8"),
  );
  const { settings: general } = await open("general");
  expect(Object.keys(general)).toContain("Read Aloud Shortcut");
  expect(Object.keys(general)).toContain("Voice");
  expect(general["Speech Speed"]).toBe("1×");
  const { text: models } = await open("models");
  expect(models).toContain("Kokoro-82M");
  expect(models).toContain("Phonon-31M");
  expect(models).toContain("Pokka Mini");
  const { settings: advanced } = await open("advanced");
  expect(Object.keys(advanced)).toContain("Show Overlay");
  const { text: history } = await open("history");
  expect(history).toContain("No spoken text yet");
  const { settings: about } = await open("about");
  expect(about["Version"]).toBe(`v${version}`);
});

test("read aloud: speaks and saves the selected text", async () => {
  await readToEnd(SHORT_TEXT);
  const { overlay } = await state(true);
  expect(overlay.visible, "overlay visible after the read").toBe(false);
});

test("read aloud: speaks Japanese", async () => {
  test.setTimeout(4 * 60_000);
  // Parrot downloads it at startup for a Kokoro installed without it.
  const kokoro = join(DATA, "models", "kokoro");
  const hasDictionary = () =>
    readdirSync(kokoro).some((file) => /^naist-jdic.*\.tar\.gz$/.test(file));
  await expect
    .poll(hasDictionary, {
      message: "the Japanese dictionary downloads",
      timeout: 2 * 60_000,
    })
    .toBe(true);
  const { settings } = await open("general");
  await set("Voice", "Alpha (Japanese Female)");
  await readToEnd("今日は東京へ行きます。");
  await open("general");
  await set("Voice", settings["Voice"]);
});

for (const useShortcut of [false, true]) {
  const how = useShortcut ? "shortcut" : "buttons";

  test(`read aloud: pauses with the ${how}`, async () => {
    test.skip(useShortcut && !PAUSE_KEY, NO_PAUSE_SHORTCUT);
    await read(LONG_TEXT);
    const paused = await control("pause", useShortcut);
    await sleep(PAUSE_SECONDS * 1000);
    const { overlay } = await state(false);
    expect(overlay.visible, "overlay visible during the pause").toBe(true);
    expect(overlay.text, "caption during the pause").toBe(paused.overlay.text);
    await control("resume", useShortcut);
    const { lastRead } = await state(true);
    expect(lastRead?.text, "the text in the history").toBe(LONG_TEXT);
    expect(
      lastRead!.waitedSeconds,
      "seconds the audio waited",
    ).toBeGreaterThanOrEqual(PAUSE_SECONDS);
  });

  test(`read aloud: stops with the ${how}`, async () => {
    const before = readCount();
    // Its audio lasts about 5 seconds. A hidden overlay doesn't prove that the
    // audio stopped, so wait until it would have ended.
    await read("This is a sentence to stop. Here comes the second sentence.");
    await control("stop", useShortcut);
    await sleep(8000);
    const { overlay, finishedReads: after } = await state(false);
    expect(overlay.visible, "overlay visible after the stop").toBe(false);
    expect(after, "finished reads").toBe(before);
  });
}

test("overlay: skips between sentences", async () => {
  const sentences = LONG_TEXT.split(/(?<=\.) /);
  await read(LONG_TEXT);
  // A paused read stays at the sentence a skip chose.
  const { overlay } = await control("pause", false);
  expect(overlay.text, "caption before the skips").toBe(sentences[0]);
  expect((await skip("next")).overlay.text).toBe(sentences[1]);
  expect((await skip("next")).overlay.text).toBe(sentences[2]);
  expect((await skip("previous")).overlay.text).toBe(sentences[1]);
  expect((await skip("previous")).overlay.text).toBe(sentences[0]);
  await control("resume", false);
  const { lastRead } = await state(true);
  expect(lastRead?.text, "the text in the history").toBe(LONG_TEXT);
});

test("overlay: stays where it is dragged", async () => {
  test.skip(!CAN_DRAG, "control.ts can't drag on macOS yet");
  /** Where the overlay appears for a new read. */
  const nextPosition = async () => {
    await read(LONG_TEXT);
    const position = overlayPosition();
    await control("stop", false);
    return position;
  };
  await read(LONG_TEXT);
  const [x, y] = overlayPosition();
  expect((await drag(-200, -300)).position).toEqual([x - 200, y - 300]);
  await control("stop", false);
  expect(await nextPosition(), "position in the next read").toEqual([
    x - 200,
    y - 300,
  ]);

  await read(LONG_TEXT);
  await drag(50, 60);
  await restart();
  expect(await nextPosition(), "position after quitting in a read").toEqual([
    x - 150,
    y - 240,
  ]);

  await read(LONG_TEXT);
  await drag(50, 60);
  await open("advanced");
  await set("Show Overlay", "off");
  await set("Show Overlay", "on");
  await control("stop", false);
  expect(await nextPosition(), "position after a reset").toEqual([x, y]);
});

/** Chooses an item in an overlay menu during a read, which must then go on. */
async function changeDuringRead(name: string, item: string) {
  const before = readCount();
  const restartsBefore = readRestarts(currentSession());
  await read(LONG_TEXT);
  await menu(name, item);
  const { finishedReads: after, lastRead } = await state(true);
  expect(after, "finished reads").toBe(before + 1);
  expect(readRestarts(currentSession()), "restarted reads").toBe(
    restartsBefore + 1,
  );
  expect(lastRead, "the read in the history").not.toBeNull();
  // The change restarts the read at the current sentence.
  expect(LONG_TEXT.endsWith(lastRead!.text), lastRead!.text).toBe(true);
  expect(lastRead!.loudness, "loudness").toBeGreaterThan(SILENCE);
}

test("overlay: the speed menu changes a read", async () => {
  await changeDuringRead("speed", "1.5×");
  const { settings } = JSON.parse(
    readFileSync(join(DATA, "settings_store.json"), "utf8"),
  );
  expect(settings.tts_speed).toBe(1.5);
});

test("overlay: the model menu changes a read", async () => {
  await changeDuringRead("model", "Phonon-31M");
  expect(await modelLoaded(currentSession())).toBe("phonon");
  await changeDuringRead("model", "Pokka Mini");
  expect(await modelLoaded(currentSession())).toBe("pokka-mini");
  // Pokka reads a very short sentence badly, so it gets the next one too.
  const shortStart =
    "Yes. This sentence is long enough to pause in the middle.";
  await read(shortStart);
  expect((await control("pause", false)).overlay.text).toBe(shortStart);
  await control("stop", false);
  await changeDuringRead("model", "Kokoro-82M");
  expect(await modelLoaded(currentSession())).toBe("kokoro");
});

test("settings: previews the voice", async () => {
  const session = currentSession();
  const entriesBefore = (await historyEntries(session)).length;
  const previewsBefore = finishedPreviews(session);
  await open("general");
  await click("Preview voice");
  let overlayShown = false;
  await expect
    .poll(
      async () => {
        overlayShown ||= (await state(false)).overlay.visible;
        return finishedPreviews(session);
      },
      {
        message: "the preview finishes",
        timeout: 30_000,
        intervals: [100],
      },
    )
    .toBe(previewsBefore + 1);
  expect(overlayShown, "overlay shown by the preview").toBe(false);
  expect(await historyEntries(session), "history").toHaveLength(entriesBefore);
  await readToEnd(SHORT_TEXT);
});

test("settings: a cancelled preview unloads the model", async () => {
  const session = currentSession();
  const model = () => modelLoaded(session);
  await open("advanced");
  await set("Unload Model", "Immediately");
  await open("general");
  // The voice list needs the model.
  await expect.poll(model, { timeout: 30_000 }).not.toBeNull();
  await click("Preview voice");
  await set("Speech Speed", "1.25×");
  await expect.poll(model, "model after a speed change").toBeNull();

  // The cancelled preview can take a moment to end.
  await expect
    .poll(() =>
      mainWindow(session).run<boolean>(
        `return document.querySelector('[aria-label="Preview voice"]') !== null;`,
      ),
    )
    .toBe(true);
  const loadsBefore = finishedLoads(session);
  await click("Preview voice");
  await click("Stop preview");
  expect(finishedLoads(session), "the model still loads").toBe(loadsBefore);
  await expect
    .poll(() => finishedLoads(session), { timeout: 30_000 })
    .toBe(loadsBefore + 1);
  await expect.poll(model, "model after a stop while loading").toBeNull();

  // A page that closes stops its preview, also when voice lists that wait for
  // the model keep the app busy.
  const playbacksBefore = startedPlaybacks(session);
  await mainWindow(session).run(
    `const { invoke } = window.__TAURI_INTERNALS__;
    for (let i = 0; i < 8; i++) invoke("get_voices");
    invoke("preview_voice");
    invoke("stop_voice_preview");`,
  );
  await expect
    .poll(() => finishedLoads(session), { timeout: 30_000 })
    .toBe(loadsBefore + 2);
  await sleep(3000);
  expect(startedPlaybacks(session), "playbacks").toBe(playbacksBefore);

  await set("Speech Speed", "1×");
  await open("advanced");
  await set("Unload Model", "Never");
  await readToEnd(SHORT_TEXT);
});

const pageText = () =>
  mainWindow(currentSession()).run<string>(
    `return document.querySelector("main").innerText;`,
  );
const selectModel = (id: string) =>
  mainWindow(currentSession()).invoke("set_active_model", { modelId: id });

/**
 * Opens the dialog that creates a voice, ready to record. Returns a file with
 * another model's speech, for the microphone.
 */
async function openVoiceDialog() {
  await readToEnd(`${LONG_TEXT} ${LONG_TEXT}`);
  const newest = (await historyEntries(currentSession())).reduce((a, b) =>
    a.id > b.id ? a : b,
  );
  await selectModel("pokka-mini");
  await restart();
  await open("general");
  await click("Create a voice");
  await set("This is my voice, or I have this person's permission.", "on");
  return join(DATA, "audio", newest.file_name);
}

/** Clicks Record, and waits until the microphone is on. */
async function startRecording() {
  await click("Record");
  await expect.poll(pageText).toContain("Recording. It stops by itself");
}

test("voices: a closed dialog or window ends the recording", async () => {
  test.skip(!HAS_MICROPHONE, "Only Linux has a virtual microphone");
  const speech = await openVoiceDialog();
  await microphone(speech);
  await startRecording();
  const playbacksBefore = startedPlaybacks(currentSession());
  await mainWindow(currentSession()).invoke("preview_voice");
  await expect
    .poll(pageText, { timeout: 20_000 })
    .toMatch(/[6-9] of 10 seconds/);
  expect(startedPlaybacks(currentSession()), "speech while recording").toBe(
    playbacksBefore,
  );

  // Opens the next dialog before the old recording has noticed its end.
  await mainWindow(currentSession()).run(
    `const button = (name) => [...document.querySelectorAll("main button")]
      .find((b) => b.textContent === name);
    button("Cancel").click();
    setTimeout(() => button("Create a voice").click(), 50);`,
  );
  await sleep(1500);
  expect(await pageText()).toContain("Find a quiet place");

  await set("This is my voice, or I have this person's permission.", "on");
  await startRecording();
  await closeWindow();
  await expect.poll(pageText).toContain("The recording was stopped.");
  await restart();
  await selectModel("kokoro");
  await restart();
});

test("voices: records, speaks with and deletes an own voice", async () => {
  test.skip(!HAS_MICROPHONE, "Only Linux has a virtual microphone");
  const savedFiles = () => {
    const folder = join(DATA, "voices");
    return existsSync(folder) ? readdirSync(folder) : [];
  };
  const speech = await openVoiceDialog();

  await startRecording();
  await sleep(1000);
  await click("Stop recording");
  await expect.poll(pageText).toContain("Parrot heard no clear speech.");

  await microphone(speech);
  await startRecording();
  await sleep(2000);
  await click("Stop recording");
  await expect.poll(pageText).toContain("Record at least 5.");

  // The speech goes on, and the recording ends by itself after enough of it.
  await startRecording();
  await expect
    .poll(pageText, { timeout: 60_000 })
    .toContain("Your voice is ready.");
  expect(savedFiles(), "voices before the save").toEqual([]);

  const previewsBefore = finishedPreviews(currentSession());
  await click("Preview voice");
  await expect
    .poll(() => finishedPreviews(currentSession()), { timeout: 60_000 })
    .toBe(previewsBefore + 1);

  await type("Voice Name", "Robin");
  await click("Save");
  await expect.poll(pageText).toContain("Robin (American)");
  expect(savedFiles(), "voices after the save").toHaveLength(1);

  // The voice is still there after a restart.
  await restart();
  expect((await open("general")).text).toContain("Robin (American)");
  const usesOwnVoice = () =>
    readFileSync(join(currentSession().evidence, "app.log"), "utf8").includes(
      `(voice=${savedFiles()[0]})`,
    );
  await readToEnd(SHORT_TEXT);
  expect(usesOwnVoice(), "the read used the saved voice").toBe(true);

  await click("Delete voice");
  await confirm("Delete voice");
  await expect.poll(pageText).toContain("Auto (By Language)");
  expect(savedFiles(), "voices after the deletion").toEqual([]);
  await readToEnd(SHORT_TEXT);
  await selectModel("kokoro");
  await restart();
});

test("settings: the speed changes the audio", async () => {
  await open("general");
  await set("Speech Speed", "1×");
  const { audioSeconds: normal } = await readToEnd(SHORT_TEXT);
  await set("Speech Speed", "2×");
  const { audioSeconds: fast } = await readToEnd(SHORT_TEXT);
  expect(fast, "seconds of audio at 2×").toBeLessThan(normal * 0.7);
});

test("settings: the pause shortcut changes during a read", async () => {
  test.skip(!PAUSE_KEY, NO_PAUSE_SHORTCUT);
  const setShortcut = (id: "speak" | "play_pause", binding: string) =>
    mainWindow(currentSession()).invoke("change_binding", { id, binding });
  await open("general");
  await read(LONG_TEXT);
  await set("Play/Pause Shortcut", "off");
  // Another shortcut can take the key only after Parrot releases it.
  expect(await setShortcut("speak", PAUSE_KEY!)).toMatchObject({
    success: true,
  });
  await setShortcut("speak", READ_KEY);
  await set("Play/Pause Shortcut", "on");
  await control("pause", true);
  // macOS can't register F21, so the old key must go on working.
  await setShortcut("play_pause", "ctrl+alt+shift+f21");
  await control("resume", true);
  await control("stop", true);
  await setShortcut("play_pause", PAUSE_KEY!);
});

test("settings: the overlay can be turned off", async () => {
  await open("advanced");
  await set("Show Overlay", "off");
  const before = readCount();
  const { overlay } = await read(SHORT_TEXT);
  expect(overlay.visible, "overlay visible although it is off").toBe(false);
  await waitForRead(before);
  await set("Show Overlay", "on");
});

test("history: plays, saves, limits and deletes entries", async () => {
  const savedText = "This entry stays in the history.";
  const contents = async () => {
    const entries = await historyEntries(currentSession());
    return {
      saved: entries.filter((e) => e.saved).map((e) => e.text),
      unsaved: entries.filter((e) => !e.saved).length,
      audioFiles: readdirSync(join(DATA, "audio")).length,
    };
  };

  await readToEnd(savedText);
  const { text: page } = await open("history");
  expect(page).toContain(savedText);
  await click("Play");
  await expect
    .poll(
      () =>
        mainWindow(currentSession()).run<number>(
          `return document.querySelector("audio").currentTime;`,
        ),
      { message: "the entry's audio plays" },
    )
    .toBeGreaterThan(0.3);
  await click("Save entry");
  await expect.poll(async () => (await contents()).saved).toEqual([savedText]);

  // Four newer entries, so the limit of three would remove the saved one too.
  for (let i = 0; i < 4; i++) await readToEnd(SHORT_TEXT);
  await open("advanced");
  await set("Keep History", "Last 3 entries");
  await expect
    .poll(contents)
    .toEqual({ saved: [savedText], unsaved: 3, audioFiles: 4 });
  const { text } = await open("history");
  expect(text).toContain(savedText);
  await click("Delete entry");
  await expect
    .poll(contents)
    .toEqual({ saved: [savedText], unsaved: 2, audioFiles: 3 });
});

test("settings: changes survive a restart", async () => {
  await open("advanced");
  await set("Unload Model", "After 1 hour");
  // What the pages show, and what the app holds.
  const values = async () => ({
    general: (await open("general")).settings,
    advanced: (await open("advanced")).settings,
    app: await mainWindow(currentSession()).invoke("get_app_settings"),
  });
  const before = await values();
  await restart();
  expect(await values()).toEqual(before);
});
