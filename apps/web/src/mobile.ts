import {newReeflatId} from '@reeflat/contracts';
import {Capacitor,registerPlugin} from '@capacitor/core';
import {translate,type Language,type LanguagePreference} from '../../../packages/i18n/messages.mts';
import {layerState,notify} from '../../../sdk/plugin/ui.js';
import type {ApplicationUpdate,NetworkDiagnostic,NetworkProxyMode,Reply,NotificationPolicy,UpdateRequest} from './native';
import {initializeAppearanceMode,type AndroidAppearance} from './appearance-mode';
import {freezeWindowInput} from './overlays';

export const mobileHost=Capacitor.isNativePlatform()&&Capacitor.getPlatform()==='android';
// Keep the chosen shell through rotation so its visited components and drafts stay mounted.
export const mobileShell=mobileHost||!window.reeflat&&matchMedia('(pointer: coarse)').matches&&Math.min(screen.width,screen.height)<=600;
const bridge=registerPlugin<AndroidAppearance&{
 cancel(input:{id:string}):Promise<void>;
 invoke(input:{request:string}):Promise<{response:string}>;
 state():Promise<{response:string}>;
 applicationLanguage(input:{preference?:LanguagePreference;legacy?:Language}):Promise<{preference:LanguagePreference;languages:string}>;
 applicationNetworkProxyMode(input:{mode?:NetworkProxyMode}):Promise<{mode:NetworkProxyMode}>;
 applicationNotifications(input?:Partial<Pick<NotificationPolicy,'state'|'enabled'|'showPreview'>>):Promise<NotificationPolicy>;
 requestNotificationPermission():Promise<{permissionState:string}>;
 openNotificationSettings():Promise<void>;
 openExactAlarmSettings():Promise<void>;
 addListener(event:'notificationsChanged'|'notificationActivate',handler:(value:{token:string})=>void):Promise<{remove():Promise<void>}>;
 applicationDiagnostics():Promise<{system:string;version?:string;kernelVersion?:string;webViewPackage?:string;webViewVersion?:string;network?:NetworkDiagnostic}>;
 addListener(event:'updatesChanged',handler:(value:ApplicationUpdate)=>void):Promise<{remove():Promise<void>}>;
 applicationUpdate(input:UpdateRequest|(Omit<UpdateRequest,'action'>&{action:'preflight'})):Promise<ApplicationUpdate>;
 updateLogs():Promise<{text:string}>;
 copyApplicationDiagnostics(input:{text:string}):Promise<void>;
 setSurfaceAppearance(input:{rgb:number;light:boolean}):Promise<void>;
 finish():Promise<void>;
 backgroundTask():Promise<void>;
 startupState():Promise<{phase:string}>;
 startupEvent(input:{action:string;instance:string;attempt:string;stage:string}):Promise<void>;
 retryStartup():Promise<{phase:string}>;
 notificationReceived(input:{token:string}):Promise<void>;
 notificationSourcesReady():Promise<void>;
 openLink(input:{uri:string}):Promise<void>;
 saveSyncDifference(input:{id:string}):Promise<{saved:boolean}>;
 saveAttachment(input:{name:string;contentBase64:string}):Promise<{saved:boolean}>;
 renderDocument(input:{document:string}):Promise<{id:string;url:string}>;
 releaseDocument(input:{id:string}):Promise<void>;
}>('Reeflat');
export const appearanceModeReady=Promise.resolve().then(()=>initializeAppearanceMode(mobileHost?bridge:undefined));
export const mobileStartupEvent=(action:string,instance:string,attempt:string,stage:string)=>bridge.startupEvent({action,instance,attempt,stage});
export const mobileStartupState=()=>bridge.startupState();
export const retryMobileStartup=()=>bridge.retryStartup();
export const exitMobileStartup=()=>bridge.finish();
export const mobileNotificationSourcesReady=()=>bridge.notificationSourcesReady();
export const mobileNetworkProxyMode=(mode?:NetworkProxyMode)=>bridge.applicationNetworkProxyMode(mode?{mode}:{});
export const mobileApplicationLanguage=(input:{preference?:LanguagePreference;legacy?:Language})=>bridge.applicationLanguage(input);
export const readMobileNotificationPolicy=async()=>({ok:true,result:await bridge.applicationNotifications({})});
export const writeMobileNotificationPolicy=async(input:Pick<NotificationPolicy,'state'|'enabled'|'showPreview'>)=>({ok:true,result:await bridge.applicationNotifications(input)});
function listenForMobileNotification(event:'notificationsChanged'|'notificationActivate',handler:(value:{token:string})=>void){
 let active=true,remove:(()=>Promise<void>)|undefined;
 void bridge.addListener(event,value=>{if(active)handler(value);}).then(listener=>{
  if(active)remove=()=>listener.remove();else void listener.remove();
 }).catch(()=>{});
 return()=>{active=false;void remove?.();};
}
export const onMobileNotificationChange=(handler:()=>void)=>listenForMobileNotification('notificationsChanged',handler);
export const onMobileNotificationActivate=(handler:(token:string)=>void)=>listenForMobileNotification('notificationActivate',value=>handler(value.token));
export const requestMobileNotificationPermission=()=>bridge.requestNotificationPermission();
export const openMobileNotificationSettings=()=>bridge.openNotificationSettings();
export const openMobileExactAlarmSettings=()=>bridge.openExactAlarmSettings();
export const mobileApplicationDiagnostics=()=>bridge.applicationDiagnostics();
export async function copyMobileApplicationDiagnostics(text:string){
 if(!mobileHost||!navigator.userActivation.isActive||!text||text.length>4096)throw Error('clipboard_unavailable');
 await bridge.copyApplicationDiagnostics({text});
}
export const setMobileSurfaceAppearance=(rgb:number,light:boolean)=>bridge.setSurfaceAppearance({rgb,light});
const decode=<T>(value:{response:string}):Reply<T>=>{
 const reply=JSON.parse(value.response) as Reply<T>;
 if(!reply||typeof reply.ok!=='boolean')throw Error('unknown');
 return reply;
};
const surfaceCalls=new Map<string,Set<Promise<unknown>>>();
export async function waitForMobileViewIdle(surfaceId:string){while(surfaceCalls.get(surfaceId)?.size)await Promise.allSettled([...surfaceCalls.get(surfaceId)!]);}
export async function mobileInvoke<T>(operationId:string,input:unknown,signal?:AbortSignal):Promise<Reply<T>>{
 const id=operationId==='platform.search.query'?newReeflatId():crypto.randomUUID();
 const abort=operationId==='platform.search.query'?signal:undefined;
 if(abort?.aborted)return {ok:false,code:'cancelled'};
 const cancel=()=>{void bridge.cancel({id}).catch(()=>{});};
 const surfaceId=input&&typeof input==='object'&&'surfaceId' in input&&typeof input.surfaceId==='string'?input.surfaceId:undefined;
 const work=bridge.invoke({request:JSON.stringify({format:1,id,operationId,input})}).then(decode<T>);
 abort?.addEventListener('abort',cancel,{once:true});
 if(surfaceId){let calls=surfaceCalls.get(surfaceId);if(!calls){calls=new Set();surfaceCalls.set(surfaceId,calls);}calls.add(work);}
 try{
  const reply=await work;
  if(operationId==='platform.notifications.open'&&input&&typeof input==='object'&&'token' in input&&typeof input.token==='string'){
   void bridge.notificationReceived({token:input.token}).catch(()=>console.warn('notification_receipt_unavailable'));
  }
  return reply;
 }
 finally{abort?.removeEventListener('abort',cancel);if(surfaceId){const calls=surfaceCalls.get(surfaceId);calls?.delete(work);if(!calls?.size)surfaceCalls.delete(surfaceId);}}
}
let beforeClose:(()=>Promise<boolean>)|undefined,closing=false,composing=false;
export const mobileLifecycle={onClose(handler:()=>Promise<boolean>){beforeClose=handler;return()=>{if(beforeClose===handler)beforeClose=undefined;};}};
export async function prepareInlineDeparture(){
 if(mobileHost&&(composing||surfaceCalls.size))return false;
 const allowed=await (beforeClose?.()??!mobileHost);
 return allowed&&(!mobileHost||!composing&&!surfaceCalls.size);
}
export const mobileUpdateLogs=()=>bridge.updateLogs();
export const onMobileUpdate=(listener:(state:ApplicationUpdate)=>void)=>bridge.addListener('updatesChanged',listener);
export async function mobileApplicationUpdate(input:UpdateRequest){
 if(input.action!=='install')return bridge.applicationUpdate(input);
 const verified=await bridge.applicationUpdate({...input,action:'preflight'});
 if(verified.phase!=='ready'||verified.code)return verified;
 const resume=freezeWindowInput();
 try{
  if(!await prepareInlineDeparture())throw Error('update_drafts_pending');
  const result=await bridge.applicationUpdate(input);
  if(result.phase==='handoff'||result.phase==='restart_required')return result;
  resume();
  return result;
 }catch(error){resume();throw error;}
}
export async function openMobileLink(uri:string){
 const url=new URL(uri);
 if(!['https:','http:'].includes(url.protocol)||url.username||url.password||!navigator.userActivation.isActive)throw Error('plugin_ui_unavailable');
 await bridge.openLink({uri:url.href});
}
export async function renderMobileDocument(document:string){return bridge.renderDocument({document});}
export async function releaseMobileDocument(id:string){await bridge.releaseDocument({id});}
export async function saveMobileSyncDifference(id:string){
 if(!mobileHost||!navigator.userActivation.isActive)throw Error('plugin_ui_unavailable');
 return (await bridge.saveSyncDifference({id})).saved;
}

