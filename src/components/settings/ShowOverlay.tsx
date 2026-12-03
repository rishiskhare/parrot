import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface ShowOverlayProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

export const ShowOverlay: React.FC<ShowOverlayProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();

    const showOverlay = getSetting("overlay_position") !== "none";

    return (
      <ToggleSwitch
        checked={showOverlay}
        onChange={(enabled) =>
          updateSetting("overlay_position", enabled ? "bottom" : "none")
        }
        isUpdating={isUpdating("overlay_position")}
        label={t("settings.advanced.overlay.label")}
        description={t("settings.advanced.overlay.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
        tooltipPosition="bottom"
      />
    );
  },
);
