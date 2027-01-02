// Runs the test copy on a virtual screen with virtual speakers, so it works on
// a computer without either and never disturbs a real desktop.
import { execFileSync, spawn } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { Desktop } from "./desktop";
import { Failure, output, sleep, waitFor } from "./helpers";

const APP_DATA =
  process.env.XDG_DATA_HOME || join(homedir(), ".local", "share");

/** Remembers the virtual desktop between commands. */
const STATE = resolve(
  import.meta.dirname,
  "../../src-tauri/target/verify/desktop.json",
);

interface VirtualDesktop {
  pid: number;
  /** Holds its sockets and settings. */
  folder: string;
  env: Record<string, string>;
}

const PACKAGES: Record<string, string> = {
  Xvfb: "xvfb",
  openbox: "openbox",
  "dbus-run-session": "dbus-daemon",
  pulseaudio: "pulseaudio",
  paplay: "pulseaudio-utils",
  xdotool: "xdotool",
};

// The window manager gives windows the focus, as on a real desktop. The null
// sinks play in real time, which a pause or a stop needs. What plays on the one
// called microphone is what the app records.
const START = `
cd "$1"
Xvfb -displayfd 3 -screen 0 1600x1000x24 -nolisten tcp 3>display.tmp &
until [ -s display.tmp ]; do sleep 0.05; done
export DISPLAY=":$(cat display.tmp)"
openbox &
pulseaudio -n --daemonize=no --exit-idle-time=-1 \\
  -L "module-null-sink sink_name=speakers" \\
  -L "module-null-sink sink_name=microphone" \\
  -L "module-native-protocol-unix socket=$1/pulse.socket" &
until [ -S pulse.socket ]; do sleep 0.05; done
pactl set-default-sink speakers
pactl set-default-source microphone.monitor
printf '%s\\n%s' "$DISPLAY" "$DBUS_SESSION_BUS_ADDRESS" > ready.tmp
mv ready.tmp ready
wait`;

const xdotool = (...args: string[]) => output("xdotool", args);

/** A process's windows on the screen. */
function windowsOf(pid: number): string[] {
  try {
    return xdotool("search", "--onlyvisible", "--pid", String(pid)).split("\n");
  } catch {
    return []; // It exits with 1 when nothing matches.
  }
}

const windowNamed = (pid: number, name: string) =>
  windowsOf(pid).find((id) => xdotool("getwindowname", id) === name);

function overlayWindow(pid: number): string {
  const window = windowNamed(pid, "Speaking");
  if (!window) throw new Failure("The overlay isn't on the screen");
  return window;
}

function position(pid: number): [number, number] {
  const geometry = xdotool("getwindowgeometry", "--shell", overlayWindow(pid));
  const value = (name: string) =>
    Number(geometry.match(new RegExp(`^${name}=(-?\\d+)$`, "m"))?.[1]);
  return [value("X"), value("Y")];
}

const readState = (): VirtualDesktop | null =>
  existsSync(STATE) ? JSON.parse(readFileSync(STATE, "utf8")) : null;

/** Whether ALSA, which Parrot plays through, can send sound to PulseAudio. */
function hasPulsePlugin(): boolean {
  const libraries = output("pkg-config", ["--variable=libdir", "alsa"]);
  return existsSync(join(libraries, "alsa-lib/libasound_module_pcm_pulse.so"));
}

