import { LogicalPosition } from "@tauri-apps/api/dpi";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Menu, type MenuOptions } from "@tauri-apps/api/menu";
import {
  ChevronDown,
  Pause,
  Play,
  SkipBack,
  SkipForward,
  X,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type MouseEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { commands, type ModelInfo } from "@/bindings";
import { formatSpeed, TTS_SPEEDS } from "@/lib/utils/ttsSpeed";
import parrot from "./parrot.webp";
import "./SpeakingOverlay.css";

type OverlayState = "processing" | "speaking";

interface Caption {
  text: string;
  /** Whether the user can skip to a next sentence. */
  has_next_sentence: boolean;
}

interface ShowPayload {
  state: OverlayState;
  caption: Caption | null;
}

/** The last menu opened, released when the next one opens. */
let lastMenu: Menu | null = null;

/**
 * Opens a native menu at `button`. A native menu can extend past the
 * overlay's small window, and macOS moves it up to fit above the screen edge.
 */
async function openMenu(button: HTMLElement, items: MenuOptions["items"]) {
  // Closing a menu also drops its items' click handlers, and a click can
  // arrive after `popup()` returns. So each menu stays until the next opens.
  await lastMenu?.close();
  const menu = await Menu.new({ items });
  lastMenu = menu;
  const { left, top } = button.getBoundingClientRect();
  await menu.popup(new LogicalPosition(left, top));
}

interface ReadSettings {
  speed: number;
  modelId: string;
  /** The downloaded models, which the model menu offers. */
  models: ModelInfo[];
}

async function loadReadSettings(): Promise<ReadSettings | null> {
  const [settings, models] = await Promise.all([
    commands.getAppSettings(),
    commands.getAvailableModels(),
  ]);
  if (settings.status !== "ok" || models.status !== "ok") return null;
  return {
    speed: settings.data.tts_speed ?? 1,
    modelId: settings.data.selected_model ?? "",
    models: models.data.filter((model) => model.is_downloaded),
  };
}

export default function SpeakingOverlay() {
  const { t } = useTranslation();
  const [visible, setVisible] = useState(false);
  const [state, setState] = useState<OverlayState>("processing");
  const [caption, setCaption] = useState<Caption | null>(null);
  const [paused, setPaused] = useState(false);
  const [readSettings, setReadSettings] = useState<ReadSettings | null>(null);
  const latestRefresh = useRef(0);

  // Reloads can overlap and finish out of order, so only the newest one is
  // shown.
  const refreshReadSettings = useCallback(async () => {
    const refresh = ++latestRefresh.current;
    const settings = await loadReadSettings();
    if (refresh === latestRefresh.current) setReadSettings(settings);
  }, []);

  useEffect(() => {
    const listeners: Promise<UnlistenFn>[] = [
      listen<ShowPayload>("show-overlay", ({ payload }) => {
        // The settings can change in the main window while the overlay is hidden.
        void refreshReadSettings();
        setState(payload.state);
        if (payload.state === "processing") {
          setPaused(false);
        } else {
          setCaption(payload.caption);
        }
        setVisible(true);
      }),
      listen("hide-overlay", () => setVisible(false)),
      listen<Caption>("overlay-caption", ({ payload }) => setCaption(payload)),
      listen<boolean>("tts-pause-state", ({ payload }) => setPaused(payload)),
      // The speed or model can change in the main window during a read.
      listen("settings-changed", () => {
        void refreshReadSettings();
      }),
    ];
    return () => {
      listeners.forEach((listener) => listener.then((unlisten) => unlisten()));
    };
  }, [refreshReadSettings]);

  const togglePause = async () => {
    const result = await commands.toggleTtsPause();
    if (result.status === "ok") setPaused(result.data);
  };

  // The system moves the window with the mouse from here on.
  const startDrag = (event: MouseEvent) => {
    const onButton = (event.target as Element).closest("button");
    if (event.button === 0 && !onButton) void commands.dragOverlay();
  };

  // Choosing a speed or model restarts the read from the sentence playing.
  // The buttons then show the setting the backend holds, also if the
  // change failed.
  const chooseSpeed = async (speed: number) => {
    await commands.changeTtsSpeedSetting(speed);
    await refreshReadSettings();
  };

  const chooseModel = async (modelId: string) => {
    await commands.setActiveModel(modelId);
    await refreshReadSettings();
  };

  const speaking = state === "speaking";
  const pauseLabel = paused ? t("overlay.resume") : t("overlay.pause");
  const model = readSettings?.models.find(
    (model) => model.id === readSettings.modelId,
  );

  return (
    <div
      className="overlay"
      data-visible={visible}
      data-state={state}
      onMouseDown={startDrag}
    >
      <p className="overlay-text">
        {speaking ? caption?.text : t("overlay.processing")}
      </p>
      <div className="controls">
        <img src={parrot} alt="" draggable={false} className="parrot" />
        {readSettings && model && (
          <button
            type="button"
            className="control menu-button"
            onClick={(event) =>
              void openMenu(
                event.currentTarget,
                readSettings.models.map(({ id, name }) => ({
                  text: name,
                  checked: id === model.id,
                  action: () => void chooseModel(id),
                })),
              )
            }
            title={t("overlay.model")}
            aria-label={`${t("overlay.model")}: ${model.name}`}
            aria-haspopup="menu"
          >
            {model.name}
            <ChevronDown size={12} />
          </button>
        )}
        {readSettings && (
          <button
            type="button"
            className="control menu-button"
            onClick={(event) =>
              void openMenu(
                event.currentTarget,
                TTS_SPEEDS.map((value) => ({
                  text: formatSpeed(value),
                  checked: value === readSettings.speed,
                  action: () => void chooseSpeed(value),
                })),
              )
            }
            title={t("overlay.speed")}
            aria-label={`${t("overlay.speed")}: ${formatSpeed(readSettings.speed)}`}
            aria-haspopup="menu"
          >
            {formatSpeed(readSettings.speed)}
            <ChevronDown size={12} />
          </button>
        )}
        <div className="playback">
          <button
            type="button"
            className="control"
            onClick={() => commands.skipSentence("previous")}
            disabled={!speaking}
            title={t("overlay.previousSentence")}
            aria-label={t("overlay.previousSentence")}
          >
            <SkipBack size={16} fill="currentColor" />
          </button>
          <button
            type="button"
            className="control"
            onClick={togglePause}
            disabled={!speaking}
            title={pauseLabel}
            aria-label={pauseLabel}
          >
            {paused ? (
              <Play size={16} fill="currentColor" strokeWidth={0} />
            ) : (
              <Pause size={16} fill="currentColor" strokeWidth={0} />
            )}
          </button>
          <button
            type="button"
            className="control"
            onClick={() => commands.skipSentence("next")}
            disabled={!speaking || !caption?.has_next_sentence}
            title={t("overlay.nextSentence")}
            aria-label={t("overlay.nextSentence")}
          >
            <SkipForward size={16} fill="currentColor" />
          </button>
          <button
            type="button"
            className="control"
            onClick={() => commands.cancelOperation()}
            title={t("overlay.stop")}
            aria-label={t("overlay.stop")}
          >
            <X size={16} />
          </button>
        </div>
      </div>
    </div>
  );
}
