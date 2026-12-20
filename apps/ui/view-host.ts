import {invoke,type Locale,type Names} from "./workbench";
import {presentViewDialog} from "./Dialog";
import {contextMenu,type Item} from "./ShellControls";
import type {Point} from "./layers";
import type {ViewRef} from "nsh";

export type Destination={moduleKey:string;viewKey:string;detail?:{operationKey:string;entityId:string};focus?:boolean;create?:boolean};
export type Surface={surfaceId:string;sessionId:string;generation:number;moduleKey:string;viewKey:string;trustedBuiltin:boolean;mount:"desktop"|"mobilePrimary"|"mobileBento";cardId?:string;workspaceId?:string;panelId?:string;dialogRequestId?:string;contentRevision:number;navigation?:Destination&{id:string};readOnly:boolean};
type Deliver=(target:Destination)=>Promise<void>;
type Retire=()=>Promise<boolean>;
export type Reach=(target:Destination)=>Promise<Surface>;
const live=new Map<string,ViewSession>();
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
 let active=true,surface=initial,refreshing=false,dirty=false,claimed="",retire:Retire|undefined,deliver:Deliver|undefined;
 async function request<T>(action:string,fields:object={}){
  if(!active)throw Error("view_unavailable");
  const result=await command<T>("platform.views."+action,{surfaceId,...fields});
  if(!active)throw Error("plugin_outcome_unknown");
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
    if(!active||!(error instanceof Error)||error.message!=="not_found"||surface.dialogRequestId||claimed||retire&&!await retire())throw error;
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
   if(surface.contentRevision!==next.contentRevision||surface.dialogRequestId!==next.dialogRequestId)update(next);
   surface=next;
   if(next.navigation)await navigate(next.navigation);
   if(active&&next.dialogRequestId)presentViewDialog(next,locale,undefined,titlebar);
  }finally{refreshing=false;if(dirty){dirty=false;void refresh().catch(()=>{});}}
 }
 async function operation<T>(key:string,input:unknown={},interaction=false){
  try{return await request<T>(interaction?"interact":"invoke",{operationId:moduleKey+"/"+key,input,generation:interaction?generation:undefined});}
  finally{void refresh().catch(()=>{});}
 }
 async function menu(keys:string[],input:object,point:Point,origin?:ViewRef){
  const {id,items}=await request<Menu>("menu.open",{keys,input});
  const choices:Item[]=items.map((row,i)=>({label:row.title[locale],disabled:row.disabled,divider:i>0&&items[i-1].group!==row.group,
   press:async()=>{try{await request("menu.invoke",{id,key:row.key});}finally{await refresh();}}}));
  contextMenu("button",point,choices,[],locale,origin,()=>void request("menu.close",{id}).catch(()=>{}));
 }
 const session={surface:()=>surface,refresh,operation,menu,reach,
  openDetail:(viewKey:string,operationKey:string,input:{id:string},focus=false,provider=moduleKey)=>reach({moduleKey:provider,viewKey,focus,detail:{operationKey,entityId:input.id}}),
  bind(onTarget:Deliver,beforeLeave:Retire){deliver=onTarget;retire=beforeLeave;},
  async leave(){return !surface.dialogRequestId&&(!retire||await retire());},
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
export function registerViewSession(...args:Parameters<typeof connectView>){
 const session=connectView(...args);
 live.set(args[0].surfaceId,session);
 void session.refresh().catch(()=>{});
 return session;
}
