import {host,signal} from "nsh";
import {OperationError} from "../../packages/contracts/src/index";
import type {Geometry,PanelLayout} from "./layout";

export type Locale="zh"|"en";
export type Names=Record<Locale,string>;
export interface Member {conflicted?:boolean;workspaceId:string;panelId:string;moduleKey:string;viewKey:string}
export interface Selection {activeWorkspaceId:string|null;selectionState:string}
export interface Preferences {id:string|null;revision:number;globalThemeKey:string;workspaceSidebarVisible:boolean;panelHeadersVisible:boolean}
export interface Workbench extends Selection {
 context:string;state:string;preferences:Preferences;
 panelWorkspace?:string;orphanPrevious?:string|null;orphanNext?:string|null;orphanCursor?:string|null;previousCursor?:string|null;nextCursor?:string|null;leftId?:string|null;rightId?:string|null;
 listGeneration?:string;displaced?:(Member&{parentName:string})[];preferencesConflicted?:boolean;workspaces:{id:string;name:string;conflicted?:boolean;restorable?:boolean;restore?:{leftId:string;rightId:string}}[];panels:Member[];
}
export type SearchSourceInfo={key:string;state:string;fields:string[];enabled:boolean;defaultEnabled:boolean};
export interface Declaration {role?:string;targetViewKey?:string;bento?:{defaultSize?:"W"|"S";sizes:string[];options?:{key:string;maxLength?:number;label?:Names}[];primaryViewKey?:string};key:string;title:Names;hosts:string[];preferredWidth?:number;preferredHeight?:number;minWidth?:number;minHeight?:number;maxInstances?:number|null;iconKey?:string;available?:boolean}
export interface Plugin {installationId?:string;revision?:number;context?:string;issue?:string;appIcon?:string;defaultViewKey?:string;searchSources?:SearchSourceInfo[];key:string;name:Names;installed:boolean;bundled:boolean;enabled:boolean;trustedBuiltin:boolean;registered:boolean;available?:boolean;views:Declaration[];maxInstances?:number|null}
export interface Snapshot {layoutState:string;layout:PanelLayout|null}
export interface Sidebar {widths:Record<string,number>;state:string}
export const authorization=signal(0);
export type SyncNotice={
 local:"none"|"bucket"|"hub";kind:""|"webdav"|"s3";role:string;attention:boolean;active:boolean;
 paused:boolean;revoked:boolean;changed:boolean;blocked:boolean;weak:boolean;unlock:boolean;moved:boolean;pending:boolean;canCancel:boolean;
};
const notice=signal<{context:string;revision:number;value:SyncNotice}|null>(null);
export const syncNotice=(context:string)=>notice()?.context===context?notice()?.value:undefined;
export function acceptSyncNotice(context:string,stamp:string,value:SyncNotice){
 const revision=Number(stamp),prior=notice();
 if(!context||!Number.isSafeInteger(revision)||revision<1||prior?.context===context&&revision<=prior.revision)return;
 notice.set({context,revision,value});
 updateSyncAttention(context,value.attention||conflictContext===context,conflictContext===context);
}
export function syncNoticeAction(current:SyncNotice|undefined,prior:SyncNotice|undefined,busy:boolean,editing:boolean){
 if(!current||current===prior||busy)return "wait";
 return editing?"preserve":"apply";
}
const attention=signal("");
let conflictContext="";
let attentionRequest=0;
export const syncAttention=(context:string)=>!!context&&attention()===context;
export function updateSyncAttention(context:string,needed:boolean,conflicts=false){
 conflictContext=conflicts?context:"";
 attentionRequest++;
 attention.set(needed?context:"");
}
export async function refreshSyncAttention(context:string,browser?:boolean){
 const sequence=++attentionRequest;
 type Progress={attention?:boolean;conflicts?:number;validationFailed?:number};
 try{
  const status=browser?(await invoke<{progress:Progress}>("platform.sync.hosting.read",{context})).progress:await invoke<Progress>("platform.sync.status.read",{context});
  if(sequence===attentionRequest)updateSyncAttention(context,status.attention??!!(status.conflicts||status.validationFailed),!!(status.conflicts||status.validationFailed));
 }catch{}
}
const projections=new Map<string,unknown>();
let projectionEpoch=0;
export function clearProjections(){projectionEpoch++;projections.clear();}
export function sessionProjection<T>(kind:string,identity:string){
 const generation=authorization(),epoch=projectionEpoch,key=JSON.stringify([generation,epoch,kind,identity]);
 const valid=()=>epoch===projectionEpoch&&authorization()===generation;
 return {
  key,valid,
  peek:()=>valid()?projections.get(key) as T|undefined:undefined,
  save(value:T){
   if(!valid())return;
   projections.delete(key);
   if(projections.size>=256)projections.delete(projections.keys().next().value!);
   projections.set(key,value);
  },
  forget(){if(valid())projections.delete(key);}
 };
}
let sequence=0;
type LayoutTicket={active:()=>boolean;expired:Promise<never>};
const readers:(()=>void)[]=[];
let reading=0;
const backgroundRead=(operation:string)=>operation==="platform.views.describe"||operation==="platform.workspaces.layout.read"||operation==="platform.plugins.resources.read"||
 operation==="platform.ui.sidebars.read"||operation.startsWith("platform.agent.")&&/\.(list|read)$/.test(operation);
