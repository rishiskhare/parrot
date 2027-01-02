// Drives a separate copy of Parrot, so an agent can prove a change works in the
// real app. Run with --help for the commands. Needs macOS or Linux.
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { connect } from "node:net";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { formatSpeed, TTS_SPEEDS } from "../../src/lib/utils/ttsSpeed";
import { desktop } from "./desktop";
import { Failure, sleep, waitFor } from "./helpers";

const HELP = `Drives a separate copy of Parrot. Every command prints JSON and exits 1 on failure.
To run the checks in app.spec.ts instead: bun run verify:app

Usage: bun scripts/verify-app/control.ts <command>

  launch [--model <id>]           Build the test copy, start it with fresh data, wait until it can read.
                                  Models: kokoro (default), phonon, pokka-mini
  doctor                          Check that the running copy is the current build and can be driven
  restart                         Quit the copy and start it again with the same data
  cleanup                         Quit the copy and delete its data. Keeps the evidence

  read <text>                     Select <text> in a window and press the read shortcut
  pause | resume | stop           Click the overlay button. --shortcut presses the keys instead
  skip previous|next              Click the overlay button that goes to another sentence
  drag <right> <down>             Drag the overlay by this many pixels. Linux only
  menu speed|model <item>         Choose an item in the overlay's speed or model menu
  state [--wait]                  Show the overlay and the last finished read. --wait waits for the read to end

  open <page>                     Open general, models, advanced, history or about, and show its settings
  set <title> <value>             Change a setting on the open page. Switches take on or off
  click <label>                   Click a button on the open page. The first one if several match
  type <label> <text>             Type into a text field on the open page
  confirm <title>                 Answer yes in the native dialog with this title. Linux only
  microphone <wav>                Play a WAV file into the virtual microphone. Linux only
                                  While a dialog is open, set and click use the dialog instead of the page

Examples:
  control.ts read "Parrot reads this sentence."
  control.ts menu speed "1.5×"
  control.ts open general
  control.ts set "Speech Speed" "1.5×"

What can mislead you:
  - read returns once speech starts, and a short text can end before your next command.
  - The overlay hides on stop even if the audio plays on. Wait longer than the audio
    lasts, then check that finishedReads hasn't changed.
  - lastRead.waitedSeconds is the time beyond the audio: starting up, plus any pause.
  - Always end with cleanup, also after a failure.`;

const REPO = resolve(import.meta.dirname, "../..");
export const TAURI = join(REPO, "src-tauri");
const CONFIG = join(TAURI, "verify.conf.json");
const APP_ID: string = JSON.parse(readFileSync(CONFIG, "utf8")).identifier;
const REAL_APP_ID: string = JSON.parse(
  readFileSync(join(TAURI, "tauri.conf.json"), "utf8"),
).identifier;

// Its own target folder, so `tauri dev` builds aren't replaced by the test copy.
const WORK = join(TAURI, "target/verify");
const BINARY = join(WORK, "debug/parrot");
const SESSION = join(WORK, "session.json");
const TEXT_WINDOW = join(WORK, "text-window");

export const DATA = join(desktop.appData, APP_ID);
const LOGS = desktop.logs(APP_ID);
/**
 * Where the test copy's models come from: the folder that keeps the ones
 * `launch` downloaded, or else the user's own Parrot. That Parrot may have only
 * a part of a model, and the downloaded ones are always complete.
 */
const DOWNLOADED_MODELS = join(homedir(), ".cache/parrot-verify/models");
const MODEL_FOLDERS = [
  DOWNLOADED_MODELS,
  join(desktop.appData, REAL_APP_ID, "models"),
];

export const READ_KEY = desktop.readKey;
export const PAUSE_KEY = desktop.pauseKey;
/** Whether `microphone` works here. */
export const HAS_MICROPHONE = desktop.playIntoMicrophone !== null;
/** Whether `drag` works here. */
export const CAN_DRAG = desktop.overlay !== null;

/** Every worktree uses this port, so it also shows whether a copy is running. */
const PORT = 4477;

/** The models the checks use. Each one's ID is also its folder name. */
export const MODELS = ["kokoro", "phonon", "pokka-mini"];
const PAGES = ["general", "models", "advanced", "history", "about"];

/** Written to the app's log at each start, so `doctor` reads only the last run. */
const START_MARK = "=== control.ts started Parrot ===\n";

interface Session {
  pid: number;
  webdriver: string;
  evidence: string;
}

interface Overlay {
  visible: boolean;
  status: string;
  text: string;
  buttons: string[];
}

