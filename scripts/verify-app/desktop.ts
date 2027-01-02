// What control.ts needs from the operating system.
import { linux } from "./desktop-linux";
import { macos } from "./desktop-macos";
import { Failure } from "./helpers";

export interface Desktop {
  /** The folder with every app's data, each in a folder named by its ID. */
  appData: string;
  /** An app's log folder. */
  logs: (appId: string) => string;

  /** The shortcuts of the test copy, as Parrot's settings write them. */
  readKey: string;
  /** Null where Parrot has no pause shortcut. */
  pauseKey: string | null;
  press: (shortcut: string) => void;

  /** Fails if a package that `start` or the checks need isn't installed. */
  requirePackages: () => void;
  /** Starts the screen and speakers that the test copy uses. */
  start: () => Promise<void>;
  /** Makes this process use what `start` started, maybe in another process. */
  attach: () => void;
  /** Stops what `start` started. */
  stop: () => Promise<void>;

  /** Builds the window that shows the text to read. */
  buildTextWindow: (path: string, log: number) => void;
  /** Asks for a process's window to be in front, and returns whether it is. */
  bringToFront: (pid: number) => boolean;
  /** Says what is on the screen. May save a picture of it to `path`. */
  describeScreen: (path: string) => string;

  /** Whether a process shows a native menu, which takes the keyboard. */
  menuIsOpen: (pid: number) => boolean;
  /** Chooses an item in the open native menu. The first is 1. */
  chooseMenuItem: (position: number) => void;

  /** Closes the front window with the keyboard. Null where that isn't supported yet. */
  closeWindow: (() => void) | null;
  /** Native dialogs. Null where that isn't supported yet. */
  dialog: {
    /** Whether a process shows a dialog with this title. */
    isOpen: (pid: number, title: string) => boolean;
    /** Answers yes in it. */
    confirm: (pid: number, title: string) => void;
  } | null;
  /** Plays a WAV file into a virtual microphone. Null where there is none. */
  playIntoMicrophone: ((path: string) => void) | null;

  /** Moves the overlay with the mouse. Null where that isn't supported yet. */
  overlay: {
    /** Where its top-left corner is, in pixels. */
    position: (pid: number) => [number, number];
    drag: (pid: number, right: number, down: number) => Promise<void>;
  } | null;

  /** The path of the program that a process runs. */
  program: (pid: number) => string;
  /** Copies a folder without taking more space, where the disk can do that. */
  copyFolder: (from: string, to: string) => void;
}

function current(): Desktop {
  if (process.platform === "darwin") return macos;
  if (process.platform === "linux") return linux;
  throw new Failure("This needs macOS or Linux.");
}

export const desktop = current();
