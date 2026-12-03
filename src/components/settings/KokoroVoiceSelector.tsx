import React, { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { SettingContainer } from "../ui/SettingContainer";
import { ResetButton } from "../ui/ResetButton";
import { Dropdown, type DropdownOption } from "../ui/Dropdown";
import { useSettings } from "../../hooks/useSettings";

const VOICE_LANGUAGES: Record<string, string> = {
  a: "American",
  b: "British",
  e: "Spanish",
  f: "French",
  h: "Hindi",
  i: "Italian",
  j: "Japanese",
  p: "Portuguese",
  z: "Chinese",
};

const VOICE_GENDERS: Record<string, string> = { f: "Female", m: "Male" };

/** Kokoro voice IDs are `<language><gender>_<name>`, e.g. "af_heart". */
function getVoiceLabel(voiceId: string): string {
  const separator = voiceId.indexOf("_");
  if (separator === -1) return voiceId;
  const prefix = voiceId.slice(0, separator);
  const name = voiceId.slice(separator + 1);
  const displayName = name.charAt(0).toUpperCase() + name.slice(1);
  const language = VOICE_LANGUAGES[prefix[0]];
  const gender = VOICE_GENDERS[prefix[1]];
  return prefix.length === 2 && language && gender
    ? `${displayName} (${language} ${gender})`
    : displayName;
}

export const KokoroVoiceSelector: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, resetSetting, isUpdating } = useSettings();
  const [voices, setVoices] = useState<string[]>([]);

  const selectedVoice = getSetting("selected_kokoro_voice") ?? null;

  const loadVoices = useCallback(async () => {
    try {
      const result = await commands.getKokoroVoices();
      if (result.status === "ok") {
        setVoices(result.data);
      } else {
        setVoices([]);
      }
    } catch {
      setVoices([]);
    }
  }, []);

  useEffect(() => {
    void loadVoices();
  }, [loadVoices]);

  const dropdownOptions: DropdownOption[] = useMemo(() => {
    return [
      {
        value: "__auto__",
        label: t("settings.modelSettings.kokoroVoice.auto"),
      },
      ...voices.map((voice) => ({
        value: voice,
        label: getVoiceLabel(voice),
      })),
    ];
  }, [voices, t]);

  const handleSelectVoice = async (value: string) => {
    const voiceValue = value === "__auto__" ? null : value;
    await updateSetting("selected_kokoro_voice", voiceValue);
  };

  const handleReset = async () => {
    await resetSetting("selected_kokoro_voice");
  };

  const selectedValue = selectedVoice ?? "__auto__";
  const disabled = isUpdating("selected_kokoro_voice");

  return (
    <SettingContainer
      title={t("settings.modelSettings.kokoroVoice.title")}
      description={t("settings.modelSettings.kokoroVoice.description")}
    >
      <div className="flex items-center space-x-1">
        <Dropdown
          options={dropdownOptions}
          selectedValue={selectedValue}
          onSelect={handleSelectVoice}
          disabled={disabled}
          onRefresh={loadVoices}
          placeholder={t("settings.modelSettings.kokoroVoice.auto")}
        />
        <ResetButton onClick={handleReset} disabled={disabled} />
      </div>
    </SettingContainer>
  );
};
