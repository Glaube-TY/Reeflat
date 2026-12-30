import {View,Text,Scroll,signal,effect,windowSize,type ViewRef} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {Icon,Button,ring,run,type SymbolName} from "./ShellControls";
import {SidebarSeparator} from "./SharedControls";
import {layers,presentLayer,focusRing} from "./LayerHost";
import {invoke,sessionProjection,type Sidebar} from "./workbench";
import {settingsWidth,message,native,Label,type SettingsScope,type Page,type Content} from "./SettingsControls";
import {AgentSettings} from "./AgentSettings";
import {General,DataSpace} from "./GeneralSettings";
import {Account} from "./AccountSettings";
import {Extensions,PluginAPI} from "./ExtensionSettings";
import {Network,About} from "./ServiceSettings";

type SettingsTab={key:string;title:string;icon:SymbolName;page:(props:Page)=>Content;group:string};
export const tabs:SettingsTab[]=[
 {key:"general",title:"settings.section.general",icon:"reeflat-settings",page:General,group:"settings.app"},
 {key:"agent",title:"settings.section.agent",icon:"reeflat-assistant",page:AgentSettings,group:"settings.app"},
 {key:"extensions",title:"settings.section.extensions",icon:"reeflat-component",page:Extensions,group:"settings.app"},
 {key:"data",title:"settings.section.data",icon:"reeflat-database",page:DataSpace,group:"settings.dataAndSync"},
 {key:"sync",title:"settings.section.sync",icon:"reeflat-sync",page:Account,group:"settings.dataAndSync"},
 {key:"network",title:"settings.section.network",icon:"reeflat-network",page:Network,group:"settings.accessAndApi"},
 {key:"api",title:"settings.section.api",icon:"reeflat-api",page:PluginAPI,group:"settings.accessAndApi"},
 {key:"about",title:"settings.section.about",icon:"reeflat-info",page:About,group:"settings.product"}
];
export const settingsGroups=[...new Set(tabs.map(tab=>tab.group))];
const narrow=()=>windowSize().width<=780;
const navigationKeys=["Home","End","ArrowUp","ArrowDown","ArrowLeft","ArrowRight"];
export function settingsTab(index:number,key:string,composing:boolean){
 if(composing||!navigationKeys.includes(key))return;
 if(key==="Home")return 0;
 if(key==="End")return tabs.length-1;
 return (index+(key==="ArrowRight"||key==="ArrowDown"?1:-1)+tabs.length)%tabs.length;
}
 export function discardChanges(zh:()=>boolean,top:number,focus:()=>void,next:()=>void){
  const buttons=focusRing();
  presentLayer({key:"discard-settings",kind:"confirm",placement:"center",titlebar:top,focusables:buttons.items,focusedIndex:buttons.index,returnFocus:focus,content:()=>
   <View style={{padding:20,gap:20,width:Math.min(420,settingsWidth()),borderRadius:10,backgroundColor:theme().surface}}>
    <Label text={zh()?"放弃尚未保存的修改？":"Discard unsaved changes?"}/>
    <View class="flex-row justify-end" style={{gap:8}}>
     <Button label={zh()?"继续编辑":"Keep editing"} bind={node=>buttons.register("edit",node)} focus={()=>buttons.focus("edit")} press={()=>layers.dismiss("programmatic")}/>
     <Button variant="danger" label={zh()?"放弃修改":"Discard changes"} bind={node=>buttons.register("discard",node)} focus={()=>buttons.focus("discard")} press={async()=>{if(await layers.dismiss("programmatic"))next();}}/>
    </View>
   </View>});
 }
