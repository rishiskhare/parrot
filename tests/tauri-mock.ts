import type { Page } from "@playwright/test";

export const defaultSettings = {
  autostart_enabled: false,
  bindings: {
    play_pause: {
      current_binding: "disabled",
      default_binding: "alt+p",
      description: "Pause or resume speech playback.",
      id: "play_pause",
      name: "Play/Pause Shortcut",
    },
    speak: {
      current_binding: "ctrl+space",
      default_binding: "ctrl+space",
      description: "Read the selected text aloud. Press again to stop.",
      id: "speak",
      name: "Read Aloud Shortcut",
    },
  },
  history_limit: 3,
  history_retention_period: "preserve_limit",
  log_level: "debug",
  model_unload_timeout: "never",
  overlay_position: "none",
  selected_language: "auto",
  selected_model: "kokoro",
  selected_output_device: null,
  selected_voices: {},
  show_tray_icon: true,
  start_hidden: false,
  tts_speed: 1.0,
  update_checks_enabled: true,
};

export type InvokeCall = { cmd: string; args: unknown };

// The window globals the Tauri JS API reads, plus __invokeCalls for assertions.
type MockWindow = Window & Record<string, unknown>;

/**
 * Installs a fake Tauri IPC layer so the React UI can run in a plain browser.
 * Every invoke is recorded on `window.__invokeCalls` for assertions.
 */
export async function mockTauri(
  page: Page,
  overrides: Record<string, unknown> = {},
) {
  await page.addInitScript(
    ({ settings, overrides }) => {
      const calls: { cmd: string; args: unknown }[] = [];
      const callbacks = new Map<number, unknown>();
      let nextId = 1;
      const responses: Record<string, unknown> = {
        get_app_settings: settings,
        get_default_settings: settings,
        has_any_models_available: true,
        get_keyboard_implementation: "tauri",
        "plugin:app|version": "0.0.0-test",
        "plugin:app|name": "Parrot",
        ...overrides,
      };
      const listLike = /(devices|models|entries|voices|languages|list)$/;

      const mockWindow = window as unknown as MockWindow;
      mockWindow.__invokeCalls = calls;
      mockWindow.__responses = responses;
      mockWindow.__callbacks = callbacks;
      mockWindow.__TAURI_OS_PLUGIN_INTERNALS__ = {
        platform: "linux",
        os_type: "linux",
        family: "unix",
        arch: "x86_64",
        version: "6.0.0",
        exe_extension: "",
        eol: "\n",
      };
      mockWindow.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
        unregisterListener: () => {},
      };
      mockWindow.__TAURI_INTERNALS__ = {
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { windowLabel: "main", label: "main" },
        },
        transformCallback: (cb: unknown) => {
          const id = nextId++;
          callbacks.set(id, cb);
          return id;
        },
        unregisterCallback: (id: number) => callbacks.delete(id),
        convertFileSrc: (path: string) => path,
        invoke: async (cmd: string, args: unknown) => {
          calls.push({ cmd, args });
          if (cmd in responses) {
            const response = responses[cmd];
            if (
              response &&
              typeof response === "object" &&
              "__error" in response
            )
              throw response.__error;
            if (
              response &&
              typeof response === "object" &&
              "__pending" in response
            )
              return new Promise(() => {});
            return response;
          }
          if (cmd === "plugin:event|listen") return nextId++;
          const name = cmd.split("|").pop() ?? cmd;
          if (name.startsWith("get_") && listLike.test(name)) return [];
          return null;
        },
      };
    },
    { settings: defaultSettings, overrides },
  );
}

/**
 * Changes a command's reply after the page has loaded. As in `mockTauri`,
 * `{ __error }` rejects the call. `{ __pending: true }` never answers it.
 */
export async function setResponse(page: Page, cmd: string, response: unknown) {
  await page.evaluate(
    ([cmd, response]) => {
      const mockWindow = window as unknown as MockWindow;
      const responses = mockWindow.__responses as Record<string, unknown>;
      responses[cmd] = response;
    },
    [cmd, response] as const,
  );
}

/** Sends an event to the page's listeners, as the backend does. */
export async function emitEvent(page: Page, event: string, payload: unknown) {
  await page.evaluate(
    ([event, payload]) => {
      const mockWindow = window as unknown as MockWindow;
      const callbacks = mockWindow.__callbacks as Map<
        number,
        (message: unknown) => void
      >;
      for (const { cmd, args } of mockWindow.__invokeCalls as InvokeCall[]) {
        if (cmd !== "plugin:event|listen") continue;
        const listener = args as { event: string; handler: number };
        if (listener.event === event) {
          callbacks.get(listener.handler)?.({ event, id: 0, payload });
        }
      }
    },
    [event, payload] as const,
  );
}

export async function invokeCalls(page: Page): Promise<InvokeCall[]> {
  return page.evaluate(
    () => (window as unknown as MockWindow).__invokeCalls as InvokeCall[],
  );
}
