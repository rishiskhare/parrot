import React from "react";
import { useTranslation } from "react-i18next";
import { Dropdown } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";
import { useSettings } from "../../hooks/useSettings";
import { formatSpeed, TTS_SPEEDS } from "../../lib/utils/ttsSpeed";

const options = TTS_SPEEDS.map((speed) => ({
  value: String(speed),
  label: formatSpeed(speed),
}));

export const TtsSpeed: React.FC = React.memo(() => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();

  const ttsSpeed = getSetting("tts_speed") ?? 1.0;

  return (
    <SettingContainer
      title={t("settings.advanced.ttsSpeed.title")}
      description={t("settings.advanced.ttsSpeed.description")}
      tooltipPosition="bottom"
    >
      <Dropdown
        options={options}
        selectedValue={String(ttsSpeed)}
        onSelect={(value) => updateSetting("tts_speed", Number(value))}
        disabled={isUpdating("tts_speed")}
      />
    </SettingContainer>
  );
});
