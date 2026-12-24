import {View,Text,Scroll,host,signal,computed,windowSize,keymap,cleanup,effect,untracked,type ViewRef} from "nsh";
import {Input} from "nsh/base";
import {appearanceTokens as theme} from "./native-appearance";
import {translate} from "./language";
import {Board,type BoardActions} from "./Canvas";
import {Titlebar,type HostSeed} from "./Startup";
import {openSettings} from "./SettingsWindow";
import {RecoveryBadge,watchRecovery,type WorkspaceRecovery} from "./WorkspaceRecovery";
import type {SettingsScope} from "./SettingsControls";
import {SidebarSeparator} from "./SharedControls";
import {Button,confirmAction,contextMenu,ring,run} from "./ShellControls";
import {layers,presentLayer,layerOpen} from "./LayerHost";
import {assistant,assistantDestination,assistantDrawerAvailable,type AssistantNavigation} from "./assistant";
import {AssistantChat} from "../../plugins/assistant/src/AssistantChat";
import type {Confirmation,Reference} from "../../plugins/assistant/src/types";
import {badgeColors,type NoticeRoute} from "./notification-feed";
import {presentNotificationCenter} from "./Notifications";
import {workbenchReceiver,type Receiver,serialize,allocate,invoke,readWorkbench,transact,type Locale,type Plugin,type Member,type Workbench,type Sidebar} from "./workbench";

