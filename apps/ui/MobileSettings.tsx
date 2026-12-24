import {View,Scroll,Text,signal,windowSize,type ViewRef} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {Icon,ring} from "./ShellControls";
import {tabs,pages,discardChanges} from "./SettingsWindow";
import {message,native,type SettingsScope} from "./SettingsControls";
import {visit,leavePage} from "./mobile-home";
import {translate,type Language} from "./language";

export const inset=(pad=16)=>Math.max(pad,(windowSize().width-480)/2);
export function Divider(p:{left:number}){
 return <View style={{position:"absolute",top:0,left:p.left,right:0,height:1,backgroundColor:theme()["border-soft"],pointerEvents:"none"}}/>;
}
export function Tool(p:{label:string;icon:string;press:()=>void;dot?:boolean;size?:number;disabled?:boolean;bind?:(node:ViewRef)=>void}){
 const width=()=>p.size??48;
 return <View ref={node=>p.bind?.(node)} role="button" focusable={!p.disabled} focusVisibleStyle={ring()} accessibilityLabel={p.label} accessibilityState={{disabled:!!p.disabled}} onPress={()=>{if(!p.disabled)p.press();}} class="items-center justify-center" style={{width:width(),height:width(),opacity:p.disabled?.35:1,borderRadius:24}} pressedStyle={{backgroundColor:theme()["button-hover-bg"]}}>
 <Icon name={p.icon} size={width()===48?24:18} color={p.icon==="reeflat-minus"&&!p.disabled?theme().danger:undefined}/>
 {p.dot&&<View style={{position:"absolute",right:8,top:8,width:8,height:8,borderRadius:4,backgroundColor:theme().accent}}/>}
 </View>;
}
export function Header(p:{surface?:boolean;title:string;locale:Language;back:()=>void;save?:()=>void;disabled?:boolean;label?:string;bind?:(node:ViewRef)=>void}){
 return <View class="flex-row items-center" style={{height:56,paddingHorizontal:8,backgroundColor:p.surface?theme().surface:theme().canvas,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
 <Tool label={translate(p.locale,"workbench.mobileBack")} icon="reeflat-chevron-left" press={p.back} bind={p.bind}/>
 <Text style={{flex:1,fontSize:15.87,fontWeight:600,color:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{p.title}</Text>
 {p.save&&<View role="button" focusable={!p.disabled} accessibilityLabel={p.label} accessibilityState={{disabled:!!p.disabled}} focusVisibleStyle={ring()} onPress={()=>{if(!p.disabled)p.save?.();}} class="justify-center" style={{height:48,paddingHorizontal:12,opacity:p.disabled?0.8:1}}><Text style={{fontSize:14,color:p.disabled?theme()["text-secondary"]:theme().accent}}>{p.label}</Text></View>}
 </View>;
}
export type Sheet={back:()=>void;register:(back:()=>void)=>void};
const groups=[[0,1,3],[2,4,5],[6,7],[8]];
export function MobileSettings(p:Sheet&{start:string;options:Omit<SettingsScope,"select"|"active"|"pending"|"writing"|"update">}){
 const mounted=tabs.map(([id])=>signal(p.start===id));
 const path=signal([p.start]),active=()=>path().at(-1)!,available=signal(false);
 const scope:SettingsScope={...p.options,select,active,pending:new Map(),writing:new Set(),update:available.set};
 const t=message(scope),title=(id:string)=>t(!id?"settings.settings":id==="account"?"account.title":"settings.section."+id);
 let prior:ViewRef,backButton:ViewRef;
 function navigate(next:string[]){
  leavePage(scope.pending,scope.writing,()=>{
   if(!next.length)return p.back();
   const previousIndex=tabs.findIndex(([id])=>id===active());
   if(previousIndex>=0&&[...scope.pending.values()].some(check=>check()))mounted[previousIndex].set(false);
   const target=tabs.findIndex(([id])=>id===next.at(-1));
   if(target>=0)mounted[target].set(true);
   path.set(next);
   requestAnimationFrame(()=>{(active()?backButton:prior)?.focus();});
  },action=>discardChanges(()=>scope.locale()==="zh",0,()=>backButton?.focus(),action));
 }
 function select(key:string){if(active()!==key)navigate(visit(path(),key));}
 const back=()=>navigate(path().slice(0,-1));
 p.register(back);
 if(scope.seed.android)void native<{result?:{phase:string}}>("update.snapshot").then(reply=>available.set(["available","ready"].includes(reply.result?.phase??""))).catch(()=>{});
 return <View style={{flex:1,backgroundColor:theme().canvas}}>
 <Header locale={scope.locale()} title={title(active())} back={back} bind={node=>backButton=node}/>
 <View style={{flex:1,display:active()?"none":"flex"}}><Scroll class="flex-1"><View style={{width:windowSize().width,paddingHorizontal:inset(13),paddingVertical:17,gap:18}}>
 {groups.map((group,index)=><View accessibilityLabel={t(["settings.app","settings.dataAndSync","settings.accessAndApi","settings.product"][index])} style={{backgroundColor:theme().surface,borderRadius:14,overflow:"hidden"}}>
 {group.map((number,i)=>{
  const [id,icon]=tabs[number];
  let node:ViewRef;
  return <View role="button" accessibilityLabel={title(id)} ref={ref=>node=ref} focusable focusVisibleStyle={ring()} onPress={()=>{prior=node;select(id);}} class="flex-row items-center" style={{gap:12,paddingLeft:12}} pressedStyle={{backgroundColor:theme()["button-hover-bg"]}}>
  <View class="items-center justify-center" style={{height:30,width:30,borderRadius:9,backgroundColor:theme()["surface-soft"]}}><Icon name={icon} size={18}/></View>
  <View class="flex-row items-center" style={{height:56,flex:1,paddingRight:16,borderTopWidth:i?1:0,borderColor:theme()["border-soft"]}}>
  <Text style={{flex:1,color:theme().text,fontSize:14}}>{title(id)}</Text>
  {id==="about"&&available()&&<View style={{height:8,width:8,borderRadius:4,backgroundColor:theme().accent}}/>}
  <Icon name="reeflat-chevron-right" color={theme()["text-secondary"]}/></View></View>;
 })}
 </View>)}
 </View></Scroll></View>
 {tabs.map(([id],index)=>{
  const Component=pages[index];
  return <View accessibilityElementsHidden={active()!==id} style={{flex:1,pointerEvents:active()===id?"auto":"none",display:active()===id?"flex":"none"}}>{mounted[index]()&&<Scroll class="flex-1"><View style={{width:windowSize().width,paddingHorizontal:inset(12),paddingVertical:16,gap:16}}><Component scope={scope}/></View></Scroll>}</View>;
 })}
 </View>;
}
