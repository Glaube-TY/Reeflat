import {View,Text,Scroll,signal,windowSize,safeAreaInsets,keyboardFrame,type ViewRef} from "nsh";
import {Input,Select} from "nsh/base";
import type {JSX} from "nsh/jsx-runtime";
import {translate,type MessageKey} from "../i18n/messages.mts";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {shellTitlebar,Icon,ring,run} from "../../../apps/ui/ShellControls";
import {layers,presentLayer} from "../../../apps/ui/LayerHost";
import type {TasksClient,TaskRow} from "./client";

export type TaskContext={api:TasksClient;touch:boolean;compact:boolean;locale:"zh"|"en";version:number;locked:boolean;
 t:(key:string)=>string;run:<T>(work:()=>Promise<T>)=>Promise<T>;before:()=>Promise<boolean>;inspect:(row:TaskRow)=>Promise<void>};
export const labels=(zh:boolean)=>(key:string)=>translate(zh,("tasks."+key) as MessageKey);
export const muted=()=>theme()["text-secondary"];
export const line=()=>({numberOfLines:1,textOverflow:"ellipsis" as const,flexShrink:1,color:theme().text});
export const size=(ctx:TaskContext)=>ctx.touch?44:32;
export function priorityColor(key?:string|null){
 return key==="high"?theme()["priority-high"]:key==="medium"?theme()["priority-medium"]:key==="low"?theme()["priority-low"]:muted();
}
export function TaskCheck(p:{ctx:TaskContext;label:string;checked:boolean;priority?:string|null;disabled:boolean;press:(shift:boolean)=>unknown}){
 return <View role="checkbox" focusable focusVisibleStyle={ring()} accessibilityState={{checked:p.checked}} accessibilityLabel={p.label} disabled={p.disabled}
  onPress={event=>run(()=>p.press(event.modifiers.shift))} class="items-center justify-center" style={{width:p.ctx.touch?44:22,height:p.ctx.touch?44:28}}>
  <View class="items-center justify-center" style={{width:16,height:16,borderWidth:2,borderRadius:3,borderColor:p.checked?theme().accent:priorityColor(p.priority),backgroundColor:p.checked?theme().accent:"transparent"}}>
   {p.checked&&<Icon name="reeflat-check" size={13} color={theme()["primary-fg"]}/>}
  </View>
 </View>;
}
export function Heading(p:{label:string}){
 return <Text style={{fontSize:18,fontWeight:600,color:theme().text,marginBottom:4}}>{p.label}</Text>;
}
type Press={ctx:TaskContext;label:string;caption?:string;expanded?:boolean;radio?:boolean;iconColor?:string;outlined?:boolean;small?:boolean;icon?:string;only?:boolean;active?:boolean;disabled?:boolean;danger?:boolean;grow?:boolean;accent?:boolean;text?:string;press:(node:ViewRef)=>unknown};
export function Action(p:Press){
 let anchor:ViewRef;
 const color=()=>p.disabled?theme()["button-disabled-text"]:p.danger?theme().danger:p.text??(p.accent||p.active?theme().accent:p.only?muted():theme().text);
 return <View role="button" focusable ref={node=>anchor=node} disabled={p.disabled} accessibilityState={{disabled:!!p.disabled,selected:!!p.active}} accessibilityLabel={p.label}
  focusVisibleStyle={ring()} onPress={()=>run(()=>p.press(anchor))} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}} class="flex-row items-center"
  style={{gap:8,borderWidth:p.outlined?1:0,borderColor:theme().border,flex:p.grow?1:undefined,borderRadius:6,paddingHorizontal:p.only?0:8,minHeight:p.ctx.touch?44:p.small?28:p.only?32:36,minWidth:size(p.ctx),justifyContent:p.only?"center":"flex-start",backgroundColor:p.active?theme()["row-selected-bg"]:"transparent"}}>
  {p.icon&&<Icon name={p.icon} size={16} color={p.iconColor??color()}/>}{!p.only&&<Text style={{...line(),fontSize:p.small?13:14,color:color(),fontWeight:p.active?600:400}}>{p.caption??p.label}</Text>}
  {p.expanded!==undefined&&<><View style={{flex:1}}/><Icon name={p.expanded?"reeflat-chevron-up":"reeflat-chevron-down"} size={14} color={muted()}/></>}
  {p.radio!==undefined&&<><View style={{flex:1}}/><View class="items-center justify-center" style={{width:16,height:16,borderRadius:8,borderWidth:1,borderColor:p.radio?theme().accent:muted()}}>{p.radio&&<View style={{width:10,height:10,borderRadius:5,backgroundColor:theme().accent}}/>}</View></>}
 </View>;
}
export async function popup(ctx:TaskContext,origin:ViewRef,label:string,content:(close:()=>Promise<boolean>)=>JSX.Element,width=360,beforeClose?:()=>boolean|Promise<boolean>,position:"anchor"|"center"|"filter"="anchor"){
 const measured=await origin.measure();if(!measured)return;
 const key="tasks-"+label,close=async()=>layers.top()?.key===key&&await layers.dismiss("programmatic");
 const safe=safeAreaInsets(),bottom=ctx.compact&&position!=="center";
 presentLayer({key,kind:bottom||position!=="anchor"?"modal":"popover",titlebar:shellTitlebar(),keyboard:true,placement:bottom?"bottom":position==="anchor"?"anchor":"center",anchor:{...measured.pagePosition,...measured.bounds.size},returnFocus:()=>origin.focus(),beforeClose,
 content:()=><View role="dialog" accessibilityLabel={label} style={{width:bottom?windowSize().width:Math.min(width,windowSize().width-32),maxHeight:Math.max(80,windowSize().height-Math.max(safe().top,shellTitlebar())-Math.max(keyboardFrame().height,safe().bottom)-36),borderWidth:1,borderColor:theme().border,backgroundColor:theme()["dialog-bg"],borderTopLeftRadius:bottom?20:10,borderTopRightRadius:bottom?20:10,borderBottomLeftRadius:bottom?0:10,borderBottomRightRadius:bottom?0:10}}>
  {bottom&&<View style={{alignSelf:"center",width:36,height:4,marginTop:8,borderRadius:2,backgroundColor:theme().border}}/>}
  <Scroll style={{flexShrink:1}}><View style={{gap:8,padding:position==="center"?20:12}}>{content(close)}</View></Scroll>
 </View>});
}
export function Field(p:{ctx:TaskContext;label:string;value:string;disabled?:boolean;change:(value:string)=>void;submit?:()=>unknown;blur?:()=>unknown;placeholder?:string;bind?:(node:ViewRef)=>void}){
 let composing=false;
 return <Input ref={node=>p.bind?.(node)} accessibilityLabel={p.label} value={p.value} readonly={p.disabled} placeholder={p.placeholder} onCompositionChange={event=>composing=event.composing} onChange={event=>p.change(event.value)}
  onSubmit={()=>{if(!composing&&p.submit)run(p.submit);}} onBlur={()=>{if(!composing&&p.blur)run(p.blur);}} focusStyle={{borderColor:theme().accent}}
  style={{height:size(p.ctx),color:theme().text,placeholderColor:muted(),borderWidth:1,borderColor:theme()["input-border"],borderRadius:6,paddingHorizontal:10,backgroundColor:theme()["input-bg"]}}/>;
}
export function Choice(p:{ctx:TaskContext;label:string;value:string;disabled?:boolean;items:[string,string][];change:(value:string)=>unknown;initial?:boolean}){
 const open=signal(false),focused=signal(false);
 function toggle(value:boolean){open.set(value);layers.childPopup(value);}
 return <View onKeyDown={event=>{if(!p.disabled&&!open()&&!event.repeat&&!event.isComposing&&["Enter"," ","ArrowDown"].includes(event.key))toggle(true);}}>
  <Select focusable focusVisibleStyle={ring()} open={open()} onFocusIn={()=>focused.set(true)} onFocusOut={()=>focused.set(false)} onOpenChange={event=>toggle(event.open)} ref={node=>{if(p.initial&&node)requestAnimationFrame(()=>node.focus());}} accessibilityLabel={p.label} disabled={p.disabled} items={p.items.map(([value,title])=>({value,title}))} value={p.value} onChange={event=>{if(event.value!==null)run(()=>p.change(event.value!));}}
  trigger={<View class="flex-row items-center" style={{height:p.ctx.touch?44:size(p.ctx)-2,paddingHorizontal:10}}><Text style={{...line(),flex:1,color:p.disabled?muted():theme().text}}>{p.items.find(([key])=>key===p.value)?.[1]??p.label}</Text><Icon name="reeflat-chevron-down" size={14}/></View>}
  style={{height:p.ctx.touch?46:size(p.ctx),borderWidth:1,borderColor:focused()&&p.initial?theme().accent:theme()["input-border"],borderRadius:6,backgroundColor:theme()["input-bg"]}}
  popupStyle={{padding:6,backgroundColor:theme().surface,borderRadius:8}} itemStyle={{color:theme().text,padding:8,minHeight:size(p.ctx)}}/>
 </View>;
}
export function Caption(p:{label:string;icon?:string}){
 return <View class="flex-row items-center" style={{gap:6}}>{p.icon&&<Icon name={p.icon} size={14} color={muted()}/>}<Text style={{fontSize:13,fontWeight:600,color:muted()}}>{p.label}</Text></View>;
}
