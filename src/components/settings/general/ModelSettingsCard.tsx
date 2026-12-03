import React from "react";
import { useTranslation } from "react-i18next";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { LanguageSelector } from "../LanguageSelector";
import { KokoroVoiceSelector } from "../KokoroVoiceSelector";
import { useModelStore } from "../../../stores/modelStore";

export const ModelSettingsCard: React.FC = () => {
  const { t } = useTranslation();
  const { currentModel, models } = useModelStore();

  const currentModelInfo = models.find((m) => m.id === currentModel);

  // Language and voice settings exist only for Kokoro models.
  if (currentModelInfo?.engine_type !== "Kokoro") {
    return null;
  }

  return (
    <SettingsGroup
      title={t("settings.modelSettings.title", {
        model: currentModelInfo.name,
      })}
    >
      <LanguageSelector
        supportedLanguages={currentModelInfo.supported_languages}
      />
      <KokoroVoiceSelector />
    </SettingsGroup>
  );
};
