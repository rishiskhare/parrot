import React, { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type Voice } from "@/bindings";
import { SettingContainer } from "../ui/SettingContainer";
import { ResetButton } from "../ui/ResetButton";
import { Dropdown, type DropdownOption } from "../ui/Dropdown";
import { VoicePreviewButton } from "./VoicePreviewButton";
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

interface VoiceSelectorProps {
  /** The selected model. Also pass it as `key`, so another model starts a new list. */
  modelId: string;
}

export const VoiceSelector: React.FC<VoiceSelectorProps> = ({ modelId }) => {
  const { t, i18n } = useTranslation();
  const { settings, getSetting, updateSetting, isUpdating } = useSettings();
  const [voices, setVoices] = useState<Voice[]>([]);
  const [refreshCount, setRefreshCount] = useState(0);

  const savedVoices = getSetting("selected_voices") ?? {};
  const selectedVoice = savedVoices[modelId] ?? null;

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

  // Saves this model's voice and keeps the other models' voices.
  const handleSelectVoice = async (value: string) => {
    const voices = { ...savedVoices };
    if (value === "__auto__") {
      delete voices[modelId];
    } else {
      voices[modelId] = value;
    }
    await updateSetting("selected_voices", voices);
  };

  // Auto applies when the model doesn't have the saved voice.
  const selectedValue = voices.some((voice) => voice.id === selectedVoice)
    ? selectedVoice
    : "__auto__";
  // A choice saves the whole voice map, so it waits until the map is loaded.
  const disabled = !settings || isUpdating("selected_voices");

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
        {/* The saved voice, because selectedValue also changes when the list loads. */}
        <VoicePreviewButton
          key={selectedVoice ?? "__auto__"}
          disabled={disabled}
        />
        <ResetButton
          onClick={() => handleSelectVoice("__auto__")}
          disabled={disabled}
        />
      </div>
    </SettingContainer>
  );
};
