import {invoke,type Locale,type Names} from "./workbench";
import {presentViewDialog} from "./Dialog";
import {contextMenu,type Item} from "./ShellControls";
import type {Point} from "./layers";
import {host,type ViewRef} from "nsh";

export type Destination={moduleKey:string;viewKey:string;detail?:{operationKey:string;entityId:string};focus?:boolean;create?:boolean};
export type Surface={surfaceId:string;sessionId:string;generation:number;moduleKey:string;viewKey:string;trustedBuiltin:boolean;mount:"desktop"|"mobilePrimary"|"mobileBento";cardId?:string;workspaceId?:string;panelId?:string;dialogRequestId?:string;contentRevision:number;navigation?:Destination&{id:string};readOnly:boolean};
type Deliver=(target:Destination)=>Promise<void>;
type Retire=()=>Promise<boolean>;
export type Reach=(target:Destination)=>Promise<Surface>;
const live=new Map<string,ViewSession>();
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
    if(!await session.leave()){allowed=false;break;}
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
export function refreshViews(){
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
export function connectView(initial:Surface,locale:Locale,titlebar:number,reach:Reach,update:(s:Surface)=>void,command=invoke){
 const {moduleKey}=initial;
 let {surfaceId,generation}=initial;
 const protections=new Set<Retire>();
 let refreshSummary:(()=>Promise<boolean>)|undefined;
 let active=true,surface=initial,refreshing=false,dirty=false,claimed="",retire:Retire|undefined,deliver:Deliver|undefined;
 async function request<T>(action:string,fields:object={}){
  if(!active)throw Error("view_unavailable");
  const issued=surfaceId;
  const result=await command<T>("platform.views."+action,{surfaceId,...fields}).catch(error=>{
   if(!active||issued!==surfaceId)throw Error("plugin_outcome_unknown");
   throw error;
  });
  if(!active||issued!==surfaceId)throw Error("plugin_outcome_unknown");
  return result;
 }
 async function navigate(target:NonNullable<Surface["navigation"]>){
  const requestId=target.id;
  if(claimed===requestId)return;
  claimed=requestId;
  try{
   await request("navigation.claim",{requestId});
   let result;
   try{result=navigationReceipt(await reach({...target,focus:!!target.detail}));}
   catch{result={failed:true};}
   await request("navigation.complete",{requestId,...result});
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
    Object.assign(initial,next);surface=next;update(next);
   }
   if(!sameSurface(initial,next))throw Error("view_unavailable");
   if(surface.contentRevision!==next.contentRevision||surface.dialogRequestId!==next.dialogRequestId||surface.readOnly!==next.readOnly)update(next);
   surface=next;
   if(next.navigation)await navigate(next.navigation);
   if(active&&next.dialogRequestId)presentViewDialog(next,locale,undefined,titlebar);
  }finally{refreshing=false;if(dirty){dirty=false;void refresh().catch(()=>{});}}
 }
 async function operation<T>(key:string,input:unknown={},interaction=false){
  const interactive=interaction&&surface.mount==="mobileBento";
  try{return await request<T>(interactive?"interact":"invoke",{operationId:moduleKey+"/"+key,input,...(interactive?{generation}:{})});}
  finally{void refresh().catch(()=>{});}
 }
 async function menu(keys:string[],input:object,point:Point,origin?:ViewRef){
  const {id,items}=await request<Menu>("menu.open",{keys,input});
  const choices:Item[]=items.map((row,i)=>({label:row.title[locale],disabled:row.disabled,divider:i>0&&items[i-1].group!==row.group,
   press:async()=>{try{await request("menu.invoke",{id,key:row.key});}finally{await refresh();}}}));
  contextMenu("button",point,choices,[],locale,origin,()=>void request("menu.close",{id}).catch(()=>{}));
 }
 async function leave():Promise<boolean>{
  if(surface.dialogRequestId)return false;
  for(const protect of [...protections])if(!await protect())return false;
  return !retire||await retire();
 }
 const session={surface:()=>surface,refresh,operation,menu,reach,leave,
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
  close(){active=false;live.delete(surfaceId);}
 };
 return session;
}
export type ViewSession=ReturnType<typeof connectView>;
export const refreshCard=(surface:Surface)=>current(surface)?.reloadSummary()??Promise.resolve(false);
export const backWithin=(surface:Surface)=>current(surface)?.back()??Promise.resolve(false);
export function registerViewSession(...args:Parameters<typeof connectView>){
 const session=connectView(...args);
 live.set(args[0].surfaceId,session);
 void session.refresh().catch(()=>{});
 return session;
}
