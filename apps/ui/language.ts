import english from "./messages/en.json";
import chinese from "./messages/zh.json";

export type Language = "zh" | "en";
export type LanguagePreference = "system" | Language;
export type MessageKey = keyof typeof english;
export const locales = { zh: "zh-CN", en: "en" } as const;

export function preferredLanguage(preference: LanguagePreference, candidates: readonly string[]): Language {
  if (preference !== "system") return preference;
  for (const candidate of candidates) {
    if (/^zh(?:-|$)/i.test(candidate)) return "zh";
    if (/^en(?:-|$)/i.test(candidate)) return "en";
  }
  return "zh";
}

export function translate(language: Language, key: string, substitutions?: readonly (string | number)[]): string {
  const catalog: Readonly<Record<string, string>> = language === "zh" ? chinese : english;
  const fallback: Readonly<Record<string, string>> = english;
  const phrase = Object.hasOwn(catalog, key) ? catalog[key] : Object.hasOwn(fallback, key) ? fallback[key] : key;
  return substitutions ? phrase.replace(/\{(\d+)\}/g, (marker: string, position: string) =>
    Number(position) in substitutions ? String(substitutions[Number(position)]) : marker) : phrase;
}
