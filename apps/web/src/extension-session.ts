import {useCallback,useEffect,useRef,useState} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {confirm,notify} from '../../../sdk/plugin/ui.js';
import {gateExtension,nativeInvoke,readPlugins,type PluginRow} from './native';
import {extensionsSettled} from './extension-loading';

import {reportUpdateBoot} from './updates';

interface SafetyState {safeMode:boolean;forced:boolean;trusted:boolean;automatic:boolean;context:string;starting:boolean;activating:boolean}
const heartbeat=(context:string,stage:'shell'|'active')=>nativeInvoke<SafetyState>('platform.safety.heartbeat',{context,stage});

export function useExtensionSession(workspace:string|undefined,locale:'zh'|'en',prepareClose:()=>Promise<boolean>) {
 const [safety,setSafety]=useState<SafetyState>(),[catalog,setCatalog]=useState<PluginRow[]>(),[failed,setFailed]=useState(false);
 const [attempt,setAttempt]=useState(0),[changing,setChanging]=useState(false);
 const generation=useRef(0),closing=useRef(false),canRestart=useRef(prepareClose);
 canRestart.current=prepareClose;
 const refresh=useCallback(async()=>{
  const current=++generation.current;
  const rows=await readPlugins();
  if(current===generation.current)setCatalog(rows);
 },[]);
 useEffect(()=>{
  if(!workspace)return;
  let current=true,frame=0;
  const start=async()=>{
   const initial=await nativeInvoke<SafetyState>('platform.safety.read',{});
   if(!current)return;
   if(!initial.context||typeof initial.safeMode!=='boolean')throw Error('invalid_safety_state');
   if(initial.safeMode)reportUpdateBoot(initial);
   setSafety(initial);
   const state=await heartbeat(initial.context,'shell');
   if(!current)return;
   if(!state.context||typeof state.safeMode!=='boolean')throw Error('invalid_safety_state');
   setSafety(state);
   await refresh();
   if(current)performance.mark('reeflat:catalog-read');
  };
  frame=requestAnimationFrame(()=>{frame=requestAnimationFrame(()=>void start().catch(()=>{if(current)setFailed(true);}));});
  return()=>{current=false;generation.current++;cancelAnimationFrame(frame);};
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
    const state=await heartbeat(safety.context,'active');
    if(current&&state.context===safety.context){
     reportUpdateBoot(state);
     if(state.trusted!==safety.trusted){await refresh();if(current)setSafety(state);}
    }
    if(current&&(state.context!==safety.context||state.safeMode!==safety.safeMode)&&!closing.current&&await canRestart.current())location.reload();
   }catch{}finally{sending=false;}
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
   if(!await confirm({label,message:translate(locale,safeMode?'extension.confirmEnter':'extension.confirmExit'),confirmLabel:label,cancelLabel:translate(locale,'settings.cancel')})||!await prepareClose())return;
   await nativeInvoke('platform.safety.change',{context:safety.context,safeMode});
   location.reload();
  }catch{notify(translate(locale,'extension.changeFailed'),{tone:'error'});}
  finally{closing.current=false;setChanging(false);}
 };
 const records=safety?.safeMode&&catalog?catalog.map(row=>row.registered?{...row,registered:false}:row):catalog??[];
 return {safety,records,ready,failed,changing,refresh,change,retry:()=>{setFailed(false);setAttempt(value=>value+1);}};
}
