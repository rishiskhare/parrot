import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

export const StartHidden: React.FC = React.memo(() => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();

  const startHidden = getSetting("start_hidden") ?? false;

  return (
    <ToggleSwitch
      checked={startHidden}
      onChange={(enabled) => updateSetting("start_hidden", enabled)}
      isUpdating={isUpdating("start_hidden")}
      label={t("settings.advanced.startHidden.label")}
      description={t("settings.advanced.startHidden.description")}
      tooltipPosition="bottom"
    />
  );
});
