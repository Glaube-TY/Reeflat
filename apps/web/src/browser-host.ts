import {closeBrowserViews,hostInvoke,type NativeView,type NativeNavigation,type NativeDialogState,type ViewPresentationSettings} from './native';
import type {Reply} from './native';
import {mobileHost,mobileLifecycle,prepareInlineDeparture} from './mobile';
import type {ViewConflictPrompt} from './SyncConflicts';
import type {ConflictResolution} from '../../../sdk/plugin/index.js';
import {listenTauriConfirmations,tauriBridge,tauriCall,tauriHost} from './tauri-host';
import {subscribeEntityChanges} from '../../../sdk/plugin/sync.js';

export const emptyBrowserPresentation:ViewPresentationSettings&{context:string;theme:Record<string,string>}={context:'',language:'zh',theme:{},icons:null};
let presentation=emptyBrowserPresentation;
const presentationListeners=new Set<()=>void>();
export const browserPresentation=()=>presentation;
export function onBrowserPresentation(handler:()=>void){presentationListeners.add(handler);return()=>{presentationListeners.delete(handler);};}
export const browserHost=typeof window!=='undefined'&&!window.reeflat&&!mobileHost&&!tauriHost;
const inlineHost=browserHost||mobileHost||tauriHost;
const hiddenViews=new Set<string>();
const pendingViews=new Map<string,number>();
const waitingForIdle=new Map<string,Set<()=>void>>();
export function waitForInlineViewIdle(surfaceId:string):Promise<void>{
 if(!pendingViews.has(surfaceId))return Promise.resolve();
 return new Promise(resolve=>{
  const callbacks=waitingForIdle.get(surfaceId)??new Set<()=>void>();
  callbacks.add(resolve);
  waitingForIdle.set(surfaceId,callbacks);
 });
}
function releaseViewCalls(surfaceId:string){
 pendingViews.delete(surfaceId);
 waitingForIdle.get(surfaceId)?.forEach(resolve=>resolve());
 waitingForIdle.delete(surfaceId);
}
let refreshView=(surfaceId:string)=>{void surfaceId;};
export let openBrowserConflictDialog: (prompt:ViewConflictPrompt, signal:AbortSignal)=>Promise<ConflictResolution>;
export function setInlineViewActivity(id:string,active:boolean){
 if(!inlineHost)return;
 if(active){hiddenViews.delete(id);refreshView(id);}
 else hiddenViews.add(id);
}
if(inlineHost){
 const views=new Map<string,NativeView>();
 const unconfirmedClosures=new Set<string>();
 async function closeSurface(surfaceId:string){
  const reply=await hostInvoke('platform.views.close',{surfaceId}).catch(():Reply=>({ok:false,code:'service_unavailable'}));
  if(reply.ok||reply.code==='view_unavailable'||reply.code==='forbidden')unconfirmedClosures.delete(surfaceId);
  else if(browserHost)unconfirmedClosures.add(surfaceId);
  return reply;
 }
 const states=new Set<(view:NativeView|{surfaceId:string;state:'closed';reason?:string})=>void>();
 const navigation=new Set<(request:NativeNavigation)=>void>();
 const dialogStates=new Set<(state:NativeDialogState)=>void>();
 const dirtyViews=new Set<string>();
 let checking=false,retiring=false,revision=0,lastDialogs='';
 let viewTimer:number|undefined;
 const dialogs:NativeDialogState={revision:0,items:[],confirmations:[],conflict:null};
 const publishDialogs=()=>{dialogs.revision=++revision;dialogStates.forEach(handler=>handler({...dialogs}));};
 if(tauriHost)listenTauriConfirmations(confirmations=>{dialogs.confirmations=confirmations;publishDialogs();});
 let finishConflict:((action:ConflictResolution['action'])=>void)|undefined;
 openBrowserConflictDialog=(prompt,signal)=>{
  if(signal.aborted)return Promise.resolve({resolved:false,action:'dismissed'});
  if(finishConflict)return Promise.reject(new Error('limit_exceeded'));
  return new Promise(resolve=>{
   const dismiss=()=>finishConflict?.('dismissed');
   finishConflict=action=>{
    finishConflict=undefined;dialogs.conflict=null;signal.removeEventListener('abort',dismiss);
    publishDialogs();resolve(action==='resolved'?{resolved:true,action}:{resolved:false,action});
   };
   dialogs.conflict={...prompt,id:crypto.randomUUID()};
   signal.addEventListener('abort',dismiss,{once:true});publishDialogs();
  });
 };
 const refreshCatalog=()=>window.dispatchEvent(new Event('reeflat-catalog-invalidated'));
 const schedule=(delay:number)=>{
  if(retiring||viewTimer!==undefined)return;
  viewTimer=window.setTimeout(()=>{
   viewTimer=undefined;
   pendingViews.forEach((_,id)=>dirtyViews.add(id));
   void check().catch(()=>{});
  },delay);
 };
 refreshView=id=>{dirtyViews.add(id);schedule(0);};
 const check=async()=>{
  if(checking||retiring)return;
  checking=true;
  try{
   const batch=[...dirtyViews];
   dirtyViews.clear();
   const items=new Map(dialogs.items.map(item=>[item.surfaceId,item]));
   for(const id of batch){
    const old=views.get(id);
    if(!old){items.delete(id);continue;}
    const reply=await hostInvoke<NativeView&{dialogRequestId?:string;navigation?:Omit<NativeNavigation,'surfaceId'>}>('platform.views.describe',{surfaceId:id});
    if(views.get(id)!==old)continue;
    if(!reply.ok&&["unknown","internal_error","busy","cancelled","deadline_exceeded","plugin_outcome_unknown","service_unavailable"].includes(reply.code??""))continue;
    if(!reply.ok||!reply.result){views.delete(id);hiddenViews.delete(id);releaseViewCalls(id);items.delete(id);states.forEach(handler=>handler({surfaceId:id,state:'closed',reason:reply.code}));continue;}
    const next={...reply.result,state:'active' as const};
    views.set(id,next);
    if(next.contentRevision!==old.contentRevision||next.readOnly!==old.readOnly)states.forEach(handler=>handler(next));
    if(reply.result.dialogRequestId)items.set(id,{surfaceId:id,requestId:reply.result.dialogRequestId,language:document.documentElement.lang.startsWith('en')?'en':'zh'});
    else items.delete(id);
    if(reply.result.navigation)navigation.forEach(handler=>handler({...reply.result!.navigation!,surfaceId:id}));
   }
   const nextItems=[...items.values()],key=JSON.stringify(nextItems);
   if(key!==lastDialogs){lastDialogs=key;dialogs.items=nextItems;publishDialogs();}
  }finally{
   checking=false;
   if(dirtyViews.size)schedule(0);
   else if(pendingViews.size)schedule(250);
  }
 };
 const invoke=async<T,>(operationId:string,input:unknown):Promise<Reply<T>>=>{
  const id=(operationId==='platform.views.invoke'||operationId==='platform.views.interact')&&input&&typeof input==='object'&&'surfaceId' in input&&typeof input.surfaceId==='string'?input.surfaceId:undefined;
  if(id&&views.has(id)){pendingViews.set(id,(pendingViews.get(id)??0)+1);schedule(250);}
  try{
   const result=await hostInvoke<T>(operationId,input);
   if(result.ok&&['platform.plugins.install','platform.plugins.enable','platform.plugins.uninstall','platform.extensions.trust.set','platform.extensions.rescue','platform.plugins.report-failure'].includes(operationId))refreshCatalog();
   return result;
  }finally{
   if(id&&pendingViews.has(id)){
    const count=pendingViews.get(id)!-1;
    if(count)pendingViews.set(id,count);
    else releaseViewCalls(id);
   }
  }
 };
 window.reeflat={
  ...(tauriHost?tauriBridge:{}),
  invoke,
  lifecycle:tauriHost?tauriBridge.lifecycle:mobileLifecycle,
  dialogs:{
   state:async()=>({ok:true,result:{...dialogs}}),
   confirm:(id,confirmed)=>tauriHost?tauriCall('dialogs.confirm',{id,confirmed}):Promise.resolve({ok:false,code:'capability_unavailable'}),
   resolveConflict:async(id,action)=>{
    if(dialogs.conflict?.id!==id||!finishConflict)return {ok:false,code:'view_unavailable'};
    finishConflict(action);return {ok:true};
   },
   call:async(surfaceId,requestId,action,input)=>{const reply=await hostInvoke('platform.dialogs.'+action,{surfaceId,requestId,...(input as object??{})});refreshView(surfaceId);return reply;},
   onState:handler=>{dialogStates.add(handler);return()=>dialogStates.delete(handler);}
  },
  views:{
   onContextMenu:()=>()=>{},
   async open(input){
    if(unconfirmedClosures.size)await Promise.all([...unconfirmedClosures].map(closeSurface));
    const reply=await hostInvoke<NativeView>('platform.views.open',{...(input as object),dialogs:true}).catch(():Reply<NativeView>=>({ok:false,code:'view_unavailable'}));
    if(reply.ok&&reply.result){
     if(retiring){await hostInvoke('platform.views.close',{surfaceId:reply.result.surfaceId},true);return {ok:false,code:'capability_unavailable'};}
     if(reply.result.kind==='component'&&!reply.result.trustedBuiltin||!['component','web'].includes(reply.result.kind)){await hostInvoke('platform.views.close',{surfaceId:reply.result.surfaceId});return {ok:false,code:'capability_unavailable'};}
     const view={...reply.result,state:'active' as const};views.set(view.surfaceId,view);return {...reply,result:view};
    }return reply;
   },
   close:async surfaceId=>{views.delete(surfaceId);hiddenViews.delete(surfaceId);releaseViewCalls(surfaceId);const reply=await closeSurface(surfaceId);refreshView(surfaceId);return reply;},
   presentation:async input=>{
    if('variables' in input){presentation={context:input.context,language:input.language,theme:input.variables,icons:input.icons};presentationListeners.forEach(handler=>handler());}
    return {ok:true};
   },
   menuResult:async()=>({ok:false,code:'capability_unavailable'}),
   onState:handler=>{states.add(handler);return()=>states.delete(handler);},
   onNavigation:handler=>{navigation.add(handler);return()=>navigation.delete(handler);}
  }
 };
 window.addEventListener('pagehide',event=>{
  if(event.persisted)return;
  retiring=true;
  clearTimeout(viewTimer);
  for(const surfaceId of views.keys())void hostInvoke('platform.views.close',{surfaceId},true).catch(()=>{});
  if(browserHost)void closeBrowserViews().catch(()=>{});
  for(const id of pendingViews.keys())releaseViewCalls(id);
  views.clear();
  hiddenViews.clear();
 });
 subscribeEntityChanges([],changes=>{
  if(changes.some(change=>change.kind==='entity.changed'&&change.domain==='platform'&&(change.type==='plugin-installation'||change.type==='plugin-setting')))void refreshCatalog();
  for(const [id,view] of views){
   if(!hiddenViews.has(id)&&view.kind==='web'&&changes.some(change=>!change.domain||change.domain===view.moduleKey))refreshView(id);
  }
 });
 if(browserHost)window.setInterval(()=>{for(const id of views.keys())refreshView(id);},120000);
}
