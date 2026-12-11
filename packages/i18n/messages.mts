import english from './en.json' with {type: 'json'};
import chinese from './zh.json' with {type: 'json'};
import {createMessages} from '../../sdk/plugin/i18n.mjs';
import type {Language} from '../../sdk/plugin/i18n.mjs';

export {languages, resolveLanguage, type Language} from '../../sdk/plugin/i18n.mjs';
export type LanguagePreference = 'system' | 'zh' | 'en';
export interface ApplicationLanguage {preference:LanguagePreference;resolved:Language}
export function languagePreference(value:unknown):value is LanguagePreference {
 return value==='system'||value==='zh'||value==='en';
}
export function resolvePreferredLanguage(preference:LanguagePreference,preferred:readonly string[]):Language {
 if(preference!=='system')return preference;
 for(const locale of preferred){
  if(/^zh(?:-|$)/i.test(locale))return 'zh';
  if(/^en(?:-|$)/i.test(locale))return 'en';
 }
 return 'zh';
}

export type MessageKey = keyof typeof english;
export const {translate} = createMessages(english, chinese);