export async function admitNavigation<T>(operation:string,submit:()=>Promise<T>){
 const retries=operation==="platform.views.open"||operation==="platform.views.close"?8:
  operation==="platform.workspaces.select"||operation==="platform.workspaces.layout.read"?3:0;
 for(let attempt=0;;attempt++){
  try{return await submit();}
  catch(reason){
   if(attempt>=retries||(reason!=="Busy"&&(!(reason instanceof Error)||reason.message!=="Busy")))throw reason;
   await new Promise<void>(resolve=>setTimeout(resolve,8<<attempt));
  }
 }
}
async function requestPacket(operation:string,packet:string,abort?:AbortSignal,ticket?:LayoutTicket){
 const submit=async()=>{
  if(abort?.aborted||ticket&&!ticket.active())throw Error("cancelled");
  if(operation==="platform.sync.hosting.activate"||operation==="platform.sync.bucket.change"||operation==="platform.sync.bucket.read"||operation==="platform.sync.hosting.read"||
     operation==="platform.plugins.inspect"||operation==="platform.plugins.install"||operation==="platform.marketplace.install")return host.call<string>("command",packet,{timeout:0});
  return host.call<string>("command",packet);
 };
 if(!backgroundRead(operation))return admitNavigation(operation,submit);
 if(reading===2)await new Promise<void>((resume,reject)=>{
  readers.push(resume);
  ticket?.expired.catch(reason=>{
   const index=readers.indexOf(resume);
   if(index>=0){readers.splice(index,1);reject(reason);}
  });
 });else reading++;
 try{
  const sent=admitNavigation(operation,submit);
  return await (ticket?Promise.race([sent,ticket.expired]):sent);
 }finally{
  const resume=readers.shift();
  if(resume)resume();else reading--;
 }
}
export function changesAuthorization(operationId:string){
 return /^platform\.(account\.(?!(?:status|methods|portal|proofs|proof\.status|profile\.read|devices\.read|grants\.read|checkout\.(?:offer|status)|login\.limit\.status)$)|sync\.(bind|unbind|reset|connect|disconnect)|marketplace\.install|plugins\.(enable|disable|install|remove|update|permissions))/.test(operationId);
}
export async function invoke<T>(operationId:string,input:object={},abort?:AbortSignal,ticket?:LayoutTicket):Promise<T>{
 const id=abort?await invoke<string>("identity.allocate"):"shell"+ ++sequence;
 const packet=JSON.stringify({format:1,id,operationId,input});
 const cancel=()=>void host.call("cancel",id).catch(()=>{});
 if(abort?.aborted)throw Error("cancelled");
 abort?.addEventListener("abort",cancel);
 ticket?.expired.catch(cancel);
 try{
 const boundary=changesAuthorization(operationId);
 if(boundary)authorization.set(authorization()+1);
 const answer=JSON.parse(await requestPacket(operationId,packet,abort,ticket));
 if(operationId==="platform.views.invoke"&&answer.id===id&&answer.code!=="unknown"&&answer.code!=="plugin_outcome_unknown"&&Array.isArray(answer.systemReceipts)){
  for(const {installationId,requestId} of answer.systemReceipts){
   try{await invoke("platform.system.actions.observe",{installationId,requestIds:[requestId],allowUnknown:false});}
   catch{throw new OperationError("plugin_outcome_unknown");}
  }
 }
 if(boundary)authorization.set(authorization()+1);
 if(!answer.ok)throw new OperationError(answer.code,answer.result);
 return answer.result;
 }finally{abort?.removeEventListener("abort",cancel);}
}
export const allocate=()=>invoke<string>("identity.allocate");
type SidebarWrite={state:string;key:string;width:number};
export function sidebarBindings(request:(change?:SidebarWrite)=>Promise<Sidebar>){
 let queue=Promise.resolve();
 return (key:string,fallback:number,apply:(width:number)=>void,cache?:{peek():Sidebar|undefined;save(value:Sidebar):void})=>{
  let saved=cache?.peek(),requested=fallback,turn=0,flight:Promise<void>|undefined;
  function reflect(){
   if(saved)cache?.save(saved);
   apply(saved?.widths[key]??fallback);
  }
  async function read(){
   if(flight)return flight;
   const ticket=++turn;
   const result=await request();
   if(ticket===turn){saved=result;reflect();}
  }
  function commit(width:number){
   requested=Math.round(width);
   apply(requested);
   if(flight)return flight;
   turn++;
   const access=authorization();
   flight=queue.then(async()=>{
    try{
     saved??=await request();
     let retry=false;
     while(access===authorization()){
      const next=requested,before=saved.widths[key];
      try{saved=await request({key,state:saved.state,width:next});}
      catch(reason){
       saved=await request();
       if(retry||!(reason instanceof Error)||reason.message!=="conflict"||saved.widths[key]!==before)throw reason;
       retry=true;
       continue;
      }
      if(next===requested)return;
      retry=false;
     }
     throw Error("cancelled");
    }finally{flight=undefined;reflect();}
   });
   queue=flight.catch(()=>{});
   return flight;
  }
  if(saved)reflect();
  return {ready:saved?Promise.resolve():read(),read,commit};
 };
}
export const bindSidebar=sidebarBindings(change=>change?invoke<Sidebar>("platform.ui.sidebars.write",change):invoke<Sidebar>("platform.ui.sidebars.read"));
export function panelKey(member:Member,plugins:readonly Plugin[]){
 const plugin=plugins.find(row=>row.key===member.moduleKey);
 return JSON.stringify([member.panelId,member.moduleKey,member.viewKey,plugin?.installationId,plugin?.revision]);
}
export function panelGeometry(member:Member,context:string,plugins:readonly Plugin[]){
 return sessionProjection<Snapshot>("layout",JSON.stringify([context,member.workspaceId,panelKey(member,plugins)]));
}
export function peekLayouts(workspaceId:string,context:string,members:readonly Member[],plugins:readonly Plugin[]){
 return members.map(member=>member.workspaceId===workspaceId?panelGeometry(member,context,plugins).peek():undefined);
}
const layoutReads=new Map<string,{consumers:Set<()=>boolean>;result:Promise<Snapshot|undefined>;cancelUnused:()=>void}>();
function layoutRead(mirror:ReturnType<typeof panelGeometry>,member:Member,consumer:()=>boolean,request:typeof invoke){
 const existing=layoutReads.get(mirror.key);
 if(existing){
  existing.consumers.add(consumer);
  return existing;
 }
 const consumers=new Set([consumer]);
 let stop!:()=>void,stopped=false;
 const active=()=>!stopped&&mirror.valid()&&[...consumers].some(current=>current());
 const expired=new Promise<never>((_,reject)=>{
  stop=()=>{
   stopped=true;
   layoutReads.delete(mirror.key);
   reject(Error("cancelled"));
  };
 });
 const timer=setTimeout(stop,800);
 const sent=request<Snapshot>("platform.workspaces.layout.read",{workspaceId:member.workspaceId,panelId:member.panelId},undefined,{active,expired});
 const result=Promise.race([sent,expired]).catch(()=>undefined).finally(()=>{
  clearTimeout(timer);
  if(!stopped)layoutReads.delete(mirror.key);
  stopped=true;
 });
 const reading={consumers,result,cancelUnused:()=>{if(!stopped&&!active())stop();}};
 layoutReads.set(mirror.key,reading);
 return reading;
}
export async function readLayouts(workspaceId:string,context:string,members:readonly Member[],plugins:readonly Plugin[],valid:()=>boolean,signal?:AbortSignal,request=invoke){
 const mirrors=members.map(member=>panelGeometry(member,context,plugins));
 const snapshots:Snapshot[]=[];
 const active=()=>!signal?.aborted&&valid();
 let next=0;
 async function fill(){
  while(next<members.length){
   const index=next++,member=members[index],mirror=mirrors[index];
   if(member.workspaceId!==workspaceId||!active()||!mirror.valid())throw Error("cancelled");
   const cached=mirror.peek();
   if(cached){snapshots[index]=cached;continue;}
   const reading=layoutRead(mirror,member,active,request);
   signal?.addEventListener("abort",reading.cancelUnused);
   const value=await reading.result;
   signal?.removeEventListener("abort",reading.cancelUnused);
   if(!active()||!mirror.valid())throw Error("cancelled");
   snapshots[index]=mirror.peek()??value??{layoutState:"",layout:null};
   if(value)mirror.save(snapshots[index]);
  }
 }
 await Promise.all([fill(),fill()]);
 return snapshots;
}
export async function warmLayouts(current:Workbench,plugins:readonly Plugin[],valid:()=>boolean,workspaceId=current.activeWorkspaceId,signal?:AbortSignal){
 const position=current.workspaces.findIndex(workspace=>workspace.id===workspaceId);
 if(position<0)return;
 const generation=authorization(),epoch=projectionEpoch;
 const active=()=>!signal?.aborted&&generation===authorization()&&epoch===projectionEpoch&&valid();
 for(const neighbour of [current.workspaces[position+1],current.workspaces[position-1]]){
  if(!active())return;
  if(!neighbour)continue;
  const members=current.panels.filter(member=>member.workspaceId===neighbour.id);
  await readLayouts(neighbour.id,current.context,members,plugins,active,signal).catch(()=>{});
 }
}
export function acceptsTheme(context:string,revision:number,current:Pick<Workbench,"context"|"preferences">){
 return current.context===context&&current.preferences.revision>=revision;
}
export async function readWorkbench(input:{cursor?:string;orphanCursor?:string;restore?:boolean;workspaceId?:string;moduleKey?:string;viewKey?:string}={}){
 const current=await invoke<Workbench>("platform.workspaces.read",input);
 if(!current.activeWorkspaceId&&current.workspaces.length)current.activeWorkspaceId=current.workspaces[0].id;
 return current;
}
export async function readCatalog(request=invoke){
 let cursor="";
 const rows:Plugin[]=[],seen=new Set<string>();
 do{
  const next=await request<{items:Plugin[];nextCursor?:string}>("platform.plugins.list",{kind:"plugin",limit:16,surfaces:true,...(cursor?{cursor}:{})});
  rows.push(...next.items);
  cursor=next.nextCursor??"";
  if(cursor&&(!next.items.length||seen.has(cursor)))throw Error("invalid_catalog");
  seen.add(cursor);
 }while(cursor);
 return rows;
}
export async function readPlugins(request=invoke){
 const rows=await readCatalog(request);
 return rows.filter(row=>row.installed&&row.enabled&&row.registered&&row.available!==false)
 .map(row=>({...row,views:row.views.filter(view=>view.available!==false&&view.hosts.includes("desktopCanvas"))})).filter(row=>row.views.length);
}
export function permits(plugin:Plugin,view:Declaration,panels:Member[]){
 const local=panels.filter(p=>p.moduleKey===plugin.key);
 return (plugin.maxInstances==null||local.length<plugin.maxInstances)&&(view.maxInstances==null||local.filter(p=>p.viewKey===view.key).length<view.maxInstances);
}
export type WorkbenchRecovery={
 protect?:(current:Workbench,operation:"change"|"preferences",requestId:string,input:object)=>void;
 before:(current:Workbench,operation:"change"|"preferences",input:object)=>Promise<void>;
 refresh:(current:Workbench)=>Promise<void>;
};
export function workbenchReceiver(initial:Workbench){
 const visible=signal(initial);
 let serial=0,backgroundSerial=0;
 function accept(next:Workbench,ticket:number,background=false){
  const prior=visible();
  if(ticket!==serial||next.context!==prior.context||next.preferences.revision<prior.preferences.revision)return false;
  const retain=<T>(before:T,after:T)=>before===after||JSON.stringify(before)===JSON.stringify(after)?before:after;
  next.preferences=retain(prior.preferences,next.preferences);
  next.workspaces=retain(prior.workspaces,next.workspaces);
  next.panels=retain(prior.panels,next.panels);
  if(background&&prior.activeWorkspaceId!==next.activeWorkspaceId&&commits.has(next.context))return false;
  const samePage=prior.leftId===next.leftId&&prior.rightId===next.rightId&&prior.orphanCursor===next.orphanCursor;
  if(background&&!samePage&&prior.state===next.state&&prior.activeWorkspaceId===next.activeWorkspaceId&&prior.selectionState===next.selectionState)return true;
  next.displaced=retain(prior.displaced,next.displaced);
  if(samePage&&prior.panelWorkspace===next.panelWorkspace&&prior.activeWorkspaceId===next.activeWorkspaceId&&prior.panels===next.panels&&prior.workspaces===next.workspaces&&prior.preferences===next.preferences&&prior.preferencesConflicted===next.preferencesConflicted&&prior.displaced===next.displaced&&!!prior.orphanPrevious===!!next.orphanPrevious&&!!prior.orphanNext===!!next.orphanNext&&!!prior.previousCursor===!!next.previousCursor&&!!prior.nextCursor===!!next.nextCursor){
   prior.state=next.state;
   prior.selectionState=next.selectionState;
   prior.listGeneration=next.listGeneration;
   prior.previousCursor=next.previousCursor;
   prior.nextCursor=next.nextCursor;
   prior.orphanPrevious=next.orphanPrevious;
   prior.orphanNext=next.orphanNext;
  }else visible.set(next);
  return true;
 }
 async function reload(background=false){
  const ticket=background?serial:++serial,round=++backgroundSerial,next=await readWorkbench();
  if(!background||round===backgroundSerial){
   accept(next,ticket,background);
   if(background&&ticket===serial&&next.context===visible().context)return next;
  }
  return visible();
 }
 return {current:visible,begin:()=>++serial,accept,reload};
}
export type Receiver=ReturnType<typeof workbenchReceiver>;

