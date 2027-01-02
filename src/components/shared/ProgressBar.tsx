import React from "react";
import { useTranslation } from "react-i18next";

export interface ProgressData {
  id: string;
  percentage: number;
  speed?: number;
}

interface ProgressBarProps {
  progress: ProgressData[];
  className?: string;
  size?: "medium" | "large";
  showSpeed?: boolean;
}

/** The colors and shape of a `<progress>` element. */
export const BAR_CLASSES =
  "[&::-webkit-progress-bar]:rounded-full [&::-webkit-progress-bar]:bg-mid-gray/20 [&::-webkit-progress-value]:rounded-full [&::-webkit-progress-value]:bg-logo-primary";

const clampPercentage = (value: number) => Math.max(0, Math.min(100, value));

const ProgressBar: React.FC<ProgressBarProps> = ({
  progress,
  className = "",
  size = "medium",
  showSpeed = false,
}) => {
  const { t } = useTranslation();
  const sizeClasses = {
    medium: "w-20 h-1.5",
    large: "w-24 h-2",
  };

  if (progress.length === 0) {
    return null;
  }

  if (progress.length === 1) {
    const item = progress[0];
    return (
      <div className={`flex items-center gap-3 ${className}`}>
        <progress
          value={clampPercentage(item.percentage)}
          max={100}
          className={`${sizeClasses[size]} ${BAR_CLASSES}`}
        />
        {showSpeed && (
          <div className="text-xs text-text/60 tabular-nums min-w-fit">
            {item.speed !== undefined && item.speed > 0
              ? t("modelSelector.downloadSpeed", {
                  speed: item.speed.toFixed(1),
                })
              : t("modelSelector.downloadingGeneric")}
          </div>
        )}
      </div>
    );
  }

  // Several downloads: one small bar each.
  return (
    <div className={`flex items-center gap-2 ${className}`}>
      <div className="flex gap-1">
        {progress.map((item) => {
          const percentage = clampPercentage(item.percentage);
          return (
            <progress
              key={item.id}
              value={percentage}
              max={100}
              title={`${percentage}%`}
              className={`w-3 h-1.5 ${BAR_CLASSES}`}
            />
          );
        })}
      </div>
      <div className="text-xs text-text/60 min-w-fit">
        {t("modelSelector.downloadingMultiple", { count: progress.length })}
      </div>
    </div>
  );
};

export default ProgressBar;
