// Runs the test copy on the user's own screen, keyboard and speakers.
import { execFileSync } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";
import type { Desktop } from "./desktop";
import { Failure, output } from "./helpers";

// F17 and F18, which the real Parrot's shortcuts are unlikely to use.
const READ_KEY = "ctrl+alt+shift+f17";
const PAUSE_KEY = "ctrl+alt+shift+f18";
const KEY_CODES: Record<string, number> = { [READ_KEY]: 64, [PAUSE_KEY]: 79 };

function appleScript(script: string): void {
  try {
    output("osascript", ["-e", script]);
  } catch (error) {
    throw new Failure(
      `macOS refused to send input. Allow the app running this command in System Settings > Privacy & Security > Accessibility and Automation. ${String(error)}`,
    );
  }
}

export const macos: Desktop = {
  appData: join(homedir(), "Library/Application Support"),
  logs: (appId) => join(homedir(), "Library/Logs", appId),

  readKey: READ_KEY,
  pauseKey: PAUSE_KEY,
  press: (shortcut) =>
    appleScript(
      `tell application "System Events" to key code ${KEY_CODES[shortcut]} using {control down, option down, shift down}`,
    ),

  requirePackages: () => {},
  start: async () => {},
  attach: () => {},
  stop: async () => {},

  buildTextWindow(path, log) {
    const source = join(import.meta.dirname, "text-window.swift");
    execFileSync("swiftc", [source, "-o", path], {
      stdio: ["ignore", log, log],
    });
  },

  bringToFront(pid) {
    appleScript(
      `tell application "System Events" to set frontmost of (first process whose unix id is ${pid}) to true`,
    );
    const front = output("lsappinfo", ["front"]);
    const info = output("lsappinfo", ["info", "-only", "pid", front]);
    return Number(info.match(/=(\d+)/)?.[1]) === pid;
  },

  describeScreen(path) {
    const app = output("lsappinfo", ["front"]);
    const front = `In front: ${output("lsappinfo", ["info", "-only", "name", app])}.`;
    try {
      output("screencapture", ["-x", path]);
      return `${front} Screen: ${path}`;
    } catch {
      // macOS needs the Screen Recording permission for this.
      return `${front} The screen couldn't be saved.`;
    }
  },

  menuIsOpen(pid) {
    const script = `ObjC.import("CoreGraphics");
      const list = $.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0);
      ObjC.deepUnwrap(ObjC.castRefToObject(list)).some((w) =>
        w.kCGWindowOwnerPID === ${pid} &&
        w.kCGWindowLayer === $.CGWindowLevelForKey($.kCGPopUpMenuWindowLevelKey));`;
    return output("osascript", ["-l", "JavaScript", "-e", script]) === "true";
  },

  chooseMenuItem: (position) =>
    // The first Down arrow highlights the first item. Return chooses it.
    appleScript(`tell application "System Events"
      repeat ${position} times
        key code 125
        delay 0.05
      end repeat
      key code 36
    end tell`),

  closeWindow: null,
  dialog: null,
  playIntoMicrophone: null,
  overlay: null,

  program: (pid) => output("ps", ["-o", "comm=", "-p", String(pid)]),
  // -c makes a copy-on-write clone, which is instant and takes no space.
  copyFolder: (from, to) => void output("cp", ["-Rc", from, to]),
};