export function navigationQueue(){
 type Job={pure:boolean;ticket:number;run:(current:()=>boolean,obsolete:Promise<void>)=>Promise<void>;finish:()=>void;fail:(reason:unknown)=>void};
 const waiting:Job[]=[];
 let sequence=0,running=false,disposed=false,requested=0,barriers=0;
 let supersede:(()=>void)|undefined;
 async function drain(){
  if(running)return;
  running=true;
  while(waiting.length){
   const job=waiting.shift()!;
   try{
    if(disposed)throw Error("cancelled");
    const obsolete=new Promise<void>(resolve=>{if(job.pure)supersede=resolve;});
    await job.run(()=>!disposed&&(!job.pure||job.ticket===requested),obsolete);
    job.finish();
   }catch(reason){job.fail(reason);}finally{if(!job.pure)barriers--;supersede=undefined;}
  }
  running=false;
 }
 function schedule(pure:boolean,run:Job["run"],present?:()=>void){
  const ticket=++sequence;
  if(pure){
   requested=ticket;supersede?.();
   if(waiting.at(-1)?.pure)waiting.pop()!.finish();
   if(!disposed&&!barriers)present?.();
  }else barriers++;
  return new Promise<void>((finish,fail)=>{
   waiting.push({ticket,pure,run,finish,fail});
   void drain();
  });
 }
 return {schedule,dispose:()=>{disposed=true;supersede?.();}};
}
export function validTarget(snapshot:Workbench,id:string){
 return snapshot.activeWorkspaceId===id&&snapshot.panelWorkspace===id||snapshot.workspaces.some(row=>row.id===id);
}
export async function confirmSelection(snapshots:Receiver,workspaceId:string,context:string,current:()=>boolean,prepared?:Workbench){
 await serialize(context,async()=>{
  if(!current())return;
  const before=snapshots.current();
  if(context!==before.context||!validTarget(prepared??before,workspaceId))throw Error("conflict");
  if(before.activeWorkspaceId===workspaceId)return;
  const ticket=snapshots.begin();
  const result=await invoke<Selection&{workbenchState:string}>("platform.workspaces.select",{workspaceId,selectionState:before.selectionState,context}).catch(async reason=>{
   if(!current()&&snapshots.current().context===context)await snapshots.reload();
   throw reason;
  });
  if(result.activeWorkspaceId!==workspaceId||context!==snapshots.current().context)throw Error("workspace_changed");
  if(result.workbenchState!==(prepared??before).state||!snapshots.accept({...(prepared??before),activeWorkspaceId:workspaceId,selectionState:result.selectionState},ticket)){
   const actual=await snapshots.reload();
   if(actual.activeWorkspaceId!==workspaceId||!validTarget(actual,workspaceId))throw Error("conflict");
  }
 });
}

