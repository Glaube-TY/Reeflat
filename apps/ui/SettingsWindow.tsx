import {View,Text,Scroll,signal,windowSize,type ScrollRef,type ViewRef} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {Icon,Button,ring,run,type SymbolName} from "./ShellControls";
import {SidebarSeparator} from "./SharedControls";
import {layers,presentLayer,focusRing} from "./LayerHost";
import {invoke,type Sidebar} from "./workbench";
import {compact,settingsWidth,message,native,Label,type SettingsScope,type Page} from "./SettingsControls";
import {General,DataSpace} from "./GeneralSettings";
import {Account} from "./AccountSettings";
import {Synchronization} from "./SyncSettings";
import {Extensions,PluginAPI} from "./ExtensionSettings";
import {Network,About} from "./ServiceSettings";

export const tabs:[string,SymbolName][]=[["general","reeflat-settings"],["agent","reeflat-assistant"],["data","reeflat-database"],["extensions","reeflat-component"],["account","reeflat-account"],["sync","reeflat-sync"],["network","reeflat-network"],["api","reeflat-api"],["about","reeflat-info"]];
export const pages=[General,AgentBoundary,DataSpace,Extensions,Account,Synchronization,Network,PluginAPI,About];
function AgentBoundary(props:Page){
 const scope=props.scope;
 return <Label small text={scope.locale()==="zh"?"AI 助理暂不可用":"AI assistant unavailable"}/>;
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
export function openSettings(options:Omit<SettingsScope,"active"|"select"|"pending"|"writing"|"update">,top:number,restore:()=>void){
 const selected=signal("general"),mountedTabs=tabs.map((_,index)=>signal(index===0)),width=signal(168),available=signal(false);
 const scope:SettingsScope={...options,active:selected,select,pending:new Map(),writing:new Set(),update:available.set};
 const t=message(scope),zh=()=>scope.locale()==="zh";
 const nodes=new Map<string,ViewRef>();
 let strip:ScrollRef,saved:Sidebar,discard=false;
 const focus=()=>nodes.get(selected())?.focus();
 const size=settingsWidth;
 const keep=(tab:string)=>["network","sync","api","about"].includes(tab);
 const dirty=(all:boolean)=>[...scope.pending].some(([key,check])=>(all||key===selected()&&!keep(key))&&check());
 const protect=(next:()=>void)=>discardChanges(zh,top,focus,next);
 function select(key:string){
  if(key===selected()){focus();return;}
  const switchPage=()=>{
   if(!keep(selected()))mountedTabs[tabs.findIndex(([id])=>id===selected())].set(false);
   mountedTabs[tabs.findIndex(([id])=>id===key)].set(true);
   selected.set(key);
   requestAnimationFrame(()=>{focus();if(compact())strip?.scrollTo({x:Math.max(0,tabs.findIndex(([id])=>id===key)*108-size()/2+60),animated:false});});
  };
  if(!keep(selected())&&scope.writing.size)return;
  if(dirty(false))protect(switchPage);else switchPage();
 }
 function beforeClose(){
  if(scope.writing.size)return false;
  if(discard||!dirty(true))return true;
  protect(()=>{discard=true;void layers.dismiss("programmatic");});
  return false;
 }
 const sidebar="settings-nav";
 async function read(){
  saved=await invoke<Sidebar>("platform.ui.sidebars.read");width.set(saved.widths[sidebar]??168);
 }
 run(read);
 if(scope.seed.desktop)void native<{result?:{phase:string}}>("update.snapshot").then(reply=>available.set(["available","ready"].includes(reply.result?.phase??""))).catch(()=>{});
 function save(next:number){
  run(async()=>{
   if(!saved)return read();
   try{saved=await invoke<Sidebar>("platform.ui.sidebars.write",{state:saved.state,key:sidebar,width:Math.round(next)});}
   catch(error){await read();throw error;}
  });
 }
 function navigation(){
  return <View role="tablist" accessibilityLabel={t("settings.settingsCategories")} style={{flexDirection:compact()?"row":"column",gap:compact()?2:4,paddingHorizontal:compact()?8:12,paddingVertical:compact()?8:16}}>
   {tabs.map(([key,icon],index)=>{
    const label=()=>t(key==="account"?"account.title":"settings.section."+key);
    const active=()=>key===selected();
    return <View ref={node=>nodes.set(key,node)} role="tab" testID={"settings-tab-"+key} accessibilityLabel={label()} accessibilityState={{selected:active()}} focusable={active()} focusVisibleStyle={ring()} onPress={()=>select(key)} captureKeys={["Home","End","ArrowUp","ArrowDown","ArrowLeft","ArrowRight"]} onKeyDown={event=>{
     const next=event.key==="Home"?0:event.key==="End"?tabs.length-1:(index+(/Right|Down/.test(event.key)?1:-1)+tabs.length)%tabs.length;
     select(tabs[next][0]);
    }} class="flex-row items-center" style={{gap:compact()?6:8,height:36,paddingHorizontal:compact()?8:12,borderRadius:6,backgroundColor:active()?theme().surface:"transparent"}} hoverStyle={{backgroundColor:theme()["button-hover-bg"]}}>
    <Icon name={icon} color={active()?theme().accent:theme()["tab-text"]}/>
    <Text style={{numberOfLines:1,textOverflow:"ellipsis",flexShrink:1,color:active()?theme().text:theme()["tab-text"],fontSize:14}}>{label()}</Text>
    {key==="about"&&available()&&<View style={{width:7,height:7,borderRadius:4,backgroundColor:theme().accent}}/>}
   </View>;
   })}
  </View>;
 }
 function Panel(props:{index:number}){
  const index=props.index,Component=pages[index],mounted=mountedTabs[index],key=tabs[index][0];
  return <View role="tabpanel" style={{display:selected()===key?"flex":"none",flex:1}}><Scroll>
   <View style={{width:size()-2-(compact()?0:width()),paddingHorizontal:compact()?16:28,paddingVertical:compact()?12:16,gap:compact()?16:20}}>{mounted()&&<Component scope={scope}/>}</View>
  </Scroll></View>;
 }
 presentLayer({key:"settings",kind:"modal",placement:"center",titlebar:top,beforeClose,initialFocus:focus,returnFocus:()=>run(async()=>{try{await scope.reload();}finally{requestAnimationFrame(restore);}}),
 content:()=><View role="dialog" style={{flexDirection:compact()?"column":"row",width:size(),height:Math.min(680,windowSize().height-top-48),borderRadius:10,overflow:"hidden",backgroundColor:theme().canvas,borderWidth:1,borderColor:theme().border}}>
  {compact()?<Scroll horizontal ref={node=>strip=node} style={{height:53,flexGrow:0,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>{navigation()}</Scroll>:
  <View style={{width:width(),borderRightWidth:1,borderColor:theme()["border-soft"]}}>
   <Scroll>{navigation()}</Scroll>
   <View style={{position:"absolute",right:-4,top:0,bottom:0,width:8,flexDirection:"row"}}><SidebarSeparator name={sidebar} width={width()} min={120} max={360} container={size()} onResize={width.set} onCommit={save}/></View>
  </View>}
  {tabs.map((_,index)=><Panel index={index}/>)}
 </View>});
}
