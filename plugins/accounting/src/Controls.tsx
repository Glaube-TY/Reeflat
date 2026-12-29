import {View,Scroll,Text,signal,windowSize,keyboardFrame,type Signal,type ViewRef} from "nsh";
import {controlColors} from "../../../apps/ui/control-colors";
import {Input,controlSurface} from "../../../apps/ui/FormControls";
import type {JSX} from "nsh/jsx-runtime";
import {anchored} from "../../../apps/ui/DateControls";
import {layers,layerOpen,presentLayer} from "../../../apps/ui/LayerHost";
import {Button,Icon,ring,run,shellTitlebar} from "../../../apps/ui/ShellControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import type {TextKey,Writes,Invoke} from "./client";
import type {Account} from "./model";

type PagerSource={current:()=>{previousCursor?:string|null;nextCursor:string|null}|undefined;error:()=>boolean;loading:()=>boolean;read:(cursor?:string)=>Promise<void>};
export type Ledger={t:(key:TextKey,...args:number[])=>string;locale:"zh"|"en";touch:boolean;compact:()=>boolean;writes:Writes;invoke:Invoke;
 retainAccounts:(ids:string[])=>void;ensureAccounts:(row:{accountId:string;targetId:string|null})=>Promise<boolean>;accountPage:PagerSource;accounts:()=>Account[];tell:(key:TextKey)=>void;check:()=>Promise<void>;reload:()=>void;revision:()=>number;active:()=>boolean};