const commits=new Map<string,Promise<void>>();
export function serialize<T>(context:string,execute:()=>Promise<T>){
 const command=(commits.get(context)??Promise.resolve()).then(execute);
 const done=command.then(()=>{},()=>{});
 commits.set(context,done);
 void done.then(()=>{if(commits.get(context)===done)commits.delete(context);});
 return command;
}
export function verifyBaseline(original:Workbench,latest:Workbench,operation:"change"|"preferences",payload:object,plugins:Plugin[]=[]){
 if(["state","context","requestId"].some(key=>key in payload))throw Error("invalid_argument");
 if(latest.context!==original.context)throw Error("workspace_changed");
 const same=(left:unknown,right:unknown)=>JSON.stringify(left)===JSON.stringify(right);
 if(operation==="preferences"){
  const patch=(payload as {preferences?:Preferences}).preferences;
  if(!patch||patch.revision!==latest.preferences.revision||latest.preferences.id&&latest.preferences.id!==patch.id||latest.preferencesConflicted||!same(latest.preferences,original.preferences))throw Error("conflict");
  return;
 }
 const {action,workspaceId,panelId}=payload as {action:string;workspaceId:string;panelId?:string};
 if(action==="create"){
  if(!workspaceId||latest.workspaces.some(w=>w.id===workspaceId))throw Error("conflict");
 }else if(action==="reorder"){
  if(!validTarget(latest,workspaceId)||!validTarget(original,workspaceId)||(payload as {listGeneration?:string}).listGeneration!==original.listGeneration)throw Error("conflict");
 }else{
  const target=(snapshot:Workbench)=>snapshot.workspaces.find(w=>w.id===workspaceId);
  const members=(snapshot:Workbench)=>snapshot.panels.filter(p=>p.workspaceId===workspaceId);
  if(action==="recover"||action==="discard")return;
  if(!validTarget(latest,workspaceId)||(!validTarget(original,workspaceId)&&!(action==="movePanel"&&original.state===latest.state)))throw Error("conflict");
  if(action==="rename"&&(!target(latest)||!target(original)))throw Error("conflict");
  if(action==="rename"&&(target(latest)?.conflicted||target(original)?.name!==target(latest)?.name&&!original.listGeneration))throw Error("conflict");
  if(action==="createPanel"||action==="movePanel"||action==="reparent"){
   if(action!=="movePanel"&&!same(members(original),members(latest)))throw Error("conflict");
   const {moduleKey,viewKey}=payload as Pick<Member,"moduleKey"|"viewKey">;
   if(action==="reparent"&&!latest.displaced?.some(row=>row.panelId===panelId&&row.moduleKey===moduleKey&&row.viewKey===viewKey))throw Error("conflict");
   const plugin=plugins.find(row=>row.key===moduleKey);
   const view=plugin?.views.find(row=>row.key===viewKey);
   if(!plugin||!view||!permits(plugin,view,members(latest)))throw Error("view_unavailable");
   if(action==="movePanel"){
    const from=(payload as {fromWorkspaceId:string}).fromWorkspaceId;
    if(!latest.panels.some(p=>p.workspaceId===from&&p.panelId===panelId&&p.moduleKey===moduleKey&&p.viewKey===viewKey))throw Error("conflict");
   }else if(!panelId||latest.panels.some(p=>p.panelId===panelId))throw Error("conflict");
  }
  if(action==="removePanel"&&!members(latest).some(p=>p.panelId===panelId))throw Error("conflict");
 }
}
export function transact(current:Workbench,operation:"change"|"preferences",payload:object,requestId:string,recovery?:WorkbenchRecovery,permitted?:(latest:Workbench)=>boolean){
 return serialize(current.context,async()=>{
  await recovery?.before(current,operation,payload);
  const plugins="action" in payload&&(payload.action==="createPanel"||payload.action==="movePanel"||payload.action==="reparent")?await readPlugins():[];
  const target=payload as {action?:string;workspaceId?:string};
  const other=operation==="change"&&target.workspaceId&&target.workspaceId!==current.activeWorkspaceId&&!["recover","discard","create"].includes(target.action??"");
  const latest=await readWorkbench(other?{workspaceId:target.workspaceId}:target.action==="reparent"&&current.orphanCursor?{orphanCursor:current.orphanCursor}:{});
  if(target.action==="movePanel"){
   const source=await readWorkbench();
   if(source.state!==latest.state||source.context!==latest.context)throw Error("conflict");
   latest.panels.push(...source.panels);
  }
  verifyBaseline(current,latest,operation,payload,plugins);
  if(permitted&&!permitted(latest))throw Error("cancelled");
  const command=payload as {action?:string;workspaceId?:string};
  const observed=command.action==="rename"?{observedName:current.workspaces.find(w=>w.id===command.workspaceId)?.name}:command.action==="clearPanels"?{members:current.panels.filter(p=>p.workspaceId===command.workspaceId).map(p=>p.panelId)}:{};
  const fields=operation==="change"?{...payload,...observed,state:latest.state}:payload;
 const input={requestId,context:current.context,...fields};
 const receipt={context:current.context,requestId};
 let result:unknown;
 try{result=await invoke("platform.workspaces."+operation,input);}
 catch(reason){
  const status=await invoke<{outcome:string;result:unknown}|null>("platform.workspaces.outcome",receipt).catch(()=>null);
  if(status?.outcome!=="confirmed"){
   if(status?.outcome==="unknown"||!status&&(!(reason instanceof OperationError)||reason.code==="unknown"))recovery?.protect?.(current,operation,requestId,payload);
   if(recovery)await recovery.refresh(current);
   throw reason;
  }
  result=status.result;
 }
 await invoke("platform.workspaces.forget",receipt).catch(()=>recovery?.refresh(current));
 return result;
 });
}
export const fallbackLayout=(index:number):PanelLayout=>({x:index%2===0?.06:.52,y:.08+(Math.floor(index/2)%3)*.28,width:.42,height:.24,locked:false,viewConfigJson:"{}"});
export function initialLayout(index:number,width=.42,height=.24):PanelLayout{
 const base=fallbackLayout(index);
 return {...base,width,height,x:Math.min(base.x,1-width),y:Math.min(base.y,1-height)};
}
export function panelInitialLayout(index:number,layout:PanelLayout|null,view?:Pick<Declaration,"preferredWidth"|"preferredHeight">):PanelLayout{
 return layout??initialLayout(index,view?.preferredWidth,view?.preferredHeight);
}
export function placedLayout(base:PanelLayout,point:{x:number;y:number}):PanelLayout{
 return {...base,x:Math.min(1-base.width,Math.max(0,point.x)),y:Math.min(1-base.height,Math.max(0,point.y))};
}
export function duplicateLayout(box:PanelLayout){
 return {...box,locked:false};
}
export function full(box:Geometry){return box.x===0&&box.y===0&&box.width===1&&box.height===1;}
export function menuGroups(source:"button"|"panel"|"canvas"|"sidebar",specific:number){
 return {workbench:source!=="button",more:source!=="button"&&specific>0};
}
export function layoutJournal<T>(){
 const past:T[]=[],future:T[]=[];
 return {
  clear(){past.length=0;future.length=0;},
  canUndo:()=>past.length>0,canRedo:()=>future.length>0,
  async apply(before:T,next:T,save:(value:T)=>Promise<void>){
   await save(next);past.push(before);if(past.length>100)past.shift();future.length=0;
  },
  async replay(current:T,redo:boolean,save:(value:T)=>Promise<void>){
   const from=redo?future:past,to=redo?past:future;
   if(!from.length)return;
   await save(from[from.length-1]);from.pop();to.push(current);
  },
 };
}
export function dragSession<T>(save:(next:T)=>Promise<void>){
 let draft:T|undefined;
 return {
  preview(next:T){draft=next;return next;},
  cancel(){draft=undefined;},
  async release(){const final=draft;draft=undefined;if(final!==undefined)await save(final);}
 };
}
