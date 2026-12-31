import {authorization,clearProjections,invoke,type Locale,type Names} from "./workbench";
import {resourceImage,type SummaryPage} from "./shared-controls";
import {presentViewDialog} from "./Dialog";
import type {Item} from "./ShellControls";
import {context,host,signal,type ViewRef} from "nsh";

export type Destination={moduleKey:string;viewKey:string;detail?:{operationKey:string;entityId:string};focus?:boolean;create?:boolean};
export type Surface={sourceDomains?:readonly string[];sourceRevision?:string;viewScope?:string;accessGeneration?:number;readOperations?:string[];deviceInspections?:string[];surfaceId:string;sessionId:string;generation:number;moduleKey:string;viewKey:string;trustedBuiltin:boolean;mount:"desktop"|"mobilePrimary"|"mobileBento";cardId?:string;workspaceId?:string;panelId?:string;dialogRequestId?:string;contentRevision:number;navigation?:Destination&{id:string};readOnly:boolean};
type Deliver=(target:Destination)=>Promise<void>;
type Retire=()=>Promise<boolean>;
export type Handoff={source:Surface;stage:(show:()=>void)=>void};
export type Reach=(target:Destination,handoff?:Handoff)=>Promise<Surface>;
export const ViewOwner=context<ViewSession|undefined>(undefined);
const live=new Map<string,ViewSession>();
let membership=0;
const waiting:(()=>void)[]=[];
let running=0;
async function dispatchView<T>(send:()=>Promise<T>,signal?:AbortSignal){
 if(signal?.aborted)throw Error("cancelled");
 if(running===4)await new Promise<void>((resume,reject)=>{
  const start=()=>{signal?.removeEventListener("abort",cancel);resume();};
  const cancel=()=>{
   const index=waiting.indexOf(start);
   if(index>=0){waiting.splice(index,1);reject(Error("cancelled"));}
  };
  signal?.addEventListener("abort",cancel);
  waiting.push(start);
 });else running++;
 try{
  if(!signal)return await send();
  if(signal.aborted)throw Error("cancelled");
  let cancel!:()=>void;
  const stopped=new Promise<never>((_,reject)=>{
   cancel=()=>reject(Error("cancelled"));
   signal.addEventListener("abort",cancel);
  });
  try{return await Promise.race([send(),stopped]);}
  finally{signal.removeEventListener("abort",cancel);}
 }
 finally{
  const resume=waiting.shift();
  if(resume)resume();else running--;
 }
}
const dirtyEditors=new Map<symbol,Surface|undefined>();
const listeners=new Set<()=>void>();
const publishReady=()=>{for(const notify of [...listeners])notify();};
export function whenReady<T>(read:()=>T|undefined,signal?:AbortSignal){
 if(signal?.aborted)return Promise.reject(Error("cancelled"));
 const found=read();
 if(found!==undefined)return Promise.resolve(found);
 return new Promise<T>((resolve,reject)=>{
  const timeout=setTimeout(()=>{clear();reject(Error("view_unavailable"));},4500);
  function clear(){listeners.delete(check);clearTimeout(timeout);signal?.removeEventListener("abort",cancel);}
  function cancel(){clear();reject(Error("cancelled"));}
  function check(){
   const value=read();
   if(value!==undefined){clear();resolve(value);}
  }
  listeners.add(check);
  signal?.addEventListener("abort",cancel);
 });
}
const firstPages=new Map<string,{module:string;sources:readonly string[];value:string;savedAt:number}>();
let pageBytes=0;
const anchors=new Map<string,number>();
const icons=new Map<string,string|null>();
const revisions=new Map<string,number>();
const versionOf=(key:string)=>pageGeneration+"/"+(revisions.get(key)??0);
const restricted=/draft|password|secret|credential|authorization|cookie|token|base64|attachment|outcome|pending|ticket|privatekey|api[-_]?key|verification|body-read|binary|transfer|^(?:read|entry|open|launch|rebuild|export)$|(?:^|-)open-|^open-|^get-file|^download|^resource/i;
export function pageValue(value:unknown){
 if(!value||typeof value!=="object"||"pending" in value&&value.pending===true||"progressCursor" in value||"snapshot" in value)return;
 const encoded=JSON.stringify(value);
 if(encoded.length<=65536&&!/"[^"]*(?:password|secret|credential|authorization|cookie|token|base64|privatekey|api[-_]?key|verificationcode|filebytes|filecontent|rawfile|attachmentbytes)[^"]*"\s*:/i.test(encoded))return encoded;
}
let pageGeneration=0;
export function invalidatePages(module?:string,broadcast=true){
 if(!module){pageGeneration++;pageBytes=0;clearProjections();firstPages.clear();anchors.clear();icons.clear();revisions.clear();return;}
 revisions.set(module,(revisions.get(module)??0)+1);
 if(broadcast){
  const affected=new Set<string>();
  for(const session of routing.get(module)??[])affected.add(session.surface().moduleKey);
  for(const key of affected)if(key!==module)revisions.set(key,(revisions.get(key)??0)+1);
 }
 if(module==="launcher"||module==="files")icons.clear();
 for(const [id,page] of firstPages)if(page.module===module||broadcast&&page.sources.includes(module))forgetPage(id);
}
function forgetPage(key:string){
 const entry=firstPages.get(key);
 if(entry){pageBytes-=(key.length+entry.value.length)*2;firstPages.delete(key);}
}
function rememberPage(key:string,surface:Surface,value:string){
 forgetPage(key);
 const bytes=(key.length+value.length)*2;
 if(bytes>8*1024*1024)return;
 while(firstPages.size>=384||pageBytes+bytes>8*1024*1024)forgetPage(firstPages.keys().next().value!);
 pageBytes+=bytes;
 firstPages.set(key,{module:surface.moduleKey,sources:surface.sourceDomains??[],value,savedAt:Date.now()});
}
export async function summaryPage(surface:Surface,scope:string,force:boolean,load:()=>Promise<SummaryPage>){
 if(!surface.trustedBuiltin||!surface.viewScope)return load();
 const epoch=versionOf(surface.moduleKey),access=authorization();
 const key=JSON.stringify(["summary",access,surface.moduleKey,surface.viewScope,surface.accessGeneration,surface.readOnly,surface.mount,surface.workspaceId,surface.panelId,surface.cardId,surface.viewKey,surface.contentRevision,surface.sourceRevision,scope]);
 const hit=firstPages.get(key);
 if(!force&&hit&&Date.now()>=hit.savedAt&&Date.now()-hit.savedAt<60000)return JSON.parse(hit.value) as SummaryPage;
 const result=await load();
 if(!result.next&&epoch===versionOf(surface.moduleKey)&&access===authorization()){
  const encoded=pageValue(result);
  if(encoded)rememberPage(key,surface,encoded);
 }
 return result;
}
export function pageKey(surface:Surface,operation:string,input:unknown){
 const key=operation.slice(surface.moduleKey.length+1);
 if(!surface.trustedBuiltin||!surface.viewScope||!surface.readOperations?.includes(key)||restricted.test(key)||!pageValue(input))return;
 return JSON.stringify([authorization(),surface.accessGeneration,surface.viewScope,surface.mount,surface.workspaceId,surface.panelId,surface.cardId,surface.viewKey,surface.readOnly,surface.contentRevision,surface.sourceRevision,operation,input]);
}
let browser=false;
export function editorProtection(owner=ViewOwner()?.surface()){
 const token=Symbol();
 return (dirty:boolean)=>{
  const before=dirtyEditors.size>0;
  if(dirty)dirtyEditors.set(token,owner);else dirtyEditors.delete(token);
  if(browser&&before!==(dirtyEditors.size>0))void host.call("window.retire",dirtyEditors.size>0).catch(()=>{});
 };
}
export function retirementChannel(web:boolean){
 if(web){browser=true;return ()=>{browser=false;};}
 let pending="",active=true;
 const resume=host.on("resume",id=>{if(!id||pending===id)pending="";});
 const stop=host.on("retire",async requestId=>{
  if(!active||pending||typeof requestId!=="string"||!requestId)return;
  pending=requestId;
  let allowed=true;
  try{
   for(const session of [...live.values()]){
    if(!active||pending!==requestId)return;
    if(!await session.prepareWindowClose()){allowed=false;break;}
   }
  }catch{allowed=false;}
  if(active&&pending===requestId){
   await host.call("window.retire",{requestId,allowed:allowed&&dirtyEditors.size===0}).catch(()=>{});
  }
 });
 void host.call("window.retire","ready").catch(()=>{});
 return ()=>{active=false;stop();resume();};
}
const current=(s:Surface)=>live.get(s.surfaceId);
export type DomainChange={kind?:string;domain:string;type:string;entityId:string;revision:number;serverSeq:number;origin:string};
export type Controls={sourceRevision?:string;surfaceId:string;dialog:boolean;navigating:boolean};
type ChangeListener=(events:readonly DomainChange[])=>void;
const routing=new Map<string,Set<ViewSession>>();
function route(session:ViewSession,surface?:Surface){
 for(const [domain,targets] of routing)if(targets.delete(session)&&!targets.size)routing.delete(domain);
 if(!surface?.trustedBuiltin)return;
 for(const domain of [surface.moduleKey,...(surface.sourceDomains??[])]){
  let targets=routing.get(domain);
  if(!targets)routing.set(domain,targets=new Set());
  targets.add(session);
 }
}
export function pendingChanges(){
 const rows=new Map<string,DomainChange>();
 function add(event:DomainChange){
  const {domain,type,entityId}=event;
  const prefix=domain+"/",all=prefix+"[]";
  let key=prefix+JSON.stringify([type,entityId]);
  if(rows.has(all)||!type&&!entityId||rows.size>=64&&!rows.has(key)){
   key=all;
   for(const [id,row] of rows)if(row.domain===domain&&id!==key){
    rows.delete(id);
    addLatest(key,row);
   }
  }
  addLatest(key,event);
  if(key===all)rows.set(all,{...rows.get(all)!,type:"",entityId:""});
 }
 function addLatest(key:string,event:DomainChange){
  const prior=rows.get(key);
  rows.set(key,prior?{...(prior.revision>event.revision?prior:event),serverSeq:Math.max(prior.serverSeq,event.serverSeq)}:event);
 }
 return {add,size:()=>rows.size,drain(){const events=[...rows.values()];rows.clear();return events;},clear:()=>rows.clear()};
}
export const surfaceIds=()=>[...live.keys()];
export function controlMonitor(){
 let known="",checked=-1,access=-1;
 return ()=>{
  const captured=membership,probe=checked===captured&&!!known;
  const ids=probe?[]:surfaceIds();
  return {ids,accept(version:string,rows:Controls[],generation:number){
   if(probe&&known===version&&captured===membership)return false;
   known="";
   if(probe){
    if(generation!==access)for(const session of live.values())session.isolate();
    return live.size>0;
   }
   if(checkControls(ids,rows,generation)&&captured===membership){
    checked=captured;known=version;access=generation;
   }
   return false;
  }};
 };
}
export function checkControls(ids:string[],controls:Controls[],accessGeneration:number){
 let stable=true;
 const states=new Map(controls.map(row=>[row.surfaceId,row]));
 for(const id of ids){
  const session=live.get(id);
  if(!session)continue;
  const status=states.get(id),surface=session.surface();
  if(!status||surface.accessGeneration!==accessGeneration)session.isolate();
  if(!status||status.sourceRevision!==surface.sourceRevision||status.navigating||status.dialog!==!!surface.dialogRequestId||surface.accessGeneration!==accessGeneration||!surface.trustedBuiltin){
   stable=false;
   void session.refresh().catch(()=>{});
  }
 }
 return stable;
}
let polling=false;
export async function pollViews(events?:DomainChange[],reconcile=false){
 if(events){
  const recipients=new Map<ViewSession,DomainChange[]>();
  const domains=new Set(events.map(row=>row.domain));
  if(reconcile)invalidatePages();
  else for(const domain of domains)invalidatePages(domain);
  for(const event of events)for(const session of routing.get(event.domain)??[]){
   let batch=recipients.get(session);
   if(!batch)recipients.set(session,batch=[]);
   batch.push(event);
  }
  if(reconcile)for(const session of live.values())if(!recipients.has(session))recipients.set(session,[]);
  for(const [session,batch] of recipients)session.changed(batch,reconcile);
  return;
 }
 if(polling)return;
 polling=true;
 try{
  for(const session of [...live.values()])await session.refresh().catch(()=>{});
 }finally{polling=false;}
}
export async function leaveViews(surfaces:Iterable<Surface>){
 for(const surface of surfaces)if(current(surface)&&!await current(surface)!.leave())return false;
 return true;
}
export function sameSurface(a:Surface,b:Surface){
 return a.surfaceId===b.surfaceId&&a.sessionId===b.sessionId&&a.generation===b.generation&&a.moduleKey===b.moduleKey&&a.viewKey===b.viewKey&&a.mount===b.mount;
}
export function navigationReceipt(s:Surface){
 return s.mount==="desktop"?{panelId:s.panelId}:{targetSurfaceId:s.surfaceId,targetGeneration:s.generation};
}
export async function deliverTo(target:Destination,workspaceId?:string,valid?:()=>boolean,panelId?:string,signal?:AbortSignal){
 const session=await whenReady(()=>[...live.values()].find(candidate=>{
  const s=candidate.surface();
  return candidate.bound()&&s.trustedBuiltin&&s.moduleKey===target.moduleKey&&s.viewKey===target.viewKey&&
   (workspaceId?s.mount==="desktop"&&s.workspaceId===workspaceId&&(!panelId||s.panelId===panelId):s.mount==="mobilePrimary")&&
   candidate.confirmAccess()&&(!valid&&!panelId||candidate.ready());
 }),signal);
 if(signal?.aborted||!session.confirmAccess())throw Error("cancelled");
 const surface=session.surface();
 if(valid){
  if(!valid()||session.protected()||!session.canSwitch()&&!await session.leave())throw Error("cancelled");
  if(!valid()||signal?.aborted||!session.confirmAccess()||session.protected()||!sameSurface(surface,session.surface()))throw Error("cancelled");
 }
 await session.deliver(target);
 return surface;
}
type Menu={id:string;items:{key:string;title:Names;disabled:boolean;group?:string}[]};
export function connectView(initial:Surface,locale:Locale,titlebar:number,reach:Reach,update:(s:Surface)=>void,command=invoke,showDialog=presentViewDialog){
 const {moduleKey}=initial;
 let {surfaceId,generation}=initial;
 const protections=new Map<Retire,()=>boolean>();
 let readyToLeave=()=>true;
 const requests=new Map<string,Promise<unknown>>();
 let reads=new AbortController();
 function cancelReads(){
  const previous=reads;
  reads=new AbortController();
  requests.clear();
  previous.abort();
 }
 const resumedReads=new Set<string>();
 const recentReads=new Set<string>();
 const owner=JSON.stringify([authorization(),initial.viewScope,initial.accessGeneration,initial.moduleKey,initial.viewKey,initial.workspaceId,initial.panelId,initial.cardId]);
 let composing=false,writes=0;
 const visible=signal(true);
 let foreground=true,changed=false,first=true,resuming=false,waitingForContent=false;
 const pending=pendingChanges();
 const subscribers=new Set<ChangeListener>();
 function publish(){
  const events=pending.drain();
  if(!events.length&&!changed)return;
  const own=events.some(event=>event.domain===moduleKey);
  if(own||changed)void refresh().catch(()=>{if(active&&surface.trustedBuiltin)changed=true;});
  for(const receive of subscribers)receive(events);
  changed=false;
 }
 let deferred:Surface|undefined,activation=0;
 function resume(){
  const ticket=++activation;
  resuming=true;
  for(const key of recentReads)if(firstPages.has(key))resumedReads.add(key);
  recentReads.clear();
  if(!deferred&&!changed&&!pending.size()&&!resumedReads.size){resuming=false;return;}
  requestAnimationFrame(()=>requestAnimationFrame(()=>{
   if(!active||!foreground||ticket!==activation)return;
   resuming=false;
   if(deferred){deferred=undefined;update(surface);}
   publish();
  }));
 }
 function settled(){
  if(!operations&&!waitingForContent){
   if(!first)return;
   first=false;
   publishReady();
  }
 }
 function checkReady(){if(first)setTimeout(settled,0);}
 let dialogResult:{requestId:string;done:(confirmed:boolean)=>void}|undefined;
 let operations=0;
 let refreshSummary:(()=>Promise<boolean>)|undefined;
 let dialogClose:{requestId:string;save:Retire}|undefined;
 let submitting="",answered="",showTarget:(()=>void)|undefined;
 let active=true,surface=initial,refreshing=false,dirty=false,claimed="",retire:Retire|undefined,deliver:Deliver|undefined;
 async function request<T>(action:string,fields:object={},read?:AbortSignal){
  if(!active)throw Error("view_unavailable");
  const issued=surface;
  const send=async()=>{
   if(!active||!sameSurface(issued,surface))throw Error("view_unavailable");
   if(read&&!verified())throw Error("forbidden");
   const result=await command<T>("platform.views."+action,{surfaceId,...fields}).catch(error=>{
    if(!active||!sameSurface(issued,surface))throw Error("plugin_outcome_unknown");
    throw error;
   });
   if(!active||!sameSurface(issued,surface))throw Error("plugin_outcome_unknown");
   return result;
  };
  return action==="invoke"||action==="interact"?dispatchView(send,read):send();
 }
 async function navigate(target:NonNullable<Surface["navigation"]>){
  const requestId=target.id;
  const source=surface,head=source.dialogRequestId;
  if(claimed||answered===requestId||head&&head!==submitting)return;
  claimed=requestId;
  try{
   await request("navigation.claim",{requestId});
   answered=requestId;
   let result,reveal:(()=>void)|undefined;
   try{
    const handoff:Handoff|undefined=head&&source.mount==="mobilePrimary"?{source,stage:show=>{reveal=show;}}:undefined;
    if(handoff&&(!await canRetire()||!active||source!==surface||submitting!==head))throw Error("cancelled");
    result=navigationReceipt(await reach({...target,focus:!!target.detail},handoff));
   }
   catch{result={failed:true};}
   await request("navigation.complete",{requestId,...result});
   if(head&&head===submitting&&active&&source===surface&&!("failed" in result))showTarget=reveal;
  }finally{claimed="";}
 }
 let controlEpoch=0,verifiedAccess=authorization(),checkingAccess=-1,verifyQueued=false;
 const verified=()=>active&&surface.trustedBuiltin&&verifiedAccess===authorization();
 function confirmAccess(){
  if(verified())return true;
  if(active&&surface.trustedBuiltin&&checkingAccess!==authorization()&&!verifyQueued){
   cancelReads();
   void refresh(true).catch(()=>{});
  }
  return false;
 }
 function isolate(){
  if(!surface.trustedBuiltin)return;
  verifiedAccess=-1;cancelReads();
  controlEpoch++;pending.clear();changed=false;deferred=undefined;
  route(session);
  invalidatePages();surface={...surface,trustedBuiltin:false,readOnly:true};update(surface);
  publishReady();
 }
 async function refresh(verifyOnly=false):Promise<void>{
  if(!active)return;
  if(refreshing){if(verifyOnly)verifyQueued=true;else dirty=true;return;}
  refreshing=true;
  const epoch=controlEpoch,access=authorization();
  checkingAccess=access;
  try{
   let next:Surface;
   try{next=await request<Surface>("describe");}
   catch(error){
    if(!active||epoch!==controlEpoch||access!==authorization())return;
    if(active&&error instanceof Error&&["forbidden","unauthorized","permission_denied","revoked"].includes(error.message)){
     isolate();
    }
    if(verifyOnly||!active||epoch!==controlEpoch||access!==authorization()||!(error instanceof Error)||error.message!=="not_found"||claimed||!await leave())throw error;
    const {viewKey,mount,workspaceId,panelId,cardId}=surface;
    const fields=mount==="desktop"?{key:moduleKey,workspaceId,panelId}:{pluginKey:moduleKey,cardId};
    next=await command<Surface>("platform.views.open",{...fields,mount,viewKey,dialogs:true});
    if(!active||epoch!==controlEpoch||access!==authorization()||!next.trustedBuiltin||next.moduleKey!==moduleKey||next.viewKey!==viewKey||next.mount!==mount){
     await command("platform.views.close",{surfaceId:next.surfaceId});return;
    }
    live.delete(surfaceId);
    surfaceId=next.surfaceId;generation=next.generation;
    live.set(surfaceId,session);membership++;
    route(session,next);
    dialogResult=undefined;
    Object.assign(initial,next);surface=next;update(next);
   }
   if(!active||epoch!==controlEpoch||access!==authorization())return;
   if(!sameSurface(initial,next))throw Error("view_unavailable");
   const previous=surface;
   if(next.contentRevision!==previous.contentRevision&&(next.navigation||next.dialogRequestId||[...live.values()].some(session=>{
    const sibling=session.surface();
    return sibling.surfaceId!==surfaceId&&sibling.moduleKey===moduleKey&&sibling.dialogRequestId;
   })))next={...next,contentRevision:previous.contentRevision};
   const boundary=previous.viewScope!==next.viewScope||previous.accessGeneration!==next.accessGeneration||previous.trustedBuiltin!==next.trustedBuiltin||previous.readOnly!==next.readOnly;
   if(boundary){controlEpoch++;cancelReads();invalidatePages();pending.clear();changed=false;resumedReads.clear();recentReads.clear();}
   else if(previous.contentRevision!==next.contentRevision)invalidatePages(moduleKey);
   const restored=verifiedAccess!==access;
   verifiedAccess=access;
   const sourcesChanged=previous.sourceRevision!==next.sourceRevision;
   surface=next;
   if(boundary||sourcesChanged)route(session,next);
   if(sourcesChanged){
    invalidatePages(moduleKey,false);
    resumedReads.clear();pending.clear();
    session.changed([],true);
   }
   if(boundary||previous.dialogRequestId!==next.dialogRequestId){deferred=undefined;update(next);}
   else if(previous.contentRevision!==next.contentRevision){
    if(foreground&&!resuming)update(next);else deferred=next;
   }
   if(restored||boundary)publishReady();
   if(verifyOnly)return;
   if(next.navigation)await navigate(next.navigation);
   const head=next.dialogRequestId;
   if(active&&head)showDialog(next,locale,undefined,titlebar,{
    prepareClose(save){dialogClose={requestId:head,save};},
    submitting(){if(active&&sameSurface(next,surface)&&surface.dialogRequestId===head){submitting=head;void refresh().catch(()=>{});}},
    closed(ok,confirmed){
     if(!active||!sameSurface(next,surface)||surface.dialogRequestId!==head)return;
     dialogClose=undefined;
     submitting="";
     const reveal=showTarget;showTarget=undefined;
     if(ok)reveal?.();
     if(dialogResult?.requestId===head){
      const {done}=dialogResult;dialogResult=undefined;
      done(ok&&confirmed===true);
     }
     void refresh().catch(()=>{});
     for(const peer of routing.get(moduleKey)??[])if(peer!==session&&peer.surface().moduleKey===moduleKey)peer.changed([],true);
    }
   });
  }finally{
   refreshing=false;checkingAccess=-1;
   if(dirty||verifyQueued){
    const verify=!dirty;
    dirty=false;verifyQueued=false;
    void refresh(verify).catch(()=>{});
   }
  }
 }
 async function operation<T>(key:string,input:unknown={},interaction=false){
  const interactive=interaction&&surface.mount==="mobileBento";
  const businessRead=!interactive&&(surface.readOperations?.includes(key)||surface.deviceInspections?.includes(key));
  const receipt=!!input&&typeof input==="object"&&"requestId" in input||/(?:^|-)(?:outcome|pending|receipt|reconcile)(?:-|$)/.test(key);
  const read=businessRead&&!receipt&&surface.mount==="desktop"?reads.signal:undefined;
  const thumbnail=businessRead&&key==="icon"&&(moduleKey==="launcher"||moduleKey==="files");
  if(!thumbnail)operations++;
  if(!businessRead)writes++;
  try{
   const source=surface;
   const operationId=moduleKey+"/"+key;
   const cacheKey=interactive||receipt?undefined:pageKey(source,operationId,input);
   if(read&&!verified())throw Error("forbidden");
   if(!foreground&&(read||cacheKey&&!first))throw Error("cancelled");
   const icon=!!cacheKey&&thumbnail;
   if(icon&&icons.has(cacheKey!)){
    const pngBase64=icons.get(cacheKey!);
    return (pngBase64?{pngBase64}:null) as T;
   }
   if(cacheKey&&recentReads.size<32)recentReads.add(cacheKey);
   const hit=cacheKey&&firstPages.get(cacheKey);
   const resumed=cacheKey&&resumedReads.delete(cacheKey);
   if(hit&&cacheKey&&(first||resuming||resumed)){
    firstPages.delete(cacheKey);firstPages.set(cacheKey,hit);
    return JSON.parse(hit.value) as T;
   }
   const requestKey=cacheKey&&versionOf(moduleKey)+cacheKey;
   const pending=requestKey&&requests.get(requestKey);
   if(pending)return await pending as T;
   if(!businessRead)invalidatePages(moduleKey,false);
   const version=versionOf(moduleKey);
   const access=authorization();
   const response=request<T>(interactive?"interact":"invoke",{operationId,input,...(interactive?{generation}:{})},read).then(result=>{
    if(read?.aborted)throw Error("cancelled");
    if((cacheKey||read)&&(access!==authorization()||source.viewScope!==surface.viewScope||source.accessGeneration!==surface.accessGeneration||!surface.trustedBuiltin||source.readOnly!==surface.readOnly))throw Error("forbidden");
    return result;
   });
   if(requestKey)requests.set(requestKey,response);
   const result=await response.catch(reason=>{
    if(icon&&cacheKey&&reason?.code==="capability_unavailable"&&version===versionOf(moduleKey)&&access===authorization()){
     if(icons.size>=160)icons.delete(icons.keys().next().value!);
     icons.set(cacheKey,null);
    }
    throw reason;
   }).finally(()=>{if(requestKey&&requests.get(requestKey)===response)requests.delete(requestKey);});
   if(cacheKey&&version===versionOf(moduleKey)&&source.contentRevision===surface.contentRevision&&surface.trustedBuiltin&&source.readOnly===surface.readOnly){
    if(icon){
     const image=resourceImage(result);
     if(icons.size>=160)icons.delete(icons.keys().next().value!);
     icons.set(cacheKey,image?.split(",")[1]??null);
    }
    const encoded=pageValue(result);
    if(encoded)rememberPage(cacheKey,source,encoded);
   }
   if(moduleKey==="launcher"&&key==="launch"&&(result as {state?:string}|null)?.state==="client-required"){
    const {uri}=result as {uri?:string};
    if(!source.trustedBuiltin||source.viewKey!=="main"||source.readOnly||source.mount==="mobileBento"||typeof uri!=="string"||!/^https?:\/\/[^/\\\s?#]/i.test(uri)||/[\\\s\u0000-\u001f]/.test(uri))throw Error("forbidden");
    const checked=await request<Surface>("describe");
    if(!sameSurface(source,checked)||checked.readOnly||!checked.trustedBuiltin||!active)throw Error("forbidden");
    if(await host.call("launcher.link",JSON.stringify({surfaceId,uri}))!=="true")throw Error("capability_unavailable");
   }
   return result;
  }
  finally{
   if(!thumbnail)operations--;
   if(!businessRead){writes--;void refresh().catch(()=>{});}
   if(!operations)checkReady();
  }
 }
 async function menu(keys:string[],input:object){
  const source=surface,access=authorization(),epoch=controlEpoch;
  const {id,items}=await request<Menu>("menu.open",{keys,input});
  let settled=false;
  const current=()=>verified()&&sameSurface(source,surface)&&access===authorization()&&epoch===controlEpoch;
  const cancel=async()=>{
   if(settled)return;
   settled=true;
   if(current())await request("menu.close",{id});
  };
  if(!current())throw Error("view_unavailable");
  const choices:Item[]=items.map((row,i)=>({label:row.title[locale],disabled:row.disabled,divider:i>0&&items[i-1].group!==row.group,
   press:async()=>{
    if(settled||row.disabled||!current())return;
    settled=true;
    try{await request("menu.invoke",{id,key:row.key});}finally{if(current())await refresh();}
   }}));
  return {choices,cancel};
 }
 async function leave():Promise<boolean>{
  return !surface.dialogRequestId&&await canRetire();
 }
 async function canRetire(){
  for(const protect of [...protections.keys()])if(!await protect())return false;
  return !retire||await retire();
 }
 async function prepareWindowClose():Promise<boolean>{
  const requestId=surface.dialogRequestId;
  if(!requestId)return leave();
  if(submitting||dialogClose?.requestId!==requestId||!await dialogClose.save())return false;
  return active&&surface.dialogRequestId===requestId&&!submitting&&await canRetire();
 }
 const session={surface:()=>surface,isolate,refresh,confirmAccess,cancelReads,operation,menu,reach,leave,prepareWindowClose,
  projection<T>(kind:string,query:string){
   const source=surface,version=versionOf(moduleKey),access=authorization();
   const valid=()=>active&&source.trustedBuiltin&&!!source.viewScope&&source.viewScope===surface.viewScope&&surface.trustedBuiltin&&source.accessGeneration===surface.accessGeneration&&access===authorization()&&source.contentRevision===surface.contentRevision&&source.readOnly===surface.readOnly&&version===versionOf(moduleKey);
   const key=JSON.stringify(["view",owner,access,source.viewScope,source.accessGeneration,source.readOnly,source.contentRevision,source.sourceRevision,kind,query]);
   return {
    peek():T|undefined{
     const hit=valid()&&firstPages.get(key);
     if(hit)return JSON.parse(hit.value) as T;
    },
    save(value:T){
     if(!valid())return;
     const encoded=pageValue(value);
     if(encoded)rememberPage(key,source,encoded);
    }
   };
  },
  bound:()=>active&&!!deliver,
  ready:()=>verified()&&!first,
  loading(value:boolean){waitingForContent=value;if(!value)checkReady();},
  offset:(initial=0)=>anchors.get(owner)??initial,
  foreground:visible,
  scrolled(y:number){if(foreground&&active)anchors.set(owner,y);},
  visible(value:boolean){
   if(value&&!foreground)resume();
   if(!value&&foreground){activation++;resuming=false;resumedReads.clear();if(surface.mount==="desktop")cancelReads();}
   foreground=value;visible.set(value);
  },
  changed(events:DomainChange[],reconcile:boolean){
   if(!active)return;
   for(const event of events)pending.add(event);
   changed||=reconcile;
   if(foreground&&!resuming)publish();
  },
  onDomainChange(receive:ChangeListener,type?:string){
   const notify:ChangeListener=events=>{
    const selected=events.filter(row=>row.domain===moduleKey&&(!type||!row.type||row.type===type));
    if(selected.length)receive(selected);
   };
   subscribers.add(notify);
   return ()=>{subscribers.delete(notify);};
  },
  watchSources(receive:(domains:Set<string>,reconcile:boolean)=>void){
   const notify:ChangeListener=events=>receive(new Set(events.map(row=>row.domain)),changed);
   subscribers.add(notify);
   return ()=>{subscribers.delete(notify);};
  },
  composition(value:boolean){composing=value;},
  canSwitch:()=>active&&surface.trustedBuiltin&&!session.protected()&&readyToLeave()&&[...protections.values()].every(ready=>ready()),
  protected:():boolean=>!!(composing||writes||claimed||submitting||surface.dialogRequestId||[...dirtyEditors.values()].some(owner=>owner&&sameSurface(owner,surface))),
  afterDialog(requestId:string,done:(confirmed:boolean)=>void){dialogResult={requestId,done};},
  protect(guard:Retire,ready=()=>false){protections.set(guard,ready);return ()=>{protections.delete(guard);};},
  summary(reload:()=>Promise<boolean>){refreshSummary=reload;return ()=>{if(refreshSummary===reload)refreshSummary=undefined;};},
  reloadSummary:()=>refreshSummary?.()??Promise.resolve(true),
  openDetail:(viewKey:string,operationKey:string,input:{id:string},focus=false,provider=moduleKey)=>reach({moduleKey:provider,viewKey,focus,detail:{operationKey,entityId:input.id}}),
  back:async()=>false,
  bind(onTarget:Deliver,beforeLeave:Retire,back?:()=>Promise<boolean>,ready=()=>false){readyToLeave=ready;deliver=onTarget;retire=beforeLeave;if(back)session.back=back;publishReady();},
  async deliver(target:Destination){
   if(!active||!deliver)throw Error("view_unavailable");
   await deliver(target);
   if(!active)throw Error("plugin_outcome_unknown");
  },
  close(){
   cancelReads();
   active=false;dialogResult=undefined;live.delete(surfaceId);membership++;pending.clear();subscribers.clear();
   route(session);
  }
 };
 return session;
}
export type ViewSession=ReturnType<typeof connectView>;
export const composition=(surface:Surface,active:boolean)=>current(surface)?.composition(active);
export function contentReady(surface:Surface){
 const session=current(surface);
 return !!session&&sameSurface(surface,session.surface())&&session.ready();
}
export function accessDenied(surface:Surface){
 const session=current(surface);
 return !!session&&sameSurface(surface,session.surface())&&!session.surface().trustedBuiltin;
}
export function confirmViewAccess(surface:Surface):boolean{
 const session=current(surface);
 return !!session&&sameSurface(surface,session.surface())&&session.confirmAccess();
}
export function cancelViewReads(surface:Surface){
 const session=current(surface);
 if(session&&sameSurface(surface,session.surface()))session.cancelReads();
}
export const canSwitchView=(surface:Surface)=>current(surface)?.canSwitch()??false;
export const protectedView=(surface:Surface)=>current(surface)?.protected()??true;
export const refreshCard=(surface:Surface)=>current(surface)?.reloadSummary()??Promise.resolve(false);
export const backWithin=(surface:Surface)=>current(surface)?.back()??Promise.resolve(false);
export function registerViewSession(...args:Parameters<typeof connectView>){
 const session=connectView(...args);
 live.set(args[0].surfaceId,session);membership++;
 route(session,args[0]);
 session.loading(false);publishReady();
 void session.refresh().catch(()=>{});
 return session;
}