interface Page {
  text: string;
  /** Each setting's title and the value its control shows. */
  settings: Record<string, string>;
}

interface HistoryEntry {
  id: number;
  file_name: string;
  text: string;
  saved: boolean;
}

async function webdriver<T>(
  method: string,
  path: string,
  body?: unknown,
): Promise<T> {
  const response = await fetch(`http://127.0.0.1:${PORT}${path}`, {
    method,
    headers: { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(20_000),
  });
  const { value } = (await response.json()) as { value: T };
  if (!response.ok) throw new Error(JSON.stringify(value));
  return value;
}

/** Whether `pid` is still the test copy, so a reused process ID is never touched. */
function isTestCopy(pid: number): boolean {
  try {
    return desktop.program(pid) === BINARY;
  } catch {
    return false;
  }
}

/** Whether a test copy is running, from this worktree or another one. */
const portInUse = () =>
  new Promise<boolean>((done) => {
    const socket = connect(PORT, "127.0.0.1");
    socket.once("connect", () => {
      socket.destroy();
      done(true);
    });
    socket.once("error", () => done(false));
  });

/** All worktrees share one data folder, so a second copy would destroy the first's. */
async function requireNoOtherCopy(): Promise<void> {
  if (await portInUse()) {
    throw new Failure(
      `Port ${PORT} is in use, probably by a test copy from another worktree. Wait until it finishes, or run cleanup in that worktree.`,
    );
  }
}

export function currentSession(): Session {
  if (existsSync(SESSION)) {
    const session: Session = JSON.parse(readFileSync(SESSION, "utf8"));
    if (isTestCopy(session.pid)) {
      desktop.attach();
      return session;
    }
  }
  throw new Failure("The test copy isn't running. Start it with: launch");
}

/** Commands for one window of the test copy. */
class Window {
  constructor(
    private session: Session,
    private label: "main" | "speaking_overlay",
  ) {}

  private async send<T>(path: string, body?: unknown): Promise<T> {
    const base = `/session/${this.session.webdriver}`;
    await webdriver("POST", `${base}/window`, { handle: this.label });
    return webdriver(body === undefined ? "GET" : "POST", base + path, body);
  }

  /** Runs `script` in the window. It reads `args` from `arguments`. */
  run<T>(script: string, ...args: string[]): Promise<T> {
    return this.send("/execute/sync", { script, args });
  }

  /** Calls a Tauri command, as the frontend does. */
  async invoke<T>(
    command: string,
    args: Record<string, unknown> = {},
  ): Promise<T> {
    const script = `const done = arguments[2];
      window.__TAURI_INTERNALS__.invoke(arguments[0], arguments[1])
        .then((ok) => done({ ok }), (error) => done({ error: String(error) }));`;
    const result = await this.send<{ ok: T; error?: string }>(
      "/execute/async",
      { script, args: [command, args] },
    );
    if (result.error) throw new Error(`${command}: ${result.error}`);
    return result.ok;
  }

  /** Clicks the first element that a CSS selector or an XPath matches. */
  async click(
    selector: string,
    using: "css selector" | "xpath" = "css selector",
  ): Promise<void> {
    await this.send(`${await this.find(selector, using)}/click`, {});
  }

  /** Types into the first element that a CSS selector matches. */
  async type(selector: string, text: string): Promise<void> {
    await this.send(`${await this.find(selector, "css selector")}/value`, {
      text,
    });
  }

  private async find(selector: string, using: string): Promise<string> {
    const element = await this.send<Record<string, string>>("/element", {
      using,
      value: selector,
    });
    return `/element/${Object.values(element)[0]}`;
  }

  async screenshot(path: string): Promise<void> {
    writeFileSync(path, await this.send<string>("/screenshot"), "base64");
  }
}

export const mainWindow = (session: Session) => new Window(session, "main");
const overlayWindow = (session: Session) =>
  new Window(session, "speaking_overlay");

const readOverlay = (session: Session) =>
  overlayWindow(session).run<Overlay>(`
    const overlay = document.querySelector(".overlay");
    return {
      visible: overlay.dataset.visible === "true",
      status: overlay.dataset.state,
      text: overlay.querySelector(".overlay-text").textContent,
      buttons: [...overlay.querySelectorAll("button")].map((b) => b.ariaLabel),
    };`);

const appLog = (session: Session) =>
  readFileSync(join(session.evidence, "app.log"), "utf8");

/** How many times a speech model finished loading. */
export const finishedLoads = (session: Session) =>
  appLog(session).split("model loaded successfully").length - 1;

/** How many times a read or a voice preview started to play. */
export const startedPlaybacks = (session: Session) =>
  appLog(session).split("TTS playback started").length - 1;

/** How many voice previews played to their end. */
export const finishedPreviews = (session: Session) =>
  appLog(session).split("Voice preview finished").length - 1;

/** How many times a changed setting restarted a read. */
export const readRestarts = (session: Session) =>
  appLog(session).split("Restarting the read with the changed setting").length -
  1;

/** Loudness and length of a 16-bit or float WAV file. */
function measureAudio(path: string) {
  const wav = readFileSync(path);
  let format = 0;
  let sampleRate = 0;
  let bits = 0;
  for (let at = 12; at + 8 <= wav.length;) {
    const id = wav.toString("latin1", at, at + 4);
    const size = wav.readUInt32LE(at + 4);
    const body = at + 8;
    if (id === "fmt ") {
      format = wav.readUInt16LE(body);
      sampleRate = wav.readUInt32LE(body + 4);
      bits = wav.readUInt16LE(body + 14);
    } else if (id === "data") {
      const bytes = bits / 8;
      const count = Math.floor(size / bytes);
      // Only 32-bit samples can be floats (format 3, or extensible).
      const sample = (i: number) =>
        bits === 16
          ? wav.readInt16LE(body + i * bytes) / 32768
          : wav.readFloatLE(body + i * bytes);
      if (bits !== 16 && !(bits === 32 && format !== 1)) {
        throw new Failure(`Can't read ${bits}-bit WAV files: ${path}`);
      }
      let sum = 0;
      for (let i = 0; i < count; i++) sum += sample(i) ** 2;
      return {
        audioSeconds: count / sampleRate,
        loudness: Math.sqrt(sum / count),
      };
    }
    at = body + size + (size % 2);
  }
  throw new Failure(`No audio data in ${path}`);
}

/** Each read that played to its end, from the app's log. */
export const finishedReads = (session: Session) =>
  [
    ...appLog(session).matchAll(
      /TTS playback finished in (\d+)ms \(([\d.]+)s audio\)/g,
    ),
  ].map(([, ms, audio]) => ({
    total: Number(ms) / 1000,
    audio: Number(audio),
  }));

export const historyEntries = (session: Session) =>
  mainWindow(session).invoke<HistoryEntry[]>("get_history_entries");

export async function lastRead(session: Session) {
  const finished = finishedReads(session);
  if (finished.length === 0) return null;
  // A read is saved just after it finishes.
  await waitFor(
    "the finished read in history",
    5,
    () =>
      appLog(session).split("Saved speech entry to database").length >
      finished.length,
  );
  const newestId = Math.max(
    0,
    ...[
      ...appLog(session).matchAll(/Deleted history entry with id: (\d+)/g),
    ].map(([, id]) => Number(id)),
  );
  const entry = (await historyEntries(session)).reduce<HistoryEntry | null>(
    (a, b) => (a && a.id > b.id ? a : b),
    null,
  );
  // The last read's entry was deleted, so an older one is the newest now.
  if (!entry || entry.id < newestId) return null;
  const { total, audio } = finished[finished.length - 1];
  const round = (value: number) => Math.round(value * 1000) / 1000;
  const { audioSeconds, loudness } = measureAudio(
    join(DATA, "audio", entry.file_name),
  );
  return {
    text: entry.text,
    audioSeconds: round(audioSeconds),
    loudness: round(loudness),
    // Time the read took beyond its audio: starting up, plus any pause.
    waitedSeconds: round(total - audio),
  };
}

/** Saves the next numbered screenshot to the evidence folder. */
async function screenshot(session: Session, window: Window, name: string) {
  const shots = readdirSync(session.evidence).filter((f) => f.endsWith(".png"));
  const number = String(shots.length + 1).padStart(2, "0");
  const path = join(session.evidence, `${number}-${name}.png`);
  await window.screenshot(path);
  return path;
}

/** What a command ends with: the state it left, and a screenshot of it. */
async function report(session: Session, name: string) {
  const overlay = await readOverlay(session);
  return {
    overlay,
    // A hidden overlay shows nothing, and Linux can't take a picture of it.
    screenshot: overlay.visible
      ? await screenshot(session, overlayWindow(session), name)
      : null,
    finishedReads: finishedReads(session).length,
    lastRead: await lastRead(session),
  };
}

/** The time the newest source file changed. */
function newestSource(): number {
  const files = execFileSync(
    "git",
    // Tracked and new files. The build itself rewrites src/bindings.ts.
    [
      "ls-files",
      "-co",
      "--exclude-standard",
      "src",
      "src-tauri",
      "index.html",
      "vite.config.ts",
      "package.json",
      "bun.lock",
    ],
    { cwd: REPO, encoding: "utf8" },
  ).split("\n");
  return Math.max(
    ...files
      .filter((file) => file && file !== "src/bindings.ts")
      .map((file) => join(REPO, file))
      .filter(existsSync)
      .map((file) => statSync(file).mtimeMs),
  );
}

function build(logPath: string): void {
  const log = openSync(logPath, "w");
  const stdio: ("ignore" | number)[] = ["ignore", log, log];
  try {
    execFileSync(
      "bunx",
      [
        ...["tauri", "build", "--debug", "--no-bundle"],
        ...["--features", "webdriver", "--config", CONFIG],
      ],
      { cwd: REPO, env: { ...process.env, CARGO_TARGET_DIR: WORK }, stdio },
    );
    desktop.buildTextWindow(TEXT_WINDOW, log);
  } catch {
    throw new Failure(`The build failed. See ${logPath}`);
  }
}

function seedData(model: string): void {
  rmSync(DATA, { recursive: true, force: true });
  mkdirSync(join(DATA, "models"), { recursive: true });
  for (const name of MODELS) {
    const folder = MODEL_FOLDERS.map((models) => join(models, name)).find(
      existsSync,
    );
    if (folder) desktop.copyFolder(folder, join(DATA, "models", name));
  }

  const binding = (id: string, keys: string) => ({
    id,
    name: id,
    description: id,
    default_binding: keys,
    current_binding: keys,
  });
  const settings = {
    selected_model: model,
    selected_language: "en",
    overlay_position: "bottom",
    update_checks_enabled: false,
    history_limit: 1000,
    bindings: {
      speak: binding("speak", READ_KEY),
      play_pause: binding("play_pause", PAUSE_KEY ?? "disabled"),
    },
  };
  writeFileSync(
    join(DATA, "settings_store.json"),
    JSON.stringify({ settings }),
  );
}

/** Starts a fresh copy that reads with `model` and has every model in `needed`. */
export async function launch(model: string, needed = [model]) {
  if (existsSync(SESSION)) {
    const { pid } = JSON.parse(readFileSync(SESSION, "utf8")) as Session;
    if (isTestCopy(pid)) {
      throw new Failure("The test copy is already running. First run: cleanup");
    }
  }
  if (!MODELS.includes(model)) {
    throw new Failure(`Unknown model: ${model}. Models: ${MODELS.join(", ")}`);
  }
  desktop.requirePackages();
  await requireNoOtherCopy();
  const started = new Date().toISOString().replace(/[:.]/g, "-");
  const evidence = join(WORK, "evidence", started);
  mkdirSync(evidence, { recursive: true });
  build(join(evidence, "build.log"));
  // Again, because the build can take minutes.
  await requireNoOtherCopy();
  try {
    await desktop.start();
    seedData(model);
    const session = await startApp(evidence);
    const missing = await missingModels(session, needed);
    if (missing.length === 0) return await ready(session);
    await downloadModels(session, missing);
    await quit(session);
    seedData(model);
    return await ready(await startApp(evidence));
  } catch (error) {
    await cleanup();
    throw error;
  }
}

/** The models that the test copy doesn't have, or has only a part of. */
async function missingModels(session: Session, names: string[]) {
  const models = await mainWindow(session).invoke<
    { id: string; is_downloaded: boolean }[]
  >("get_available_models");
  return names.filter(
    (name) =>
      !models.some(({ id, is_downloaded }) => id === name && is_downloaded),
  );
}

/** Downloads models in the test copy, and keeps them for the next launches. */
async function downloadModels(session: Session, names: string[]) {
  for (const name of names) {
    // The download outlasts a WebDriver command, so this only starts it.
    await mainWindow(session).run(
      `window.modelDownload = null;
      window.__TAURI_INTERNALS__.invoke("download_model", { modelId: arguments[0] })
        .then(() => { window.modelDownload = "done"; },
              (error) => { window.modelDownload = String(error); });`,
      name,
    );
    const result = await waitFor(`the download of ${name}`, 10 * 60, () => {
      if (!isTestCopy(session.pid)) {
        throw new Failure(
          `Parrot quit during the download of ${name}. See ${join(session.evidence, "app.log")}`,
        );
      }
      return mainWindow(session).run<string | null>(
        "return window.modelDownload;",
      );
    });
    if (result !== "done") {
      throw new Failure(`Couldn't download ${name}: ${result}`);
    }
  }
  mkdirSync(DOWNLOADED_MODELS, { recursive: true });
  for (const name of names) {
    // Renamed at the end, so an interrupted copy never counts as the model.
    const folder = join(DOWNLOADED_MODELS, name);
    rmSync(`${folder}.partial`, { recursive: true, force: true });
    desktop.copyFolder(join(DATA, "models", name), `${folder}.partial`);
    rmSync(folder, { recursive: true, force: true });
    renameSync(`${folder}.partial`, folder);
  }
}

/** Quits as the tray menu does, and starts the copy again with the same data. */
export async function restart() {
  const session = currentSession();
  await mainWindow(session)
    .invoke("plugin:process|exit", { code: 0 })
    .catch(() => {}); // The copy can be gone before it answers.
  await waitToQuit(session);
  try {
    return await ready(await startApp(session.evidence));
  } catch (error) {
    await cleanup();
    throw error;
  }
}

/** Waits until a started copy can read. */
async function ready(session: Session) {
  await waitFor("the model to load", 60, () => modelLoaded(session));
  return doctor();
}

/** Starts the built copy with the data it has. */
async function startApp(evidence: string): Promise<Session> {
  const logPath = join(evidence, "app.log");
  appendFileSync(logPath, START_MARK);
  const log = openSync(logPath, "a");
  const app = spawn(BINARY, {
    cwd: TAURI, // Debug builds write ../src/bindings.ts.
    detached: true,
    stdio: ["ignore", log, log],
    env: {
      ...process.env,
      RUST_LOG: "parrot_app_lib=debug,tauri_plugin_wdio_webdriver=warn",
      TAURI_WEBDRIVER_PORT: String(PORT),
    },
  });
  app.unref();
  const session: Session = { pid: app.pid!, webdriver: "", evidence };
  const save = () => writeFileSync(SESSION, JSON.stringify(session));
  save();

  const { sessionId } = await waitFor("the app to start", 30, () => {
    if (app.exitCode !== null) {
      throw new Failure(`Parrot quit. See ${logPath}`);
    }
    return webdriver<{ sessionId: string }>("POST", "/session", {
      capabilities: {},
    });
  });
  session.webdriver = sessionId;
  save();
  return session;
}

/** The loaded model's ID, or null. */
export const modelLoaded = (session: Session) =>
  mainWindow(session).invoke<string | null>("get_tts_model_status");

async function doctor() {
  const session = currentSession();
  const dataFolder =
    await mainWindow(session).invoke<string>("get_app_dir_path");
  const logSinceStart = appLog(session).split(START_MARK).pop()!;
  const checks = {
    usesTestData: dataFolder === DATA,
    buildIsCurrent: statSync(BINARY).mtimeMs >= newestSource(),
    modelIsLoaded: Boolean(await modelLoaded(session)),
    // On macOS, this needs the Accessibility permission.
    canCopySelectedText: logSinceStart.includes(
      "Enigo initialized successfully",
    ),
  };
  const failed = Object.entries(checks).filter(([, ok]) => !ok);
  if (failed.length > 0) {
    throw new Failure(`Not ready: ${failed.map(([name]) => name).join(", ")}`);
  }
  return { ...checks, evidence: session.evidence };
}

export async function read(text: string) {
  const session = currentSession();
  if ((await readOverlay(session)).visible) {
    throw new Failure("A read is already in progress. First run: stop");
  }
  const logBefore = appLog(session).length;
  const textWindow = spawn(TEXT_WINDOW, [text], {
    stdio: ["ignore", "pipe", "ignore"],
  });
  try {
    await new Promise((ready, fail) => {
      textWindow.stdout.once("data", ready);
      textWindow.once("exit", () =>
        fail(new Failure("The text window closed before it showed the text")),
      );
    });
    await waitFor("the text window to come to the front", 5, () =>
      desktop.bringToFront(textWindow.pid!),
    );
    desktop.press(READ_KEY);
    await waitFor("the read to start speaking", 20, async () => {
      const log = appLog(session).slice(logBefore);
      if (log.includes("No selected text found")) {
        throw new Failure(
          "Parrot copied no text. Another app may have taken the focus.",
        );
      }
      return log.includes("TTS playback started");
    });
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    const picture = join(session.evidence, `failed-read-${Date.now()}.png`);
    throw new Failure(`${reason} ${desktop.describeScreen(picture)}`);
  } finally {
    await close(textWindow);
  }
  return report(session, "read");
}

async function close(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise((done) => child.once("exit", done));
  child.kill("SIGTERM");
  await exited;
}

/** Clicks an overlay button or presses its shortcut, then waits for the result. */
export async function control(
  name: "pause" | "resume" | "stop",
  useShortcut: boolean,
) {
  const session = currentSession();
  const { button, key, done } = {
    pause: {
      button: "Pause",
      key: PAUSE_KEY,
      done: (overlay: Overlay) => overlay.buttons.includes("Resume"),
    },
    resume: {
      button: "Resume",
      key: PAUSE_KEY,
      done: (overlay: Overlay) => overlay.buttons.includes("Pause"),
    },
    stop: {
      button: "Stop",
      key: READ_KEY,
      done: (overlay: Overlay) => !overlay.visible,
    },
  }[name];
  const before = await readOverlay(session);
  if (!before.visible || !before.buttons.includes(button)) {
    throw new Failure(
      `Can't ${name}: the overlay ${before.visible ? `shows ${before.buttons.join(", ")}` : "is hidden"}`,
    );
  }
  if (useShortcut && !key) {
    throw new Failure("Parrot has no pause shortcut on this system");
  }
  if (useShortcut) desktop.press(key!);
  else await overlayWindow(session).click(`button[aria-label="${button}"]`);
  await waitFor(`${name} to show in the overlay`, 5, async () =>
    done(await readOverlay(session)),
  );
  return report(session, name);
}

/** Clicks an overlay button that goes to another sentence, and waits for it. */
export async function skip(to: "previous" | "next") {
  const session = currentSession();
  const before = await readOverlay(session);
  if (!before.visible || before.status !== "speaking") {
    throw new Failure(`Can't skip: the overlay doesn't show a sentence`);
  }
  const label = to === "next" ? "Next sentence" : "Previous sentence";
  await overlayWindow(session).click(`button[aria-label="${label}"]`);
  await waitFor(
    "another sentence to show in the overlay",
    5,
    async () => (await readOverlay(session)).text !== before.text,
  );
  return report(session, `skip-${to}`);
}

export async function state(wait: boolean) {
  const session = currentSession();
  if (wait) {
    await waitFor(
      "the read to end",
      120,
      async () => !(await readOverlay(session)).visible,
    );
  }
  return report(session, "state");
}

const overlayOnScreen = () => {
  if (!desktop.overlay) {
    throw new Failure("Dragging the overlay needs Linux so far");
  }
  return desktop.overlay;
};

/** Where the overlay's top-left corner is on the screen, in pixels. */
export const overlayPosition = () =>
  overlayOnScreen().position(currentSession().pid);

/** Drags the overlay with the mouse, by this many pixels. */
export async function drag(right: number, down: number) {
  const session = currentSession();
  if (!(await readOverlay(session)).visible) {
    throw new Failure("Can't drag: the overlay is hidden");
  }
  const before = overlayPosition();
  await overlayOnScreen().drag(session.pid, right, down);
  await waitFor(
    "the overlay to move",
    5,
    () => String(overlayPosition()) !== String(before),
  );
  return { position: overlayPosition(), ...(await report(session, "drag")) };
}

/** Chooses an item in one of the overlay's native menus, with the keyboard. */
export async function menu(name: string, item: string) {
  const session = currentSession();
  if (name !== "speed" && name !== "model") {
    throw new Failure('Unknown menu. Example: menu speed "1.5×"');
  }
  if (!(await readOverlay(session)).visible) {
    throw new Failure("Can't open the menu: the overlay is hidden");
  }
  const items =
    name === "speed"
      ? TTS_SPEEDS.map(formatSpeed)
      : (
          await mainWindow(session).invoke<
            { name: string; is_downloaded: boolean }[]
          >("get_available_models")
        )
          .filter((model) => model.is_downloaded)
          .map((model) => model.name);
  const position = items.indexOf(item);
  if (position < 0) {
    throw new Failure(`No item ${item}. The menu has: ${items.join(", ")}`);
  }
  const label = name === "speed" ? "Speed" : "Model";
  await overlayWindow(session).click(`button[aria-label^="${label}: "]`);
  // Without the menu, the keys would go to the app in front.
  await waitFor("the menu to open", 5, () => desktop.menuIsOpen(session.pid));
  desktop.chooseMenuItem(position + 1);
  await waitFor(`${item} to show in the overlay`, 30, async () =>
    (await readOverlay(session)).buttons.includes(`${label}: ${item}`),
  );
  return report(session, `menu-${name}`);
}

/** What a user can use: an open dialog, or else the page. */
const PAGE = `(document.querySelector("main dialog[open]") ?? document.querySelector("main"))`;

const readPage = (session: Session) =>
  mainWindow(session).run<Page>(`
    const page = ${PAGE};
    const settings = {};
    for (const row of page.querySelectorAll("[role=group]")) {
      const heading = document.getElementById(row.getAttribute("aria-labelledby"));
      const checkbox = row.querySelector("input[type=checkbox]");
      settings[heading.textContent] = checkbox
        ? checkbox.checked ? "on" : "off"
        : row.innerText.replace(heading.innerText, "").trim();
    }
    return { text: page.innerText, settings };`);

/** Waits until the page stops changing, because some values load late. */
async function settledPage(session: Session): Promise<Page> {
  let previous = "";
  return waitFor("the page to settle", 10, async () => {
    const page = await readPage(session);
    const same = JSON.stringify(page) === previous;
    previous = JSON.stringify(page);
    if (!same) await sleep(250);
    return same && page;
  });
}

async function reportPage(session: Session, name: string) {
  return {
    ...(await settledPage(session)),
    screenshot: await screenshot(session, mainWindow(session), name),
  };
}

export async function open(page: string) {
  const session = currentSession();
  if (!PAGES.includes(page)) {
    throw new Failure(`Unknown page: ${page}. Pages: ${PAGES.join(", ")}`);
  }
  const label = page[0].toUpperCase() + page.slice(1);
  await mainWindow(session).click(`//nav//button[.="${label}"]`, "xpath");
  return reportPage(session, page);
}

/** Changes a switch or a dropdown on the open page, as a click does. */
export async function set(title: string, value: string) {
  const session = currentSession();
  // It would make the test copy start with the computer.
  if (title === "Launch on Startup") {
    throw new Failure(
      "Launch on Startup would change this computer. Not allowed",
    );
  }
  const window = mainWindow(session);
  const { settings } = await settledPage(session);
  if (!(title in settings)) {
    throw new Failure(
      `No setting ${title} here. This page has: ${Object.keys(settings).join(", ") || "none"}`,
    );
  }
  if (settings[title] !== value) {
    const inRow = (script: string) =>
      window.run<string | null>(
        `const row = [...${PAGE}.querySelectorAll("[role=group]")].find((group) =>
          document.getElementById(group.getAttribute("aria-labelledby"))
            .textContent === arguments[0]);
        ${script}`,
        title,
        value,
      );
    // Flips the switch, or opens the dropdown. Returns why it can't, or null.
    const problem = await inRow(`
      const checkbox = row.querySelector("input[type=checkbox]");
      if (checkbox) {
        if (!["on", "off"].includes(arguments[1])) return "Use on or off";
        checkbox.click();
        return null;
      }
      const button = row.querySelector("button");
      if (!button) return "It can't be changed here";
      button.click();
      return null;`);
    if (problem) throw new Failure(`Can't set ${title}: ${problem}`);
    if (value !== "on" && value !== "off") {
      const choices = await waitFor("the choices to show", 5, () =>
        window.run<string[] | null>(
          `const options = [...document.querySelectorAll("[role=option]")];
          options.find((o) => o.textContent === arguments[0])?.click();
          return options.length ? options.map((o) => o.textContent) : null;`,
          value,
        ),
      );
      if (!choices.includes(value)) {
        throw new Failure(`No choice ${value}. Choices: ${choices.join(", ")}`);
      }
    }
    await waitFor(
      `${title} to show ${value}`,
      10,
      async () => (await readPage(session)).settings[title] === value,
    );
  }
  return reportPage(session, "set");
}

export async function click(label: string) {
  const session = currentSession();
  const buttons = await mainWindow(session).run<string[]>(
    `const page = ${PAGE};
    const name = (b) => b.ariaLabel || b.title || b.textContent.trim();
    const buttons = [...page.querySelectorAll("button:enabled")];
    buttons.find((b) => name(b) === arguments[0])?.click();
    return buttons.map(name);`,
    label,
  );
  if (!buttons.includes(label)) {
    throw new Failure(
      `No button ${label} here. This page has: ${[...new Set(buttons)].join(", ") || "none"}`,
    );
  }
  return reportPage(session, "click");
}

/** Types into a text field on the open page. */
export async function type(label: string, text: string) {
  const session = currentSession();
  await mainWindow(session).type(`main input[aria-label="${label}"]`, text);
  return reportPage(session, "type");
}

/** Answers yes in the native dialog with this title. */
export async function confirm(title: string) {
  const session = currentSession();
  const { dialog } = desktop;
  if (!dialog) {
    throw new Failure("Answering a native dialog needs Linux so far");
  }
  const isOpen = () => dialog.isOpen(session.pid, title);
  await waitFor(`the dialog ${title} to open`, 5, isOpen);
  dialog.confirm(session.pid, title);
  await waitFor(`the dialog ${title} to close`, 5, () => !isOpen());
  return reportPage(session, "confirm");
}

/** Closes the main window, which hides it. Only `restart` shows it again. */
export async function closeWindow() {
  const { pid } = currentSession();
  if (!desktop.closeWindow) {
    throw new Failure("Closing the window needs Linux so far");
  }
  await waitFor("the main window to come to the front", 5, () =>
    desktop.bringToFront(pid),
  );
  desktop.closeWindow();
}

/** Plays a WAV file into the virtual microphone. Returns while it plays. */
export async function microphone(path: string) {
  currentSession();
  if (!desktop.playIntoMicrophone) {
    throw new Failure("The virtual microphone needs Linux");
  }
  if (!existsSync(path)) throw new Failure(`No file ${path}`);
  desktop.playIntoMicrophone(path);
  return { playing: path };
}

async function quit(session: Session): Promise<void> {
  if (!isTestCopy(session.pid)) return;
  process.kill(session.pid, "SIGTERM");
  await waitToQuit(session);
}

async function waitToQuit(session: Session): Promise<void> {
  // The port can stay open for a moment after the process is gone.
  await waitFor(
    "Parrot to quit",
    10,
    async () => !isTestCopy(session.pid) && !(await portInUse()),
  );
}

export async function cleanup() {
  let evidence: string | null = null;
  if (existsSync(SESSION)) {
    const session: Session = JSON.parse(readFileSync(SESSION, "utf8"));
    evidence = session.evidence;
    await quit(session);
    rmSync(SESSION);
  }
  await desktop.stop();
  // This worktree's copy has quit, so a used port means another one needs the data.
  if (!(await portInUse())) {
    for (const path of [DATA, LOGS]) {
      rmSync(path, { recursive: true, force: true });
    }
  }
  return { evidence };
}

const [command, ...args] = process.argv.slice(2);
const option = (name: string) => {
  const at = args.indexOf(name);
  return at < 0 ? undefined : args[at + 1];
};

/** The command's arguments, or a failure that shows how to use it. */
function required(count: number, example: string): string[] {
  if (args.length < count || args.slice(0, count).some((arg) => !arg.trim())) {
    throw new Failure(`Missing argument. Example: ${example}`);
  }
  return args;
}

const commands: Record<string, () => Promise<object>> = {
  launch: () => launch(option("--model") ?? "kokoro"),
  doctor,
  restart,
  read: () => read(required(1, 'read "Hello there."')[0]),
  drag: () => {
    const [right, down] = required(2, "drag -200 -300").map(Number);
    if (!Number.isInteger(right) || !Number.isInteger(down)) {
      throw new Failure("Use whole pixels. Example: drag -200 -300");
    }
    return drag(right, down);
  },
  menu: () => {
    const [name, item] = required(2, 'menu speed "1.5×"');
    return menu(name, item);
  },
  open: () => open(required(1, "open advanced")[0]),
  set: () => {
    const [title, value] = required(2, 'set "Speech Speed" "1.5×"');
    return set(title, value);
  },
  click: () => click(required(1, 'click "Save entry"')[0]),
  type: () => {
    const [label, text] = required(2, 'type "Voice Name" "My voice"');
    return type(label, text);
  },
  confirm: () => confirm(required(1, 'confirm "Delete voice"')[0]),
  microphone: () => microphone(required(1, "microphone speech.wav")[0]),
  pause: () => control("pause", args.includes("--shortcut")),
  resume: () => control("resume", args.includes("--shortcut")),
  stop: () => control("stop", args.includes("--shortcut")),
  skip: () => {
    const [to] = required(1, "skip next");
    if (to !== "previous" && to !== "next") {
      throw new Failure("Skip to previous or next. Example: skip next");
    }
    return skip(to);
  },
  state: () => state(args.includes("--wait")),
  cleanup,
};

async function runCommand() {
  if (!command || command === "--help" || args.includes("--help")) {
    console.log(HELP);
  } else {
    try {
      const run = commands[command];
      if (!run) throw new Failure(`Unknown command: ${command}. See --help`);
      console.log(JSON.stringify({ ok: true, ...(await run()) }, null, 2));
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      console.log(JSON.stringify({ ok: false, error: message }, null, 2));
      process.exitCode = 1;
    }
  }
}

// app.spec.ts imports the functions above.
if (import.meta.main) await runCommand();
