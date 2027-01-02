// Drives a separate copy of Parrot, so an agent can prove a change works in the
// real app. Run with --help for the commands. Needs macOS.
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { connect } from "node:net";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { formatSpeed, TTS_SPEEDS } from "../../src/lib/utils/ttsSpeed";

const HELP = `Drives a separate copy of Parrot. Every command prints JSON and exits 1 on failure.
To run the checks in app.spec.ts instead: bun run verify:app

Usage: bun scripts/verify-app/control.ts <command>

  launch [--model kokoro|phonon]  Build the test copy, start it with fresh data, wait until it can read
  doctor                          Check that the running copy is the current build and can be driven
  restart                         Quit the copy and start it again with the same data
  cleanup                         Quit the copy and delete its data. Keeps the evidence

  read <text>                     Select <text> in a window and press the read shortcut
  pause | resume | stop           Click the overlay button. --shortcut presses the keys instead
  skip previous|next              Click the overlay button that goes to another sentence
  menu speed|model <item>         Choose an item in the overlay's speed or model menu
  state [--wait]                  Show the overlay and the last finished read. --wait waits for the read to end

  open <page>                     Open general, models, advanced, history or about, and show its settings
  set <title> <value>             Change a setting on the open page. Switches take on or off
  click <label>                   Click a button on the open page. The first one if several match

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

const APP_DATA = join(homedir(), "Library/Application Support");
export const DATA = join(APP_DATA, APP_ID);
const LOGS = join(homedir(), "Library/Logs", APP_ID);
/** The models in the user's own Parrot, which the test copy gets clones of. */
const REAL_MODELS = join(APP_DATA, REAL_APP_ID, "models");

/** Every worktree uses this port, so it also shows whether a copy is running. */
const PORT = 4477;

/** The models the checks use. Each one's ID is also its folder name. */
export const MODELS = ["kokoro", "phonon"];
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

class Failure extends Error {}

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

async function waitFor<T>(
  what: string,
  seconds: number,
  check: () => Promise<T | false | null | undefined> | T | false | null,
): Promise<T> {
  const deadline = Date.now() + seconds * 1000;
  let lastError: unknown;
  while (Date.now() < deadline) {
    try {
      const value = await check();
      if (value) return value;
    } catch (error) {
      if (error instanceof Failure) throw error;
      lastError = error;
    }
    await sleep(50);
  }
  const reason = lastError ? ` Last error: ${String(lastError)}` : "";
  throw new Failure(
    `Timed out after ${seconds}s waiting for ${what}.${reason}`,
  );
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

const output = (command: string, args: string[]) =>
  execFileSync(command, args, { encoding: "utf8", stdio: "pipe" }).trim();

interface Key {
  /** The shortcut, as Parrot's settings write it. */
  shortcut: string;
  /** The key's macOS key code. */
  code: number;
}

// F17 and F18, which the real Parrot's shortcuts are unlikely to use.
export const READ_KEY: Key = { shortcut: "ctrl+alt+shift+f17", code: 64 };
export const PAUSE_KEY: Key = { shortcut: "ctrl+alt+shift+f18", code: 79 };

function appleScript(script: string): void {
  try {
    output("osascript", ["-e", script]);
  } catch (error) {
    throw new Failure(
      `macOS refused to send input. Allow the app running this command in System Settings > Privacy & Security > Accessibility and Automation. ${String(error)}`,
    );
  }
}

const press = (key: Key) =>
  appleScript(
    `tell application "System Events" to key code ${key.code} using {control down, option down, shift down}`,
  );

/** Asks for a process's window to be in front, and returns whether it is. */
function bringToFront(pid: number): boolean {
  appleScript(
    `tell application "System Events" to set frontmost of (first process whose unix id is ${pid}) to true`,
  );
  const front = output("lsappinfo", ["front"]);
  const info = output("lsappinfo", ["info", "-only", "pid", front]);
  return Number(info.match(/=(\d+)/)?.[1]) === pid;
}

/** Whether a process shows a native menu, which takes the keyboard. */
function menuIsOpen(pid: number): boolean {
  const script = `ObjC.import("CoreGraphics");
    const list = $.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0);
    ObjC.deepUnwrap(ObjC.castRefToObject(list)).some((w) =>
      w.kCGWindowOwnerPID === ${pid} &&
      w.kCGWindowLayer === $.CGWindowLevelForKey($.kCGPopUpMenuWindowLevelKey));`;
  return output("osascript", ["-l", "JavaScript", "-e", script]) === "true";
}

/** Chooses an item in the open native menu. The first is 1. */
const chooseMenuItem = (position: number) =>
  // The first Down arrow highlights the first item. Return chooses it.
  appleScript(`tell application "System Events"
    repeat ${position} times
      key code 125
      delay 0.05
    end repeat
    key code 36
  end tell`);

/** Whether `pid` is still the test copy, so a reused process ID is never touched. */
function isTestCopy(pid: number): boolean {
  try {
    return output("ps", ["-o", "comm=", "-p", String(pid)]) === BINARY;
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
    if (isTestCopy(session.pid)) return session;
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
    args: Record<string, string> = {},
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
    const element = await this.send<Record<string, string>>("/element", {
      using,
      value: selector,
    });
    await this.send(`/element/${Object.values(element)[0]}/click`, {});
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
  return {
    overlay: await readOverlay(session),
    screenshot: await screenshot(session, overlayWindow(session), name),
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
    const source = join(import.meta.dirname, "text-window.swift");
    execFileSync("swiftc", [source, "-o", TEXT_WINDOW], { stdio });
  } catch {
    throw new Failure(`The build failed. See ${logPath}`);
  }
}

function seedData(model: string): void {
  rmSync(DATA, { recursive: true, force: true });
  mkdirSync(join(DATA, "models"), { recursive: true });
  for (const name of MODELS) {
    const folder = join(REAL_MODELS, name);
    // -c makes a copy-on-write clone, which is instant and takes no space.
    if (existsSync(folder)) {
      output("cp", ["-Rc", folder, join(DATA, "models", name)]);
    }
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
      speak: binding("speak", READ_KEY.shortcut),
      play_pause: binding("play_pause", PAUSE_KEY.shortcut),
    },
  };
  writeFileSync(
    join(DATA, "settings_store.json"),
    JSON.stringify({ settings }),
  );
}

/** Starts a fresh copy that reads with `model` and has every model in `needed`. */
export async function launch(model: string, needed = [model]) {
  if (process.platform !== "darwin") throw new Failure("This needs macOS.");
  if (existsSync(SESSION)) {
    const { pid } = JSON.parse(readFileSync(SESSION, "utf8")) as Session;
    if (isTestCopy(pid)) {
      throw new Failure("The test copy is already running. First run: cleanup");
    }
  }
  if (!MODELS.includes(model)) {
    throw new Failure(`Unknown model: ${model}. Models: ${MODELS.join(", ")}`);
  }
  const missing = needed.filter((name) => !existsSync(join(REAL_MODELS, name)));
  if (missing.length > 0) {
    throw new Failure(
      `Missing models: ${missing.join(", ")}. Download them on the Models page of your own Parrot first.`,
    );
  }
  await requireNoOtherCopy();
  const started = new Date().toISOString().replace(/[:.]/g, "-");
  const evidence = join(WORK, "evidence", started);
  mkdirSync(evidence, { recursive: true });
  build(join(evidence, "build.log"));
  // Again, because the build can take minutes.
  await requireNoOtherCopy();
  try {
    seedData(model);
    return await start(evidence);
  } catch (error) {
    await cleanup();
    throw error;
  }
}

export async function restart() {
  const session = currentSession();
  await quit(session);
  try {
    return await start(session.evidence);
  } catch (error) {
    await cleanup();
    throw error;
  }
}

/** Starts the built copy with the data it has, and waits until it can read. */
async function start(evidence: string) {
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
  await waitFor("the model to load", 60, () => modelLoaded(session));
  return doctor();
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
    // This needs the Accessibility permission.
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

/** Says what is on the screen, to explain why a read didn't start. */
function describeScreen(session: Session): string {
  const app = output("lsappinfo", ["front"]);
  const front = `In front: ${output("lsappinfo", ["info", "-only", "name", app])}.`;
  const path = join(session.evidence, `failed-read-${Date.now()}.png`);
  try {
    output("screencapture", ["-x", path]);
    return `${front} Screen: ${path}`;
  } catch {
    // macOS needs the Screen Recording permission for this.
    return `${front} The screen couldn't be saved.`;
  }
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
      bringToFront(textWindow.pid!),
    );
    press(READ_KEY);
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
    throw new Failure(`${reason} ${describeScreen(session)}`);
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
  if (useShortcut) press(key);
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
  await waitFor("the menu to open", 5, () => menuIsOpen(session.pid));
  chooseMenuItem(position + 1);
  await waitFor(`${item} to show in the overlay`, 30, async () =>
    (await readOverlay(session)).buttons.includes(`${label}: ${item}`),
  );
  return report(session, `menu-${name}`);
}

const readPage = (session: Session) =>
  mainWindow(session).run<Page>(`
    const page = document.querySelector("main");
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
        `const row = [...document.querySelectorAll("[role=group]")].find((group) =>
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
    `const page = document.querySelector("main");
    const name = (b) => b.ariaLabel || b.title || b.textContent.trim();
    const buttons = [...page.querySelectorAll("button")];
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

async function quit(session: Session): Promise<void> {
  if (!isTestCopy(session.pid)) return;
  process.kill(session.pid, "SIGTERM");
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
