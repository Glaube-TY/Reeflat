import {View,Text,Scroll,host,batch,lifecycle,signal,computed,windowSize,keymap,cleanup,effect,untracked,type ViewRef} from "nsh";
import {Tooltip} from "nsh/base";
import {Input} from "./FormControls";
import {appearanceTokens as theme} from "./native-appearance";
import {translate} from "./language";
import {Board,type BoardActions} from "./Canvas";
import {Titlebar,titlebarHeight,type HostSeed} from "./Startup";
import {openSettings} from "./SettingsWindow";
import {RecoveryBadge,watchRecovery,type WorkspaceRecovery} from "./WorkspaceRecovery";
import type {SettingsScope} from "./SettingsControls";
import {SidebarSeparator} from "./SharedControls";
import {Button,confirmAction,contextMenu,ring,run} from "./ShellControls";
import {layers,presentLayer,layerOpen} from "./LayerHost";
import {assistant,assistantRead,assistantDestination,assistantDrawerAvailable,type AssistantNavigation} from "./assistant";
import {AssistantChat} from "../../plugins/assistant/src/AssistantChat";
import type {Confirmation,Reference} from "../../plugins/assistant/src/types";
import {badgeColors,type NoticeRoute} from "./notification-feed";
import {presentNotificationCenter} from "./Notifications";
import {authorization,warmLayouts,syncAttention,refreshSyncAttention,workbenchReceiver,type Receiver,navigationQueue,confirmSelection,validTarget,allocate,invoke,readWorkbench,transact,type Locale,type Plugin,type Member,type Workbench,type Sidebar} from "./workbench";

