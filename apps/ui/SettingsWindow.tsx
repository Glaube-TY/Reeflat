import {View,Text,Scroll,signal,windowSize,type ScrollRef,type ViewRef} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {Icon,Button,ring,run,type SymbolName} from "./ShellControls";
import {SidebarSeparator} from "./SharedControls";
import {layers,presentLayer,focusRing} from "./LayerHost";
import {invoke,sessionProjection,type Sidebar} from "./workbench";
import {compact,settingsWidth,message,native,Label,type SettingsScope,type Page} from "./SettingsControls";
import {AgentSettings} from "./AgentSettings";
import {General,DataSpace} from "./GeneralSettings";
import {Account} from "./AccountSettings";
import {Synchronization} from "./SyncSettings";
import {Extensions,PluginAPI} from "./ExtensionSettings";
import {Network,About} from "./ServiceSettings";

export const tabs:[string,SymbolName][]=[["general","reeflat-settings"],["agent","reeflat-assistant"],["data","reeflat-database"],["extensions","reeflat-component"],["account","reeflat-account"],["sync","reeflat-sync"],["network","reeflat-network"],["api","reeflat-api"],["about","reeflat-info"]];
export const pages=[General,AgentSettings,DataSpace,Extensions,Account,Synchronization,Network,PluginAPI,About];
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
export function openSettings(options:Omit<SettingsScope,"active"|"select"|"pending"|"writing"|"update">,top:number,restore:()=>void,initial="general"){
 const selected=signal(initial),mountedTabs=tabs.map(([key])=>signal(key===initial)),width=signal(168),available=signal(false);
 const scope:SettingsScope={...options,active:selected,select,pending:new Map(),writing:new Set(),update:available.set};
 const t=message(scope),zh=()=>scope.locale()==="zh";
 const nodes=new Map<string,ViewRef>();
 const preference=sessionProjection<Sidebar>("settings",scope.current().context);
 let strip:ScrollRef,saved=preference.peek(),discard=false;
 const focus=()=>nodes.get(selected())?.focus();
 const size=settingsWidth;
 const keep=(tab:string)=>["network","sync","api","about"].includes(tab);
 const dirty=(all:boolean)=>[...scope.pending].some(([key,check])=>(all||key===selected()&&!keep(key))&&check());
 const protect=(next:()=>void)=>discardChanges(zh,top,focus,next);
 function select(key:string){
  if(key===selected()){focus();return;}
  const switchPage=()=>{
   mountedTabs[tabs.findIndex(([id])=>id===key)].set(true);
   selected.set(key);
   requestAnimationFrame(()=>{if(selected()!==key)return;focus();if(compact())strip?.scrollTo({x:Math.max(0,tabs.findIndex(([id])=>id===key)*108-size()/2+60),animated:false});});
  };
  if(dirty(false)&&!scope.writing.size)protect(()=>{
   mountedTabs[tabs.findIndex(([id])=>id===selected())].set(false);
   switchPage();
  });else switchPage();
 }
 function beforeClose(){
  if(scope.writing.size)return false;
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
  return <View role="tablist" accessibilityLabel={t("settings.settingsCategories")} style={{flexDirection:compact()?"row":"column",gap:compact()?2:4,paddingHorizontal:compact()?8:12,paddingVertical:compact()?4:16}}>
   {tabs.map(([key,icon],index)=>{
    const label=()=>t(key==="account"?"account.title":"settings.section."+key);
    const active=()=>key===selected();
    return <View ref={node=>nodes.set(key,node)} role="tab" testID={"settings-tab-"+key} accessibilityLabel={label()} accessibilityState={{selected:active()}} focusable={active()} focusVisibleStyle={ring()} onPress={()=>select(key)} captureKeys={navigationKeys} onKeyDown={event=>{
     const next=settingsTab(index,event.key,event.isComposing);
     if(next!==undefined)select(tabs[next][0]);
    }} class="flex-row items-center" style={{gap:8,height:compact()?44:36,paddingHorizontal:12,borderRadius:8,borderCurve:"continuous",backgroundColor:active()?theme().surface:"transparent",boxShadow:active()?theme()["card-shadow"]:undefined}} hoverStyle={active()?undefined:{backgroundColor:theme()["button-hover-bg"]}} activeStyle={{backgroundColor:theme()["button-active-bg"]}}>
    <Icon name={icon} color={active()?theme().accent:theme()["tab-text"]}/>
    <Text style={{numberOfLines:1,textOverflow:"ellipsis",flexShrink:1,color:active()?theme().text:theme()["tab-text"],fontSize:14,fontWeight:active()?600:400}}>{label()}</Text>
    {key==="about"&&available()&&<View style={{width:7,height:7,borderRadius:4,backgroundColor:theme().accent}}/>}
   </View>;
   })}
  </View>;
 }
 function Panel(props:{index:number}){
  const index=props.index,Component=pages[index],mounted=mountedTabs[index],key=tabs[index][0];
  return <View role="tabpanel" accessibilityElementsHidden={selected()!==key} style={{display:selected()===key?"flex":"none",pointerEvents:selected()===key?"auto":"none",flex:1}}><Scroll testID={"settings-content-"+key}>
   <View style={{width:size()-2-(compact()?0:width()),paddingHorizontal:compact()?16:28,paddingVertical:compact()?12:16,gap:compact()?16:20}}>{mounted()&&<Component scope={scope}/>}</View>
  </Scroll></View>;
 }
 presentLayer({key:"settings",kind:"modal",placement:"center",titlebar:top,beforeClose,initialFocus:focus,returnFocus:()=>requestAnimationFrame(restore),
 content:()=><View role="dialog" style={{flexDirection:compact()?"column":"row",width:size(),height:Math.min(680,windowSize().height-top-48),borderRadius:16,borderCurve:"continuous",overflow:"hidden",backgroundColor:theme().canvas,borderWidth:1,borderColor:theme().border,boxShadow:theme()["dialog-shadow"]}}>
  {compact()?<Scroll horizontal ref={node=>strip=node} style={{height:53,flexGrow:0,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>{navigation()}</Scroll>:
  <View style={{width:width(),borderRightWidth:1,borderColor:theme()["border-soft"]}}>
   <Scroll>{navigation()}</Scroll>
   <View style={{position:"absolute",right:-4,top:0,bottom:0,width:8,flexDirection:"row"}}><SidebarSeparator name={sidebar} width={width()} min={120} max={360} container={size()} onResize={width.set} onCommit={save}/></View>
  </View>}
  {tabs.map((_,index)=><Panel index={index}/>)}
 </View>});
}
