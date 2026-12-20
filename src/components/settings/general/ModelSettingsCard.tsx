import React from "react";
import { useTranslation } from "react-i18next";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { LanguageSelector } from "../LanguageSelector";
import { VoiceSelector } from "../VoiceSelector";
import { useModelStore } from "../../../stores/modelStore";

export const ModelSettingsCard: React.FC = () => {
  const { t } = useTranslation();
  const { currentModel, models } = useModelStore();

  const currentModelInfo = models.find((m) => m.id === currentModel);

  if (!currentModelInfo) {
    return null;
  }

  return (
    <SettingsGroup
      title={t("settings.modelSettings.title", {
        model: currentModelInfo.name,
      })}
    >
      {currentModelInfo.supported_languages.length > 1 && (
        <LanguageSelector
          supportedLanguages={currentModelInfo.supported_languages}
        />
      )}
      <VoiceSelector key={currentModelInfo.id} modelId={currentModelInfo.id} />
    </SettingsGroup>
  );
};
