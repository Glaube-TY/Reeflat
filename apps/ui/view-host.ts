import {invoke,type Locale,type Names} from "./workbench";
import {presentViewDialog} from "./Dialog";
import {contextMenu,type Item} from "./ShellControls";
import type {Point} from "./layers";
import {host,type ViewRef} from "nsh";

export type Destination={moduleKey:string;viewKey:string;detail?:{operationKey:string;entityId:string};focus?:boolean;create?:boolean};
export type Surface={surfaceId:string;sessionId:string;generation:number;moduleKey:string;viewKey:string;trustedBuiltin:boolean;mount:"desktop"|"mobilePrimary"|"mobileBento";cardId?:string;workspaceId?:string;panelId?:string;dialogRequestId?:string;contentRevision:number;navigation?:Destination&{id:string};readOnly:boolean};
type Deliver=(target:Destination)=>Promise<void>;
type Retire=()=>Promise<boolean>;
export type Handoff={source:Surface;stage:(show:()=>void)=>void};
export type Reach=(target:Destination,handoff?:Handoff)=>Promise<Surface>;
const live=new Map<string,ViewSession>();
const waiting:(()=>void)[]=[];
let running=0;
async function dispatchView<T>(send:()=>Promise<T>){
 if(running===4)await new Promise<void>(resume=>waiting.push(resume));else running++;
 try{return await send();}
 finally{
  const resume=waiting.shift();
  if(resume)resume();else running--;
 }
}
const dirtyEditors=new Set<symbol>();
let browser=false;
export function editorProtection(){
 const token=Symbol();
 return (dirty:boolean)=>{
  const before=dirtyEditors.size>0;
  if(dirty)dirtyEditors.add(token);else dirtyEditors.delete(token);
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
let polling=false;
export async function pollViews(domains=new Set<string>(),reconcile=false){
 for(const session of live.values())session.changed(domains,reconcile);
 if(polling)return;
 polling=true;
 try{
  for(const session of [...live.values()])await session.refresh().catch(()=>{});
 }finally{polling=false;}
}
function refreshViews(){
 for(const session of live.values())void session.refresh().catch(()=>{});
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
export async function deliverTo(target:Destination,workspaceId?:string){
 const until=Date.now()+4500;
 do{
  for(const session of live.values()){
   const s=session.surface();
   if(s.trustedBuiltin&&s.moduleKey===target.moduleKey&&s.viewKey===target.viewKey&&
     (workspaceId?s.mount==="desktop"&&s.workspaceId===workspaceId:s.mount==="mobilePrimary")){
     await session.deliver(target);return s;
   }
  }
  await new Promise(resolve=>setTimeout(resolve,25));
 }while(Date.now()<until);
 throw Error("view_unavailable");
}
type Menu={id:string;items:{key:string;title:Names;disabled:boolean;group?:string}[]};
export function connectView(initial:Surface,locale:Locale,titlebar:number,reach:Reach,update:(s:Surface)=>void,command=invoke,showDialog=presentViewDialog){
 const {moduleKey}=initial;
 let {surfaceId,generation}=initial;
 const protections=new Set<Retire>();
 let dialogResult:{requestId:string;done:(confirmed:boolean)=>void}|undefined;
 let sources:((domains:Set<string>,reconcile:boolean)=>void)|undefined,operations=0;
 let refreshSummary:(()=>Promise<boolean>)|undefined;
 let dialogClose:{requestId:string;save:Retire}|undefined;
 let submitting="",answered="",showTarget:(()=>void)|undefined;
 let active=true,surface=initial,refreshing=false,dirty=false,claimed="",retire:Retire|undefined,deliver:Deliver|undefined;
 async function request<T>(action:string,fields:object={}){
  if(!active)throw Error("view_unavailable");
  const issued=surface;
  const send=async()=>{
   if(!active||!sameSurface(issued,surface))throw Error("view_unavailable");
   const result=await command<T>("platform.views."+action,{surfaceId,...fields}).catch(error=>{
    if(!active||!sameSurface(issued,surface))throw Error("plugin_outcome_unknown");
    throw error;
   });
   if(!active||!sameSurface(issued,surface))throw Error("plugin_outcome_unknown");
   return result;
  };
  return action==="invoke"||action==="interact"?dispatchView(send):send();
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
 async function refresh():Promise<void>{
  if(!active)return;
  if(refreshing){dirty=true;return;}
  refreshing=true;
  try{
   let next:Surface;
   try{next=await request<Surface>("describe");}
   catch(error){
    if(active&&error instanceof Error&&["forbidden","unauthorized","permission_denied","revoked"].includes(error.message)){
     surface={...surface,trustedBuiltin:false,readOnly:true};update(surface);
    }
    if(!active||!(error instanceof Error)||error.message!=="not_found"||claimed||!await leave())throw error;
    const {viewKey,mount,workspaceId,panelId,cardId}=surface;
    const fields=mount==="desktop"?{key:moduleKey,workspaceId,panelId}:{pluginKey:moduleKey,cardId};
    next=await command<Surface>("platform.views.open",{...fields,mount,viewKey,dialogs:true});
    if(!active||!next.trustedBuiltin||next.moduleKey!==moduleKey||next.viewKey!==viewKey||next.mount!==mount){
     await command("platform.views.close",{surfaceId:next.surfaceId});return;
    }
    live.delete(surfaceId);
    surfaceId=next.surfaceId;generation=next.generation;
    live.set(surfaceId,session);
    dialogResult=undefined;
    Object.assign(initial,next);surface=next;update(next);
   }
   if(!sameSurface(initial,next))throw Error("view_unavailable");
   const previous=surface;
   if(next.contentRevision!==previous.contentRevision&&(next.navigation||next.dialogRequestId||[...live.values()].some(session=>{
    const sibling=session.surface();
    return sibling.surfaceId!==surfaceId&&sibling.moduleKey===moduleKey&&sibling.dialogRequestId;
   })))next={...next,contentRevision:previous.contentRevision};
   surface=next;
   if(previous.trustedBuiltin!==next.trustedBuiltin||previous.contentRevision!==next.contentRevision||previous.dialogRequestId!==next.dialogRequestId||previous.readOnly!==next.readOnly)update(next);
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
     void refresh().then(refreshViews,refreshViews);
    }
   });
  }finally{refreshing=false;if(dirty){dirty=false;void refresh().catch(()=>{});}}
 }
 async function operation<T>(key:string,input:unknown={},interaction=false){
  operations++;
  const interactive=interaction&&surface.mount==="mobileBento";
  try{
   const source=surface;
   const result=await request<T>(interactive?"interact":"invoke",{operationId:moduleKey+"/"+key,input,...(interactive?{generation}:{})});
   if(moduleKey==="launcher"&&key==="launch"&&(result as {state?:string}|null)?.state==="client-required"){
    const {uri}=result as {uri?:string};
    if(!source.trustedBuiltin||source.viewKey!=="main"||source.readOnly||source.mount==="mobileBento"||typeof uri!=="string"||!/^https?:\/\/[^/\\\s?#]/i.test(uri)||/[\\\s\u0000-\u001f]/.test(uri))throw Error("forbidden");
    const checked=await request<Surface>("describe");
    if(!sameSurface(source,checked)||checked.readOnly||!checked.trustedBuiltin||!active)throw Error("forbidden");
    if(await host.call("launcher.link",JSON.stringify({surfaceId,uri}))!=="true")throw Error("capability_unavailable");
   }
   return result;
  }
  finally{operations--;if(!operations)void refresh().catch(()=>{});}
 }
 async function menu(keys:string[],input:object,point:Point,origin?:ViewRef){
  const {id,items}=await request<Menu>("menu.open",{keys,input});
  const choices:Item[]=items.map((row,i)=>({label:row.title[locale],disabled:row.disabled,divider:i>0&&items[i-1].group!==row.group,
   press:async()=>{try{await request("menu.invoke",{id,key:row.key});}finally{await refresh();}}}));
  contextMenu("button",point,choices,[],locale,origin,()=>void request("menu.close",{id}).catch(()=>{}));
 }
 async function leave():Promise<boolean>{
  return !surface.dialogRequestId&&await canRetire();
 }
 async function canRetire(){
  for(const protect of [...protections])if(!await protect())return false;
  return !retire||await retire();
 }
 async function prepareWindowClose():Promise<boolean>{
  const requestId=surface.dialogRequestId;
  if(!requestId)return leave();
  if(submitting||dialogClose?.requestId!==requestId||!await dialogClose.save())return false;
  return active&&surface.dialogRequestId===requestId&&!submitting&&await canRetire();
 }
 const session={surface:()=>surface,refresh,operation,menu,reach,leave,prepareWindowClose,
  changed(domains:Set<string>,reconcile:boolean){sources?.(domains,reconcile);},
  watchSources(receive:(domains:Set<string>,reconcile:boolean)=>void){sources=receive;return ()=>{sources=undefined;};},
  protected:()=>!!(operations||claimed||submitting||surface.dialogRequestId||dirtyEditors.size),
  afterDialog(requestId:string,done:(confirmed:boolean)=>void){dialogResult={requestId,done};},
  protect(guard:Retire){protections.add(guard);return ()=>{protections.delete(guard);};},
  summary(reload:()=>Promise<boolean>){refreshSummary=reload;return ()=>{if(refreshSummary===reload)refreshSummary=undefined;};},
  reloadSummary:()=>refreshSummary?.()??Promise.resolve(true),
  openDetail:(viewKey:string,operationKey:string,input:{id:string},focus=false,provider=moduleKey)=>reach({moduleKey:provider,viewKey,focus,detail:{operationKey,entityId:input.id}}),
  back:async()=>false,
  bind(onTarget:Deliver,beforeLeave:Retire,back?:()=>Promise<boolean>){deliver=onTarget;retire=beforeLeave;if(back)session.back=back;},
  async deliver(target:Destination){
   if(!active||!deliver)throw Error("view_unavailable");
   await deliver(target);
   if(!active)throw Error("plugin_outcome_unknown");
  },
  close(){active=false;dialogResult=undefined;live.delete(surfaceId);}
 };
 return session;
}
export type ViewSession=ReturnType<typeof connectView>;
export const protectedView=(surface:Surface)=>current(surface)?.protected()??true;
export const refreshCard=(surface:Surface)=>current(surface)?.reloadSummary()??Promise.resolve(false);
export const backWithin=(surface:Surface)=>current(surface)?.back()??Promise.resolve(false);
export function registerViewSession(...args:Parameters<typeof connectView>){
 const session=connectView(...args);
 live.set(args[0].surfaceId,session);
 void session.refresh().catch(()=>{});
 return session;
}
