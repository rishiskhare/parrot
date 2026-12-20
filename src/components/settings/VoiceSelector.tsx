import React, { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type Voice } from "@/bindings";
import { SettingContainer } from "../ui/SettingContainer";
import { ResetButton } from "../ui/ResetButton";
import { Dropdown, type DropdownOption } from "../ui/Dropdown";
import { useSettings } from "../../hooks/useSettings";
import { languageName } from "../../lib/utils/languageName";

const VOICE_LANGUAGES: Record<string, string> = {
  "en-US": "American",
  "en-GB": "British",
  es: "Spanish",
  fr: "French",
  hi: "Hindi",
  it: "Italian",
  ja: "Japanese",
  "pt-BR": "Portuguese",
  zh: "Chinese",
};

/** The voices of the selected model, in alphabetical order of their IDs. */
async function fetchVoices(): Promise<Voice[]> {
  try {
    const result = await commands.getVoices();
    if (result.status !== "ok") return [];
    return result.data.sort((a, b) => (a.id < b.id ? -1 : 1));
  } catch {
    return [];
  }
}

/** Give it the model's ID as `key`, so that another model starts a new list. */
export const VoiceSelector: React.FC = () => {
  const { t, i18n } = useTranslation();
  const { getSetting, updateSetting, resetSetting, isUpdating } = useSettings();
  const [voices, setVoices] = useState<Voice[]>([]);
  const [refreshCount, setRefreshCount] = useState(0);

  const selectedVoice = getSetting("selected_kokoro_voice") ?? null;

  useEffect(() => {
    // Ignores an answer that arrives after a newer request or another model.
    let isCurrent = true;
    void fetchVoices().then((fetched) => {
      if (isCurrent) setVoices(fetched);
    });
    return () => {
      isCurrent = false;
    };
  }, [refreshCount]);

  const dropdownOptions: DropdownOption[] = useMemo(() => {
    return [
      {
        value: "__auto__",
        label: t("settings.modelSettings.voice.auto"),
      },
      ...voices.map(({ id, name, language, gender }) => ({
        value: id,
        label: `${name} (${VOICE_LANGUAGES[language] ?? languageName(language, i18n.language)} ${gender})`,
      })),
    ];
  }, [voices, t, i18n.language]);

  const handleSelectVoice = async (value: string) => {
    const voiceValue = value === "__auto__" ? null : value;
    await updateSetting("selected_kokoro_voice", voiceValue);
  };

  const handleReset = async () => {
    await resetSetting("selected_kokoro_voice");
  };

  // A voice saved for another model isn't in the list, and Auto applies.
  const selectedValue = voices.some((voice) => voice.id === selectedVoice)
    ? selectedVoice
    : "__auto__";
  const disabled = isUpdating("selected_kokoro_voice");

  return (
    <SettingContainer
      title={t("settings.modelSettings.voice.title")}
      description={t("settings.modelSettings.voice.description")}
    >
      <div className="flex items-center space-x-1">
        <Dropdown
          options={dropdownOptions}
          selectedValue={selectedValue}
          onSelect={handleSelectVoice}
          disabled={disabled}
          onRefresh={() => setRefreshCount((count) => count + 1)}
          placeholder={t("settings.modelSettings.voice.auto")}
        />
        <ResetButton onClick={handleReset} disabled={disabled} />
      </div>
    </SettingContainer>
  );
};
