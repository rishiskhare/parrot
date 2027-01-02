import { ask } from "@tauri-apps/plugin-dialog";
import { Trash2 } from "lucide-react";
import React, { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { commands, type ModelInfo, type Voice } from "@/bindings";
import { CreateVoiceDialog } from "./CreateVoiceDialog";
import { Button } from "../ui/Button";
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

/**
 * The voices of the selected model. The user's own are first, and each part is
 * in alphabetical order of the IDs.
 */
async function fetchVoices(): Promise<Voice[]> {
  try {
    const result = await commands.getVoices();
    if (result.status !== "ok") return [];
    return result.data.sort(
      (a, b) =>
        Number(b.is_cloned) - Number(a.is_cloned) || (a.id < b.id ? -1 : 1),
    );
  } catch {
    return [];
  }
}

interface VoiceSelectorProps {
  /** The selected model. Also pass its ID as `key`, so another model starts a new list. */
  model: ModelInfo;
}

export const VoiceSelector: React.FC<VoiceSelectorProps> = ({ model }) => {
  const modelId = model.id;
  const { t, i18n } = useTranslation();
  const { settings, getSetting, updateSetting, isUpdating } = useSettings();
  const [voices, setVoices] = useState<Voice[]>([]);
  const [refreshCount, setRefreshCount] = useState(0);
  const [isCreating, setIsCreating] = useState(false);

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
      ...voices.map(({ id, name, language, gender }) => {
        const spoken =
          VOICE_LANGUAGES[language] ?? languageName(language, i18n.language);
        // Parrot doesn't know the gender of the user's own voices.
        const details = gender ? `${spoken} ${gender}` : spoken;
        return { value: id, label: `${name} (${details})` };
      }),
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

  const handleVoiceCreated = async (voice: Voice) => {
    setIsCreating(false);
    setVoices((voices) => [voice, ...voices]);
    await handleSelectVoice(voice.id);
  };

  const handleDeleteVoice = async ({ id, name }: Voice) => {
    const confirmed = await ask(
      t("settings.modelSettings.voice.deleteConfirm", { name }),
      { title: t("settings.modelSettings.voice.delete"), kind: "warning" },
    );
    if (!confirmed) return;
    const result = await commands.deleteVoice(id);
    if (result.status === "error") {
      toast.error(result.error);
      return;
    }
    setVoices((voices) => voices.filter((voice) => voice.id !== id));
    await handleSelectVoice("__auto__");
  };

  // Auto applies when the model doesn't have the saved voice.
  const offeredVoice = voices.find((voice) => voice.id === selectedVoice);
  const selectedValue = offeredVoice?.id ?? "__auto__";
  // A choice saves the whole voice map, so it waits until the map is loaded.
  const disabled = !settings || isUpdating("selected_voices");

  return (
    <SettingContainer
      title={t("settings.modelSettings.voice.title")}
      description={t("settings.modelSettings.voice.description")}
    >
      <div className="flex items-center space-x-1">
        <Dropdown
          // A long voice name must not push the buttons out of the window.
          className="w-[200px]"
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
        {offeredVoice?.is_cloned && (
          <Button
            variant="ghost"
            size="sm"
            aria-label={t("settings.modelSettings.voice.delete")}
            title={t("settings.modelSettings.voice.delete")}
            onClick={() => handleDeleteVoice(offeredVoice)}
            disabled={disabled}
          >
            <Trash2 size={16} />
          </Button>
        )}
        {model.supports_voice_cloning && (
          <Button
            variant="secondary"
            size="sm"
            onClick={() => setIsCreating(true)}
            disabled={disabled}
          >
            {t("settings.createVoice.open")}
          </Button>
        )}
      </div>
      {isCreating && (
        <CreateVoiceDialog
          modelId={modelId}
          languages={model.supported_languages}
          onCreated={handleVoiceCreated}
          onClose={() => setIsCreating(false)}
        />
      )}
    </SettingContainer>
  );
};
