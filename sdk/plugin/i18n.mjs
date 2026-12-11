export const languages = {zh: 'zh-CN', en: 'en'};

export function resolveLanguage(locale) {
 const value = locale ?? globalThis.document?.documentElement.lang;
 return value === false || typeof value === 'string' && /^en(?:-|$)/i.test(value) ? 'en' : 'zh';
}

export function createMessages(english, chinese) {
 const messages = {zh: chinese, en: english};
 function translate(locale, key, parameters) {
  const catalog = messages[resolveLanguage(locale)];
  const phrase = Object.hasOwn(catalog,key) ? catalog[key] : Object.hasOwn(english,key) ? english[key] : String(key);
  return parameters ? phrase.replace(/\{(\d+)\}/g, (placeholder, index) => index in parameters ? String(parameters[index]) : placeholder) : phrase;
 }
 function localizedLabels(key, parameters) {
  return {zh: translate('zh', key, parameters), en: translate('en', key, parameters)};
 }
 return {translate, localizedLabels};
}
