import {AlertDialog} from "nsh/base";
import {showForm,closeForm,activeRequest} from "./FormRequests";
import {View,Text,Scroll,signal,effect,windowSize,type ViewRef} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {Icon,Button,ring,run,type SymbolName} from "./ShellControls";
import {ResizablePanelGroup,ResizablePanel} from "nsh/base";
import {splitterClass,splitterStyle} from "./SharedControls";
import {bindSidebar,sessionProjection,type Sidebar} from "./workbench";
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
 const owner=activeRequest();
 run(async()=>{
  const decision=await AlertDialog.show({title:zh()?"放弃尚未保存的修改？":"Discard unsaved changes?",actions:[
   {id:"edit",role:"cancel",label:zh()?"继续编辑":"Keep editing"},
   {id:"discard",role:"destructive",label:zh()?"放弃修改":"Discard changes"}
  ]});
  if(activeRequest()!==owner)return;
  if(decision.action==="discard")next();
  else focus();
 });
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
 let back:ViewRef,discard=false,prior=start||"general";
 const focus=()=>{if(activeRequest()?.key==="settings")(detail()?back:nodes.get(selected()||prior))?.focus();};
 const size=settingsWidth;
 const railMinimum=()=>narrow()||zh()?120:216;
 const railLimit=()=>Math.max(railMinimum(),Math.min(360,size()-420));
 const railWidth=()=>narrow()?0:Math.max(railMinimum(),Math.min(width(),railLimit()));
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
  protect(()=>{discard=true;void closeForm();});
  return false;
 }
 const sidebar="settings-nav";
 const navigationWidth=bindSidebar(sidebar,168,width.set,preference);
 run(navigationWidth.ready);
 if(scope.seed.desktop)void native<{result?:{phase:string}}>("update.snapshot").then(reply=>available.set(["available","ready"].includes(reply.result?.phase??""))).catch(()=>{});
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
  return <View role={narrow()?"group":"tablist"} accessibilityLabel={t("settings.settingsCategories")} style={{width:"100%",gap:narrow()?16:4,paddingHorizontal:narrow()?14:12,paddingVertical:12}}>
   {narrow()?settingsGroups.map(group=><View role="group" accessibilityLabel={t(group)} style={{backgroundColor:theme().surface,borderRadius:parseFloat(theme()["card-radius"]),borderCurve:"continuous",overflow:"hidden"}}>
    {tabs.filter(tab=>tab.group===group).map(row)}
   </View>):tabs.map(row)}
  </View>;
 }
 function Panel(props:{tab:SettingsTab}){
  const {key,page:Component}=props.tab,mounted=mountedTabs.get(key)!;
  effect(()=>{if(selected()===key)mounted.set(true);});
  return <View role="tabpanel" accessibilityElementsHidden={selected()!==key} style={{display:selected()===key?"flex":"none",pointerEvents:selected()===key?"auto":"none",flex:1}}>{key==="sync"?mounted()&&<Component scope={scope}/>:key==="extensions"?<View testID="settings-content-extensions" style={{flex:1,minHeight:0,width:"100%",paddingHorizontal:narrow()?16:28,paddingTop:narrow()?12:16}}>{mounted()&&<Component scope={scope}/>}</View>:<Scroll smoothWheel style={{flex:1,width:"100%"}} testID={"settings-content-"+key}>
   <View testID={"settings-fields-"+key} style={{width:"100%",paddingHorizontal:narrow()?16:28,paddingVertical:narrow()?12:16,gap:narrow()?16:20}}>{mounted()&&<Component scope={scope}/>}</View>
  </Scroll>}</View>;
 }
 showForm({key:"settings",titlebar:top,beforeClose,initialFocus:focus,returnFocus:()=>requestAnimationFrame(restore),
 content:()=><View testID="settings-surface" style={{flexDirection:narrow()?"column":"row",width:size(),height:Math.min(680,windowSize().height-top-48),borderRadius:16,borderCurve:"continuous",overflow:"hidden",backgroundColor:theme().canvas,borderWidth:1,borderColor:theme().border,boxShadow:theme()["dialog-shadow"]}}>
  {narrow()&&<View class="flex-row items-center" style={{gap:12,height:52,paddingHorizontal:16,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
   {!!selected()&&<Button variant="icon" label={t("workbench.mobileBack")} icon="reeflat-chevron-left" width={32} height={32} testID="settings-back" bind={node=>back=node} press={()=>{if(selected()!=="sync"||!scope.syncNavigation?.back?.())select("");}}/>}
   <Text role="header" testID="settings-heading" style={{flex:1,fontSize:16,fontWeight:600,color:theme().text}}>{selected()==="sync"&&child()||t(tabs.find(tab=>tab.key===selected())?.title??"settings.settings")}</Text>
  </View>}
  <ResizablePanelGroup class="flex-1" handleAccessibilityLabel={sidebar} handleClass={splitterClass} handleStyle={splitterStyle()}>
   <ResizablePanel visible={!detail()} fixed={!narrow()} size={narrow()?null:railWidth()} minSize={railMinimum()} maxSize={narrow()?null:railLimit()} onResize={({size})=>run(navigationWidth.commit(size))}>
    <Scroll smoothWheel class="flex-1">{navigation()}</Scroll>
   </ResizablePanel>
   <ResizablePanel minSize={0} visible={!!selected()}>{tabs.map(tab=><Panel tab={tab}/>)}</ResizablePanel>
  </ResizablePanelGroup>
 </View>});
}