type Workspace=Workbench["workspaces"][number];
const sidebarKey="workspace-sidebar";
export function Desktop(props:{snapshots?:Receiver;recovery?:WorkspaceRecovery;registerNotice:(open:(route:NoticeRoute)=>Promise<void>)=>void;appearance:SettingsScope["appearance"];seed:HostSeed;locale:Locale;initial:Workbench;plugins:Plugin[];unread:number}){
 const zh=()=>props.locale==="zh",t=(key:string)=>translate(props.locale,"workbench."+key);
 const snapshots=props.snapshots??workbenchReceiver(props.initial),current=snapshots.current,editing=signal(host.params.action==="edit"),fullscreen=signal(false);
 const width=signal(192),draft=signal<(Workspace&{targetId?:string;requestId?:string;baseline:Workbench})|null>(null),name=signal(""),drop=signal(-1);
 const narrow=computed(()=>windowSize().width<=600),hidden=computed(()=>narrow()||!current().preferences.workspaceSidebarVisible);
 const sidebarWidth=computed(()=>Math.min(Math.max(120,width()),480,Math.floor(windowSize().width*.55)));
 const top=()=>props.seed.desktop&&!fullscreen()?34:0;
 const rows=computed(()=>current().workspaces);
 const boardKey=computed(()=>current().activeWorkspaceId);
 let board:BoardActions|undefined;
 let saved:Sidebar,composing=false,workspaceNameFocused=false,settingsButton:ViewRef,assistantButton:ViewRef;
 run(async()=>{saved=await invoke<Sidebar>("platform.ui.sidebars.read");width.set(saved.widths[sidebarKey]??192);});
 const commitWidth=(next:number)=>run(async()=>{
  if(!saved)return;
  try{saved=await invoke<Sidebar>("platform.ui.sidebars.write",{state:saved.state,key:sidebarKey,width:Math.round(next)});}
  finally{width.set(saved.widths[sidebarKey]??192);}
 });
 async function toggle(){
  if(board&&!await board.leave())return;
  const preferences=current().preferences;
  await transact(current(),"preferences",{preferences:{...preferences,id:preferences.id??await allocate(),workspaceSidebarVisible:!preferences.workspaceSidebarVisible}},await allocate(),props.recovery);
  await snapshots.reload();
  if(layers.top()?.key==="workspace-popover")await layers.dismiss("programmatic");
 }
 async function select(workspaceId:string,prepared=false){
  if(workspaceId!==current().activeWorkspaceId){
   if(!prepared&&board&&!await board.leave())throw Error("cancelled");
   const {context}=current();
   await serialize(context,async()=>{
    const latest=await readWorkbench();
    if(context!==latest.context||!latest.workspaces.some(row=>row.id===workspaceId&&!row.conflicted))throw Error("conflict");
    await invoke("platform.workspaces.select",{workspaceId,selectionState:latest.selectionState,context});
    editing.set(false);deliveries.set([]);await snapshots.reload();
   });
  }
  if(layers.top()?.key==="workspace-popover")await layers.dismiss("programmatic");
 }
 async function change(fields:object,after?:()=>Promise<void>,append?:(member:Member)=>Promise<void>,baseline=current(),requestId?:string){
  if(!append&&board&&!await board.leave())throw Error("cancelled");
  await transact(baseline,"change",fields,requestId??await allocate(),props.recovery);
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
 function reorder(index:number,to:number){
  const order=rows().map(row=>row.id);
  if(to<0||to>=order.length||index===to)return;
  order.splice(to,0,order.splice(index,1)[0]);
  return change({action:"reorder",workspaceId:"",order});
 }
 function settings(initial="general"){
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
  },top(),()=>settingsButton?.focus(),initial);
 }
 if(host.params.action==="settings")requestAnimationFrame(()=>settings());
 let bell:ViewRef|undefined;
 const notices=(highlight?:string)=>presentNotificationCenter({locale:props.locale,trigger:hidden()?undefined:bell,compact:hidden(),navigate:openNotice,highlight});
 async function openNotice(route:NoticeRoute){
  if(route.center){await notices(route.jobId);return;}
  const {moduleKey,viewKey,detail}=route;
  if(!board||!moduleKey||!viewKey)throw Error("view_unavailable");
  await board.reach({moduleKey,viewKey,detail});
  if(layers.top()?.key==="notification-center")await layers.dismiss("programmatic");
 }
 props.registerNotice(openNotice);
 if(typeof host.params.action==="string"&&host.params.action.startsWith("{")){
  const route=JSON.parse(host.params.action) as NoticeRoute;
  requestAnimationFrame(()=>run(()=>openNotice(route)));
 }
 const deliveries=signal<{serial:number;item:Reference}[]>([]),badge=signal(0);
 const ready=()=>assistantDrawerAvailable(props.seed.safeMode,props.plugins);
 let serial=0,leaving=async()=>true,latest=0;
 async function refreshBadge(){
  if(!ready()){badge.set(0);return;}
  const id=++latest;
  const rows=await assistant.request<Confirmation[]>("confirmations.list").catch(()=>undefined);
  if(rows&&id===latest)badge.set(rows.filter(row=>!row.transport&&row.status==="pending").length);
 }
 effect(()=>{assistant.changes();ready();untracked(()=>void refreshBadge());});
 const closeAssistant=()=>layers.top()?.key==="assistant-drawer"?layers.dismiss("programmatic"):Promise.resolve(!layerOpen("assistant-drawer"));
 function openAssistant(toggle=true){
  if(!ready()||editing()||!current().activeWorkspaceId)return false;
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
  const panels=current().panels.filter(panel=>panel.moduleKey===moduleKey&&panel.viewKey==="main");
  const existing=panels.find(panel=>panel.workspaceId===current().activeWorkspaceId)??panels[0];
  if(!existing&&!create)throw Error("main_view_required");
  if(existing&&existing.workspaceId!==current().activeWorkspaceId){
   await select(existing.workspaceId);
   if(current().activeWorkspaceId!==existing.workspaceId)throw Error("cancelled");
   await new Promise<void>(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve())));
  }
  if(!board)throw Error("view_unavailable");
  await board.reach({moduleKey,viewKey:"main",detail,focus,create});
 }
 async function openPanel(){if(await closeAssistant())await toExisting("assistant",undefined,false,true);}
 const navigation:AssistantNavigation={
  identity:()=>current().context+"/"+(current().activeWorkspaceId??""),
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
   <Input ref={node=>requestAnimationFrame(()=>node?.focus())} accessibilityLabel={t("workspaceName")} value={name()} maxLength={1024} onChange={event=>{if(!submitting)name.set(event.value);}}
    onCompositionChange={event=>{composing=event.composing;if(!composing&&!workspaceNameFocused){const workspace=draft();requestAnimationFrame(()=>{if(draft()===workspace)finishBlurredName();});}}}
    onSubmit={()=>run(submit)} onFocus={()=>workspaceNameFocused=true} onBlur={()=>{workspaceNameFocused=false;finishBlurredName();}} style={{height:30,fontSize:14,color:theme().text}}/>
  </View>;
 }
 function workspace(row:Workspace,index:number){
  const selected=()=>row.id===current().activeWorkspaceId;
  let start=0,origin:ViewRef,dragging=false;
  const remove=()=>confirmAction(props.locale,t("removeWorkspace2")+row.name,t("removeWorkspace"),()=>change({action:"remove",workspaceId:row.id}),origin);
  return <View ref={node=>origin=node} role="button" focusable accessibilityLabel={row.name} focusVisibleStyle={ring()} class="justify-center"
   style={{height:32,paddingHorizontal:11,borderWidth:1,borderColor:selected()?theme().border:"transparent",borderRadius:6,backgroundColor:selected()?theme()["sidebar-selected-bg"]:"transparent",boxShadow:selected()?theme()["card-shadow"]:undefined}}
   hoverStyle={{backgroundColor:selected()?theme()["sidebar-selected-bg"]:theme()["row-hover-bg"]}}
   onPress={()=>{if(!dragging)run(()=>select(row.id));}}
   onContextMenu={event=>contextMenu("sidebar",event.pagePosition,[{label:t("newWorkspace"),press:()=>begin()},{label:t("rename"),press:()=>begin(row)},{label:t("removeWorkspace"),press:remove}],global(),props.locale,origin)}
   onKeyDown={event=>{if(event.modifiers.alt&&["ArrowUp","ArrowDown"].includes(event.key))run(()=>reorder(index,index+(event.key==="ArrowUp"?-1:1)));}}
   onTouchStart={event=>{start=event.pageY;dragging=false;}}
   onTouchMove={event=>{
    const delta=event.pageY-start;if(Math.abs(delta)<5)return;
    dragging=true;drop.set(Math.max(0,Math.min(rows().length,index+Math.floor(delta/36)+1)));
   }}
   onTouchCancel={()=>drop.set(-1)} onTouchEnd={()=>{const target=drop();drop.set(-1);if(target>=0)run(()=>reorder(index,target>index?target-1:target));}}>
   <Text style={{numberOfLines:1,textOverflow:"ellipsis",fontSize:14,fontWeight:selected()?600:400,color:selected()?theme()["sidebar-selected-text"]:theme().text}}>{row.name}</Text>
   {(drop()===index||drop()===rows().length&&index===drop()-1)&&<View class="absolute" style={{left:4,right:4,height:2,top:drop()===index?-2:31,backgroundColor:theme().accent}}/>}
  </View>;
 }
 function sidebar(floating:boolean){

  return <View style={{width:sidebarWidth(),height:floating?Math.min(windowSize().height*.7,66+36*(rows().length+(draft()?.id===""?1:0))+(props.seed.browser?40:0)):"100%",padding:8,borderRadius:floating?10:0,borderWidth:floating?1:0,borderRightWidth:1,borderColor:theme()[floating?"popover-border":"border-soft"],backgroundColor:theme()["sidebar-bg"]}}>
   {props.seed.browser&&ready()&&<View class="flex-row items-center justify-end" style={{paddingRight:8,height:40}}><View><Button icon="reeflat-assistant" variant="icon" label={zh()?"AI 助理":"AI assistant"} bind={node=>assistantButton=node} press={async()=>{if(floating&&layers.top()?.key==="workspace-popover"&&!await layers.dismiss("programmatic"))return;openAssistant();}}/>{badge()>0&&<Text class="absolute" style={{right:0,top:0,color:theme().danger,fontSize:10,pointerEvents:"none"}}>{Math.min(99,badge())}</Text>}</View></View>}
   <Scroll class="flex-1" onContextMenu={event=>contextMenu("sidebar",event.pagePosition,[{label:t("newWorkspace"),press:()=>begin()}],global(),props.locale)}>
    <View style={{gap:4,paddingTop:4,paddingBottom:8}}>
     {rows().map((row,index)=>draft()?.id===row.id?editor():workspace(row,index))}
     {draft()?.id===""&&editor()}
    </View>
   </Scroll>
   <View class="flex-row items-center" style={{paddingTop:8,gap:4,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
    <View><Button variant="icon" label={zh()?"设置":"Settings"} icon="reeflat-settings" bind={node=>settingsButton=node} press={()=>settings()}/><RecoveryBadge recovery={props.recovery} current={current}/></View>
    <View>
     <Button variant="icon" label={t("notifications")} icon="reeflat-bell" bind={node=>bell=node} press={()=>notices()}/>
     {props.unread>0&&<View testID="unread-badge" class="absolute items-center" style={{top:-5,right:props.unread>9?-7:-5,paddingHorizontal:6,height:19,borderRadius:6,borderWidth:1,borderColor:theme()["tag-border"],backgroundColor:badgeColors(theme()).backgroundColor,pointerEvents:"none"}}><Text style={{fontSize:11.2,color:badgeColors(theme()).color}}>{props.unread>9?"9+":props.unread}</Text></View>}
    </View>
    <Button variant="icon" icon="reeflat-add" label={t("newWorkspace")} press={()=>begin()}/>
    <View class="flex-1"/>
    <Button variant="icon" icon={floating?"reeflat-sidebar-expand":"reeflat-sidebar-collapse"} label={t("workspaceSidebar")} press={toggle}/>
   </View>
  </View>;
 }
 const popup=()=>{if(!layers.top())presentLayer({key:"workspace-popover",kind:"popover",placement:"sidebar",titlebar:top(),content:()=>sidebar(true)});};
 return <View class="flex-1" style={{backgroundColor:theme().canvas}}>
  {props.seed.desktop&&<Titlebar name={props.seed.spaceName||"Reeflat"} locale={props.locale} assistant={ready()?()=>openAssistant():undefined} assistantBadge={badge()} assistantBind={node=>assistantButton=node} fullscreen={fullscreen.set}/>}

  <View testID="workspace-frame" class="flex-1 flex-row">
   {!hidden()&&sidebar(false)}
   {boardKey()?<Board assistant={navigation} attach={actions=>board=actions} current={current()} plugins={props.plugins} locale={props.locale} offset={hidden()?0:sidebarWidth()} top={top()} settings={()=>settings()} edit={editing()} setEdit={editing.set} change={change}/>:<View class="flex-1 items-center justify-center"><Button label={t("newWorkspace")} press={()=>begin()}/></View>}
   {hidden()?<View class="absolute" style={{width:8,top:0,bottom:0,left:0}} onPress={popup} onMouseEnter={popup}/>:
    <View class="absolute flex-row" style={{left:sidebarWidth()-4,width:8,top:0,bottom:0}}>
     <SidebarSeparator name={sidebarKey} width={sidebarWidth()} min={120} max={Math.min(480,Math.floor(windowSize().width*.55))} container={windowSize().width} onResize={width.set} onCommit={commitWidth}/>
    </View>}
  </View>
 </View>;
}
