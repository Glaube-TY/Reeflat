import {useCallback,useEffect,useRef,useState} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {confirm,notify} from '../../../sdk/plugin/ui.js';
import {gateExtension,nativeInvoke,readPlugins,type PluginRow} from './native';
import {extensionsSettled} from './extension-loading';

import {startupEvent,startupFailed,type LaunchState} from './startup-host';
import {tauriHost} from './tauri-host';
import {mobileHost} from './mobile';
import {reportUpdateBoot} from './updates';

interface SafetyState extends LaunchState {forced:boolean;trusted:boolean;automatic:boolean;context:string;starting:boolean;activating:boolean}
const heartbeat=({instance,attempt}:LaunchState,stage:'shell'|'active')=>nativeInvoke<SafetyState>('platform.safety.heartbeat',{instance,attempt,stage});

export function useExtensionSession(workspace:string|undefined,locale:'zh'|'en',prepareClose:()=>Promise<boolean>) {
 const [safety,setSafety]=useState<SafetyState>(),[catalog,setCatalog]=useState<PluginRow[]>(),[failed,setFailed]=useState(false);
 const [attempt,setAttempt]=useState(0),[changing,setChanging]=useState(false);
 const generation=useRef(0),closing=useRef(false);
 const refresh=useCallback(async()=>{
  const current=++generation.current;
  const rows=await readPlugins();
  if(current===generation.current)setCatalog(rows);
 },[]);
 useEffect(()=>{
  if(!workspace)return;
  let current=true;
  const start=async()=>{
   const initial=await nativeInvoke<SafetyState>('platform.safety.read',{});
   if(!current)return;
   if(!initial.context||typeof initial.safeMode!=='boolean')throw Error('invalid_safety_state');
   if(initial.safeMode)reportUpdateBoot(initial);
   setSafety(initial);
   await startupEvent('stage',initial);
   let state=await heartbeat(initial,'shell');
   while(current&&state.stage!=='ready'){
    await startupEvent('stage',state);
    if(state.stage==='failed'||state.instance!==initial.instance)throw Error('startup_failed');
    await new Promise(resolve=>setTimeout(resolve,250));
    state=await nativeInvoke<SafetyState>('platform.safety.read',{});
   }
   if(!current)return;
   if(!state.context||typeof state.safeMode!=='boolean')throw Error('invalid_safety_state');
   setSafety(state);
   await refresh();
   if(current)performance.mark('reeflat:catalog-read');
  };
  void start().catch(()=>{if(current){setFailed(true);startupFailed();}});
  return()=>{current=false;generation.current++;};
 },[workspace,attempt,refresh]);
 const ready=!!safety&&!!catalog;
 useEffect(()=>{
  if(!ready||!safety)return;
  let current=true,sending=false;
  const isolate=()=>setCatalog(rows=>rows?.map(gateExtension));
  const invalidate=()=>void refresh().catch(()=>{});
  const pulse=async()=>{
   if(sending||document.hidden||!extensionsSettled())return;
   sending=true;
   try{
    const state=await heartbeat(safety,'active');
    if(current&&state.context===safety.context){
     reportUpdateBoot(state);
     if(state.trusted!==safety.trusted){await refresh();if(current)setSafety(state);}
    }
   }catch(cause){if(current&&!tauriHost&&!mobileHost&&(cause as {code?:string})?.code!=='unauthorized')startupFailed();}finally{sending=false;}
  };
  const timer=window.setInterval(()=>void pulse(),2000);
  window.addEventListener('reeflat-isolated',isolate);
  window.addEventListener('reeflat-catalog-invalidated',invalidate);
  return()=>{current=false;clearInterval(timer);window.removeEventListener('reeflat-isolated',isolate);window.removeEventListener('reeflat-catalog-invalidated',invalidate);};
 },[ready,safety,refresh]);
 const change=async()=>{
  if(!safety||closing.current)return;
  closing.current=true;setChanging(true);
  try{
   const safeMode=!safety.safeMode,label=translate(locale,safeMode?'extension.enter':'extension.exit');
   if(!await confirm({label,message:translate(locale,safeMode?'extension.confirmEnter':'extension.confirmExit'),confirmLabel:label,cancelLabel:translate(locale,'settings.cancel')})||!tauriHost&&!await prepareClose())return;
   await startupEvent(safeMode?'safe':'restart',safety);
  }catch{notify(translate(locale,'extension.changeFailed'),{tone:'error'});}
  finally{closing.current=false;setChanging(false);}
 };
 const records=catalog??[];
 return {safety,records,ready,failed,changing,refresh,change,retry:()=>{setFailed(false);setAttempt(value=>value+1);}};
}
