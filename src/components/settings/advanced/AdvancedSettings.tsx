import React from "react";
import { useTranslation } from "react-i18next";
import { ShowOverlay } from "../ShowOverlay";
import { ModelUnloadTimeoutSetting } from "../ModelUnloadTimeout";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { StartHidden } from "../StartHidden";
import { AutostartToggle } from "../AutostartToggle";
import { ShowTrayIcon } from "../ShowTrayIcon";
import { HistoryRetention } from "../HistoryRetention";
import { TtsSpeed } from "../TtsSpeed";
import { LogLevelSelector } from "../debug";
import { UpdateChecksToggle } from "../UpdateChecksToggle";

export const AdvancedSettings: React.FC = () => {
  const { t } = useTranslation();

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6">
      <SettingsGroup title={t("settings.advanced.groups.app")}>
        <StartHidden />
        <AutostartToggle />
        <ShowTrayIcon />
        <ShowOverlay />
        <ModelUnloadTimeoutSetting />
        <UpdateChecksToggle />
        <LogLevelSelector />
      </SettingsGroup>

      <SettingsGroup title={t("settings.advanced.groups.speech")}>
        <TtsSpeed />
      </SettingsGroup>

      <SettingsGroup title={t("settings.advanced.groups.history")}>
        <HistoryRetention />
      </SettingsGroup>
    </div>
  );
};