export const linux: Desktop = {
  requirePackages() {
    const missing = Object.keys(PACKAGES)
      .filter((program) => {
        try {
          output("sh", ["-c", `command -v ${program}`]);
          return false;
        } catch {
          return true;
        }
      })
      .map((program) => PACKAGES[program]);
    if (!hasPulsePlugin()) missing.push("libasound2-plugins");
    if (missing.length > 0) {
      throw new Failure(
        `Missing packages. On Ubuntu or Debian, run: sudo apt install ${missing.join(" ")}`,
      );
    }
  },

  appData: APP_DATA,
  logs: (appId) => join(APP_DATA, appId, "logs"),

  // The virtual keyboard has no F17.
  readKey: "ctrl+alt+shift+f9",
  pauseKey: null,
  press: (shortcut) =>
    void xdotool(
      "key",
      shortcut.replace(/f\d+$/, (key) => key.toUpperCase()),
    ),

  async start() {
    await linux.stop();
    // In the temporary folder, because the path of a socket must be short.
    const folder = mkdtempSync(join(tmpdir(), "parrot-verify-"));
    // Without this, sound could reach the real speakers through PipeWire.
    writeFileSync(
      join(folder, "asound.conf"),
      "pcm.!default { type pulse }\nctl.!default { type pulse }\n",
    );
    const own = {
      XDG_RUNTIME_DIR: folder,
      PULSE_SERVER: `unix:${folder}/pulse.socket`,
      PULSE_RUNTIME_PATH: folder,
      PULSE_STATE_PATH: folder,
      ALSA_CONFIG_PATH: join(folder, "asound.conf"),
      // The real desktop may use Wayland.
      XDG_SESSION_TYPE: "x11",
      GDK_BACKEND: "x11",
      WAYLAND_DISPLAY: "",
    };
    // Detached, so it is the leader of a process group that `stop` can end.
    const child = spawn(
      "dbus-run-session",
      ["--", "sh", "-c", START, "virtual-desktop", folder],
      { detached: true, stdio: "ignore", env: { ...process.env, ...own } },
    );
    child.unref();
    const save = (env: Record<string, string>) =>
      writeFileSync(STATE, JSON.stringify({ pid: child.pid, folder, env }));
    save(own);
    await waitFor("the virtual desktop to start", 20, () =>
      existsSync(join(folder, "ready")),
    );
    const [display, bus] = readFileSync(join(folder, "ready"), "utf8").split(
      "\n",
    );
    save({ ...own, DISPLAY: display, DBUS_SESSION_BUS_ADDRESS: bus });
    linux.attach();
  },

  attach() {
    Object.assign(process.env, readState()?.env);
  },

  async stop() {
    const state = readState();
    if (!state) return;
    let command = "";
    try {
      command = readFileSync(`/proc/${state.pid}/cmdline`, "utf8");
    } catch {
      // It has already ended.
    }
    // Another process can have this ID after a restart of the computer.
    if (command.includes(state.folder)) {
      process.kill(-state.pid, "SIGTERM");
      // They change the folder until they end, so deleting it earlier can fail.
      await waitFor("the virtual desktop to stop", 10, () => {
        try {
          process.kill(-state.pid, 0);
          return false;
        } catch {
          return true;
        }
      });
    }
    rmSync(state.folder, { recursive: true, force: true });
    rmSync(STATE);
  },

  buildTextWindow(path, log) {
    const source = join(import.meta.dirname, "text-window.c");
    const gtk = execFileSync("pkg-config", ["--cflags", "--libs", "gtk+-3.0"], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", log],
    });
    execFileSync("cc", [source, "-o", path, ...gtk.trim().split(/\s+/)], {
      stdio: ["ignore", log, log],
    });
  },

  bringToFront(pid) {
    const [window] = windowsOf(pid);
    if (!window) return false;
    xdotool("windowactivate", "--sync", window);
    return xdotool("getwindowfocus") === window;
  },

  describeScreen() {
    try {
      return `In front: ${xdotool("getwindowfocus", "getwindowname")}.`;
    } catch {
      return "No window is in front.";
    }
  },

  // The settings window and the overlay are the other two windows.
  menuIsOpen: (pid) => windowsOf(pid).length > 2,
  chooseMenuItem: (position) =>
    // The first Down arrow highlights the first item. Return chooses it.
    void xdotool("key", ...Array(position).fill("Down"), "Return"),

  closeWindow: () => void xdotool("key", "alt+F4"),

  dialog: {
    isOpen: (pid, title) => windowNamed(pid, title) !== undefined,
    confirm(pid, title) {
      xdotool("windowactivate", "--sync", windowNamed(pid, title)!);
      // The mnemonic of the Yes button.
      xdotool("key", "alt+y");
    },
  },

  playIntoMicrophone: (path) =>
    void spawn("paplay", ["--device=microphone", path], { stdio: "ignore" }),

  overlay: {
    position,
    async drag(pid, right, down) {
      const [x, y] = position(pid);
      // On the caption, away from the buttons.
      const from = [x + 276, y + 36];
      const steps = 10;
      const moveTo = (step: number) =>
        xdotool(
          "mousemove",
          String(Math.round(from[0] + (right * step) / steps)),
          String(Math.round(from[1] + (down * step) / steps)),
        );
      moveTo(0);
      xdotool("mousedown", "1");
      // The app asks the window manager to take over the drag.
      await sleep(300);
      for (let step = 1; step <= steps; step++) {
        moveTo(step);
        await sleep(20);
      }
      xdotool("mouseup", "1");
    },
  },

  // A program replaced by a newer build has " (deleted)" after its path.
  program: (pid) =>
    readlinkSync(`/proc/${pid}/exe`).replace(/ \(deleted\)$/, ""),
  copyFolder: (from, to) =>
    void output("cp", ["-R", "--reflink=auto", from, to]),
};
