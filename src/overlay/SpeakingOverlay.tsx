import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Pause, Play, X } from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { PixelParrot } from "./PixelParrot";
import "./SpeakingOverlay.css";

type OverlayState = "processing" | "speaking";

interface ShowPayload {
  state: OverlayState;
  text: string | null;
}

export default function SpeakingOverlay() {
  const { t } = useTranslation();
  const [visible, setVisible] = useState(false);
  const [state, setState] = useState<OverlayState>("processing");
  const [text, setText] = useState("");
  const [paused, setPaused] = useState(false);

  useEffect(() => {
    const listeners: Promise<UnlistenFn>[] = [
      listen<ShowPayload>("show-overlay", ({ payload }) => {
        setState(payload.state);
        if (payload.state === "processing") {
          setPaused(false);
        } else if (payload.text) {
          setText(payload.text);
        }
        setVisible(true);
      }),
      listen("hide-overlay", () => setVisible(false)),
      listen<string>("overlay-text", ({ payload }) => setText(payload)),
      listen<boolean>("tts-pause-state", ({ payload }) => setPaused(payload)),
    ];
    return () => {
      listeners.forEach((listener) => listener.then((unlisten) => unlisten()));
    };
  }, []);

  const togglePause = async () => {
    const result = await commands.toggleTtsPause();
    if (result.status === "ok") setPaused(result.data);
  };

  const speaking = state === "speaking";
  const pauseLabel = paused ? t("overlay.resume") : t("overlay.pause");

  return (
    <div className="overlay" data-visible={visible} data-state={state}>
      <PixelParrot />
      <p className="overlay-text">
        {speaking ? text : t("overlay.processing")}
      </p>
      <div className="controls">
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
          onClick={() => commands.cancelOperation()}
          title={t("overlay.stop")}
          aria-label={t("overlay.stop")}
        >
          <X size={16} />
        </button>
      </div>
    </div>
  );
}