export async function saveMobileAttachment(name:string,bytes:Uint8Array){
 if(!mobileHost||!navigator.userActivation.isActive||bytes.length>1024*1024)throw Error('plugin_ui_unavailable');
 const parts:string[]=[];
 for(let offset=0;offset<bytes.length;offset+=8192)parts.push(String.fromCharCode(...bytes.subarray(offset,offset+8192)));
 return (await bridge.saveAttachment({name,contentBase64:btoa(parts.join(''))})).saved;
}
if(mobileHost){
 document.documentElement.dataset.rfHost='mobile';
 document.addEventListener('compositionstart',()=>{composing=true;},true);
 document.addEventListener('compositionend',()=>{composing=false;},true);
 window.addEventListener('reeflat-back',async()=>{
  if(closing)return;
  const warn=(key:'workbench.resolveUnsavedPanelInputFirst'|'workbench.departureFailed'|'workbench.actionUnconfirmedTryAgain')=>notify(translate(document.documentElement.lang.startsWith('en')?'en':'zh',key),{tone:'warning',key:'protected-panel-input'});
  if(composing){warn('workbench.resolveUnsavedPanelInputFirst');return;}
  if(layerState().count){window.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));return;}
  const back=new Event('reeflat-navigate-back',{cancelable:true});window.dispatchEvent(back);if(back.defaultPrevented)return;
  closing=true;
  const resume=freezeWindowInput();
  try{
   if(!await prepareInlineDeparture()){warn(surfaceCalls.size?'workbench.actionUnconfirmedTryAgain':'workbench.resolveUnsavedPanelInputFirst');return;}
   await bridge.backgroundTask();
  }catch{warn('workbench.departureFailed');}
  finally{resume();closing=false;}
 });
}
