import React from "react";
import { useTranslation } from "react-i18next";
import { SettingContainer } from "../ui/SettingContainer";
import { Dropdown } from "../ui/Dropdown";
import { ResetButton } from "../ui/ResetButton";
import { useSettings } from "../../hooks/useSettings";
import { LANGUAGES } from "../../lib/constants/languages";

interface LanguageSelectorProps {
  /** The current model's languages; "auto" is always offered. */
  supportedLanguages: string[];
}

export const LanguageSelector: React.FC<LanguageSelectorProps> = ({
  supportedLanguages,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, resetSetting, isUpdating } = useSettings();
  const disabled = isUpdating("selected_language");

  const options = LANGUAGES.filter(
    (lang) => lang.value === "auto" || supportedLanguages.includes(lang.value),
  ).map((lang) => ({
    value: lang.value,
    label:
      lang.value === "auto" ? t("settings.general.language.auto") : lang.label,
  }));

  return (
    <SettingContainer
      title={t("settings.general.language.title")}
      description={t("settings.general.language.description")}
    >
      <div className="flex items-center space-x-1">
        <Dropdown
          options={options}
          selectedValue={getSetting("selected_language") || "auto"}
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
