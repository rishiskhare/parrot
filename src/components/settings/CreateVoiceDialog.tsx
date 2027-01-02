import { listen } from "@tauri-apps/api/event";
import React, { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type Voice } from "@/bindings";
import { useSettings } from "../../hooks/useSettings";
import { findLanguage, languageName } from "../../lib/utils/languageName";
import { BAR_CLASSES } from "../shared/ProgressBar";
import { Button } from "../ui/Button";
import { Dropdown } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { VoicePreviewButton } from "./VoicePreviewButton";

/** The backend ends a recording by itself after this much speech. */
const MAX_SPEECH_SECONDS = 10;

/** The payload of `voice-recording-progress`. */
interface RecordingProgress {
  speech_seconds: number;
  is_recording: boolean;
}

type Step =
  "ready" | "starting" | "recording" | "processing" | "recorded" | "saving";

interface CreateVoiceDialogProps {
  modelId: string;
  /** The languages that the voice can speak. */
  languages: string[];
  onCreated: (voice: Voice) => void;
  onClose: () => void;
}

/** Records the user, and saves the recording as a voice. */
export const CreateVoiceDialog: React.FC<CreateVoiceDialogProps> = ({
  modelId,
  languages,
  onCreated,
  onClose,
}) => {
  const { t, i18n } = useTranslation();
  const { getSetting } = useSettings();
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  const latestRecording = useRef(0);

  const [name, setName] = useState("");
  const [language, setLanguage] = useState(
    () =>
      findLanguage(languages, getSetting("selected_language") ?? "auto") ??
      findLanguage(languages, navigator.language) ??
      languages[0],
  );
  const [hasPermission, setHasPermission] = useState(false);
  const [step, setStep] = useState<Step>("ready");
  const [speechSeconds, setSpeechSeconds] = useState(0);
  const [error, setError] = useState<string | null>(null);

  // Closing the dialog, or leaving the page, turns the microphone off.
  useEffect(() => {
    dialogRef.current?.showModal();
    nameRef.current?.focus();
    return () => {
      void commands.discardVoiceRecording();
    };
  }, []);

  useEffect(() => {
    const unlisten = listen<RecordingProgress>(
      "voice-recording-progress",
      ({ payload }) => {
        setSpeechSeconds(payload.speech_seconds);
        if (!payload.is_recording) {
          setStep("processing");
        } else {
          // The first report means that the microphone is on.
          setStep((step) => (step === "starting" ? "recording" : step));
        }
      },
    );
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, []);

  const handleRecord = async () => {
    const recording = ++latestRecording.current;
    setError(null);
    setSpeechSeconds(0);
    setStep("starting");
    let result = await commands.startVoiceRecording(modelId);
    if (result.status === "ok") result = await commands.waitForVoiceRecording();
    if (recording !== latestRecording.current) return;
    if (result.status === "error") setError(result.error);
    setStep(result.status === "ok" ? "recorded" : "ready");
  };

  const handleSave = async () => {
    setError(null);
    setStep("saving");
    const result = await commands.saveRecordedVoice(name, language);
    if (result.status === "ok") {
      onCreated(result.data);
      return;
    }
    setError(result.error);
    setStep("recorded");
  };

  const isBusy = ["starting", "processing", "saving"].includes(step);
  const isRecorded = step === "recorded" || step === "saving";

  const status = {
    ready: t("settings.createVoice.ready"),
    starting: t("settings.createVoice.starting"),
    recording: t("settings.createVoice.recording"),
    processing: t("settings.createVoice.processing"),
    recorded: t("settings.createVoice.recorded"),
    saving: t("settings.createVoice.recorded"),
  }[step];

  return (
    <dialog
      ref={dialogRef}
      aria-labelledby={titleId}
      onClose={onClose}
      className="m-auto w-[30rem] max-w-[calc(100vw-2rem)] max-h-[calc(100vh-2rem)] overflow-y-auto rounded-lg border border-mid-gray/20 bg-background text-text shadow-lg backdrop:bg-black/50"
    >
      <h2 id={titleId} className="px-4 pt-4 pb-2 font-semibold">
        {t("settings.createVoice.title")}
      </h2>
      <SettingContainer
        title={t("settings.createVoice.name.title")}
        description={t("settings.createVoice.name.description")}
        tooltipPosition="bottom"
      >
        <input
          ref={nameRef}
          type="text"
          aria-label={t("settings.createVoice.name.title")}
          className="w-[200px] px-2 py-1 text-sm bg-mid-gray/10 border border-mid-gray/80 rounded-md focus:outline-none focus:border-logo-primary"
          value={name}
          maxLength={40}
          onChange={(event) => setName(event.target.value)}
        />
      </SettingContainer>
      <SettingContainer
        title={t("settings.createVoice.language.title")}
        description={t("settings.createVoice.language.description")}
        tooltipPosition="bottom"
      >
        <Dropdown
          options={languages.map((code) => ({
            value: code,
            label: languageName(code, i18n.language),
          }))}
          selectedValue={language}
          onSelect={setLanguage}
        />
      </SettingContainer>
      <ToggleSwitch
        label={t("settings.createVoice.permission.title")}
        description={t("settings.createVoice.permission.description")}
        checked={hasPermission}
        onChange={setHasPermission}
      />

      <div className="mx-4 my-2 p-3 space-y-2 rounded-lg bg-mid-gray/10 text-sm">
        <p className="text-mid-gray">{t("settings.createVoice.readAloud")}</p>
        <p className="leading-relaxed">{t("settings.createVoice.script")}</p>
      </div>

      <div className="px-4 py-2 space-y-2 text-sm">
        <div className="flex items-center gap-3">
          <progress
            aria-label={t("settings.createVoice.speech")}
            className={`flex-1 h-2 ${BAR_CLASSES}`}
            value={speechSeconds}
            max={MAX_SPEECH_SECONDS}
          />
          <span className="tabular-nums text-mid-gray">
            {t("settings.createVoice.speechSeconds", {
              seconds: Math.floor(speechSeconds),
              max: MAX_SPEECH_SECONDS,
            })}
          </span>
        </div>
        {error ? (
          <p role="alert" className="text-red-500">
            {error}
          </p>
        ) : (
          <p role="status">{status}</p>
        )}
      </div>

      <div className="flex items-center gap-2 px-4 pt-2 pb-4">
        {step === "recording" ? (
          <Button onClick={() => commands.stopVoiceRecording()}>
            {t("settings.createVoice.stop")}
          </Button>
        ) : (
          <Button
            variant={isRecorded ? "secondary" : "primary"}
            disabled={!hasPermission || isBusy}
            onClick={handleRecord}
          >
            {isRecorded
              ? t("settings.createVoice.recordAgain")
              : t("settings.createVoice.record")}
          </Button>
        )}
        {isRecorded && (
          <VoicePreviewButton key={language} recordedLanguage={language} />
        )}
        <div className="flex-1" />
        <Button variant="ghost" onClick={() => dialogRef.current?.close()}>
          {t("common.cancel")}
        </Button>
        <Button
          disabled={step !== "recorded" || !name.trim() || !hasPermission}
          onClick={handleSave}
        >
          {t("common.save")}
        </Button>
      </div>
    </dialog>
  );
};
