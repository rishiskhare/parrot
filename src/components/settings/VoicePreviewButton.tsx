import { Play, Square } from "lucide-react";
import React, { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";

interface VoicePreviewButtonProps {
  disabled?: boolean;
  /** Plays the recorded voice, in this language, instead of the selected one. */
  recordedLanguage?: string;
}

/**
 * Plays a phrase with the selected voice, or stops it. Pass the voice as
 * `key`, so choosing another voice stops the preview of the old one.
 */
export const VoicePreviewButton: React.FC<VoicePreviewButtonProps> = ({
  disabled = false,
  recordedLanguage,
}) => {
  const { t } = useTranslation();
  const [isPlaying, setIsPlaying] = useState(false);
  const latestPreview = useRef(0);

  // Leaving the page stops the preview. Other speech goes on.
  useEffect(() => {
    return () => {
      void commands.stopVoicePreview();
    };
  }, []);

  const togglePreview = async () => {
    // A stopped preview can take a moment to end, when a newer one may play.
    const preview = ++latestPreview.current;
    setIsPlaying(!isPlaying);
    if (isPlaying) {
      await commands.stopVoicePreview();
      return;
    }
    try {
      if (recordedLanguage) {
        await commands.previewRecordedVoice(recordedLanguage);
      } else {
        await commands.previewVoice();
      }
      await commands.waitForVoicePreview();
    } finally {
      if (preview === latestPreview.current) setIsPlaying(false);
    }
  };

  const label = isPlaying
    ? t("settings.modelSettings.voice.stopPreview")
    : t("settings.modelSettings.voice.preview");
  const Icon = isPlaying ? Square : Play;

  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className={`p-1.5 rounded-md border border-transparent transition-all duration-150 ${
        disabled
          ? "opacity-50 cursor-not-allowed text-text/40"
          : "hover:bg-logo-primary/30 active:bg-logo-primary/50 active:translate-y-[1px] hover:cursor-pointer hover:border-logo-primary text-text/80"
      }`}
      onClick={togglePreview}
      disabled={disabled}
    >
      <Icon size={16} fill="currentColor" strokeWidth={0} />
    </button>
  );
};
