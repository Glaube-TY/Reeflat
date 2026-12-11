import {useSyncExternalStore} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {notify} from '../../../sdk/plugin/ui.js';

export type AppearanceMode='system'|'light'|'dark';
type NativeMode=(mode?:AppearanceMode)=>Promise<AppearanceMode>;
const key='reeflat.appearanceMode';
const changes=new EventTarget();
let mode:AppearanceMode='system';
let android:NativeMode|undefined,revision=0;
const validMode=(value:unknown):value is AppearanceMode=>value==='system'||value==='light'||value==='dark';

function applyMode(value:AppearanceMode){
 const changed=mode!==value;
 mode=value;
 document.documentElement.dataset.rfMode=value;
 if(changed)changes.dispatchEvent(new Event('change'));
}

function browserMode(){
 try{
  const saved=localStorage.getItem(key);
  return validMode(saved)?saved:'system';
 }catch{return mode;}
}

function subscribe(onChange:()=>void){
 changes.addEventListener('change',onChange);
 return ()=>changes.removeEventListener('change',onChange);
}
export function useAppearanceMode(){return useSyncExternalStore(subscribe,()=>mode);}

function saveFailed(){
 notify(translate(undefined,'settings.appearanceSaveFailed'),{tone:'error',key:'appearance-save'});
}

export async function initializeAppearanceMode(nativeMode?:NativeMode){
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
  const selected=await android().catch(()=>undefined);
  if(initial===revision&&validMode(selected))applyMode(selected);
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
  void android(value).then(selected=>{
   if(selected!==value){saveFailed();return;}
   if(request===revision)applyMode(selected);
  }).catch(saveFailed);
  return;
 }
 try{localStorage.setItem(key,value);}catch{saveFailed();return;}
 applyMode(value);
}
