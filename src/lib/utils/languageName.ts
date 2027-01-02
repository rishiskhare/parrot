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

/**
 * The offered tag for a language, e.g. "en-US" for "en". Each model has its own
 * tags, and the backend matches them by their primary language too.
 */
export function findLanguage(
  offered: string[],
  code: string,
): string | undefined {
  const primary = (tag: string) => tag.split("-")[0].toLowerCase();
  return (
    offered.find((tag) => tag.toLowerCase() === code.toLowerCase()) ??
    offered.find((tag) => primary(tag) === primary(code))
  );
}
