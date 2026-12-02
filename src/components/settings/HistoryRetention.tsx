import React from "react";
import { useTranslation } from "react-i18next";
import type { HistoryRetentionPeriod } from "@/bindings";
import { useSettings } from "../../hooks/useSettings";
import { Dropdown } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";

const COUNT_LIMITS = [3, 10, 25, 100];
const COUNT_PREFIX = "count:";

interface HistoryRetentionProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/**
 * One control for how much history to keep. "Last N" options set
 * history_limit with the preserve_limit period; the others set the period.
 */
export const HistoryRetention: React.FC<HistoryRetentionProps> = ({
  descriptionMode = "tooltip",
  grouped = false,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();

  const period = getSetting("history_retention_period") ?? "preserve_limit";
  const limit = getSetting("history_limit") ?? 3;
  const selected =
    period === "preserve_limit" ? `${COUNT_PREFIX}${limit}` : period;

  // A stored limit outside the list (set with the old number field) still shows.
  const limits = COUNT_LIMITS.includes(limit)
    ? COUNT_LIMITS
    : [...COUNT_LIMITS, limit].sort((a, b) => a - b);

  const options = [
    ...limits.map((count) => ({
      value: `${COUNT_PREFIX}${count}`,
      label: t("settings.advanced.historyRetention.keepLast", { count }),
    })),
    { value: "days3", label: t("settings.advanced.historyRetention.days3") },
    { value: "weeks2", label: t("settings.advanced.historyRetention.weeks2") },
    {
      value: "months3",
      label: t("settings.advanced.historyRetention.months3"),
    },
    { value: "never", label: t("settings.advanced.historyRetention.forever") },
  ];

  const handleSelect = async (value: string) => {
    if (value.startsWith(COUNT_PREFIX)) {
      await updateSetting(
        "history_limit",
        Number(value.slice(COUNT_PREFIX.length)),
      );
      await updateSetting("history_retention_period", "preserve_limit");
    } else {
      await updateSetting(
        "history_retention_period",
        value as HistoryRetentionPeriod,
      );
    }
  };

  return (
    <SettingContainer
      title={t("settings.advanced.historyRetention.title")}
      description={t("settings.advanced.historyRetention.description")}
      descriptionMode={descriptionMode}
      grouped={grouped}
    >
      <Dropdown
        options={options}
        selectedValue={selected}
        onSelect={handleSelect}
        disabled={
          isUpdating("history_limit") || isUpdating("history_retention_period")
        }
      />
    </SettingContainer>
  );
};
