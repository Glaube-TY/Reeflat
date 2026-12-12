import {Capacitor,registerPlugin} from '@capacitor/core';
import type {Language,LanguagePreference} from '../../../packages/i18n/messages.mts';
import {layerState} from '../../../sdk/plugin/ui.js';
import type {ApplicationUpdate,NetworkDiagnostic,NetworkProxyMode,Reply,NotificationPolicy,ReleaseChannel} from './native';
import {initializeAppearanceMode,type AppearanceMode} from './appearance-mode';
import {freezeWindowInput} from './overlays';

export const mobileHost=Capacitor.isNativePlatform()&&Capacitor.getPlatform()==='android';
// Keep the chosen shell through rotation so its visited components and drafts stay mounted.
export const mobileShell=mobileHost||!window.reeflat&&matchMedia('(pointer: coarse)').matches&&Math.min(screen.width,screen.height)<=600;
const bridge=registerPlugin<{
 invoke(input:{request:string}):Promise<{response:string}>;
 state():Promise<{response:string}>;
 applicationLanguage(input:{preference?:LanguagePreference;legacy?:Language}):Promise<{preference:LanguagePreference;languages:string}>;
 applicationAppearanceMode(input:{mode?:AppearanceMode}):Promise<{mode:AppearanceMode}>;
 applicationNetworkProxyMode(input:{mode?:NetworkProxyMode}):Promise<{mode:NetworkProxyMode}>;
 applicationNotifications(input?:Partial<Pick<NotificationPolicy,'state'|'enabled'|'showPreview'>>):Promise<NotificationPolicy>;
 requestNotificationPermission():Promise<{permissionState:string}>;
 openNotificationSettings():Promise<void>;
 openExactAlarmSettings():Promise<void>;
 addListener(event:'notificationsChanged'|'notificationActivate',handler:(value:{token:string})=>void):Promise<{remove():Promise<void>}>;
 applicationDiagnostics():Promise<{system:string;version?:string;kernelVersion?:string;webViewPackage?:string;webViewVersion?:string;network?:NetworkDiagnostic}>;
 applicationUpdate(input:{action:'check'|'download'|'install';channel:ReleaseChannel;version?:string}):Promise<ApplicationUpdate>;
 copyApplicationDiagnostics(input:{text:string}):Promise<void>;
 setSurfaceBackground(input:{rgb:number}):Promise<void>;
 finish():Promise<void>;
 openLink(input:{uri:string}):Promise<void>;
 saveSyncDifference(input:{id:string}):Promise<{saved:boolean}>;
 saveAttachment(input:{name:string;contentBase64:string}):Promise<{saved:boolean}>;
 renderDocument(input:{document:string}):Promise<{id:string;url:string}>;
 releaseDocument(input:{id:string}):Promise<void>;
}>('Reeflat');
export const appearanceModeReady=Promise.resolve().then(()=>initializeAppearanceMode(mobileHost?async mode=>(await bridge.applicationAppearanceMode(mode===undefined?{}:{mode})).mode:undefined));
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
export const setMobileSurfaceBackground=(rgb:number)=>bridge.setSurfaceBackground({rgb});
const decode=<T>(value:{response:string}):Reply<T>=>{
 const reply=JSON.parse(value.response) as Reply<T>;
 if(!reply||typeof reply.ok!=='boolean')throw Error('unknown');
 return reply;
};
const surfaceCalls=new Map<string,Set<Promise<unknown>>>();
export async function waitForMobileViewIdle(surfaceId:string){while(surfaceCalls.get(surfaceId)?.size)await Promise.allSettled([...surfaceCalls.get(surfaceId)!]);}
export async function mobileInvoke<T>(operationId:string,input:unknown):Promise<Reply<T>>{
 const surfaceId=input&&typeof input==='object'&&'surfaceId' in input&&typeof input.surfaceId==='string'?input.surfaceId:undefined;
 const work=bridge.invoke({request:JSON.stringify({format:1,id:crypto.randomUUID(),operationId,input})}).then(decode<T>);
 if(surfaceId){let calls=surfaceCalls.get(surfaceId);if(!calls){calls=new Set();surfaceCalls.set(surfaceId,calls);}calls.add(work);}
 try{return await work;}
 finally{if(surfaceId){const calls=surfaceCalls.get(surfaceId);calls?.delete(work);if(!calls?.size)surfaceCalls.delete(surfaceId);}}
}
let beforeClose:(()=>Promise<boolean>)|undefined,closing=false;
export const mobileLifecycle={onClose(handler:()=>Promise<boolean>){beforeClose=handler;return()=>{if(beforeClose===handler)beforeClose=undefined;};}};
export const prepareInlineDeparture=()=>Promise.resolve().then(()=>beforeClose?.()??true);
export async function mobileApplicationUpdate(action:'check'|'download'|'install',channel:ReleaseChannel,version?:string){
 if(action!=='install')return bridge.applicationUpdate({action,channel,version});
 const resume=freezeWindowInput();
 try{
  if(!await prepareInlineDeparture())throw Error('update_drafts_pending');
  return await bridge.applicationUpdate({action,channel,version});
 }finally{resume();}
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
const bars=registerPlugin<{setStyle(input:{style:'LIGHT'|'DARK'}):Promise<void>}>('SystemBars');
let barStyle='';
function updateBars(){
 const scheme=getComputedStyle(document.documentElement).colorScheme;
 const style=scheme==='dark'||scheme!=='light'&&matchMedia('(prefers-color-scheme:dark)').matches?'DARK':'LIGHT';
 if(style!==barStyle){barStyle=style;void bars.setStyle({style}).catch(()=>{barStyle='';});}
}
if(mobileHost){
 document.documentElement.dataset.rfHost='mobile';
 new MutationObserver(updateBars).observe(document.documentElement,{attributes:true,attributeFilter:['data-rf-mode']});
 matchMedia('(prefers-color-scheme:dark)').addEventListener('change',updateBars);
 window.addEventListener('reeflat-appearance',updateBars);updateBars();
 window.addEventListener('reeflat-back',()=>{
  if(layerState().count){window.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));return;}
  const back=new Event('reeflat-navigate-back',{cancelable:true});window.dispatchEvent(back);if(back.defaultPrevented)return;
  if(closing)return;
  closing=true;
  void prepareInlineDeparture().then(ok=>{if(ok)return bridge.finish();}).catch(()=>{}).finally(()=>{closing=false;});
 });
}
