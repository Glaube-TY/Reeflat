import {View,Text,Scroll,host,signal,windowSize,type ViewRef} from "nsh";
import {Input} from "nsh/base";
import {appearanceTokens as theme} from "./native-appearance";
import {translate} from "./language";
import {Board} from "./Canvas";
import {Titlebar,type HostSeed} from "./Startup";
import {SidebarSeparator} from "./SharedControls";
import {Button,Icon,confirmAction,contextMenu,ring,run,type SymbolName} from "./ShellControls";
import {layers,presentLayer} from "./LayerHost";
import {badgeColors} from "./notification-feed";
import {presentNotificationCenter} from "./Notifications";
import {allocate,invoke,readWorkbench,transact,type Locale,type Plugin,type Workbench,type Sidebar} from "./workbench";

type Workspace=Workbench["workspaces"][number];
const sidebarKey="workspace-sidebar";
export function Desktop(props:{seed:HostSeed;locale:Locale;initial:Workbench;plugins:Plugin[];unread:number}){
 const zh=()=>props.locale==="zh",t=(key:string)=>translate(props.locale,"workbench."+key);
 const current=signal(props.initial),editing=signal(host.params.action==="edit"),drawer=signal(false),fullscreen=signal(false);
 const width=signal(192),draft=signal<Workspace|null>(null),name=signal(""),drop=signal(-1);
 const narrow=()=>windowSize().width<=600,hidden=()=>narrow()||!current().preferences.workspaceSidebarVisible;
 const sidebarWidth=()=>Math.min(Math.max(120,width()),480,Math.floor(windowSize().width*.55));
 const top=()=>props.seed.desktop&&!fullscreen()?34:0;
 const rows=()=>current().workspaces;
 let saved:Sidebar,composing=false,settingsButton:ViewRef,assistantButton:ViewRef;
 run(async()=>{saved=await invoke<Sidebar>("platform.ui.sidebars.read");width.set(saved.widths[sidebarKey]??192);});
 const commitWidth=(next:number)=>run(async()=>{
  if(!saved)return;
  try{saved=await invoke<Sidebar>("platform.ui.sidebars.write",{state:saved.state,key:sidebarKey,width:Math.round(next)});}
  finally{width.set(saved.widths[sidebarKey]??192);}
 });
 async function toggle(){
  const preferences=current().preferences;
  await transact(current(),"preferences",{preferences:{...preferences,id:preferences.id??await allocate(),workspaceSidebarVisible:!preferences.workspaceSidebarVisible}},await allocate());
  current.set(await readWorkbench());
  if(layers.top()?.key==="workspace-popover")await layers.dismiss("programmatic");
 }
 async function select(workspaceId:string){
  const {context,selectionState,activeWorkspaceId}=current();
  if(workspaceId!==activeWorkspaceId){
   await invoke("platform.workspaces.select",{workspaceId,selectionState,context});
   editing.set(false);current.set(await readWorkbench());
  }
  if(layers.top()?.key==="workspace-popover")await layers.dismiss("programmatic");
 }
 async function change(fields:object,after?:()=>Promise<void>){
  await transact(current(),"change",fields,await allocate());
  try{await after?.();}finally{current.set(await readWorkbench());}
 }
 function begin(workspace?:Workspace){
  composing=false;name.set(workspace?.name??"");draft.set(workspace??{id:"",name:""});
 }
 async function submit(){
  const row=draft();if(!row||composing)return;
  const next=name().trim();draft.set(null);
  if(!next||next===row.name)return;
  const workspaceId=row.id||await allocate();
  try{await change({action:row.id?"rename":"create",workspaceId,name:next});}
  catch(reason){if(!draft()){name.set(next);draft.set(row);}throw reason;}
  if(!row.id)await select(workspaceId);
 }
 function reorder(index:number,to:number){
  const order=rows().map(row=>row.id);
  if(to<0||to>=order.length||index===to)return;
  order.splice(to,0,order.splice(index,1)[0]);
  return change({action:"reorder",workspaceId:"",order});
 }
 function settings(){
  const categories:[string,string,SymbolName][]=[["通用","General","reeflat-settings"],["AI 助理","AI assistant","reeflat-assistant"],["数据空间","Data spaces","reeflat-database"],["扩展","Extensions","reeflat-component"],["个人账号","Account","reeflat-account"],["账号与同步","Sync","reeflat-sync"],["网络服务","Network","reeflat-network"],["插件接口","Plugin API","reeflat-api"],["关于","About","reeflat-info"]];
  let category:ViewRef;
  presentLayer({key:"settings",kind:"modal",placement:"center",titlebar:top(),initialFocus:()=>category?.focus(),returnFocus:()=>settingsButton?.focus(),
   content:()=><View class="flex-row" style={{width:Math.min(1000,windowSize().width-48),height:Math.min(680,windowSize().height-top()-48),borderRadius:10,overflow:"hidden",backgroundColor:theme().canvas,borderWidth:1,borderColor:theme().border}}>
    <View style={{width:168,paddingHorizontal:12,paddingVertical:16,gap:4,backgroundColor:theme().canvas,borderRightWidth:1,borderColor:theme()["border-soft"]}}>
     {categories.map(([label,en,icon],index)=><View ref={node=>{if(!index)category=node;}} focusable={!index} focusVisibleStyle={ring()} class="flex-row items-center" style={{gap:8,height:36,paddingHorizontal:12,borderRadius:6,backgroundColor:index?"transparent":theme().surface}}>
      <Icon name={icon} color={index?theme()["tab-text"]:theme().accent}/><Text style={{color:index?theme()["tab-text"]:theme().text,fontSize:14}}>{zh()?label:en}</Text>
     </View>)}
    </View>
    <View class="flex-1 flex-row justify-between" style={{paddingHorizontal:28,paddingTop:16}}>
     <Text style={{color:theme()["text-muted"],fontSize:13}}>{zh()?"设置内容将在 R10b-2 接入":"Settings pages · R10b-2"}</Text>
    </View>
   </View>});
 }
 if(host.params.action==="settings")requestAnimationFrame(settings);
 const assistant=()=>drawer.set(!drawer());
 const global=()=>[{label:editing()?(zh()?"完成编辑":"Done"):t("editWorkbench"),press:()=>editing.set(!editing())},{label:zh()?"工作台设置":"Workbench settings",press:settings}];
 function editor(){
  return <View style={{height:32,borderRadius:6,borderWidth:1,borderColor:theme()["input-focus-border"],backgroundColor:theme()["input-bg"],paddingHorizontal:8}} onKeyDown={event=>{if(event.key==="Escape"&&!composing&&!event.isComposing)draft.set(null);}}>
   <Input ref={node=>requestAnimationFrame(()=>node?.focus())} accessibilityLabel={t("workspaceName")} value={name()} maxLength={512} onChange={event=>name.set(event.value)} onCompositionChange={event=>composing=event.composing} onSubmit={()=>run(submit)} onBlur={()=>run(submit)} style={{height:30,fontSize:14,color:theme().text}}/>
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
  let bell:ViewRef;
  const notices=()=>presentNotificationCenter({locale:props.locale,trigger:bell,navigate:async route=>{
   const panel=current().panels.find(item=>item.moduleKey===route.moduleKey&&item.viewKey===route.viewKey);
   if(!panel)throw Error("view_unavailable");
   await select(panel.workspaceId);await layers.dismiss("programmatic");
  }});
  return <View style={{width:sidebarWidth(),height:floating?Math.min(windowSize().height*.7,66+36*(rows().length+(draft()?.id===""?1:0))+(props.seed.browser?40:0)):"100%",padding:8,borderRadius:floating?10:0,borderWidth:floating?1:0,borderRightWidth:1,borderColor:theme()[floating?"popover-border":"border-soft"],backgroundColor:theme()["sidebar-bg"]}}>
   {props.seed.browser&&<View class="flex-row items-center justify-end" style={{paddingRight:8,height:40}}><Button icon="reeflat-assistant" variant="icon" label={zh()?"AI 助理":"AI assistant"} bind={node=>assistantButton=node} press={assistant}/></View>}
   <Scroll class="flex-1" onContextMenu={event=>contextMenu("sidebar",event.pagePosition,[{label:t("newWorkspace"),press:()=>begin()}],global(),props.locale)}>
    <View style={{gap:4,paddingTop:4,paddingBottom:8}}>
     {rows().map((row,index)=>draft()?.id===row.id?editor():workspace(row,index))}
     {draft()?.id===""&&editor()}
    </View>
   </Scroll>
   <View class="flex-row items-center" style={{paddingTop:8,gap:4,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
    <Button variant="icon" label={zh()?"设置":"Settings"} icon="reeflat-settings" bind={node=>settingsButton=node} press={settings}/>
    <View>
     <Button variant="icon" label={t("notifications")} icon="reeflat-bell" bind={node=>bell=node} press={notices}/>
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
  {props.seed.desktop&&<Titlebar name={props.seed.spaceName||"Reeflat"} locale={props.locale} assistant={assistant} fullscreen={fullscreen.set}/>}
  <View class="flex-1 flex-row">
   {!hidden()&&sidebar(false)}
   {current().activeWorkspaceId?<Board current={current()} plugins={props.plugins} locale={props.locale} offset={hidden()?0:sidebarWidth()} top={top()} settings={settings} edit={editing()} setEdit={editing.set} change={change}/>:<View class="flex-1 items-center justify-center"><Button label={t("newWorkspace")} press={()=>begin()}/></View>}
   {hidden()?<View class="absolute" style={{width:8,top:0,bottom:0,left:0}} onPress={popup} onMouseEnter={popup}/>:
    <View class="absolute flex-row" style={{left:sidebarWidth()-4,width:8,top:0,bottom:0}}>
     <SidebarSeparator name={sidebarKey} width={sidebarWidth()} min={120} max={Math.min(480,Math.floor(windowSize().width*.55))} container={windowSize().width} onResize={width.set} onCommit={commitWidth}/>
    </View>}
   {drawer()&&<View class="absolute" style={{right:0,top:0,bottom:0,width:Math.min(420,windowSize().width),backgroundColor:theme().surface,borderTopLeftRadius:10,boxShadow:theme()["dialog-shadow"],borderTopWidth:1,borderLeftWidth:1,borderColor:theme()["border-soft"]}}
    onKeyDown={event=>{if(event.key==="Escape"&&!event.isComposing){drawer.set(false);assistantButton?.focus();}}}>
    <View class="flex-row items-center" style={{paddingHorizontal:14,height:61,borderBottomWidth:1,borderColor:theme()["border-soft"],gap:4}}>
     <Text class="flex-1" style={{fontSize:14,fontWeight:600,color:theme().text}}>{zh()?"AI 助理":"AI assistant"}</Text>
     {(["reeflat-add","reeflat-messages","reeflat-component","reeflat-settings"] as const).map((icon,index)=><View role="button" disabled accessibilityLabel={(zh()?["新会话","切换会话","在新组件打开","助理设置"]:["New chat","History","Open in panel","Assistant settings"])[index]} class="items-center justify-center" style={{width:44,height:44}}>
      <Icon name={icon} color={theme()["text-secondary"]}/>
     </View>)}
    </View>
    <Scroll class="flex-1"><View style={{padding:16}}><Text style={{color:theme()["text-muted"],fontSize:14}}>{zh()?"助理服务将在 R14 接入":"Assistant service · R14"}</Text></View></Scroll>
    <View style={{margin:16,padding:8,borderRadius:16,borderWidth:1,borderColor:theme()["border-soft"],gap:4}}>
     <Input multiline ref={node=>requestAnimationFrame(()=>node?.focus())} accessibilityLabel={zh()?"消息":"Message"} placeholder={zh()?"尽管问，@ 引用条目，/ 使用指令":"Ask anything, @ for entries, / for commands"} style={{height:48,fontSize:14,paddingHorizontal:12,color:theme().text}}/>
     <View class="flex-row items-center" style={{gap:4}}>
      <View role="button" disabled accessibilityLabel={zh()?"添加附件":"Attach"} class="items-center justify-center" style={{width:28,height:28}}><Icon name="reeflat-add" size={16} color={theme()["text-muted"]}/></View>
      <View class="flex-1"/>
      <View role="button" disabled class="flex-row items-center" style={{gap:4,paddingHorizontal:6}}><Text style={{fontSize:14,color:theme()["text-muted"]}}>{zh()?"选择模型":"Select model"}</Text><Icon name="reeflat-chevron-down" size={14} color={theme()["text-muted"]}/></View>
      <View role="button" disabled accessibilityLabel={zh()?"发送":"Send"} class="items-center justify-center" style={{width:32,height:32,borderRadius:16,backgroundColor:theme()["input-border"]}}><Text style={{color:theme()["text-muted"],fontSize:16}}>↑</Text></View>
     </View>
    </View>
   </View>}
  </View>
 </View>;
}
