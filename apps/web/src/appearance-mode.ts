import {useSyncExternalStore} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {notify} from '../../../sdk/plugin/ui.js';

export type AppearanceMode='system'|'light'|'dark';
type SystemMode='light'|'dark';
export type AndroidAppearance={
 applicationAppearanceMode(input:{mode?:AppearanceMode}):Promise<{mode:AppearanceMode;systemMode:SystemMode}>;
 addListener(event:'systemAppearanceChanged',listener:(value:{systemMode:SystemMode})=>void):Promise<{remove():Promise<void>}>;
};
const key='reeflat.appearanceMode';
const changes=new EventTarget();
let appearance:{mode:AppearanceMode;effectiveMode:AppearanceMode}={mode:'system',effectiveMode:'system'};
let android:AndroidAppearance|undefined,systemMode:SystemMode|undefined,revision=0;
const validMode=(value:unknown):value is AppearanceMode=>value==='system'||value==='light'||value==='dark';

function applyMode(mode:AppearanceMode){
 const effectiveMode=mode==='system'&&systemMode?systemMode:mode;
 const root=document.documentElement;
 root.dataset.rfMode=effectiveMode;
 if(android&&effectiveMode!=='system')root.style.setProperty('--rf-color-scheme',effectiveMode);
 if(appearance.mode===mode&&appearance.effectiveMode===effectiveMode)return;
 appearance={mode,effectiveMode};
 changes.dispatchEvent(new Event('change'));
}

function browserMode(){
 try{
  const saved=localStorage.getItem(key);
  return validMode(saved)?saved:'system';
 }catch{return appearance.mode;}
}

function subscribe(onChange:()=>void){
 changes.addEventListener('change',onChange);
 return ()=>changes.removeEventListener('change',onChange);
}
export function useAppearanceMode(){return useSyncExternalStore(subscribe,()=>appearance);}

function saveFailed(){
 notify(translate(undefined,'settings.appearanceSaveFailed'),{tone:'error',key:'appearance-save'});
}

export async function initializeAppearanceMode(nativeMode?:AndroidAppearance){
 const bridge=window.reeflat?.appearance;
 if(bridge){
  let received=false;
  const stop=bridge.onChange(value=>{if(validMode(value)){received=true;applyMode(value);}});
  window.addEventListener('pagehide',stop,{once:true});
  const result=await bridge.read().catch(()=>undefined);
  if(!received&&result?.ok&&validMode(result.result))applyMode(result.result);
  return;
 }
 android=nativeMode;
 if(android){
  const initial=revision;
  void android.addListener('systemAppearanceChanged',({systemMode:next})=>{
   if((next!=='light'&&next!=='dark')||next===systemMode)return;
   systemMode=next;
   if(appearance.mode==='system')applyMode('system');
  }).then(listener=>window.addEventListener('pagehide',event=>{
   if(!event.persisted)void listener.remove();
  })).catch(()=>{});
  const selected=await android.applicationAppearanceMode({}).catch(()=>undefined);
  if(selected?.systemMode==='light'||selected?.systemMode==='dark')systemMode??=selected.systemMode;
  if(initial===revision&&validMode(selected?.mode))applyMode(selected.mode);
  return;
 }
 const refresh=()=>applyMode(browserMode());
 refresh();
 window.addEventListener('storage',event=>{if(event.key===key||event.key===null)refresh();});
 document.addEventListener('visibilitychange',()=>{if(!document.hidden)refresh();});
}

export function setAppearanceMode(value:AppearanceMode){
 const bridge=window.reeflat?.appearance;
 if(bridge){
  void bridge.write(value).then(reply=>{if(!reply.ok||reply.result!==value)saveFailed();}).catch(saveFailed);
  return;
 }
 if(android){
  const request=++revision;
  void android.applicationAppearanceMode({mode:value}).then(selected=>{
   if(selected.mode!==value){saveFailed();return;}
   if(request===revision)applyMode(selected.mode);
  }).catch(saveFailed);
  return;
 }
 try{localStorage.setItem(key,value);}catch{saveFailed();return;}
 applyMode(value);
}
