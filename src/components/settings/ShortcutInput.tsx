import React, { useEffect, useState } from "react";
import { commands } from "@/bindings";
import { GlobalShortcutInput } from "./GlobalShortcutInput";
import { HandyKeysShortcutInput } from "./HandyKeysShortcutInput";

interface ShortcutInputProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
  shortcutId: string;
  disabled?: boolean;
  allowDisable?: boolean;
}

/**
 * Picks the shortcut input that matches the backend the app started with:
 * "handy_keys" records keys in the backend, "tauri" uses JS keyboard events.
 */
export const ShortcutInput: React.FC<ShortcutInputProps> = (props) => {
  const [implementation, setImplementation] = useState<string | null>(null);

  useEffect(() => {
    commands.getKeyboardImplementation().then(setImplementation);
  }, []);

  if (implementation === null) return null;
  if (implementation === "handy_keys") {
    return <HandyKeysShortcutInput {...props} />;
  }
  return <GlobalShortcutInput {...props} />;
};
