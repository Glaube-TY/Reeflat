import {View,Text,Scroll,signal,windowSize,cleanup,keymap,type ViewRef} from "nsh";
import {Input} from "nsh/base";
import {appearanceTokens as theme} from "./native-appearance";
import {presentLayer,layers} from "./LayerHost";
import {Button,Icon,contextMenu,ring,run,shellTitlebar} from "./ShellControls";
import {compact,type Content,type SettingsScope} from "./SettingsControls";

export type AgentControlScope=Pick<SettingsScope,"seed"|"locale">;
export const agentTouch=(scope:AgentControlScope)=>!!(scope.seed.android||scope.seed.mobile||compact());
export const controlHeight=(scope:AgentControlScope)=>agentTouch(scope)?44:36;
export const heading=(text:string)=><Text style={{fontSize:13,fontWeight:500,color:theme().text,lineHeight:18}}>{text}</Text>;

export function agentDialog(key:string,title:string,width:number,body:()=>Content,beforeClose:()=>boolean|Promise<boolean>,origin?:ViewRef,focus?:()=>void){
 const size=()=>Math.min(width,windowSize().width-44);
 presentLayer({key,kind:"modal",placement:"center",keyboard:true,titlebar:shellTitlebar(),initialFocus:focus,beforeClose,returnFocus:()=>origin?.focus(),content:()=>
  <View role="dialog" testID={key} accessibilityLabel={title} style={{width:size(),maxHeight:Math.min(parseFloat(theme()["dialog-max-height"]),windowSize().height*.8,windowSize().height-shellTitlebar()-48),borderRadius:10,borderWidth:1,borderColor:theme().border,backgroundColor:theme()["dialog-bg"],overflow:"hidden"}}>
   <Scroll style={{flexShrink:1}}><View style={{width:size()-2,paddingHorizontal:20,paddingVertical:16,gap:key==="provider-models"?4:key==="assistant-provider"?windowSize().width<=648?6:12:12}}>{body()}</View></Scroll>
  </View>});
}
export function AgentInput(p:{scope:AgentControlScope;label:string;inline?:boolean;search?:boolean;placeholder?:string;clear?:{label:string;press:()=>void};secret?:boolean;readonly?:boolean;limit?:number;stepRange?:[number,number,number];value:string;disabled?:boolean;set?:(s:string)=>void;focus?:()=>void;submit?:()=>unknown;commit?:()=>unknown;bind?:(node:ViewRef)=>void}){
 const focused=signal(false);
 let composing=false,releaseKeys:(()=>void)|undefined;
 const stopKeys=()=>{releaseKeys?.();releaseKeys=undefined;};
 function step(direction:number){
  if(!p.stepRange||p.disabled||composing)return;
  const [min,max,increment]=p.stepRange;
  const entered=Number(p.value),units=((Number.isFinite(entered)?entered:0)-min)/increment;
  const aligned=direction>0?Math.floor(units+1e-8)+1:Math.ceil(units-1e-8)-1;
  p.set?.(String(Number(Math.min(max,Math.max(min,min+aligned*increment)).toFixed(1))));
 }
 cleanup(stopKeys);
 return <View style={{gap:4,minWidth:0,flexShrink:1}}>
  {!p.inline&&heading(p.label)}
  <View class="flex-row items-center" style={{gap:8,paddingHorizontal:10,height:controlHeight(p.scope)+(agentTouch(p.scope)?2:0),backgroundColor:theme()[p.search?"surface-soft":"input-bg"],borderRadius:6,borderWidth:1,borderColor:focused()?theme().accent:theme()[p.search?"border-soft":"input-border"]}}>
   {p.search&&<Icon name="reeflat-search" size={16} color={theme()["text-muted"]}/>}
   <Input ref={node=>p.bind?.(node)} accessibilityLabel={p.label} testID={p.label} placeholder={p.placeholder??""} value={p.value} autoCapitalize="none" autoCorrect={false} masked={p.secret} readonly={p.readonly} selectTextOnFocus={p.readonly} maxLength={p.limit} disabled={p.disabled} onSubmit={()=>{const action=p.submit??p.commit;if(action&&!composing)run(action);}} onCompositionChange={event=>{composing=event.composing;layers.composition(composing);}} onFocus={()=>{focused.set(true);p.focus?.();stopKeys();if(p.stepRange)releaseKeys=keymap.bind({up:()=>step(1),down:()=>step(-1)},{when:"always",forFocus:true,repeat:true});}} onBlur={()=>{stopKeys();focused.set(false);if(p.commit)run(p.commit);}} onChange={event=>p.set?.(event.value)} style={{flex:1,minWidth:0,height:agentTouch(p.scope)?44:34,fontSize:14,color:theme().text,placeholderColor:theme()["text-secondary"],backgroundColor:"transparent",borderWidth:0,padding:0}}/>
   {!!p.value&&p.clear&&<Button variant="icon" label={p.clear.label} icon="reeflat-close" size={14} height={controlHeight(p.scope)} width={controlHeight(p.scope)} press={p.clear.press}/>}
  </View>
 </View>;
}
export function AgentSelect(p:{scope:SettingsScope;title:string;options:string[];selected:number;disabled:boolean;change:(index:number)=>unknown}){
 let trigger:ViewRef;
 async function open(){
  const rect=await trigger.measure();
  if(rect)contextMenu("button",{x:rect.pagePosition.x,y:rect.pagePosition.y+rect.bounds.size.height+4},p.options.map((label,index)=>({label,checked:index===p.selected,press:()=>p.change(index)})),[],p.scope.locale(),trigger,undefined,agentTouch(p.scope));
 }
 return <View style={{gap:4}}>{heading(p.title)}
 <View ref={node=>trigger=node} role="combobox" testID={p.title} accessibilityLabel={p.title} focusable focusVisibleStyle={ring()} disabled={p.disabled} onPress={()=>run(open)} class="flex-row items-center justify-between" style={{height:controlHeight(p.scope),paddingHorizontal:10,borderRadius:6,borderWidth:1,borderColor:theme()["input-border"],backgroundColor:theme()["input-bg"]}}>
 <Text style={{fontSize:14,color:theme().text}}>{p.options[p.selected]}</Text><Icon name="reeflat-chevron-down" size={14}/></View></View>;
}
