/** A language's display name, e.g. "zh-Hans" -> "Simplified Chinese". */
export function languageName(code: string, locale: string): string {
  try {
    return (
      new Intl.DisplayNames([locale], { type: "language" }).of(code) ?? code
    );
  } catch {
    return code; // Not a valid language tag
  }
}
