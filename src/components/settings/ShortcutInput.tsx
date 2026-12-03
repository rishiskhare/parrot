import React, { useEffect, useState, useRef } from "react";
import { useTranslation } from "react-i18next";
import { getKeyName, formatKeyCombination } from "../../lib/utils/keyboard";
import { ResetButton } from "../ui/ResetButton";
import { SettingContainer } from "../ui/SettingContainer";
import { useSettings } from "../../hooks/useSettings";
import { useOsType } from "../../hooks/useOsType";
import { commands } from "@/bindings";
import { toast } from "sonner";

interface ShortcutInputProps {
  shortcutId: string;
  allowDisable?: boolean;
}

export const ShortcutInput: React.FC<ShortcutInputProps> = ({
  shortcutId,
  allowDisable = false,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateBinding, resetBinding, isUpdating, isLoading } =
    useSettings();
  const [keyPressed, setKeyPressed] = useState<string[]>([]);
  const [recordedKeys, setRecordedKeys] = useState<string[]>([]);
  const [isRecording, setIsRecording] = useState(false);
  const [originalBinding, setOriginalBinding] = useState<string>("");
  const recordingRef = useRef<HTMLDivElement>(null);
  const osType = useOsType();

  const bindings = getSetting("bindings") || {};

  const stopRecording = () => {
    setIsRecording(false);
    setKeyPressed([]);
    setRecordedKeys([]);
    setOriginalBinding("");
  };

  useEffect(() => {
    // Only add event listeners while recording
    if (!isRecording) return;

    let cleanup = false;

    // Cancels recording and restores the shortcut it started from.
    const cancelRecording = async () => {
      if (originalBinding) {
        try {
          await updateBinding(shortcutId, originalBinding);
        } catch (error) {
          console.error("Failed to restore original binding:", error);
          toast.error(t("settings.general.shortcut.errors.restore"));
        }
      } else {
        await commands.resumeBinding(shortcutId).catch(console.error);
      }
      stopRecording();
    };

    // Keyboard event listeners
    const handleKeyDown = async (e: KeyboardEvent) => {
      if (cleanup) return;
      if (e.repeat) return; // ignore auto-repeat
      if (
        e.key === "Escape" &&
        !e.ctrlKey &&
        !e.shiftKey &&
        !e.altKey &&
        !e.metaKey &&
        keyPressed.length === 0
      ) {
        await cancelRecording();
        return;
      }
      e.preventDefault();

      const key = getKeyName(e, osType);

      if (!keyPressed.includes(key)) {
        setKeyPressed((prev) => [...prev, key]);
        // Also add to recorded keys if not already there
        if (!recordedKeys.includes(key)) {
          setRecordedKeys((prev) => [...prev, key]);
        }
      }
    };

    const handleKeyUp = async (e: KeyboardEvent) => {
      if (cleanup) return;
      e.preventDefault();

      const key = getKeyName(e, osType);

      // Remove from currently pressed keys
      setKeyPressed((prev) => prev.filter((k) => k !== key));

      // If no keys are pressed anymore, commit the shortcut
      const updatedKeyPressed = keyPressed.filter((k) => k !== key);
      if (updatedKeyPressed.length === 0 && recordedKeys.length > 0) {
        // Create the shortcut string from all recorded keys
        // Sort keys so modifiers come first, then the main key
        const modifiers = [
          "ctrl",
          "control",
          "shift",
          "alt",
          "option",
          "meta",
          "command",
          "cmd",
          "super",
          "win",
          "windows",
        ];
        const sortedKeys = [...recordedKeys].sort((a, b) => {
          const aIsModifier = modifiers.includes(a.toLowerCase());
          const bIsModifier = modifiers.includes(b.toLowerCase());
          if (aIsModifier && !bIsModifier) return -1;
          if (!aIsModifier && bIsModifier) return 1;
          return 0;
        });
        const newShortcut = sortedKeys.join("+");

        try {
          await updateBinding(shortcutId, newShortcut);
        } catch (error) {
          console.error("Failed to change binding:", error);
          toast.error(
            t("settings.general.shortcut.errors.set", {
              error: String(error),
            }),
          );

          // Reset to original binding on error
          if (originalBinding) {
            try {
              await updateBinding(shortcutId, originalBinding);
            } catch (resetError) {
              console.error("Failed to reset binding:", resetError);
              toast.error(t("settings.general.shortcut.errors.reset"));
            }
          }
        }
        stopRecording();
      }
    };

    // Clicking outside cancels recording.
    const handleClickOutside = async (e: MouseEvent) => {
      if (cleanup) return;
      const element = recordingRef.current;
      if (element && !element.contains(e.target as Node)) {
        await cancelRecording();
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    window.addEventListener("keyup", handleKeyUp);
    window.addEventListener("click", handleClickOutside);

    return () => {
      cleanup = true;
      window.removeEventListener("keydown", handleKeyDown);
      window.removeEventListener("keyup", handleKeyUp);
      window.removeEventListener("click", handleClickOutside);
    };
  }, [
    keyPressed,
    recordedKeys,
    isRecording,
    shortcutId,
    originalBinding,
    updateBinding,
    osType,
  ]);

  // Start recording a new shortcut
  const startRecording = async () => {
    if (isRecording) return;

    // Suspend current binding to avoid firing while recording
    await commands.suspendBinding(shortcutId).catch(console.error);

    // Store the original binding to restore if canceled
    setOriginalBinding(bindings[shortcutId]?.current_binding || "");
    setIsRecording(true);
    setKeyPressed([]);
    setRecordedKeys([]);
  };

  // Format the current shortcut keys being recorded
  const formatCurrentKeys = (): string => {
    if (recordedKeys.length === 0)
      return t("settings.general.shortcut.pressKeys");

    // Use the same formatting as the display to ensure consistency
    return formatKeyCombination(recordedKeys.join("+"));
  };

  // Settings loading always adds missing default bindings, so `binding` only
  // stays undefined until settings have loaded.
  const binding = bindings[shortcutId];
  if (isLoading || !binding) return null;

  // Get translated name and description for the binding
  const translatedName = t(
    `settings.general.shortcut.bindings.${shortcutId}.name`,
    binding.name,
  );
  const translatedDescription = t(
    `settings.general.shortcut.bindings.${shortcutId}.description`,
    binding.description,
  );

  const isShortcutDisabled =
    allowDisable && binding.current_binding === "disabled";

  const handleToggleEnable = async () => {
    if (isShortcutDisabled) {
      await resetBinding(shortcutId);
    } else {
      await updateBinding(shortcutId, "disabled");
    }
  };

  return (
    <SettingContainer
      title={translatedName}
      description={translatedDescription}
      className={allowDisable ? "min-h-[46px]" : undefined}
    >
      <div className="flex items-center space-x-2 min-h-7">
        {!isShortcutDisabled && (
          <div className="flex items-center space-x-1">
            {isRecording ? (
              <div
                ref={recordingRef}
                className="px-2 py-1 text-sm font-semibold border border-logo-primary bg-logo-primary/30 rounded-md"
              >
                {formatCurrentKeys()}
              </div>
            ) : (
              <div
                className="px-2 py-1 text-sm font-semibold bg-mid-gray/10 border border-mid-gray/80 hover:bg-logo-primary/10 rounded-md cursor-pointer hover:border-logo-primary"
                onClick={startRecording}
              >
                {formatKeyCombination(binding.current_binding)}
              </div>
            )}
            <ResetButton
              onClick={() => resetBinding(shortcutId)}
              disabled={isUpdating(`binding_${shortcutId}`)}
            />
          </div>
        )}
        {allowDisable && (
          <label
            className={`inline-flex items-center ${isUpdating(`binding_${shortcutId}`) ? "cursor-not-allowed" : "cursor-pointer"}`}
          >
            <input
              type="checkbox"
              className="sr-only peer"
              checked={!isShortcutDisabled}
              disabled={isUpdating(`binding_${shortcutId}`)}
              onChange={handleToggleEnable}
            />
            <div className="relative w-11 h-6 bg-mid-gray/20 peer-focus:outline-none rounded-full peer peer-checked:after:translate-x-full peer-checked:after:border-white after:content-[''] after:absolute after:top-[2px] after:start-[2px] after:bg-white after:border-gray-300 after:border after:rounded-full after:h-5 after:w-5 after:transition-all peer-checked:bg-background-ui peer-disabled:opacity-50" />
          </label>
        )}
      </div>
    </SettingContainer>
  );
};