type Workspace=Workbench["workspaces"][number];
const sidebarKey="workspace-sidebar";
const minimumSidebar=192;
export const sidebarLimit=(available:number)=>Math.min(480,available-589);
type Activation={deliveryId:string;expiresAt:number;route:NoticeRoute};
function validNotice(route:NoticeRoute){
 const text=(value:unknown)=>typeof value==="string"&&value.length>0;
 if(route?.center===true&&route.jobId===undefined)return !route.moduleKey&&!route.viewKey&&!route.detail;
 if(!text(route?.jobId))return false;
 return route.center===true?!route.moduleKey&&!route.viewKey&&!route.detail:
  route.center===undefined&&text(route.moduleKey)&&text(route.viewKey)&&text(route.detail?.operationKey)&&text(route.detail?.entityId);
}
export function Desktop(props:{snapshots?:Receiver;recovery?:WorkspaceRecovery;registerNotice:(open:(route:NoticeRoute)=>Promise<void>)=>void;appearance:SettingsScope["appearance"];seed:HostSeed;locale:Locale;initial:Workbench;plugins:Plugin[];unread:number}){
 const zh=()=>props.locale==="zh",t=(key:string)=>translate(props.locale,"workbench."+key);
 const snapshots=props.snapshots??workbenchReceiver(props.initial),current=snapshots.current,editing=signal(host.params.action==="edit"),fullscreen=signal(false);
 const width=signal(192),draft=signal<(Workspace&{targetId?:string;requestId?:string;baseline:Workbench})|null>(null),name=signal(""),drop=signal(-1);
 const drawerOpen=()=>layerOpen("workspace-popover");
 const narrow=computed(()=>sidebarLimit(windowSize().width)<minimumSidebar),hidden=computed(()=>narrow()||!current().preferences.workspaceSidebarVisible||drawerOpen());
 const sidebarWidth=computed(()=>Math.max(minimumSidebar,Math.min(width(),sidebarLimit(windowSize().width))));
 const top=()=>props.seed.desktop&&!fullscreen()?titlebarHeight:0;
 const rows=computed(()=>current().workspaces);
 const displayed=signal<string|null>(null),entering=signal(""),requested=signal("");
 const queue=navigationQueue();
 type Place={id:string;used:number;snapshot:Workbench;actions?:BoardActions;settled?:boolean};
 const seats=Array.from({length:8},()=>signal<Place|undefined>(undefined));
 let clock=0,alive=true,selecting=0,selectionIntent=0;
 const places=()=>seats.flatMap(seat=>seat()?[seat()!]:[]);
 const find=(id:string|null)=>places().find(place=>place.id===id);
 const front=()=>find(displayed())?.actions;
 const background=()=>places().filter(place=>place.id!==displayed()&&place.id!==entering()).sort((a,b)=>a.used-b.used);
 const releaseBackground=()=>background().some(place=>place.actions?.releaseOne());
 function prepare(id:string,snapshot=current()){
  const existing=find(id);
  if(existing){existing.snapshot=snapshot;return existing;}
  if(places().length===seats.length){
   const oldest=background().find(place=>place.actions?.canSwitch()&&!place.actions.protected());
   if(!oldest)return;
   seats.find(seat=>seat()===oldest)!.set(undefined);
  }
  const place:Place={id,snapshot,used:++clock};
  seats.find(seat=>!seat())!.set(place);
  return place;
 }
 let gesture:{id:string;start:number;baseline:Workbench}|undefined;
 function cancelMove(){gesture=undefined;drop.set(-1);}
 cleanup(()=>{cancelMove();alive=false;queue.dispose();});
 let saved:Sidebar,composing=false,workspaceNameFocused=false,settingsButton:ViewRef,syncButton:ViewRef,assistantButton:ViewRef;
 run(async()=>{saved=await invoke<Sidebar>("platform.ui.sidebars.read");width.set(saved.widths[sidebarKey]??192);});
 const commitWidth=(next:number)=>run(async()=>{
  if(!saved||hidden())return;
  try{saved=await invoke<Sidebar>("platform.ui.sidebars.write",{state:saved.state,key:sidebarKey,width:Math.round(next)});}
  finally{width.set(saved.widths[sidebarKey]??192);}
 });
 async function toggle(){
  if(narrow()){if(layers.top()?.key==="workspace-popover")await layers.dismiss("programmatic");else popup();return;}
  if(!await leave())return;
  const preferences=current().preferences;
  await transact(current(),"preferences",{preferences:{...preferences,id:preferences.id??await allocate(),workspaceSidebarVisible:!preferences.workspaceSidebarVisible}},await allocate(),props.recovery);
  await snapshots.reload();
  if(layers.top()?.key==="workspace-popover")await layers.dismiss("programmatic");
 }
 async function leave(){
  const board=front();
  return !board||await board.leave();
 }
 function present(place:Place){
  batch(()=>{
   editing.set(false);
   if(displayed()!==place.id)deliveries.set([]);
   place.used=++clock;
   displayed.set(place.id);entering.set("");requested.set("");
  });
 }
 function preview(id:string,snapshot=current()){
  const place=prepare(id,snapshot);
  if(place)entering.set(displayed()===id?"":id);
  return place;
 }
 effect(()=>{
  const id=displayed(),state=current(),plugins=props.plugins;
  if(!id||entering()||lifecycle()!=="active")return;
  const controller=new AbortController();
  const frame=requestAnimationFrame(()=>void warmLayouts(state,plugins,()=>alive&&!entering()&&displayed()===id,id,controller.signal));
  cleanup(()=>{cancelAnimationFrame(frame);controller.abort();});
 });
 function select(workspaceId:string,prepared=false,pure=false,allowed?:()=>boolean){
  if(!allowed)selectionIntent++;
  const context=current().context,access=authorization();
  const immediate=()=>{
   requested.set(workspaceId);
   if((!current().panelWorkspace||current().panelWorkspace===workspaceId)&&validTarget(current(),workspaceId)&&!editing()&&!layers.top()&&front()?.canSwitch())preview(workspaceId);
  };
  return queue.schedule(pure,async latest=>{
   selecting++;
   try{
    const cached=find(workspaceId)?.snapshot;
    const destination=!current().panelWorkspace||current().panelWorkspace===workspaceId?current():
     cached&&cached.state===current().state&&cached.context===context?cached:await readWorkbench({workspaceId});
    const valid=()=>alive&&latest()&&authorization()===access&&current().context===context&&destination.context===context&&validTarget(destination,workspaceId)&&
     (!allowed||allowed()&&(displayed()===workspaceId||!front()?.protected()));
    if(!valid())throw Error("conflict");
    const source=front();
    if(displayed()!==workspaceId&&!prepared&&source&&!source.canSwitch()&&!await source.leave())throw Error("cancelled");
    if(source!==front()&&displayed()!==workspaceId)return;
    if(!valid())return;
    const place=preview(workspaceId,destination);
    if(!place)throw Error("view_unavailable");
    await confirmSelection(snapshots,workspaceId,context,valid,destination);
    if(!valid())return;
    if(find(workspaceId)!==place)throw Error("cancelled");
    present(place);
    if(valid()&&layers.top()?.key==="workspace-popover")await layers.dismiss("programmatic");
   }catch(error){
    if(alive&&latest()){
     const actual=await snapshots.reload().catch(()=>null);
     if(!latest())return;
     if(!actual||actual.context!==context)throw error;
     const confirmed=find(current().activeWorkspaceId);
     if(confirmed&&validTarget(current(),confirmed.id)&&front()?.canSwitch())present(confirmed);
     else if(!displayed()||!validTarget(current(),displayed()!))reconcile();
     throw error;
    }
   }finally{
    selecting--;
    if(latest()){entering.set("");requested.set("");}
   }
  },allowed?undefined:immediate);
 }
 async function change(fields:object,after?:()=>Promise<void>,append?:(member:Member)=>Promise<void>,baseline=current(),requestId?:string,allowed?:()=>boolean){
  if(!append&&!await leave())throw Error("cancelled");
  const permitted=allowed?(latest:Workbench)=>{
   const {workspaceId,fromWorkspaceId,moduleKey,viewKey}=fields as Member&{fromWorkspaceId?:string};
   return allowed()&&latest.activeWorkspaceId===(fromWorkspaceId??workspaceId)&&
    (!append||!latest.panels.some(panel=>panel.moduleKey===moduleKey&&panel.viewKey===viewKey));
  }:undefined;
  await transact(baseline,"change",fields,requestId??await allocate(),props.recovery,permitted);
  try{
   await after?.();
   const ticket=snapshots.begin(),next=await readWorkbench();
   if(next.context!==baseline.context)throw Error("workspace_changed");
   const member=next.panels.find(panel=>panel.panelId===("panelId" in fields?fields.panelId:""));
   if(append&&member&&next.activeWorkspaceId===current().activeWorkspaceId&&JSON.stringify(next.panels.filter(panel=>panel!==member))===JSON.stringify(current().panels)){
    Object.assign(current(),next);await append(member);
   }else snapshots.accept(next,ticket);
  }catch{
   await snapshots.reload().catch(()=>{});
   throw Error("saved_refresh_failed");
  }
 }
 let submitting=false;
 if(props.recovery){
  props.recovery.resolved=id=>{if(draft()?.requestId===id)draft.set(null);};
  watchRecovery({current,recovery:props.recovery,locale:()=>props.locale,mobile:false,reload:async()=>{await snapshots.reload();}});
 }
 function begin(workspace?:Workspace){
  if(submitting||draft())return;
  composing=false;workspaceNameFocused=false;name.set(workspace?.name??"");
  draft.set({id:workspace?.id??"",name:workspace?.name??"",baseline:current()});
 }
 async function submit(){
  const row=draft();
  if(!row||composing||submitting)return;
  const raw=name(),next=raw.trim();
  if(!next||next===row.name){draft.set(null);return;}
  submitting=true;
  try{
   row.targetId??=row.id||await allocate();
   row.requestId??=await allocate();
   if(row!==draft()||name()!==raw||composing)return;
   await change({action:row.id?"rename":"create",workspaceId:row.targetId,name:next},undefined,undefined,row.baseline,row.requestId);
   draft.set(null);
   if(!row.id)try{await select(row.targetId,true);}catch{throw Error("created_not_selected");}
  }catch(reason){
   if(reason instanceof Error&&reason.message==="saved_refresh_failed")draft.set(null);
   if(props.recovery?.entries(current()).some(item=>item.requestId===row.requestId)){
    draft.set(null);return;
   }
   throw reason;
  }finally{submitting=false;}
 }
 function reorder(index:number,to:number,baseline=current()){
  const list=baseline.workspaces;
  if(to<0||to>=list.length||index===to||!list[index])return;
  return change({action:"reorder",workspaceId:list[index].id,leftId:list[to-(to<index?1:0)]?.id??baseline.leftId??"",rightId:list[to+(to>index?1:0)]?.id??baseline.rightId??"",listGeneration:baseline.listGeneration},undefined,undefined,baseline);
 }
 const needsAttention=()=>syncAttention(current().context);
 const syncLabel=()=>translate(props.locale,"settings.section.sync")+(needsAttention()?" · "+translate(props.locale,"settings.syncNeedsAttention"):"");
 effect(()=>{
  if(lifecycle()==="active")untracked(()=>{void refreshSyncAttention(current().context,props.seed.browser);});
 });
 function settings(initial?:string){
  if(layers.top()?.key==="workspace-popover"){
   run(async()=>{if(await layers.dismiss("programmatic"))settings(initial);});
   return;
  }
  openSettings({seed:props.seed,locale:()=>props.locale,appearance:props.appearance,current,change,recovery:props.recovery,
   reload:async()=>{
    await snapshots.reload();
    saved=await invoke<Sidebar>("platform.ui.sidebars.read");
   },
   preferences:async patch=>{
    const previous=current().preferences;
    const preferences={...previous,id:previous.id??await allocate(),...patch};
    await transact(current(),"preferences",{preferences},await allocate(),props.recovery);
    await snapshots.reload();
   }
  },top(),()=>(hidden()?expand:initial==="sync"?syncButton:settingsButton)?.focus(),initial);
 }
 if(host.params.action==="settings")requestAnimationFrame(()=>settings());
 let bell:ViewRef|undefined;
 const notices=(highlight?:string,permitted?:()=>boolean)=>presentNotificationCenter({locale:props.locale,trigger:hidden()?undefined:bell,compact:hidden(),navigate:openNotice,highlight,permitted});
 async function existingPanel(moduleKey:string,viewKey:string){
  const board=current();
  const local=board.panels.find(panel=>panel.workspaceId===displayed()&&panel.moduleKey===moduleKey&&panel.viewKey===viewKey);
  if(local||!board.panelWorkspace)return local;
  const remote=await readWorkbench({moduleKey,viewKey});
  if(board.context!==remote.context||board.state!==remote.state)throw Error("conflict");
  return remote.panels.find(panel=>panel.moduleKey===moduleKey&&panel.viewKey===viewKey);
 }
 async function openNotice(route:NoticeRoute,permitted:()=>boolean=()=>true){
  const context=current().context,intent=selectionIntent,access=authorization(),layer=layers.top();
  const authorized=()=>alive&&intent===selectionIntent&&context===current().context&&authorization()===access&&permitted();
  const valid=()=>authorized()&&!draft()&&!editing()&&!gesture&&layers.top()===layer&&(!layer||layer.key==="notification-center");
  if(!valid()||selecting||entering()||requested())throw Error("cancelled");
  if(route.center){await notices(route.jobId,authorized);return;}
  const {moduleKey,viewKey,detail}=route;
  if(!moduleKey||!viewKey)throw Error("view_unavailable");
  const existing=await existingPanel(moduleKey,viewKey);
  const destination=existing?.workspaceId??displayed();
  if(!destination||!valid())throw Error("view_unavailable");
  if(destination!==displayed())await select(destination,false,true,valid);
  const board=front();
  const visible=()=>valid()&&board===front()&&displayed()===destination&&current().activeWorkspaceId===destination;
  if(!visible()||!board)throw Error("cancelled");
  await board.reachNotice({moduleKey,viewKey,detail,focus:true},visible,!!existing);
  if(!authorized()||board!==front()||current().activeWorkspaceId!==destination)throw Error("cancelled");
  if(layer?.key==="notification-center"&&layers.top()===layer)await layers.dismiss("programmatic");
 }
 props.registerNotice(openNotice);
 if(props.seed.desktop){
  const seen=new Set<string>();
  let chain=Promise.resolve(),queued=0;
  const acknowledge=(deliveryId:string,status:"opened"|"rejected")=>host.call("notification.ack",JSON.stringify({deliveryId,status})).catch(()=>{});
  cleanup(host.on("notification.activate",packet=>{
   if(!alive||typeof packet!=="string"||packet.length>16384)return;
   let activation:Activation;
   try{activation=JSON.parse(packet);}catch{return;}
   const {deliveryId,expiresAt,route}=activation??{};
   if(typeof deliveryId!=="string"||!/^\d{1,20}$/.test(deliveryId)||seen.has(deliveryId))return;
   seen.add(deliveryId);
   if(seen.size>128)seen.delete(seen.values().next().value!);
   const intent=selectionIntent,access=authorization(),context=current().context;
   const permitted=()=>alive&&intent===selectionIntent&&authorization()===access&&current().context===context&&Date.now()<expiresAt;
   if(queued>=16||!Number.isSafeInteger(expiresAt)||!permitted()||!validNotice(route)){
    void acknowledge(deliveryId,"rejected");return;
   }
   queued++;
   chain=chain.then(async()=>{
    let status:"opened"|"rejected"="rejected";
    try{
     await openNotice(route,permitted);
     if(permitted())status="opened";
    }catch(error){if(permitted())run(()=>{throw error;});}
    finally{queued--;if(alive)void acknowledge(deliveryId,status);}
   });
  }));
  requestAnimationFrame(()=>{if(alive&&(!displayed()||front()?.frameReady()))void host.call("notification.ready",true).catch(()=>{});});
 }
 const deliveries=signal<{serial:number;item:Reference}[]>([]),badge=signal(0);
 const ready=()=>assistantDrawerAvailable(props.seed.safeMode,props.plugins);
 let serial=0,leaving=async()=>true,latest=0;
 async function refreshBadge(){
  if(!ready()){badge.set(0);return;}
  const id=++latest;
  const rows=await assistantRead<Confirmation[]>(current().context,"confirmations.list").catch(()=>undefined);
  if(rows&&id===latest)badge.set(rows.filter(row=>!row.transport&&row.status==="pending").length);
 }
 effect(()=>{assistant.changes();ready();untracked(()=>void refreshBadge());});
 const closeAssistant=()=>layers.top()?.key==="assistant-drawer"?layers.dismiss("programmatic"):Promise.resolve(!layerOpen("assistant-drawer"));
 function openAssistant(toggle=true){
  if(!ready()||editing()||!displayed())return false;
  if(layerOpen("assistant-drawer")){if(toggle&&layers.top()?.key==="assistant-drawer")void closeAssistant();return true;}
  if(layers.top())return false;
  leaving=async()=>true;
  presentLayer({key:"assistant-drawer",kind:"drawer",placement:"drawer",keyboard:true,titlebar:top(),
   beforeClose:()=>leaving(),returnFocus:()=>assistantButton?.focus(),content:()=><View style={{width:Math.min(420,windowSize().width),height:windowSize().height-top(),backgroundColor:theme().surface,borderTopLeftRadius:10,borderWidth:1,borderColor:theme()["border-soft"],overflow:"hidden"}}>
    <AssistantChat locale={props.locale} navigation={{...navigation,openPanel}} visible={()=>layerOpen("assistant-drawer")} writable={()=>ready()&&layerOpen("assistant-drawer")} guard={action=>leaving=action} drawer focus/>
   </View>});
  return true;
 }
 async function toExisting(moduleKey:string,detail?:{operationKey:string;entityId:string},focus=false,create=false){
  const existing=await existingPanel(moduleKey,"main");
  if(!existing&&!create)throw Error("main_view_required");
  if(existing&&existing.workspaceId!==displayed()){
   await select(existing.workspaceId);
   if(current().activeWorkspaceId!==existing.workspaceId)throw Error("cancelled");
   if(displayed()!==existing.workspaceId)throw Error("cancelled");
  }
  const board=front();
  if(!board)throw Error("view_unavailable");
  await board.reach({moduleKey,viewKey:"main",detail,focus,create});
 }
 async function openPanel(){if(await closeAssistant())await toExisting("assistant",undefined,false,true);}
 const navigation:AssistantNavigation={
  identity:()=>current().context+"/"+(displayed()??""),
  appearance:props.appearance,touch:narrow,handoff:()=>deliveries()[0],
  consume:value=>deliveries.set(deliveries().filter(row=>row.serial!==value)),
  async share(item){
   assistantDestination(item);
   if(!openAssistant(false))throw Error("view_unavailable");
   deliveries.set([...deliveries(),{serial:++serial,item}]);
  },
  async openReference(item){
   const target=assistantDestination(item);
   if(await closeAssistant())await toExisting(target.moduleKey,target.detail,target.focus);
  },
  openSettings:()=>run(async()=>{if(await closeAssistant())settings("agent");}),
 };
 cleanup(keymap.bind("alt+a",()=>openAssistant(false),{when:"always",overFocused:true,repeat:false}));
 const global=()=>[{label:editing()?(zh()?"完成编辑":"Done"):t("editWorkbench"),press:()=>editing.set(!editing())},{label:zh()?"工作台设置":"Workbench settings",press:()=>settings()}];
 function finishBlurredName(){
  const workspace=draft();
  if(workspace&&!composing&&!workspaceNameFocused&&!props.recovery?.blocked(current(),"change",{workspaceId:workspace.id}))run(submit);
 }
 function editor(){
  return <View style={{height:32,borderRadius:6,borderWidth:1,borderColor:theme()["input-focus-border"],backgroundColor:theme()["input-bg"],paddingHorizontal:8}} onKeyDown={event=>{if(event.key==="Escape"&&!submitting&&!composing&&!event.isComposing)draft.set(null);}}>
   <Input variant="compact" ref={node=>requestAnimationFrame(()=>node?.focus())} accessibilityLabel={t("workspaceName")} value={name()} maxLength={1024} onChange={event=>{if(!submitting)name.set(event.value);}}
    onCompositionChange={event=>{composing=event.composing;if(!composing&&!workspaceNameFocused){const workspace=draft();requestAnimationFrame(()=>{if(draft()===workspace)finishBlurredName();});}}}
    onSubmit={()=>run(submit)} onFocus={()=>workspaceNameFocused=true} onBlur={()=>{workspaceNameFocused=false;finishBlurredName();}} style={{paddingHorizontal:8}}/>
  </View>;
 }
 function workspace(row:Workspace,index:number){
  const selected=()=>row.id===(entering()||displayed());
  let origin:ViewRef,dragging=false;
  function finish(){
   const active=gesture,target=drop();
   cancelMove();
   if(!active||row.id!==active.id||target<0)return;
   const from=active.baseline.workspaces.findIndex(item=>item.id===active.id);
   if(from>=0)run(()=>reorder(from,target>from?target-1:target,active.baseline));
  }
  async function restore(){
   const baseline=current(),page=await readWorkbench({workspaceId:row.id,restore:true});
   const anchors=page.workspaces.find(item=>item.id===row.id)?.restore;
   if(!anchors||page.context!==baseline.context||page.state!==baseline.state||current()!==baseline)throw Error("conflict");
   if(anchors.leftId!==(rows()[index-1]?.id??baseline.leftId??""))await change({action:"reorder",workspaceId:row.id,...anchors,listGeneration:baseline.listGeneration},undefined,undefined,baseline);
  }
  const remove=()=>confirmAction(props.locale,t("removeWorkspace2")+row.name,t("removeWorkspace"),()=>change({action:"remove",workspaceId:row.id}),origin);
  return <View ref={node=>origin=node} role="button" focusable accessibilityLabel={row.name} accessibilityState={{selected:selected()}} focusVisibleStyle={ring()} class="justify-center"
   style={{height:32,paddingHorizontal:11,borderWidth:1,borderColor:requested()===row.id?theme().accent:"transparent",borderRadius:parseFloat(theme().radius),borderCurve:"continuous",backgroundColor:selected()?theme()["sidebar-selected-bg"]:"transparent"}}
   hoverStyle={{backgroundColor:selected()?theme()["sidebar-selected-bg"]:theme()["row-hover-bg"]}}
   onPress={()=>{if(!dragging)run(select(row.id,false,true));}}
   onContextMenu={event=>contextMenu("sidebar",event.pagePosition,[{label:t("newWorkspace"),press:()=>begin()},{label:t("rename"),press:()=>begin(row)},...(row.restorable?[{label:zh()?"恢复上次位置":"Restore previous position",press:()=>run(restore)}]:[]),{label:t("removeWorkspace"),press:remove}],global(),props.locale,origin)}
   onKeyDown={event=>{if(event.modifiers.alt&&["ArrowUp","ArrowDown"].includes(event.key))run(()=>reorder(index,index+(event.key==="ArrowUp"?-1:1)));}}
   onBlur={()=>{if(gesture?.id===row.id)cancelMove();}}
   onTouchStart={event=>{cancelMove();gesture={id:row.id,start:event.pageY,baseline:current()};dragging=false;}}
   onTouchMove={event=>{
    if(gesture?.id!==row.id)return;
    const delta=event.pageY-gesture.start;if(Math.abs(delta)<5){drop.set(-1);return;}
    dragging=true;drop.set(Math.max(0,Math.min(rows().length,index+Math.floor(delta/36)+1)));
   }}
   onTouchCancel={cancelMove} onTouchEnd={finish}>
   <Text style={{numberOfLines:1,textOverflow:"ellipsis",fontSize:14,fontWeight:selected()?600:400,color:selected()?theme()["sidebar-selected-text"]:theme().text}}>{row.name}</Text>
   {(drop()===index||drop()===rows().length&&index===drop()-1)&&<View class="absolute" style={{left:4,right:4,height:2,top:drop()===index?-2:31,backgroundColor:theme().accent}}/>}
  </View>;
 }
 async function browse(cursor:string,orphans=false){
  if(draft()||gesture||selecting)return;
  const base=current(),ticket=snapshots.begin();
  const page=await readWorkbench(orphans?{orphanCursor:cursor}:{cursor});
  if(orphans)Object.assign(page,{workspaces:base.workspaces,previousCursor:base.previousCursor,nextCursor:base.nextCursor,leftId:base.leftId,rightId:base.rightId});
  if(base.state!==page.state||base.selectionState!==page.selectionState||!snapshots.accept(page,ticket))throw Error("conflict");
 }
 function sidebar(floating:boolean){

  return <View testID="workspace-island" style={{width:floating?Math.min(windowSize().width-16,sidebarWidth()):sidebarWidth()-16,
   height:floating?Math.max(0,windowSize().height-top()-16):"100%",
   paddingHorizontal:6,paddingVertical:8,borderRadius:parseFloat(theme()["popover-radius"]),borderCurve:"continuous",borderWidth:1,
   borderColor:theme()[floating?"popover-border":"border-soft"],backgroundColor:theme().surface,boxShadow:theme()[floating?"popover-shadow":"card-shadow"]}}>
   {props.seed.browser&&ready()&&<View class="flex-row items-center justify-end" style={{paddingRight:8,height:40}}><View><Button icon="reeflat-assistant" variant="icon" label={zh()?"AI 助理":"AI assistant"} bind={node=>assistantButton=node} press={async()=>{if(floating&&layers.top()?.key==="workspace-popover"&&!await layers.dismiss("programmatic"))return;openAssistant();}}/>{badge()>0&&<Text class="absolute" style={{right:0,top:0,color:theme().danger,fontSize:10,pointerEvents:"none"}}>{Math.min(99,badge())}</Text>}</View></View>}
   <Scroll class="flex-1" onContextMenu={event=>contextMenu("sidebar",event.pagePosition,[{label:t("newWorkspace"),press:()=>begin()}],global(),props.locale)}>
    <View style={{gap:4,paddingTop:4,paddingBottom:8}}>
     {!!current().previousCursor&&<Button variant="text" label={zh()?"上一组":"Previous"} disabled={!!draft()} press={()=>browse(current().previousCursor!)}/>}
     {rows().map((row,index)=>draft()?.id===row.id?editor():workspace(row,index))}
     {!!current().nextCursor&&<Button variant="text" label={zh()?"下一组":"Next"} disabled={!!draft()} press={()=>browse(current().nextCursor!)}/>}
     {draft()?.id===""&&editor()}
     {!!current().orphanPrevious&&<Button variant="text" label={zh()?"上一组待归位":"Previous unassigned"} press={()=>browse(current().orphanPrevious!,true)}/>}
     {(current().displaced??[]).map(panel=><View style={{gap:4,paddingVertical:6}}>
      <Text style={{color:theme().text,fontSize:13}}>{(zh()?"待归位 · ":"Unassigned · ")+panel.parentName+" / "+panel.moduleKey}</Text>
      <Button label={zh()?"恢复工作区":"Restore workspace"} press={()=>change({action:"recover",workspaceId:panel.workspaceId})}/>
      {displayed()&&<Button label={zh()?"移到当前工作区":"Move here"} press={()=>front()?.reparent(panel)}/>}
      <Button label={zh()?"删除面板":"Delete panel"} press={()=>confirmAction(props.locale,panel.moduleKey,zh()?"删除面板":"Delete panel",()=>change({action:"discard",workspaceId:panel.workspaceId,panelId:panel.panelId}))}/>
     </View>)}
     {!!current().orphanNext&&<Button variant="text" label={zh()?"下一组待归位":"Next unassigned"} press={()=>browse(current().orphanNext!,true)}/>}
    </View>
   </Scroll>
   <View testID="workspace-tools" class="flex-row items-center flex-wrap" style={{paddingTop:floating?14:8,justifyContent:"space-between",borderTopWidth:1,borderColor:theme()["border-soft"]}}>
    <View><Button variant="icon" label={zh()?"设置":"Settings"} icon="reeflat-settings" bind={node=>settingsButton=node} press={()=>settings()}/><RecoveryBadge recovery={props.recovery} current={current}/></View>
    <View tooltip={<Tooltip style={{padding:6,borderRadius:6,backgroundColor:theme()["menu-bg"]}}><Text style={{fontSize:12,color:theme().text}}>{syncLabel()}</Text></Tooltip>}>
     <Button variant="icon" label={syncLabel()} icon="reeflat-sync" bind={node=>syncButton=node} press={()=>settings("sync")}/>
     {needsAttention()&&<View testID="sync-attention" class="absolute" style={{right:3,top:3,width:6,height:6,borderRadius:3,backgroundColor:theme().warning,pointerEvents:"none"}}/>}
    </View>
    <View>
     <Button variant="icon" label={t("notifications")} icon="reeflat-bell" bind={node=>bell=node} press={()=>notices()}/>
     {props.unread>0&&<View testID="unread-badge" class="absolute items-center" style={{top:-5,right:props.unread>9?-7:-5,paddingHorizontal:6,height:19,borderRadius:6,borderWidth:1,borderColor:theme()["tag-border"],backgroundColor:badgeColors(theme()).backgroundColor,pointerEvents:"none"}}><Text style={{fontSize:11.2,color:badgeColors(theme()).color}}>{props.unread>9?"9+":props.unread}</Text></View>}
    </View>
    <Button variant="icon" icon="reeflat-add" label={t("newWorkspace")} press={()=>begin()}/>
    <Button variant="icon" icon={floating&&!narrow()?"reeflat-sidebar-expand":"reeflat-sidebar-collapse"} label={t("workspaceSidebar")} press={toggle}/>
   </View>
  </View>;
 }
 function reconcile(){
  const state=current();
  for(const seat of seats)if(seat()&&!state.nextCursor&&!state.previousCursor&&!validTarget(state,seat()!.id))seat.set(undefined);
  const id=state.activeWorkspaceId;
  const previous=displayed();
  if(previous&&(validTarget(state,previous)||state.previousCursor||state.nextCursor)&&id&&validTarget(state,id)&&previous!==id){
   if(!selecting)run(()=>select(id,false,true));
   return;
  }
  if(id&&validTarget(state,id)&&prepare(id))displayed.set(id);
  else displayed.set(null);
 }
 effect(()=>{
  const state=current();
  untracked(()=>{if(!selecting||displayed()&&!validTarget(state,displayed()!))reconcile();});
 });
 let minimum="";
 function windowMinimum(width:number,height:number){
  if(!props.seed.desktop)return;
  const packet=JSON.stringify({width:Math.ceil(width),height:Math.ceil(height)});
  if(packet===minimum)return;
  minimum=packet;
  void host.call("window.minimum",packet).catch(()=>{if(minimum===packet)minimum="";});
 }
 effect(()=>{if(!displayed())windowMinimum(0,0);});
 cleanup(()=>windowMinimum(0,0));
 const boards=seats.map(seat=>computed(()=>{
  const place=seat();
  if(!place)return;
  return untracked(()=>{
   const workspaceId=place.id,visible=()=>!entering()&&displayed()===workspaceId;
   const owner:AssistantNavigation={...navigation,identity:()=>current().context+"/"+workspaceId,handoff:()=>visible()?navigation.handoff():undefined};
   const model=()=>{const value=current();if(!value.panelWorkspace||value.panelWorkspace===workspaceId)place.snapshot=value;return place.snapshot;};
   const preparing=()=>entering()===workspaceId;
   return <View class="absolute" accessibilityElementsHidden={!visible()} style={{left:0,top:0,bottom:0,right:0,visibility:visible()||preparing()?"visible":"hidden",pointerEvents:visible()?"auto":"none"}}>
    <Board workspaceId={workspaceId} releaseBackground={releaseBackground} minimum={windowMinimum} newWorkspace={()=>{editing.set(false);if(hidden()&&!drawerOpen())popup();begin();}}
      visible={visible()} entering={entering()===workspaceId} assistant={owner} attach={actions=>place.actions=actions} mounted={()=>place.settled=true} current={model()} plugins={props.plugins} locale={props.locale} top={top()} settings={()=>settings()} edit={visible()&&editing()} setEdit={editing.set} change={(fields,after,append,allowed)=>change(fields,after,append,current(),undefined,allowed)}/>
   </View>;
  });
 }));
 let expand:ViewRef;
 const popup=()=>{if(!layers.top())presentLayer({key:"workspace-popover",kind:"popover",placement:"sidebar",returnFocus:()=>expand?.focus(),titlebar:top(),content:()=>sidebar(true)});};
 cleanup(keymap.bind("alt+b",()=>{if(!layers.top()&&!composing)run(toggle);},{when:"always",repeat:false}));
 return <View class="flex-1" style={{backgroundColor:theme().canvas}}>
  {props.seed.desktop&&<Titlebar onDeactivate={cancelMove} name={props.seed.spaceName||"Reeflat"} locale={props.locale} assistant={ready()?()=>openAssistant():undefined} assistantBadge={badge()} assistantBind={node=>assistantButton=node} fullscreen={fullscreen.set}/>}

  <View testID="workspace-frame" class="flex-1 flex-row">
   {hidden()?<View class="items-center" accessibilityElementsHidden={drawerOpen()} style={{width:40,paddingVertical:8,visibility:drawerOpen()?"hidden":"visible"}}>
    <Button variant="icon" label={t("workspaceSidebar")+" (Alt+B)"} testID="expand-navigation" icon="reeflat-sidebar-expand" bind={node=>expand=node} press={narrow()?popup:toggle}/>
    <View class="flex-1"/>
    <Button variant="icon" label={zh()?"设置":"Settings"} icon="reeflat-settings" bind={node=>settingsButton=node} press={()=>settings()}/>
   </View>:<View style={{padding:8,width:sidebarWidth()}}>{sidebar(false)}</View>}
   <View class="flex-1">{boards.map(board=>board())}</View>
   {!displayed()&&current().workspaces.length===0&&<View class="absolute items-center justify-center" style={{top:0,left:hidden()?40:sidebarWidth(),bottom:0,right:0,gap:16}}>
    <Text style={{fontSize:24,fontWeight:600,color:theme().text}}>{zh()?"欢迎使用 Reeflat":"Welcome to Reeflat"}</Text>
    <Button variant="primary" height={44} label={t("newWorkspace")} press={()=>{if(hidden())popup();begin();}}/>
    <Button variant="text" height={44} label={zh()?"账号与同步":"Account and sync"} press={()=>settings("sync")}/>
   </View>}
   {!hidden()&&
    <View class="absolute flex-row" style={{left:sidebarWidth()-4,width:8,top:0,bottom:0}}>
     <SidebarSeparator name={sidebarKey} width={sidebarWidth()} min={minimumSidebar} max={sidebarLimit(windowSize().width)} container={windowSize().width} onResize={width.set} onCommit={commitWidth}/>
    </View>}
  </View>
 </View>;
}
