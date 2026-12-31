import {showForm,closeForm,activeRequest} from "../../../apps/ui/FormRequests";
import {AlertDialog} from "nsh/base";
import {View,Scroll,Text,signal,windowSize,keyboardFrame,type Signal} from "nsh";
import {Checkbox,Input,Select as NativeSelect,controlSurface} from "../../../apps/ui/FormControls";
import type {JSX} from "nsh/jsx-runtime";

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
 const bottom=ctx.compact(),close=()=>{if(activeRequest()?.key===key)void closeForm();};
 showForm({key,sheet:bottom?"bottom":undefined,titlebar:shellTitlebar(),
  beforeClose:()=>!ctx.writes.hasFlight(),returnFocus:onClose,content:()=>
   <View style={{width:Math.min(480,windowSize().width-(bottom?0:48)),maxHeight:Math.round((windowSize().height-keyboardFrame().height-shellTitlebar())*(bottom?.78:1))-(bottom?0:48),
    borderCurve:"continuous",borderRadius:bottom?0:10,borderTopLeftRadius:bottom?20:10,borderTopRightRadius:bottom?20:10,backgroundColor:theme()["dialog-bg"],borderWidth:1,borderColor:theme().border}}>
        <Scroll smoothWheel style={{flexShrink:1}}><View style={{padding:bottom?27:35,gap:12}}>{body(close)}</View></Scroll>
   </View>});
}
export function confirm(ctx:Ledger,message:string,variant:"primary"|"danger",accept:()=>unknown,label?:string){
 if(ctx.writes.hasFlight())return;
 run(async()=>{
  const decision=await AlertDialog.show({title:message,actions:[
   {id:"cancel",role:"cancel",label:ctx.locale==="zh"?"取消":"Cancel"},
   {id:"accept",role:variant==="danger"?"destructive":"default",label:label??(ctx.locale==="zh"?"确定":"Confirm")}
  ]});
  if(decision.action==="accept"&&!ctx.writes.hasFlight())await accept();
 });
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
 return <NativeSelect accessibilityLabel={p.label} disabled={p.disabled} value={p.value}
  items={p.options.map(([value,title])=>({value,title}))} onChange={({value})=>{if(value!==null)p.change(value);}}
  onOpen={()=>{if(p.pagedAccounts)p.ctx.retainAccounts(p.pagedAccounts);}}
  header={p.pagedAccounts&&<Pager ctx={p.ctx} page={p.ctx.accountPage}/>}
  style={{...controlSurface(p.soft),backgroundColor:theme()[p.disabled?"input-disabled-bg":p.soft?"surface-soft":"input-bg"]}}
  trigger={<View class="flex-row items-center" style={{minHeight:p.ctx.touch?48:36,paddingHorizontal:10}}>
   <Text style={{flex:1,fontSize:14,color:p.disabled?theme()["text-muted"]:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{p.options.find(pair=>pair[0]===p.value)?.[1]??""}</Text>
   <Icon name="reeflat-chevron-down" size={14} color={theme()["text-secondary"]}/>
  </View>}/>;
}
export function Edit(p:Common&{value:string;change:(value:string)=>void;limit?:number;decimal?:boolean;large?:boolean;placeholder?:string;focus?:boolean;options?:string[];submit?:()=>unknown}){
 const height=()=>p.large?52:p.ctx.touch?48:36;
 const field=<Input value={p.value} accessibilityLabel={p.label} disabled={p.disabled} autoFocus={p.focus}
  keyboardType={p.decimal?"decimal-pad":"default"} placeholder={p.placeholder} maxLength={p.limit??64}
  onChange={event=>p.change(event.value)} onSubmit={()=>p.submit?.()}
  style={{...controlSurface(p.soft),minHeight:height(),fontSize:p.large?26.13:14,paddingHorizontal:10,color:p.disabled?theme()["text-muted"]:theme().text,fontVariant:p.decimal?"tabular-nums":undefined}}/>;
 if(!p.options?.length)return field;
 return <View class="flex-row items-center" style={{gap:4}}>
  <View class="flex-1">{field}</View>
  <NativeSelect accessibilityLabel={p.label+"…"} disabled={p.disabled} value={p.options.includes(p.value)?p.value:null}
   items={Array.from(new Set(p.options)).filter(title=>title.length<=(p.limit??64)).map(title=>({title,value:title}))}
   onChange={({value})=>{if(value!==null&&!p.disabled)p.change(value);}}
   trigger={<View class="items-center justify-center" style={{width:p.ctx.touch?48:32,minHeight:height()}}><Icon name="reeflat-chevron-down" size={14} color={theme()["text-secondary"]}/></View>}/>
 </View>;
}
export function Check(p:Common&{value:boolean;change:(value:boolean)=>void}){
 return <Checkbox accessibilityLabel={p.label} checked={p.value} disabled={p.disabled} onChange={event=>p.change(event.checked)} style={{minHeight:p.ctx.touch?48:22}}>
  <Text style={{fontSize:14,color:theme().text}}>{p.label}</Text>
 </Checkbox>;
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
