import {View,Text,Scroll,signal,windowSize,host,cleanup,type ViewRef,Clipboard,Picker} from "nsh";
import {controlColors} from "./control-colors";
import {feedback} from "./Notifications";
import {Input,Switch,controlSurface,touch} from "./FormControls";
import type {JSX} from "nsh/jsx-runtime";
import {shellTitlebar,Button,Icon,ring,run,contextMenu} from "./ShellControls";
import {appearanceTokens as theme,type attachAppearance} from "./native-appearance";
import {layers,presentLayer} from "./LayerHost";
import {translate} from "./language";
import type {HostSeed} from "./Startup";
import {sessionProjection,type Locale,type Workbench,type Preferences} from "./workbench";
import type {WorkspaceRecovery} from "./WorkspaceRecovery";

export type SettingsScope={
 locale:()=>Locale;
 seed:HostSeed;
 appearance:ReturnType<typeof attachAppearance>;
 current:()=>Workbench;
 recovery?:WorkspaceRecovery;
 preferences:(patch:Partial<Preferences>)=>Promise<void>;
 reload:()=>Promise<void>;
 change:(fields:object)=>Promise<void>;
 select:(tab:string)=>void;
 active:()=>string;
 pending:Map<string,()=>boolean>;
 writing:Set<string>;
 update:(available:boolean)=>void;
};
export type Page={scope:SettingsScope};
export type Content=JSX.Element;
export const settingsWidth=()=>Math.min(1000,windowSize().width-48);
export const compact=()=>settingsWidth()<=600;
export function localTime(value:string|number|undefined,locale:Locale,seconds=false){
 const date=new Date(value??"");
 if(!Number.isFinite(date.getTime()))return "—";
 const pad=(part:number)=>String(part).padStart(2,"0");
 const year=date.getFullYear(),month=date.getMonth()+1,day=date.getDate();
 const calendar=locale==="zh"?year+"年"+month+"月"+day+"日":year+"-"+pad(month)+"-"+pad(day);
 const time=pad(date.getHours())+":"+pad(date.getMinutes())+(seconds?":"+pad(date.getSeconds()):"");
 const offset=-date.getTimezoneOffset();
 return calendar+" "+time+(seconds?" UTC"+(offset<0?"-":"+")+pad(Math.floor(Math.abs(offset)/60))+":"+pad(Math.abs(offset)%60):"");
}
export function Pill(p:{text:string;accent?:boolean;warning?:boolean;code?:boolean;flat?:boolean}){
 return <View class="justify-center" style={{borderRadius:p.flat?6:999,paddingHorizontal:p.flat?6:10,minHeight:p.flat?18:22,borderWidth:p.flat?1:0,borderColor:theme()["tag-border"],backgroundColor:p.warning?theme()["warning-soft"]:p.accent?theme()["accent-soft"]:theme()["surface-soft"]}}>
  <Text style={{fontSize:12.13,fontFamily:p.code?"monospace":undefined,color:p.warning?theme().warning:p.accent?theme().accent:theme()["text-secondary"]}}>{p.text}</Text>
 </View>;
}
export function Warning(p:{text:string}){
 return <View class="flex-row items-center" style={{gap:8,flexShrink:1}}><View style={{width:6,height:6,borderRadius:3,backgroundColor:theme().warning}}/><View style={{flexShrink:1}}><Label text={p.text} small color={theme().warning}/></View></View>;
}
export const message=(scope:SettingsScope)=>(key:string,...values:(string|number)[])=>translate(scope.locale(),key,values);
export const native=async<T,>(action:string,input:object={})=>JSON.parse(await host.call<string>(action,JSON.stringify(input))) as T;
export const closeDialog=()=>layers.dismiss("programmatic");
export function Label(p:{text:string;small?:boolean;numeric?:boolean;medium?:boolean;bold?:boolean;danger?:boolean;color?:string}){
 return <Text style={{fontVariant:p.numeric?"tabular-nums":undefined,fontWeight:p.bold?600:p.medium?500:400,fontSize:p.small?12:14,lineHeight:p.small?18:20,color:p.color??(p.danger?theme().danger:p.small?theme()["text-muted"]:theme().text)}}>{p.text}</Text>;
}
export function Group(p:{title:string;titleInset?:number;children?:Content}){
 return <View role="group" accessibilityLabel={p.title} style={{gap:8}}>
  <Text role="header" style={{fontSize:13,fontWeight:600,color:theme()["text-secondary"],lineHeight:19,paddingLeft:p.titleInset??4}}>{p.title}</Text>
  <View style={{backgroundColor:theme()["card-bg"],borderRadius:parseFloat(theme()["card-radius"]),borderCurve:"continuous",overflow:"hidden"}}>{p.children}</View>
 </View>;
}
export function Row(p:{title?:string;inlineDetail?:string;agent?:boolean;bold?:boolean;inset?:boolean;badge?:string;warning?:string;error?:string;avatar?:boolean;code?:string;detail?:string;first?:boolean;stack?:boolean;minHeight?:number;horizontalPadding?:number;children?:Content}){
 const vertical=()=>!!p.stack;
 return <View style={{flexDirection:vertical()?"column":"row",flexWrap:vertical()?"nowrap":"wrap",alignItems:vertical()?"stretch":"center",justifyContent:"space-between",gap:vertical()?8:12,paddingHorizontal:p.horizontalPadding??(p.inset?0:p.agent?20:compact()?12:20),paddingVertical:p.agent?4:compact()?6:8,minHeight:p.minHeight??(p.agent?52:compact()?48:p.first?52:53),borderTopWidth:p.first?0:1,borderColor:theme()["border-soft"]}}>
  {!!p.title&&<View style={{flexGrow:vertical()?0:1,flexBasis:vertical()?undefined:144,flexShrink:1,gap:2}}>
   <View class="flex-row items-center flex-wrap" style={{gap:8}}>
    {p.avatar&&<Icon name="reeflat-account" color={theme()["text-secondary"]} size={24}/>}
    <Label text={p.title!} medium bold={p.bold}/>{!!p.inlineDetail&&<Label text={p.inlineDetail!} small/>}
    {!!p.badge&&<Pill text={p.badge!}/>}{!!p.warning&&<Pill warning text={p.warning!}/>}{!!p.code&&<Pill code text={p.code!}/>}
   </View>
   {!!p.detail&&<Label text={p.detail!} small/>}{!!p.error&&<Label text={p.error!} small danger/>}
  </View>}
  {p.children}
 </View>;
}
export function Toggle(p:{title:string;inset?:boolean;badge?:string;warning?:string;detail?:string;first?:boolean;checked:boolean;disabled?:boolean;change:(next:boolean)=>unknown}){
 return <Row inset={p.inset} badge={p.badge} warning={p.warning} title={p.title} first={p.first} detail={p.detail}><SettingSwitch title={p.title} checked={p.checked} disabled={p.disabled} change={p.change}/></Row>;
}
export function SettingSwitch(p:{title:string;touch?:boolean;bind?:(node?:{focus:()=>void})=>void;focus?:()=>void;checked:boolean;disabled?:boolean;change:(next:boolean)=>unknown}){
 return <Switch ref={node=>p.bind?.(node)} onFocusIn={()=>p.focus?.()} touch={p.touch} accessibilityLabel={p.title} checked={p.checked} disabled={p.disabled} onChange={event=>run(()=>p.change(event.checked))}/>;
}
export function Segments(p:{plain?:boolean;touch?:boolean;syncMobile?:boolean;options:string[];icons?:string[];selected:number;change:(index:number)=>unknown;disabled?:boolean}){
 return <View class="flex-row items-center" role="group" style={{backgroundColor:p.plain||p.syncMobile?"transparent":theme()["surface-soft"],borderRadius:10,padding:p.plain||p.syncMobile?0:4,gap:2,alignSelf:"center"}}>
 {p.options.map((label,index)=><View role="button" focusable accessibilityLabel={label} accessibilityState={{selected:p.selected===index}} disabled={p.disabled} focusVisibleStyle={ring()} hoverStyle={p.disabled||p.selected===index?undefined:{backgroundColor:theme()["surface-hover"]}} activeStyle={p.disabled?undefined:{backgroundColor:theme()["surface-selected"]}} onPress={()=>run(()=>p.change(index))} class="flex-row items-center justify-center" style={{gap:5,paddingHorizontal:p.syncMobile?0:9,minHeight:touch()||p.touch?48:p.syncMobile?44:p.plain?36:28,minWidth:touch()||p.touch?48:p.syncMobile?44:undefined,borderRadius:7,backgroundColor:p.syncMobile?"transparent":p.selected===index?p.plain?theme()["accent-soft"]:theme().surface:"transparent"}}>
 {p.syncMobile?<View class="justify-center items-center" style={{height:32,minWidth:44,paddingHorizontal:8,borderRadius:6,backgroundColor:p.selected===index?theme()["accent-soft"]:"transparent"}}><Text style={{fontSize:12.5,fontWeight:500,color:p.selected===index?controlColors(theme()).selected.color:theme()["text-secondary"]}}>{label}</Text></View>:<>{p.icons&&<Icon name={p.icons[index]} size={15} color={p.selected===index?(p.plain?controlColors(theme()).selected.color:controlColors(theme()).accent):theme()["text-muted"]}/>}<Text style={{fontSize:p.plain?14:12.5,fontWeight:p.plain&&p.selected===index?600:500,color:p.selected===index?(p.plain?controlColors(theme()).selected.color:controlColors(theme()).accent):theme()["text-muted"]}}>{label}</Text></>}</View>)}
 </View>;
}
export function SettingSelect(p:{title:string;stacked?:boolean;options:string[];selected:number;locale:Locale;disabled?:boolean;first?:boolean;change:(index:number)=>unknown}){
 let trigger:ViewRef;
 async function open(){
  const anchor=await trigger.measure();
  if(!anchor)return;
  const {pagePosition:{x,y},bounds:{size}}=anchor;
  if(touch()){
   presentLayer({key:"setting-choice",kind:"modal",placement:"bottom",titlebar:shellTitlebar(),returnFocus:()=>trigger.focus(),content:()=><View style={{width:windowSize().width,padding:16,backgroundColor:theme().surface}}>
    {p.options.map((label,index)=><Button height={44} label={label} selected={index===p.selected} variant="ghost" press={async()=>{if(await closeDialog())await p.change(index);}}/>)}
   </View>});
  }else contextMenu("button",{x:x+size.width-180,y:y+size.height+4},p.options.map((label,index)=>({label,checked:index===p.selected,press:()=>p.change(index)})),[],p.locale,trigger);
 }
 const control= <View ref={node=>trigger=node} role="combobox" focusable disabled={p.disabled} accessibilityLabel={p.title} focusVisibleStyle={ring()} class="flex-row items-center justify-between" style={{minWidth:p.stacked?154:compact()?140:settingsWidth()<720?154:182,...controlSurface(true),minHeight:touch()?48:compact()?44:36,paddingHorizontal:12,gap:12}} hoverStyle={p.disabled?undefined:{borderColor:theme()["input-hover-border"]}} activeStyle={p.disabled?undefined:{borderColor:controlColors(theme()).focus}} onPress={()=>run(open)}>
 <Label text={p.options[p.selected]??"…"} color={p.disabled?controlColors(theme()).disabled.color:controlColors(theme()).soft}/><Icon name="reeflat-chevron-down" size={12} color={controlColors(theme()).soft}/></View>;
 return p.stacked?<View style={{gap:8,width:154}}><Label small text={p.title}/>{control}</View>:<Row title={p.title} first={p.first}>{control}</Row>;
}
export function Field(p:{label:string;autoCorrect?:boolean;height?:number;search?:boolean;stretch?:boolean;value:string;set:(value:string)=>void;secret?:boolean;limit?:number;placeholder?:string;disabled?:boolean;error?:string;invalid?:boolean;submit?:()=>unknown;multiline?:boolean;bind?:(node:ViewRef)=>void}){
 return <View style={{gap:4,flexGrow:p.stretch?1:0,flexShrink:1,minWidth:90}}>
 <Input invalid={p.invalid||!!p.error} variant={p.search?"search":undefined} testID={p.label} accessibilityLabel={p.label} ref={node=>p.bind?.(node)} placeholder={p.placeholder??p.label} value={p.value} autoCorrect={p.autoCorrect} masked={p.secret} multiline={p.multiline} maxLength={p.limit} disabled={p.disabled} onChange={event=>p.set(event.value)} onCompositionChange={event=>layers.composition(event.composing)} onSubmit={()=>{if(p.submit)run(p.submit);}} style={{height:p.multiline?92:p.height===44?46:36}}/>
 {p.search&&<View style={{position:"absolute",left:11,top:touch()?16:10}}><Icon name="reeflat-search" size={16} color={theme()["text-muted"]}/></View>}
 {!!p.error&&<Label text={p.error!} small danger/>}</View>;
}
export function dialog(scope:SettingsScope,key:string,title:string,width:number,body:()=>Content,beforeClose?:()=>boolean|Promise<boolean>,icon?:()=>Content,origin?:ViewRef){
 let close:ViewRef;
 const size=scope.seed.desktop&&!compact()?32:44;
 presentLayer({key,kind:"modal",placement:"center",titlebar:shellTitlebar(),beforeClose,initialFocus:()=>close?.focus(),returnFocus:()=>requestAnimationFrame(()=>origin?.focus()),content:()=><View role="dialog" accessibilityLabel={title} style={{width:Math.min(width,windowSize().width-48),maxHeight:Math.min(580,windowSize().height-120),padding:20,borderRadius:10,gap:16,backgroundColor:theme()["dialog-bg"]}}>
 <View class="flex-row items-center" style={{gap:12,borderBottomWidth:icon?1:0,borderColor:theme()["border-soft"],paddingBottom:icon?16:0}}>{icon?.()}<Text style={{flex:1,fontWeight:600,fontSize:16,color:theme().text}}>{title}</Text>
  <Button variant="icon" icon="reeflat-close" label={scope.locale()==="zh"?"关闭":"Close"} bind={node=>close=node} width={size} height={size} color={theme()["text-secondary"]} press={closeDialog}/>
 </View>
 <Scroll style={{flexShrink:1}}><View style={{width:Math.min(width,windowSize().width-48)-40,gap:12}}>{body()}</View></Scroll></View>});
}
export function draft(scope:SettingsScope,key:string,dirty:()=>boolean){
 scope.pending.set(key,dirty);
 cleanup(()=>{if(scope.pending.get(key)===dirty)scope.pending.delete(key);});
}
export function guarded<T>(scope:SettingsScope,key:string,read:()=>Promise<T>,initial:T){
 const mirror=["window","zoom","notifications","status"].includes(key)?sessionProjection<T>("preferences",scope.current().context+"/"+key):undefined;
 const cached=mirror?.peek();
 const value=signal<T>(cached??initial),phase=signal<"loading"|"ready"|"unknown"|"checked"|"failed">(cached===undefined?"loading":"ready");
 let checked=initial,alive=true;
 cleanup(()=>{alive=false;});
 const refresh=async()=>{
  if(scope.writing.has(key))return;
  const uncertain=phase()==="unknown"||phase()==="checked";
  try{
   const result=await read();
   if(!alive)return;
   if(uncertain){checked=result;phase.set("checked");}
   else{mirror?.save(result);value.set(result);phase.set("ready");}
  }catch{phase.set(uncertain?"unknown":"failed");}
 };
 if(cached===undefined||key==="status")void refresh();
 const busy=signal(false);
 async function write(action:()=>Promise<unknown>){
  if(phase()!=="ready"||scope.writing.has(key))return;
  scope.writing.add(key);busy.set(true);
  mirror?.forget();
  try{await action();const saved=await read();mirror?.save(saved);value.set(saved);}
  catch{phase.set("unknown");}
  finally{busy.set(false);scope.writing.delete(key);}
 }
 const feedback=()=> <>{["failed","unknown","checked"].includes(phase())&&<View class="flex-row items-center" style={{gap:8,paddingHorizontal:20,paddingVertical:10,flexWrap:"wrap"}}>
 <Warning text={message(scope)(phase()==="failed"?"settings.checkState":"settings.theChangeIsUnconfirmedYourOriginalChoiceIs")}/>
 <Button label={message(scope)("settings.checkState")} press={refresh}/>
 {phase()==="checked"&&<Button label={message(scope)("settings.useCurrentState")} press={()=>{value.set(checked);phase.set("ready");}}/>}</View>}</>;
 return {value,phase,refresh,write,feedback,disabled:()=>busy()||phase()!=="ready"};
}
export async function copyText(locale:Locale,text:string){
 const result=await Clipboard.writeText(text);
 if(result==="failed")throw Error(locale==="zh"?"复制失败":"Copy failed");
 feedback.show(result==="written"?translate(locale,"account.copied"):locale==="zh"?"已请求复制":"Copy requested",{duration:2200});
 return result;
}
export async function pickArchive(limit:number){
 const [picked]=await Picker.pickFiles({filters:[{name:"ZIP",extensions:["zip"]}],maxSize:limit});
 if(!picked)return;
 if(!picked.file||!picked.name.toLowerCase().endsWith(".zip"))throw Error("invalid_package");
 const bytes=new Uint8Array(await picked.file.arrayBuffer());
 if(bytes[0]!==80||bytes[1]!==75||bytes.length>limit)throw Error("invalid_package");
 let binary="";
 for(let i=0;i<bytes.length;i+=8192)binary+=String.fromCharCode(...bytes.subarray(i,i+8192));
 return btoa(binary);
}
