import {View,Text,Scroll,signal,computed,cleanup,effect,untracked,windowSize,keyboardFrame,type ViewRef} from "nsh";
import {revalidation,coldIndicator} from "../../../../apps/ui/shared-controls";
import type {JSX} from "nsh/jsx-runtime";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {Button,Icon,ring,shellTitlebar,contextMenu,type SymbolName} from "../../../../apps/ui/ShellControls";
import {layers,presentLayer} from "../../../../apps/ui/LayerHost";
import {feedback} from "../../../../apps/ui/Notifications";
import {DateInput,anchored} from "../../../../apps/ui/DateControls";
import {dayNumber,dayLabel} from "../../../../apps/ui/date-grid";
import {translate,localizedLabels} from "../../i18n/messages.mts";
import {dayKey,timeAt,addDays} from "../dates.js";
import {modes,dateValue,heading,period,entryText,byDay,generation,read,sources,type Source,type Mode,type Entry,type Period} from "../calendar";
import {MonthView,Timeline} from "../Grid";

const own={key:"calendar",name:localizedLabels("calendar.events")};
type Group={source:Source;items:Entry[];failed?:boolean};
const muted=()=>theme()["text-muted"];
const title=(text:string)=><Text style={{fontSize:16.38,fontWeight:600,color:theme().text}}>{text}</Text>;
export function CalendarView(p:ViewProps){
 const touch=untracked(p.surface).mount!=="desktop",call=p.session.operation;
 const t=(key:string)=>translate(p.locale,"calendar."+key);
 const width=signal(0),height=signal(0),compact=()=>width()<=600,wide=()=>width()>=760;
 const mode=signal<Mode>(touch?"day":"week"),date=signal(new Date()),span=computed(()=>period(mode(),date()));
 const hidden=signal(new Set<string>()),available=signal<Source[]>([own]),entries=signal<Group[]>([]),retry=signal(0);
 const detail=signal<Date|null>(null),rows=signal<Group[]>([]),loading=signal(false),pending=signal(false);
 const gridRequest=generation(),dayRequest=generation();
 const active=()=>p.available&&p.visible!==false&&p.active!==false;
 const locked=()=>p.readOnly||!p.available||pending()||!!p.surface().dialogRequestId;
 let mounted=true,more:ViewRef,filter:ViewRef,jump:ViewRef,picker:ViewRef;
 const fail=(message:string,key:string)=>feedback.show(message,{tone:"error",duration:4200,key:"calendar-"+key});
 const reload=()=>retry.set(retry()+1);
 const shown=computed(()=>available().filter(row=>!hidden().has(row.key)));
 const days=computed(()=>byDay(entries().flatMap(group=>hidden().has(group.source.key)?[]:group.items.map(item=>({...item,source:group.source.key,sourceName:group.source.name[p.locale]}))),span()));
 async function load(source:Source,range:Period,current:()=>boolean,summary=false):Promise<Group>{
  try{return {source,items:await read(call,source.key,range,p.locale,current,summary)};}
  catch(error){
   if(current()&&!["provider_unavailable","forbidden"].includes((error as {code?:string}).code??""))fail(t("unableToRead")+source.name[p.locale],source.key);
   else if(current()&&source.key!==own.key)available.set(available().filter(row=>row.key!==source.key));
   return {source,items:[],failed:true};
  }
 }
 const refreshGrid=revalidation(),details=revalidation(),cold=coldIndicator(()=>loading()&&!rows().length);
 let periodKey="",detailKey="";
 if(p.session.watchSources)cleanup(p.session.watchSources((domains,reconcile)=>{
  if(active()&&(reconcile||shown().some(source=>source.key!==own.key&&domains.has(source.key))))reload();
 }));
 effect(()=>{
  const current=gridRequest(),range=span(),summary=mode()==="year";
  const key=JSON.stringify([range,summary,p.locale,[...hidden()]]);
  const mirror=p.session.projection<Group[]>("calendar-grid",key);
  retry();p.contentRevision;hidden();
  if(!p.available||periodKey!==key){
   periodKey=key;entries.set(p.available?mirror.peek()??[]:[]);
   if(!p.available)available.set([]);
  }
  if(!active())return;
  untracked(()=>void refreshGrid(key,async()=>{
   if(!current())return;
   const local=load(own,range,current);
   let list:Source[]=[];
   try{list=await sources(call,current);}
   catch{if(current())fail(t("unableToRead")+t("calendarSources2"),"sources");}
   if(!current())return;
   const groups=await Promise.all([local,...list.filter(source=>!hidden().has(source.key)).map(source=>load(source,range,current,summary))]);
   if(!current())return;
   const denied=new Set(groups.filter(group=>group.failed&&!available().some(item=>item.key===group.source.key)).map(group=>group.source.key));
   available.set([own,...list.filter(source=>!denied.has(source.key))]);
   entries.set(groups.filter(group=>!denied.has(group.source.key)).map(group=>group.failed?entries().find(previous=>previous.source.key===group.source.key)??group:group));
   if(!groups.some(group=>group.failed))mirror.save(groups);
  }));
 });
 effect(()=>{
  const current=dayRequest(),day=detail(),list=shown();
  const key=JSON.stringify([day,p.locale,list.map(source=>source.key)]);
  const mirror=p.session.projection<Group[]>("calendar-detail",key);
  if(!p.available||key!==detailKey){rows.set(p.available?mirror.peek()??[]:[]);detailKey=key;}
  if(!day||!active()||!list.length)return;
  loading.set(true);
  untracked(()=>void details(key,async()=>{
   const result=await Promise.all(list.map(source=>load(source,period("day",day),current)));
   if(current()){rows.set(result);if(!result.some(group=>group.failed))mirror.save(result);loading.set(false);}
  }));
 });
 cleanup(()=>{mounted=false;gridRequest();dayRequest();if(layers.top()?.key.startsWith("calendar-"))void layers.dismiss("programmatic");});
 async function open(key:string,input:object){
  if(locked())throw Error("view_unavailable");
  pending.set(true);
  try{await call(key,input);await p.session.refresh();}
  catch(error){
   if(mounted)fail(t((error as {code?:string}).code==="conflict"?"thisItemChangedOpenItAgainToEdit":"theOperationCouldNotBeCompleted"),key);
   throw error;
  }finally{if(mounted)pending.set(false);}
 }
 const action=(key:string,input:object)=>void open(key,input).catch(()=>{});
 function create(){
  const start=timeAt(date(),540);
  return open("open-event",{startAt:start.toISOString(),endAt:new Date(+start+3600000).toISOString()});
 }
 p.session.bind(async target=>{
  if(target.create)await create();
  else if(target.detail){
   if(target.detail.operationKey!=="open-event"||!target.detail.entityId)throw Error("view_unavailable");
   await open("open-event",{id:target.detail.entityId});
  }
 },async()=>!pending(),undefined,()=>!pending());
 function pop(name:string,node:ViewRef,size:number,content:(close:()=>void)=>JSX.Element,center=false){
  const key="calendar-"+name,bottom=touch||width()<500;
  if(!center&&!bottom){void anchored(node,key,size,content);return;}
  const close=()=>{if(layers.top()?.key===key)void layers.dismiss("programmatic");};
  presentLayer({key,kind:"modal",placement:bottom?"bottom":"center",keyboard:true,titlebar:shellTitlebar(),returnFocus:()=>{
   if(center)detail.set(null);
   node?.focus();
  },content:()=><View role="dialog" style={{width:Math.min(bottom?480:size,windowSize().width-(bottom?0:48)),maxHeight:Math.max(96,windowSize().height-keyboardFrame().height-shellTitlebar()-48),backgroundColor:theme()["dialog-bg"],borderRadius:bottom?0:10,borderTopLeftRadius:bottom?20:10,borderTopRightRadius:bottom?20:10,borderWidth:1,borderColor:theme().border}}>
   {bottom&&<View style={{width:36,height:4,marginTop:8,alignSelf:"center",backgroundColor:theme()["border-strong"],borderRadius:2}}/>}
   <Scroll style={{flexShrink:1}}><View style={{padding:12,gap:8}}>{content(close)}</View></Scroll>
  </View>});
 }
 function itemRow(item:Entry,local:boolean){
  let trigger:ViewRef;
  const time=entryText(item);
  const body=()=> <>{!!time&&<Text style={{fontSize:12.13,color:muted()}}>{time}</Text>}<Text style={{numberOfLines:local?1:undefined,textOverflow:"ellipsis",flex:1,fontSize:14,color:theme().text}}>{item.title}</Text></>;
  if(!local)return <View class="flex-row items-center" style={{gap:8,paddingVertical:4}}>{body()}</View>;
  const menu=(point:{x:number;y:number})=>{if(!locked())contextMenu("button",point,[{label:t("deleteEvent"),press:()=>action("confirm-delete",{eventId:item.id})}],[],p.locale,trigger);};
  return <View class="flex-row items-center" onContextMenu={event=>menu(event.pagePosition)} style={{gap:8,paddingVertical:4}}>
   <View role="button" class="flex-row items-center" focusable focusVisibleStyle={ring()} disabled={locked()} accessibilityLabel={time+" · "+item.title} onPress={()=>action("open-event",{eventId:item.id})}
    style={{flex:1,gap:8,minHeight:touch?44:32,paddingHorizontal:8,borderRadius:6}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}>{body()}</View>
   {!p.readOnly&&<Button label={t("actionsFor")+item.title} variant="icon" icon="reeflat-more" bind={node=>trigger=node} height={touch?44:32} width={touch?44:32}
    press={async()=>{const at=await trigger.measure();if(at)menu({x:at.pagePosition.x,y:at.pagePosition.y+at.bounds.size.height});}}/>}
  </View>;
 }
 function show(day:Date,node:ViewRef){
  if(detail())return;
  detail.set(day);
  pop("day",node,520,()=><>
   {title(dayLabel(dayNumber(day),p.locale))}
   {rows().filter(row=>row.failed||row.items.length).map(({source,items,failed},i)=><View style={{gap:4,borderTopWidth:i?1:0,borderColor:theme()["border-soft"],paddingTop:i?8:0}}>
    <Text style={{fontSize:12.13,color:theme()["text-secondary"],fontWeight:600}}>{source.name[p.locale]+(items.length?" · "+items.length:"")}</Text>
    {items.sort((a,b)=>+dateValue(a.start)-+dateValue(b.start)||a.title.localeCompare(b.title)).map(item=>itemRow(item,source.key===own.key))}
    {failed&&<Button variant="text" label={t("retry")} height={touch?44:32} press={reload}/>}
   </View>)}
   {(cold()||!loading()&&!rows().some(row=>row.failed||row.items.length))&&<Text role="status" style={{color:muted(),fontSize:12.13}}>{t(loading()?"loading":"noItems")}</Text>}
  </>,true);
 }
 function filters(){
  pop("sources",compact()?more:filter,Math.max(98,...available().map(source=>72+source.name[p.locale].length*(p.locale==="zh"?14:9))),()=><View style={{padding:8,gap:8}}>
   {title(t("sources"))}
   {available().map(source=><View class="flex-row items-center" role="checkbox" focusable focusVisibleStyle={ring()} accessibilityLabel={source.name[p.locale]} accessibilityState={{checked:!hidden().has(source.key)}} style={{gap:8,minHeight:touch?44:36}}
    onPress={()=>{const next=new Set(hidden());if(next.has(source.key))next.delete(source.key);else next.add(source.key);hidden.set(next);}}>
     <View class="items-center justify-center" style={{width:18,height:18,borderRadius:3,borderWidth:1,borderColor:hidden().has(source.key)?muted():theme()["button-primary-bg"],backgroundColor:hidden().has(source.key)?theme()["input-bg"]:theme()["button-primary-bg"]}}>
      {!hidden().has(source.key)&&<Icon name="reeflat-check" size={14} color={theme()["button-primary-text"]}/>}
     </View>
     <Text style={{flex:1,color:theme().text}}>{source.name[p.locale]}</Text>
   </View>)}
  </View>);
 }
 function go(){
  pop("jump",compact()?more:jump,284,close=><>
   <Text style={{color:theme().text}}>{t("goToDate")}</Text>
   <DateInput label={t("goToDate")} locale={p.locale} touch={touch} value={dayKey(date())} change={value=>{if(value){date.set(dateValue(value));requestAnimationFrame(close);}}}/>
  </>);
 }
 function step(offset:number){
  const {start,end}=span();
  date.set(offset>0?end:period(mode(),addDays(start,-1)).start);
 }
 const actions:[string,SymbolName,()=>void][]=[["previous","reeflat-chevron-left",()=>step(-1)],["next","reeflat-chevron-right",()=>step(1)],["goToDate","reeflat-calendar",go],["sources","reeflat-filter",filters]];
 function tools(){
  pop("tools",more,240,close=><>{actions.map(([label,icon,run])=><Button alignStart variant="ghost" height={touch?48:36} label={t(label)} icon={icon} press={()=>{close();requestAnimationFrame(run);}}/>)}</>);
 }
 function choose(){
  pop("modes",picker,132,close=><>{modes.map(key=><Button variant="ghost" height={touch?48:36} selected={mode()===key} label={t("mode."+key)} press={()=>{mode.set(key);close();}}/>)}</>);
 }
 const hit=()=>touch?48:compact()?44:32;
 const measured=computed(()=>height()>0);
 const grid={get width(){return width();},get height(){return height();},touch,get locale(){return p.locale;},get span(){return span();},get days(){return days();},show};
 return <View class="flex-1" style={{backgroundColor:theme().surface,overflow:"hidden"}} onLayout={event=>{if(event.bounds.size.width>0)width.set(event.bounds.size.width);}}>
  <View class="flex-row items-center" style={{paddingHorizontal:compact()?8:16,paddingVertical:compact()?4:8,gap:compact()?4:8,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
   <Text style={{numberOfLines:1,textOverflow:"ellipsis",flex:1,fontWeight:600,fontSize:compact()?16.38:20.53,color:theme().text}}>{heading(mode(),span(),p.locale,touch)}</Text>
   <View class="flex-row items-center" style={{gap:4,padding:compact()?0:2,borderWidth:compact()?0:1,borderColor:theme()["border-soft"],backgroundColor:compact()?"transparent":theme()["surface-soft"],borderRadius:8}}>
    {!compact()&&<Button variant="icon" label={t("previous")} icon="reeflat-chevron-left" width={hit()} height={hit()} press={()=>step(-1)}/>}
    <Button variant="ghost" label={t("today")} medium color={theme()["text-secondary"]} height={hit()} press={()=>date.set(new Date())}/>
    {!compact()&&<Button variant="icon" label={t("next")} icon="reeflat-chevron-right" width={hit()} height={hit()} press={()=>step(1)}/>}
   </View>
   <View class="flex-row items-center" style={{padding:wide()?3:0,gap:2,borderRadius:8,backgroundColor:theme()["surface-soft"]}}>
    {wide()?modes.map(key=><View role="button" focusable focusVisibleStyle={ring()} accessibilityState={{selected:mode()===key}} accessibilityLabel={t("mode."+key)} onPress={()=>mode.set(key)}
     class="items-center justify-center" style={{height:touch?48:30,paddingHorizontal:12,backgroundColor:mode()===key?theme().surface:"transparent",borderRadius:6,boxShadow:mode()===key?theme()["card-shadow"]:undefined}}>
     <Text style={{fontSize:14,color:mode()===key?theme().accent:theme()["text-secondary"],fontWeight:500}}>{t("mode."+key)}</Text>
    </View>):<View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={t("calendarView")} ref={node=>picker=node} class="flex-row items-center justify-center" style={{gap:6,height:hit(),width:56,borderWidth:1,borderColor:theme()["input-border"],borderRadius:6}} onPress={choose}>
     <Text style={{color:theme().text,fontSize:14}}>{t("mode."+mode())}</Text><Icon name="reeflat-chevron-down" size={14}/>
    </View>}
   </View>
   {compact()?<Button variant="icon" label={t("calendarTools")} icon="reeflat-more" width={hit()} height={hit()} bind={node=>more=node} press={tools}/>:<View class="flex-row" style={{gap:4}}>
    <Button variant="icon" label={t("goToDate")} icon="reeflat-calendar" width={hit()} height={hit()} bind={node=>jump=node} press={go}/>
    <Button variant="icon" label={t("sources")} icon="reeflat-filter" width={hit()} height={hit()} bind={node=>filter=node} press={filters}/>
   </View>}
   {wide()?<Button variant="primary" label={t("newEvent")} icon="reeflat-add" disabled={locked()} height={touch?48:36} press={()=>void create().catch(()=>{})}/>:<View role="button" focusable focusVisibleStyle={ring()} disabled={locked()} accessibilityLabel={t("newEvent")} onPress={()=>void create().catch(()=>{})} style={{width:hit(),height:hit(),borderRadius:8,backgroundColor:locked()?theme()["button-disabled-bg"]:theme()["button-primary-bg"]}} class="items-center justify-center"><Icon name="reeflat-add" color={theme()["button-primary-text"]}/></View>}
  </View>
  <View class="flex-1" style={{overflow:"hidden"}} onLayout={event=>{if(event.bounds.size.height>0)height.set(event.bounds.size.height);}}>
   {measured()&&(mode()==="month"||mode()==="year"?<MonthView {...grid} year={mode()==="year"}/>:<Timeline {...grid} week={mode()==="week"}/>)}
  </View>
 </View>;
}