export function openSettings(options:Omit<SettingsScope,"active"|"select"|"pending"|"writing"|"update">,top:number,restore:()=>void,initial?:string){
 const start=tabs.find(tab=>tab.key===initial)?.key??(narrow()?"":"general");
 const route=signal(start),mountedTabs=new Map(tabs.map(({key})=>[key,signal(key===start)])),width=signal(168),available=signal(false);
 const selected=()=>route()||(narrow()?"":prior),detail=()=>narrow()&&!!selected();
 const child=signal("");
 const scope:SettingsScope={...options,syncNavigation:{title:child.set,wide:()=>!narrow()},active:selected,select,pending:new Map(),writing:new Set(),update:available.set};
 const t=message(scope),zh=()=>scope.locale()==="zh";
 const nodes=new Map<string,ViewRef>();
 const preference=sessionProjection<Sidebar>("settings",scope.current().context);
 let back:ViewRef,saved=preference.peek(),discard=false,prior=start||"general";
 const focus=()=>{if(layers.top()?.key==="settings")(detail()?back:nodes.get(selected()||prior))?.focus();};
 const size=settingsWidth;
 const railLimit=()=>Math.max(120,Math.min(360,size()-420));
 const railWidth=()=>narrow()?0:Math.min(width(),railLimit());
 const keep=(tab:string)=>["network","sync","api","about"].includes(tab);
 const dirty=(all:boolean)=>[...scope.pending].some(([key,check])=>(all||key===selected()&&!keep(key))&&check());
 const protect=(next:()=>void)=>discardChanges(zh,top,focus,next);
 function select(key:string){
  if(scope.writing.size||key&&!mountedTabs.has(key))return;
  if(key===selected()){focus();return;}
  const previous=selected();
  const switchPage=()=>{
   if(key)prior=key;
   route.set(key);
   requestAnimationFrame(focus);
  };
  if(dirty(false))protect(()=>{
   mountedTabs.get(previous)?.set(false);
   switchPage();
  });else switchPage();
 }
 function beforeClose(reason:"outside"|"escape"|"programmatic"){
  if(scope.writing.size)return false;
  if(reason==="escape"&&selected()==="sync"&&scope.syncNavigation?.back?.())return false;
  if(reason==="escape"&&detail()){select("");return false;}
  if(discard||!dirty(true))return true;
  protect(()=>{discard=true;void layers.dismiss("programmatic");});
  return false;
 }
 const sidebar="settings-nav";
 async function read(){
  saved=await invoke<Sidebar>("platform.ui.sidebars.read");preference.save(saved);width.set(saved.widths[sidebar]??168);
 }
 if(saved)width.set(saved.widths[sidebar]??168);else run(read);
 if(scope.seed.desktop)void native<{result?:{phase:string}}>("update.snapshot").then(reply=>available.set(["available","ready"].includes(reply.result?.phase??""))).catch(()=>{});
 function save(next:number){
  run(async()=>{
   if(!saved)return read();
   try{saved=await invoke<Sidebar>("platform.ui.sidebars.write",{state:saved.state,key:sidebar,width:Math.round(next)});preference.save(saved);}
   catch(error){await read();throw error;}
  });
 }
 function navigation(){
  function row(tab:SettingsTab,index:number){
    const {key,icon,title}=tab,active=()=>key===selected();
    return <View ref={node=>nodes.set(key,node)} role={narrow()?"button":"tab"} testID={"settings-tab-"+key} accessibilityLabel={t(title)} accessibilityState={{selected:active()}} focusable={narrow()||active()} focusVisibleStyle={ring(narrow()?-2:1)} onPress={()=>select(key)} captureKeys={navigationKeys} onKeyDown={event=>{
     const next=settingsTab(tabs.indexOf(tab),event.key,event.isComposing);
     if(next===undefined)return;
     if(narrow())nodes.get(tabs[next].key)?.focus();else select(tabs[next].key);
    }} class="flex-row items-center" style={{gap:8,height:narrow()?48:36,paddingHorizontal:12,borderTopWidth:narrow()&&index?1:0,borderColor:theme()["border-soft"],borderRadius:narrow()?0:parseFloat(theme()["button-radius"]),borderCurve:"continuous",backgroundColor:active()?theme().surface:"transparent",boxShadow:active()?theme()["card-shadow"]:undefined}} hoverStyle={active()?undefined:{backgroundColor:theme()["button-hover-bg"]}} activeStyle={{backgroundColor:theme()["button-active-bg"]}}>
    <Icon name={icon} color={active()?theme().accent:theme()["tab-text"]}/>
    <Text class="flex-1" style={{numberOfLines:1,textOverflow:"ellipsis",color:active()?theme().text:theme()["tab-text"],fontSize:14,fontWeight:active()?600:400}}>{t(title)}</Text>
    {key==="about"&&available()&&<View style={{width:7,height:7,borderRadius:4,backgroundColor:theme().accent}}/>}
    {narrow()&&<Icon name="reeflat-chevron-right" color={theme()["text-secondary"]}/>}
   </View>;
  }
  return <View role={narrow()?"group":"tablist"} accessibilityLabel={t("settings.settingsCategories")} style={{width:narrow()?size()-2:railWidth()-1,gap:narrow()?16:4,paddingHorizontal:narrow()?14:12,paddingVertical:12}}>
   {narrow()?settingsGroups.map(group=><View role="group" accessibilityLabel={t(group)} style={{backgroundColor:theme().surface,borderRadius:parseFloat(theme()["card-radius"]),borderCurve:"continuous",overflow:"hidden"}}>
    {tabs.filter(tab=>tab.group===group).map(row)}
   </View>):tabs.map(row)}
  </View>;
 }
 function Panel(props:{tab:SettingsTab}){
  const {key,page:Component}=props.tab,mounted=mountedTabs.get(key)!;
  effect(()=>{if(selected()===key)mounted.set(true);});
  return <View role="tabpanel" accessibilityElementsHidden={selected()!==key} style={{display:selected()===key?"flex":"none",pointerEvents:selected()===key?"auto":"none",flex:1}}>{key==="sync"?mounted()&&<Component scope={scope}/>:key==="extensions"?<View testID="settings-content-extensions" style={{flex:1,minHeight:0,width:Math.max(0,size()-2-railWidth()),paddingHorizontal:narrow()?16:28,paddingTop:narrow()?12:16}}>{mounted()&&<Component scope={scope}/>}</View>:<Scroll testID={"settings-content-"+key}>
   <View style={{width:size()-2-railWidth(),paddingHorizontal:narrow()?16:28,paddingVertical:narrow()?12:16,gap:narrow()?16:20}}>{mounted()&&<Component scope={scope}/>}</View>
  </Scroll>}</View>;
 }
 presentLayer({key:"settings",kind:"modal",placement:"center",titlebar:top,beforeClose,initialFocus:focus,returnFocus:()=>requestAnimationFrame(restore),
 content:()=><View role="dialog" style={{flexDirection:narrow()?"column":"row",width:size(),height:Math.min(680,windowSize().height-top-48),borderRadius:16,borderCurve:"continuous",overflow:"hidden",backgroundColor:theme().canvas,borderWidth:1,borderColor:theme().border,boxShadow:theme()["dialog-shadow"]}}>
  {narrow()&&<View class="flex-row items-center" style={{gap:12,height:52,paddingHorizontal:16,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
   {!!selected()&&<Button variant="icon" label={t("workbench.mobileBack")} icon="reeflat-chevron-left" width={32} height={32} testID="settings-back" bind={node=>back=node} press={()=>{if(selected()!=="sync"||!scope.syncNavigation?.back?.())select("");}}/>}
   <Text role="header" testID="settings-heading" style={{flex:1,fontSize:16,fontWeight:600,color:theme().text}}>{selected()==="sync"&&child()||t(tabs.find(tab=>tab.key===selected())?.title??"settings.settings")}</Text>
  </View>}
  <View accessibilityElementsHidden={detail()} style={{display:detail()?"none":"flex",pointerEvents:detail()?"none":"auto",flex:narrow()?1:undefined,width:narrow()?size()-2:railWidth(),borderRightWidth:narrow()?0:1,borderColor:theme()["border-soft"]}}>
   <Scroll class="flex-1">{navigation()}</Scroll>
   {!narrow()&&<View style={{position:"absolute",right:-4,top:0,bottom:0,width:8,flexDirection:"row"}}><SidebarSeparator name={sidebar} width={railWidth()} min={120} max={railLimit()} container={size()} onResize={width.set} onCommit={save}/></View>}
  </View>
  {tabs.map(tab=><Panel tab={tab}/>)}
 </View>});
}
