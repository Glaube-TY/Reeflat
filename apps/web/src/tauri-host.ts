import {newReeflatId} from '@reeflat/contracts';
import {Channel,invoke} from '@tauri-apps/api/core';
import type {AppearanceMode} from './appearance-mode';
import type {NativeDialogState,NativeNotification,NativeView,Reply} from './native';
import {freezeWindowInput} from './overlays';

type DesktopBridge=NonNullable<Window['reeflat']>;
type HostEvent={kind:string;value:unknown};
type Presentation={panel:string|null;x:number;y:number};
type Departure={id:string;tray:boolean};

const windowKey=typeof window!=='undefined'&&window===window.top
 ? (window as Window&{__REEFLAT_TAURI_WINDOW__?:string}).__REEFLAT_TAURI_WINDOW__
 : undefined;
export const tauriHost=typeof windowKey==='string';
const generations=new Map<string,number>();
const listeners=new Map<string,Set<(value:unknown)=>void>>();
let subscription:Promise<void>|undefined;
let closeHandler:(()=>Promise<boolean>)|undefined;
let stopClosing:(()=>void)|undefined;
let pendingDeparture:{id:string;abort:AbortController}|undefined;
let frozenDeparture:{id:string;resume:()=>void}|undefined;
let presentation:()=>Presentation|undefined=()=>undefined;
let composing=false;
let interactive=false;
let announced=false;

if(tauriHost){
 document.addEventListener('compositionstart',()=>{composing=true;},true);
 document.addEventListener('compositionend',()=>{composing=false;},true);
}

export function restoreTauriPresentation(canvas:HTMLElement,select:(panel:string)=>void){
 const saved=(window as Window&{__REEFLAT_TAURI_PRESENTATION__?:Presentation|null}).__REEFLAT_TAURI_PRESENTATION__;
 if(saved?.panel)select(saved.panel);
 if(saved)canvas.scrollTo(saved.x,saved.y);
}

export function tauriWorkbenchReady(capture:()=>Presentation|undefined){
 presentation=capture;
 if(tauriHost&&!interactive){
  interactive=true;
  void events().then(()=>tauriCall('lifecycle.interactive')).catch(()=>{interactive=false;});
 }
}

function whenDepartureIsSafe(signal:AbortSignal){
 const blocked=()=>composing||!!document.querySelector('dialog[open]');
 if(!blocked())return Promise.resolve();
 return new Promise<void>(resolve=>{
  const clear=()=>{
   observer.disconnect();
   document.removeEventListener('compositionend',test,true);
   signal.removeEventListener('abort',clear);
   resolve();
  };
  const test=()=>{if(!blocked())clear();};
  const observer=new MutationObserver(test);
  observer.observe(document.body,{subtree:true,childList:true,attributes:true,attributeFilter:['open']});
  document.addEventListener('compositionend',test,true);
  signal.addEventListener('abort',clear,{once:true});
 });
}

async function prepareDeparture({id,tray}:Departure){
 if(pendingDeparture)return;
 const abort=new AbortController();
 pendingDeparture={id,abort};
 let keepFrozen=false;
 let resume:(()=>void)|undefined;
 try{
  if(tray)await whenDepartureIsSafe(abort.signal);
  if(abort.signal.aborted)return;
  resume=freezeWindowInput();
  const allowed=await Promise.resolve().then(()=>closeHandler?.()??false).catch(()=>false);
  if(!abort.signal.aborted){
   const reply=await tauriCall('lifecycle.closed',{id,allowed,presentation:tray&&allowed?presentation():null});
   keepFrozen=allowed&&reply.ok&&!abort.signal.aborted;
   if(keepFrozen)frozenDeparture={id,resume};
  }
 }finally{
  if(!keepFrozen)resume?.();
  if(pendingDeparture?.id===id)pendingDeparture=undefined;
 }
}

function events(){
 if(!subscription){
  const channel=new Channel<HostEvent>(message=>{
   for(const listener of listeners.get(message.kind)??[])listener(message.value);
  });
  subscription=invoke<void>('host_events',{windowKey,channel}).catch(error=>{subscription=undefined;throw error;});
 }
 return subscription;
}

export const onDesktopUpdate=(listener:(state:import('./native').ApplicationUpdate)=>void)=>listen('updates',listener);
function listen<T>(kind:string,listener:(value:T)=>void){
 let subscribers=listeners.get(kind);
 if(!subscribers){subscribers=new Set();listeners.set(kind,subscribers);}
 const handler=(value:unknown)=>listener(value as T);
 subscribers.add(handler);
 void events().catch(()=>{});
 return ()=>{subscribers.delete(handler);if(!subscribers.size)listeners.delete(kind);};
}

export async function tauriCall<T=unknown>(action:string,input:unknown={}):Promise<Reply<T>>{
 if(!tauriHost)return {ok:false,code:'capability_unavailable'};
 try{return await invoke<Reply<T>>('host_call',{windowKey,action,input});}
 catch{return {ok:false,code:'unknown'};}
}