type Content=JSX.Element;
export const secondary=()=>({fontSize:12.13,lineHeight:18,color:theme()["text-secondary"]});
export const categories:TextKey[]=["category.food","category.shopping","category.transport","category.housing","category.health","category.leisure","category.salary","other"];
export const accountOptions=(rows:Account[])=>rows.map(a=>[a.accountId,a.name+" · "+a.currency] as const);
export function sheet(ctx:Ledger,key:string,body:(close:()=>void)=>Content,onClose?:()=>void){
 const bottom=ctx.compact(),close=()=>{if(layers.top()?.key===key)void layers.dismiss("programmatic");};
 presentLayer({key,kind:"modal",placement:bottom?"bottom":"center",titlebar:shellTitlebar(),keyboard:true,
  beforeClose:()=>!ctx.writes.hasFlight(),returnFocus:onClose,content:()=>
   <View style={{width:Math.min(480,windowSize().width-(bottom?0:48)),maxHeight:Math.round((windowSize().height-keyboardFrame().height-shellTitlebar())*(bottom?.78:1))-(bottom?0:48),
    borderCurve:"continuous",borderRadius:bottom?0:10,borderTopLeftRadius:bottom?20:10,borderTopRightRadius:bottom?20:10,backgroundColor:theme()["dialog-bg"],borderWidth:1,borderColor:theme().border}}>
    {bottom&&<View style={{width:36,height:4,marginTop:8,alignSelf:"center",backgroundColor:theme()["border-strong"],borderRadius:2}}/>}
    <Scroll style={{flexShrink:1}}><View style={{padding:bottom?27:35,gap:12}}>{body(close)}</View></Scroll>
   </View>});
}
export function confirm(ctx:Ledger,message:string,variant:"primary"|"danger",accept:()=>unknown,label?:string){
 const close=()=>layers.dismiss("programmatic");
 presentLayer({key:"accounting-confirm",kind:"confirm",placement:"center",titlebar:shellTitlebar(),keyboard:true,beforeClose:()=>!ctx.writes.hasFlight(),
 content:()=><View style={{width:Math.min(windowSize().width-48,420),padding:20,gap:20,borderRadius:10,borderWidth:1,borderColor:theme().border,backgroundColor:theme()["dialog-bg"]}}>
  <Text style={{fontSize:14,color:theme().text}}>{message}</Text>
  <Footer><Button height={ctx.touch?44:36} label={ctx.locale==="zh"?"取消":"Cancel"} press={close}/>
   <Button height={ctx.touch?44:36} variant={variant} label={label??(ctx.locale==="zh"?"确定":"Confirm")} press={async()=>{if(await close())await accept();}}/></Footer>
 </View>});
}
export function Title(p:{text:string}){return <Text style={{fontSize:15.87,lineHeight:24,fontWeight:600,color:theme().text}}>{p.text}</Text>;}
export function Footer(p:{children?:Content}){return <View class="flex-row items-center justify-end" style={{flexWrap:"wrap",gap:8}}>{p.children}</View>;}
export function Field(p:{label:string;children?:Content;small?:boolean}){
 return <View style={{gap:4}}><Text style={{fontSize:p.small?12.13:14,lineHeight:p.small?18:21,color:p.small?theme()["text-secondary"]:theme().text}}>{p.label}</Text>{p.children}</View>;
}
type Common={ctx:Ledger;label:string;disabled?:boolean;soft?:boolean};
export function Action(p:Common&{press:()=>unknown;primary?:boolean;row?:boolean}){
 return <View style={{alignItems:"flex-start",paddingHorizontal:p.primary?0:p.row?8:4,opacity:p.disabled?Number(theme()["disabled-opacity"]):1}}>
  {p.row?<View focusable role="button" accessibilityLabel={p.label} disabled={p.disabled} focusVisibleStyle={ring()} onPress={()=>run(p.press)}
   class="justify-center" style={{minWidth:p.ctx.touch?44:0,height:p.ctx.touch?48:24,alignItems:"flex-end"}}>
   <Text style={{fontSize:12.13,color:theme()["text-button-text"]}}>{p.label}</Text>
  </View>:<Button label={p.label} alignStart={!p.primary} variant={p.primary?"primary":"text"} height={p.ctx.touch?44:p.primary?36:24} fontSize={p.primary?14:12.13} color={p.primary?undefined:theme()["text-button-text"]}
   width={p.ctx.touch&&!p.primary&&p.label.length<=3?44:undefined} disabled={p.disabled} press={p.press}/>}
 </View>;
}
export function Select(p:Common&{pagedAccounts?:string[];value:string;options:readonly (readonly [string,string])[];change:(value:string)=>void}){
 let anchor:ViewRef;
 function open(){
  if(p.pagedAccounts)p.ctx.retainAccounts(p.pagedAccounts);
  void anchored(anchor,"accounting-select",264,close=><>{p.options.map(([value,label])=>
   <Button alignStart variant="ghost" label={label} selected={value===p.value} height={p.ctx.touch?44:36} press={()=>{close();p.change(value);}}/>)}{p.pagedAccounts&&<Pager ctx={p.ctx} page={p.ctx.accountPage}/>}</>);
 }
 return <View ref={node=>anchor=node} focusable role="button" accessibilityLabel={p.label} disabled={p.disabled} focusVisibleStyle={ring()} onPress={open}
  class="flex-row items-center" style={{...controlSurface(p.soft),height:p.ctx.touch?48:36,paddingHorizontal:10,borderRadius:parseFloat(theme()["select-radius"]),backgroundColor:theme()[p.disabled?"input-disabled-bg":p.soft?"surface-soft":"input-bg"]}}>
  <Text style={{flex:1,fontSize:14,color:p.disabled?theme()["text-muted"]:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{p.options.find(pair=>pair[0]===p.value)?.[1]??""}</Text>
  <View style={{opacity:p.disabled?Number(theme()["disabled-opacity"]):1}}><Icon name="reeflat-chevron-down" size={14} color={theme()["text-secondary"]}/></View>
 </View>;
}
export function Edit(p:Common&{value:string;change:(value:string)=>void;limit?:number;decimal?:boolean;large?:boolean;placeholder?:string;focus?:boolean;options?:string[];submit?:()=>unknown}){
 const focused=signal(false),key="ledger-categories-"+p.label;
 const active=()=>!p.disabled&&(focused()||!!p.options&&layerOpen(key));
 let anchor:ViewRef,group:ViewRef;
 const height=()=>p.large?52:p.ctx.touch?48:36;
 function suggest(){
  if(!p.options)return;
  void anchored(anchor,key,"anchor",close=><>{p.options?.filter(name=>name.toLowerCase().includes(p.value.trim().toLowerCase())).map(name=>
   <Button alignStart height={p.ctx.touch?44:36} variant="ghost" label={name} press={()=>{p.change(name);close();}}/>)}</>,group);
 }
 return <View ref={node=>group=node} class="flex-row items-center" style={{...controlSurface(),height:height(),borderColor:theme()[active()?"input-focus-border":p.soft?"border-soft":"input-border"],backgroundColor:theme()[p.disabled?"input-disabled-bg":p.soft&&!active()?"surface-soft":"input-bg"]}}>
  <Input variant="joined" ref={node=>{anchor=node;if(node&&p.focus)requestAnimationFrame(()=>node.focus());}} value={p.value} accessibilityLabel={p.label} disabled={p.disabled}
   keyboardType={p.decimal?"decimal-pad":"default"} placeholder={p.placeholder} maxLength={p.limit??64} onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)}
   onChange={event=>p.change(event.value)} onSubmit={()=>p.submit?.()} onCompositionChange={event=>layers.composition(event.composing)}
   style={{flex:1,height:height(),fontSize:p.large?26.13:14,paddingHorizontal:10,color:p.disabled?theme()["text-muted"]:theme().text,placeholderColor:theme()["text-muted"],fontVariant:p.decimal?"tabular-nums":undefined}}/>
  {p.options&&<Button variant="icon" size={14} icon="reeflat-chevron-down" height={height()} width={p.ctx.touch?44:28} disabledColor={theme()["text-muted"]} disabled={p.disabled} label={p.label} press={suggest}/>}
 </View>;
}
export function Check(p:Common&{value:boolean;change:(value:boolean)=>void}){
 const fill=()=>controlColors(theme()).accentFill;
 return <View role="checkbox" focusable accessibilityLabel={p.label} accessibilityState={{checked:p.value}} disabled={p.disabled} focusVisibleStyle={ring()} onPress={()=>p.change(!p.value)}
  class="flex-row items-center" style={{minHeight:p.ctx.touch?44:22,gap:8}}>
  <View class="items-center justify-center" style={{width:16,height:16,borderRadius:4,borderCurve:"continuous",borderWidth:1,borderColor:p.value?fill().background:theme()["text-muted"],backgroundColor:p.value?fill().background:theme()["input-bg"]}}>
   {p.value&&<Icon name="reeflat-check" size={14} color={fill().color}/>}
  </View><Text style={{fontSize:14,color:theme().text}}>{p.label}</Text>
 </View>;
}
export function Disclosure(p:Common&{children?:Content;expanded?:Signal<boolean>}){
 const open=p.expanded??signal(false);
 return <View><View role="button" focusable accessibilityLabel={p.label} focusVisibleStyle={ring()} onPress={()=>open.set(!open())}
  class="flex-row items-center" style={{minHeight:p.ctx.touch?44:29,gap:6}}>
  <Icon name={open()?"reeflat-chevron-down":"reeflat-chevron-right"} size={14}/><Text style={{fontSize:14,color:theme().text}}>{p.label}</Text>
 </View>{open()&&p.children}</View>;
}
export function Row(p:{title:string;detail:string;amount:string;color?:string;open:()=>void;children?:Content}){
 return <View class="flex-row items-center" style={{borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
  <View role="button" focusable accessibilityLabel={p.title} focusVisibleStyle={ring()} onPress={p.open} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}
   class="flex-row items-center" style={{flex:1,paddingHorizontal:8,minHeight:54,gap:12}}>
   <View style={{flex:1,gap:4}}>
    <Text style={{fontSize:14,fontWeight:600,lineHeight:21,color:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{p.title}</Text>
    <Text style={{...secondary(),numberOfLines:1,textOverflow:"ellipsis"}}>{p.detail}</Text>
   </View><Text style={{textAlign:"right",fontVariant:"tabular-nums",fontSize:14,fontWeight:500,color:p.color??theme().text}}>{p.amount}</Text>
  </View>{p.children}
 </View>;
}
export function Totals(p:{values:[string,string,string?][]}){
 const width=signal(0);
 const cell=()=>{const count=Math.max(1,Math.min(p.values.length,Math.floor((width()+8)/152)));return Math.floor((width()+8)/count)-8;};
 return <View class="flex-row" onLayout={event=>width.set(event.bounds.size.width)} style={{flexWrap:"wrap",gap:8,marginVertical:8}}>
  {p.values.map(([label,value,color])=><View style={{width:Math.max(1,cell()),padding:12,gap:4,borderWidth:1,borderColor:theme()["border-soft"],borderRadius:8,backgroundColor:theme()["surface-soft"]}}>
   <Text style={secondary()}>{label}</Text><Text style={{textAlign:"right",fontVariant:"tabular-nums",fontWeight:600,fontSize:20.53,lineHeight:30,color:color??theme().text}}>{value}</Text>
  </View>)}
 </View>;
}
export function Empty(p:{label:string;account?:boolean}){
 return <View class="items-center justify-center" style={{gap:8,paddingVertical:40}}>
  <Icon name={p.account?"reeflat-account":"reeflat-inbox"} size={28} color={theme()["text-muted"]}/>
  <Text style={{fontSize:14,color:theme()["text-secondary"]}}>{p.label}</Text>
 </View>;
}

export function Pager(p:{ctx:Ledger;page:PagerSource}){
 const {ctx,page}=p;
 return <View class="flex-row items-center justify-end" style={{gap:8}}>
  {!!page.current()?.previousCursor&&<Action ctx={ctx} label={ctx.t("previousPage")} disabled={page.loading()} press={()=>page.read(page.current()?.previousCursor??undefined)}/>}
  {!!page.current()?.nextCursor&&<Action ctx={ctx} label={ctx.t("nextPage")} disabled={page.loading()} press={()=>page.read(page.current()?.nextCursor??undefined)}/>}
  {page.error()&&<Action ctx={ctx} label={ctx.t("reload")} press={()=>page.read()}/>}
 </View>;
}
