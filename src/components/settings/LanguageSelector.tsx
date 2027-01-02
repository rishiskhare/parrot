import React from "react";
import { useTranslation } from "react-i18next";
import { SettingContainer } from "../ui/SettingContainer";
import { Dropdown } from "../ui/Dropdown";
import { ResetButton } from "../ui/ResetButton";
import { useSettings } from "../../hooks/useSettings";
import { findLanguage, languageName } from "../../lib/utils/languageName";

interface LanguageSelectorProps {
  /** The current model's languages; "auto" is always offered. */
  supportedLanguages: string[];
}

export const LanguageSelector: React.FC<LanguageSelectorProps> = ({
  supportedLanguages,
}) => {
  const { t, i18n } = useTranslation();
  const { getSetting, updateSetting, resetSetting, isUpdating } = useSettings();
  const disabled = isUpdating("selected_language");

  const saved = getSetting("selected_language") || "auto";
  const offered = findLanguage(supportedLanguages, saved);

  const options = [
    { value: "auto", label: t("settings.general.language.auto") },
    ...supportedLanguages.map((code) => ({
      value: code,
      label: languageName(code, i18n.language),
    })),
  ];

  return (
    <SettingContainer
      title={t("settings.general.language.title")}
      description={t("settings.general.language.description")}
    >
      <div className="flex items-center space-x-1">
        <Dropdown
          options={options}
          selectedValue={offered ?? saved}
          // Shown when the current model doesn't speak the saved language.
          placeholder={languageName(saved, i18n.language)}
          onSelect={(value) => updateSetting("selected_language", value)}
          disabled={disabled}
        />
        <ResetButton
          onClick={() => resetSetting("selected_language")}
          disabled={disabled}
        />
      </div>
    </SettingContainer>
  );
};
