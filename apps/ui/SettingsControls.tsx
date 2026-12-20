import {View,Text,Scroll,signal,windowSize,host,cleanup,type ViewRef,Clipboard,Picker} from "nsh";
import {feedback} from "./Notifications";
import {Input,Switch} from "nsh/base";
import type {JSX} from "nsh/jsx-runtime";
import {Button,Icon,ring,run,contextMenu} from "./ShellControls";
import {appearanceTokens as theme,type attachAppearance} from "./native-appearance";
import {layers,presentLayer} from "./LayerHost";
import {translate} from "./language";
import type {HostSeed} from "./Startup";
import type {Locale,Workbench,Preferences} from "./workbench";

export type SettingsScope={
 locale:()=>Locale;
 seed:HostSeed;
 appearance:ReturnType<typeof attachAppearance>;
 current:()=>Workbench;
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
export const compact=()=>windowSize().width<=600;
export const message=(scope:SettingsScope)=>(key:string,...values:(string|number)[])=>translate(scope.locale(),key,values);
export const native=async<T,>(action:string,input:object={})=>JSON.parse(await host.call<string>(action,JSON.stringify(input))) as T;
export const closeDialog=()=>layers.dismiss("programmatic");
export function Label(p:{text:string;small?:boolean;bold?:boolean;danger?:boolean;color?:string}){
 return <Text style={{fontVariant:"tabular-nums",fontWeight:p.bold?500:400,fontSize:p.small?12:14,lineHeight:p.small?18:20,color:p.color??(p.danger?theme().danger:p.small?theme()["text-muted"]:theme().text)}}>{p.text}</Text>;
}
export function Group(p:{title:string;children?:Content}){
 return <View role="group" accessibilityLabel={p.title} style={{gap:8}}>
  <Text role="header" style={{fontSize:12.5,fontWeight:500,color:theme()["text-muted"],lineHeight:17.5}}>{p.title}</Text>
  <View style={{backgroundColor:theme().surface,borderRadius:12,borderWidth:1,borderColor:theme()["border-soft"],overflow:"hidden"}}>{p.children}</View>
 </View>;
}
export function Row(p:{title?:string;detail?:string;first?:boolean;stack?:boolean;children?:Content}){
 const vertical=()=>p.stack||compact()&&!!p.detail;
 return <View style={{flexDirection:vertical()?"column":"row",alignItems:vertical()?"stretch":"center",justifyContent:"space-between",gap:vertical()?8:12,paddingHorizontal:compact()?12:20,paddingVertical:8,minHeight:p.first?52:53,borderTopWidth:p.first?0:1,borderColor:theme()["border-soft"]}}>
  {!!p.title&&<View style={{flexShrink:1,gap:2}}><Label text={p.title!} bold/>{!!p.detail&&<Label text={p.detail!} small/>}</View>}
  {p.children}
 </View>;
}
export function Toggle(p:{title:string;detail?:string;first?:boolean;checked:boolean;disabled?:boolean;change:(next:boolean)=>unknown}){
 return <Row title={p.title} first={p.first} detail={p.detail}><SettingSwitch title={p.title} checked={p.checked} disabled={p.disabled} change={p.change}/></Row>;
}
export function SettingSwitch(p:{title:string;checked:boolean;disabled?:boolean;change:(next:boolean)=>unknown}){
 return <Switch accessibilityLabel={p.title} checked={p.checked} disabled={p.disabled} trackStyle={{width:36,height:20,padding:3,borderRadius:10,backgroundColor:p.checked?theme().accent:theme()["switch-track-bg"]}} thumbStyle={{width:14,height:14,borderRadius:7,transform:[{translateX:p.checked?16:0}],backgroundColor:theme()["switch-thumb-bg"]}} onChange={event=>run(()=>p.change(event.checked))}/>;
}
export function Segments(p:{options:string[];selected:number;change:(index:number)=>unknown;disabled?:boolean}){
 return <View class="flex-row items-center" role="group" style={{backgroundColor:theme()["surface-soft"],borderRadius:10,padding:4,gap:2,alignSelf:"center"}}>
 {p.options.map((label,index)=><View role="button" focusable accessibilityLabel={label} accessibilityState={{selected:p.selected===index}} disabled={p.disabled} focusVisibleStyle={ring()} onPress={()=>run(()=>p.change(index))} class="items-center justify-center" style={{paddingHorizontal:9,height:28,borderRadius:4,backgroundColor:p.selected===index?theme().surface:"transparent"}}>
 <Text style={{fontSize:12.5,fontWeight:500,color:p.selected===index?theme().text:theme()["text-muted"]}}>{label}</Text></View>)}
 </View>;
}
export function SettingSelect(p:{title:string;stacked?:boolean;options:string[];selected:number;locale:Locale;disabled?:boolean;first?:boolean;change:(index:number)=>unknown}){
 let trigger:ViewRef;
 async function open(){
  const anchor=await trigger.measure();
  if(!anchor)return;
  const {pagePosition:{x,y},bounds:{size}}=anchor;
  if(compact()){
   presentLayer({key:"setting-choice",kind:"modal",placement:"bottom",titlebar:34,returnFocus:()=>trigger.focus(),content:()=><View style={{width:windowSize().width,padding:16,backgroundColor:theme().surface}}>
    {p.options.map((label,index)=><Button height={44} label={label} selected={index===p.selected} variant="ghost" press={async()=>{if(await closeDialog())await p.change(index);}}/>)}
   </View>});
  }else contextMenu("button",{x:x+size.width-180,y:y+size.height+4},p.options.map((label,index)=>({label,press:()=>p.change(index)})),[],p.locale,trigger);
 }
 const control= <View ref={node=>trigger=node} role="combobox" focusable disabled={p.disabled} accessibilityLabel={p.title} focusVisibleStyle={ring()} class="flex-row items-center justify-between" style={{minWidth:p.stacked?154:compact()?140:182,height:36,paddingHorizontal:12,gap:12,borderColor:theme()["input-border"],borderWidth:1,backgroundColor:theme()["surface-soft"],borderRadius:6}} onPress={()=>run(open)}>
 <Label text={p.options[p.selected]??"…"} /><Icon name="reeflat-chevron-down" size={14}/></View>;
 return p.stacked?<View style={{gap:8,width:154}}><Label small text={p.title}/>{control}</View>:<Row title={p.title} first={p.first}>{control}</Row>;
}
export function Field(p:{label:string;stretch?:boolean;value:string;set:(value:string)=>void;secret?:boolean;limit?:number;placeholder?:string;disabled?:boolean;error?:string;submit?:()=>unknown;multiline?:boolean;bind?:(node:ViewRef)=>void}){
 return <View style={{gap:4,flexGrow:p.stretch?1:0,flexShrink:1,minWidth:90}}>
 <Input testID={p.label} accessibilityLabel={p.label} ref={node=>p.bind?.(node)} placeholder={p.placeholder??p.label} value={p.value} masked={p.secret} multiline={p.multiline} maxLength={p.limit} disabled={p.disabled} onChange={event=>p.set(event.value)} onCompositionChange={event=>layers.composition(event.composing)} onSubmit={()=>{if(p.submit)run(p.submit);}} style={{height:p.multiline?92:36,paddingHorizontal:10,fontSize:14,color:theme().text,backgroundColor:theme()["input-bg"],borderColor:p.error?theme().danger:theme()["input-border"],borderWidth:1,borderRadius:6}}/>
 {!!p.error&&<Label text={p.error!} small danger/>}</View>;
}
export function dialog(key:string,title:string,width:number,body:()=>Content,beforeClose?:()=>boolean){
 presentLayer({key,kind:"modal",placement:"center",titlebar:34,beforeClose,content:()=><View role="dialog" accessibilityLabel={title} style={{width:Math.min(width,windowSize().width-48),maxHeight:windowSize().height-82,padding:20,borderRadius:10,gap:16,backgroundColor:theme()["dialog-bg"]}}>
 <Text style={{fontWeight:600,fontSize:16,color:theme().text}}>{title}</Text>
 <Scroll style={{flexShrink:1}}><View style={{width:Math.min(width,windowSize().width-48)-40,gap:12}}>{body()}</View></Scroll></View>});
}
export function draft(scope:SettingsScope,key:string,dirty:()=>boolean){
 scope.pending.set(key,dirty);
 cleanup(()=>{if(scope.pending.get(key)===dirty)scope.pending.delete(key);});
}
export function guarded<T>(scope:SettingsScope,key:string,read:()=>Promise<T>,initial:T){
 const value=signal<T>(initial),phase=signal<"loading"|"ready"|"unknown"|"checked"|"failed">("loading");
 let checked=initial,alive=true;
 cleanup(()=>{alive=false;});
 const refresh=async()=>{
  if(scope.writing.has(key))return;
  const uncertain=phase()==="unknown"||phase()==="checked";
  try{
   const result=await read();
   if(!alive)return;
   if(uncertain){checked=result;phase.set("checked");}
   else{value.set(result);phase.set("ready");}
  }catch{phase.set(uncertain?"unknown":"failed");}
 };
 void refresh();
 const busy=signal(false);
 async function write(action:()=>Promise<unknown>){
  if(phase()!=="ready"||scope.writing.has(key))return;
  scope.writing.add(key);busy.set(true);
  try{await action();value.set(await read());}
  catch{phase.set("unknown");}
  finally{busy.set(false);scope.writing.delete(key);}
 }
 const feedback=()=> <>{["failed","unknown","checked"].includes(phase())&&<View class="flex-row items-center" style={{gap:8,padding:8}}>
 <Label danger text={message(scope)(phase()==="failed"?"settings.checkState":"settings.theChangeIsUnconfirmedYourOriginalChoiceIs")}/>
 <Button variant="text" label={message(scope)("settings.checkState")} press={refresh}/>
 {phase()==="checked"&&<Button label={message(scope)("settings.useCurrentState")} press={()=>{value.set(checked);phase.set("ready");}}/>}</View>}</>;
 return {value,refresh,write,feedback,disabled:()=>busy()||phase()!=="ready"};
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
