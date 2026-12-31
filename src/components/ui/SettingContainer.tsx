import React, { useEffect, useId, useRef, useState } from "react";
import { Tooltip } from "./Tooltip";

interface SettingContainerProps {
  title: string;
  description: string;
  children: React.ReactNode;
  layout?: "horizontal" | "stacked";
  disabled?: boolean;
  tooltipPosition?: "top" | "bottom";
  className?: string;
}

/** A setting row in a SettingsGroup: title, info tooltip, then its control. */
export const SettingContainer: React.FC<SettingContainerProps> = ({
  title,
  description,
  children,
  layout = "horizontal",
  disabled = false,
  tooltipPosition = "top",
  className,
}) => {
  const [showTooltip, setShowTooltip] = useState(false);
  const tooltipRef = useRef<HTMLDivElement>(null);
  const titleId = useId();

  // Handle click outside to close tooltip
  useEffect(() => {
    const handleClickOutside = (event: MouseEvent) => {
      if (
        tooltipRef.current &&
        !tooltipRef.current.contains(event.target as Node)
      ) {
        setShowTooltip(false);
      }
    };

    if (showTooltip) {
      document.addEventListener("mousedown", handleClickOutside);
      return () =>
        document.removeEventListener("mousedown", handleClickOutside);
    }
  }, [showTooltip]);

  const toggleTooltip = () => {
    setShowTooltip(!showTooltip);
  };

  const heading = (
    <div className="flex items-center gap-2">
      <h3
        id={titleId}
        className={`text-sm font-medium ${disabled ? "opacity-50" : ""}`}
      >
        {title}
      </h3>
      <div
        ref={tooltipRef}
        className="relative"
        onMouseEnter={() => setShowTooltip(true)}
        onMouseLeave={() => setShowTooltip(false)}
        onClick={toggleTooltip}
      >
        <svg
          className="w-4 h-4 text-mid-gray cursor-help hover:text-logo-primary transition-colors duration-200 select-none"
          fill="none"
          stroke="currentColor"
          viewBox="0 0 24 24"
          aria-label="More information"
          role="button"
          tabIndex={0}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              toggleTooltip();
            }
          }}
        >
          <path
            strokeLinecap="round"
            strokeLinejoin="round"
            strokeWidth={2}
            d="M13 16h-1v-4h-1m1-4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z"
          />
        </svg>
        {showTooltip && (
          <Tooltip
            targetRef={tooltipRef}
            position={layout === "stacked" ? "top" : tooltipPosition}
          >
            <p className="text-sm text-center leading-relaxed">{description}</p>
          </Tooltip>
        )}
      </div>
    </div>
  );

  if (layout === "stacked") {
    return (
      <div role="group" aria-labelledby={titleId} className="px-4 p-2">
        <div className="mb-2">{heading}</div>
        <div className="w-full">{children}</div>
      </div>
    );
  }

  return (
    <div
      role="group"
      aria-labelledby={titleId}
      className={["flex items-center justify-between px-4 p-2", className]
        .filter(Boolean)
        .join(" ")}
    >
      <div className="max-w-2/3">{heading}</div>
      <div className="relative">{children}</div>
    </div>
  );
};