export async function tauriInvoke<T>(operationId:string,input:unknown,signal?:AbortSignal):Promise<Reply<T>>{
 const abort=operationId==='platform.search.query'?signal:undefined;
 if(abort?.aborted)return {ok:false,code:'cancelled'};
 const id=operationId==='platform.search.query'?newReeflatId():undefined;
 const cancel=()=>{void tauriCall('broker.cancel',{id}).catch(()=>{});};
 const surfaceId=input&&typeof input==='object'&&'surfaceId' in input&&typeof input.surfaceId==='string'?input.surfaceId:undefined;
 const generation=surfaceId?generations.get(surfaceId):undefined;
 const work=tauriCall<T>('broker',{operationId,input,generation,id});
 abort?.addEventListener('abort',cancel,{once:true});
 const reply=await work.finally(()=>abort?.removeEventListener('abort',cancel));
 if(reply.ok&&operationId==='platform.views.open'){
  const view=reply.result as NativeView;
  generations.set(view.surfaceId,view.generation);
 }
 if(surfaceId&&(operationId==='platform.views.close'||reply.code==='view_unavailable'))generations.delete(surfaceId);
 if(reply.ok&&'systemDelivery' in reply&&typeof reply.systemDelivery==='string'){
  if(!(await tauriCall('broker.observed',{delivery:reply.systemDelivery})).ok)return {...reply,ok:false,code:'plugin_outcome_unknown'};
 }
 return reply;
}

export async function renderTauriView(view:NativeView,document:string){
 const reply=await tauriCall<{url:string}>('views.document',{surfaceId:view.surfaceId,generation:view.generation,document});
 if(!reply.ok||!reply.result)throw Error(reply.code??'view_unavailable');
 return reply.result.url;
}

export function listenTauriConfirmations(listener:(confirmations:NativeDialogState['confirmations'])=>void){
 return listen('dialogs.confirmations',listener);
}

export const tauriBridge:Omit<DesktopBridge,'invoke'|'dialogs'|'views'>={
 language:{
  read:()=>tauriCall('language.read'),
  write:preference=>tauriCall('language.write',{preference}),
  onChange:listener=>listen('language',listener)
 },
 appearance:{
  read:()=>tauriCall('appearance.read'),
  write:mode=>tauriCall('appearance.write',{mode}),
  onChange:listener=>listen<AppearanceMode>('appearance',listener)
 },
 application:{
  diagnostics:()=>tauriCall('application.diagnostics'),
  openLogs:()=>tauriCall('application.open-logs')
 },
 windowControls:{
  zoom:()=>tauriCall('window.zoom'),
  configureZoom:input=>tauriCall('window.configure-zoom',input),
  onZoom:listener=>listen('window.zoom',listener),
  loginItem:()=>tauriCall('window.login'),
  configureLoginItem:enabled=>tauriCall('window.configure-login',{enabled}),
  settings:()=>tauriCall('window.settings'),
  configure:input=>tauriCall('window.configure',input),
  state:()=>tauriCall('window.state'),
  action:action=>tauriCall('window.action',{action}),
  drag:()=>tauriCall('window.drag'),
  onState:listener=>listen('window.state',listener)
 },
 notificationPolicy:{
  read:()=>tauriCall('notifications.policy'),
  configure:input=>tauriCall('notifications.configure',input),
  onChange:listener=>listen('notifications.policy',listener)
 },
 notifications:{
  onActivate:listener=>listen('notifications.activate',listener),
  onMessage:listener=>listen<NativeNotification>('notifications.message',listener),
  result:input=>tauriCall('notifications.result',{...input,generation:generations.get(input.surfaceId)})
 },
 fileAccess:{grant:(plugin,write)=>tauriCall('file.grant',{plugin,write})},
 clipboard:{
  writeText:text=>tauriCall('clipboard.text',{text}),
  copyLocalToken:()=>tauriCall('clipboard.local-token')
 },
 localApi:{
  state:()=>tauriCall('api.state'),
  configure:input=>tauriCall('api.configure',input),
  docs:()=>tauriCall('api.docs')
 },
 dataSpaces:{
  state:()=>tauriCall('spaces.state'),
  action:(action,value=null)=>tauriCall('spaces.action',{action,value}),
  onChange:listener=>listen('spaces',listener)
 },
 lifecycle:{onClose(handler){
  closeHandler=handler;
  stopClosing??=(()=>{
   const stopPrepare=listen<Departure>('lifecycle.close',request=>{void prepareDeparture(request);});
   const stopResume=listen<string>('lifecycle.resume',id=>{
    if(pendingDeparture?.id===id)pendingDeparture.abort.abort();
    if(frozenDeparture?.id===id){frozenDeparture.resume();frozenDeparture=undefined;}
   });
   if(!announced){
    announced=true;
    void events().then(()=>tauriCall('lifecycle.ready')).then(reply=>{if(!reply.ok)announced=false;},()=>{announced=false;});
   }
   return ()=>{stopPrepare();stopResume();};
  })();
  return ()=>{if(closeHandler===handler){closeHandler=undefined;stopClosing?.();stopClosing=undefined;}};
 }},
 workbench:{onAction:listener=>listen('workbench.action',listener)}
};
