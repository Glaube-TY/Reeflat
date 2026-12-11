export type Language = 'zh' | 'en';
export type TranslatorFor<Key extends string> = (key: Key, parameters?: readonly unknown[]) => string;
export const languages: Readonly<Record<Language, string>>;
export function resolveLanguage(locale?: string | boolean | null): Language;
export function createMessages<Key extends string>(
 english: Readonly<Record<Key, string>>,
 chinese: Readonly<Record<NoInfer<Key>, string>>,
): {
 translate(locale: string | boolean | null | undefined, key: Key, parameters?: readonly unknown[]): string;
 localizedLabels(key: Key, parameters?: readonly unknown[]): {zh: string; en: string};
};
