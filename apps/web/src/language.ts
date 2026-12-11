import {useSyncExternalStore} from 'react';
import {languages,languagePreference,resolvePreferredLanguage,translate,type ApplicationLanguage,type Language,type LanguagePreference} from '../../../packages/i18n/messages.mts';
import {notify} from '../../../sdk/plugin/ui.js';
import {mobileApplicationLanguage,mobileHost} from './mobile';

const preferenceKey='reeflat.language';
const updates=new EventTarget();
let current:ApplicationLanguage={preference:'system',resolved:'zh'};
let nativeInitialization:Promise<void>|undefined,revision=0;
export const languageOptions=(locale:Language)=>[
 {value:'system' as const,label:translate(locale,'settings.languageFollowSystem')},
 ...(Object.keys(languages) as Language[]).map(value=>({value,label:translate(value,'language.name')}))
];

function applyLanguage(next:ApplicationLanguage){
 if(current.preference===next.preference&&current.resolved===next.resolved&&document.documentElement.lang===languages[next.resolved])return;
 const resolvedChanged=current.resolved!==next.resolved;
 current=next;
 document.documentElement.lang=languages[next.resolved];
 if(resolvedChanged)void window.reeflat?.views?.presentation({language:next.resolved}).catch(()=>{});
 updates.dispatchEvent(new Event('change'));
}
function subscribe(listener:()=>void){
 updates.addEventListener('change',listener);
 return ()=>updates.removeEventListener('change',listener);
}
export function useLanguage(){return useSyncExternalStore(subscribe,()=>current.resolved);}
export function useLanguagePreference(){return useSyncExternalStore(subscribe,()=>current.preference);}
function reportFailure(){
 notify(translate(current.resolved,'workbench.languageSaveFailed'),{tone:'error',key:'language-save'});
}
function browserPreference(){
 try{const stored=localStorage.getItem(preferenceKey);return languagePreference(stored)?stored:'system';}
 catch{return current.preference;}
}
function applyBrowser(preference:LanguagePreference){
 applyLanguage({preference,resolved:resolvePreferredLanguage(preference,navigator.languages)});
}
async function applyMobile(preference?:LanguagePreference,legacy?:Language){
 const generation=++revision;
 const selected=await mobileApplicationLanguage({preference,legacy});
 if(!languagePreference(selected.preference))throw Error('invalid_language');
 const resolved=resolvePreferredLanguage(selected.preference,selected.languages.split(','));
 if(generation===revision)applyLanguage({preference:selected.preference,resolved});
}

export function setLanguage(preference:LanguagePreference){
 const bridge=window.reeflat?.language;
 if(bridge){
  void bridge.write(preference).then(reply=>{
   if(!reply.ok||!reply.result)throw Error('language_unconfirmed');
  }).catch(reportFailure);
  return;
 }
 if(mobileHost){
  void Promise.resolve(nativeInitialization).then(()=>applyMobile(preference)).catch(reportFailure);
  return;
 }
 try{localStorage.setItem(preferenceKey,preference);}
 catch{reportFailure();return;}
 applyBrowser(preference);
}

export async function initializeLanguage(){
 const bridge=window.reeflat?.language;
 if(bridge){
  let changed=false;
  const stop=bridge.onChange(next=>{changed=true;applyLanguage(next);});
  window.addEventListener('pagehide',stop,{once:true});
  const reply=await bridge.read().catch(()=>undefined);
  if(!changed&&reply?.ok&&reply.result)applyLanguage(reply.result);
  return;
 }
 if(mobileHost){
  nativeInitialization=(async()=>{
   let legacy:Language|undefined;
   try{
    const previous=localStorage.getItem(preferenceKey);
    if(previous==='zh'||previous==='en')legacy=previous;
   }catch{}
   await applyMobile(undefined,legacy);
   if(legacy)try{localStorage.removeItem(preferenceKey);}catch{}
  })().catch(()=>applyBrowser('system'));
  document.addEventListener('visibilitychange',()=>{
   if(!document.hidden)void nativeInitialization!.then(()=>applyMobile()).catch(()=>{});
  });
  await nativeInitialization;
  return;
 }
 const refresh=()=>applyBrowser(browserPreference());
 refresh();
 window.addEventListener('storage',event=>{if(event.key===preferenceKey||event.key===null)refresh();});
 window.addEventListener('languagechange',refresh);
 document.addEventListener('visibilitychange',()=>{if(!document.hidden)refresh();});
}
