import React from "react";
import { useTranslation } from "react-i18next";
import ResetIcon from "../icons/ResetIcon";

interface ResetButtonProps {
  onClick: () => void;
  disabled?: boolean;
}

/** Resets a setting to its default value. */
export const ResetButton: React.FC<ResetButtonProps> = React.memo(
  ({ onClick, disabled = false }) => {
    const { t } = useTranslation();
    return (
      <button
        type="button"
        aria-label={t("common.reset")}
        title={t("common.reset")}
        className={`p-1 rounded-md border border-transparent transition-all duration-150 ${
          disabled
            ? "opacity-50 cursor-not-allowed text-text/40"
            : "hover:bg-logo-primary/30 active:bg-logo-primary/50 active:translate-y-[1px] hover:cursor-pointer hover:border-logo-primary text-text/80"
        }`}
        onClick={onClick}
        disabled={disabled}
      >
        <ResetIcon />
      </button>
    );
  },
);
