import {View,Text,Scroll,signal,computed,cleanup,effect,untracked,windowSize,keyboardFrame,type ViewRef} from "nsh";
import {coldIndicator} from "../../../../apps/ui/shared-controls";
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
import {modes,dateValue,heading,period,entryText,summarize,inspectSource,generation,sources,type Source,type Mode,type Entry,type Group} from "../calendar";
import {Agenda} from "../Agenda";
import {MonthView,Timeline} from "../Grid";

const own={key:"calendar",name:localizedLabels("calendar.events")};
const empty=(source:Source):Group=>({source,items:[],counts:{},more:[]});
const muted=()=>theme()["text-muted"];
const title=(text:string)=><Text style={{fontSize:16.38,fontWeight:600,color:theme().text}}>{text}</Text>;
export function CalendarView(p:ViewProps){
 const touch=untracked(p.surface).mount!=="desktop",call=p.session.operation;
 const t=(key:string)=>translate(p.locale,"calendar."+key);
 const width=signal(0),height=signal(0),compact=()=>width()<=600,wide=()=>width()>=760;
 const mode=signal<Mode>(touch?"day":"week"),date=signal(new Date()),span=computed(()=>period(mode(),date()));
 const hidden=signal(new Set<string>()),available=signal<Source[]>([own]),entries=signal<Group[]>([]),retry=signal(0);
 const detail=signal<Date|null>(null),pending=signal(false),directoryFailed=signal(false);
 const gridRequest=generation();
 const active=()=>p.available&&p.visible!==false&&p.active!==false;
 const locked=()=>p.readOnly||!p.available||pending()||!!p.surface().dialogRequestId;
 let mounted=true,more:ViewRef,filter:ViewRef,jump:ViewRef,picker:ViewRef;
 const fail=(message:string,key:string)=>feedback.show(message,{tone:"error",duration:4200,key:"calendar-"+key});
 const reload=()=>retry.set(retry()+1);
 const shown=computed(()=>available().filter(row=>!hidden().has(row.key)));
 const summary=computed(()=>summarize(entries().filter(group=>!hidden().has(group.source.key)),span(),p.locale));
 const cold=coldIndicator(()=>active()&&entries().some(group=>group.loading));
 const failed=computed(()=>entries().filter(group=>group.failed&&!hidden().has(group.source.key)));
 let periodKey="";
 let retrySource=(source:Source)=>reload();
 if(p.session.watchSources)cleanup(p.session.watchSources((domains,reconcile)=>{
  if(active()&&(reconcile||shown().some(source=>source.key!==own.key&&domains.has(source.key))))reload();
 }));
 effect(()=>{
  const current=gridRequest(),range=span(),view=mode(),locale=p.locale,mutedSources=hidden();
  const key=JSON.stringify([range,view,locale,[...mutedSources]]);
  const mirror=p.session.projection<Group[]>("calendar-grid",key);
  retry();p.contentRevision;
  if(!p.available||periodKey!==key){
   periodKey=key;entries.set(p.available?mirror.peek()??[]:[]);
   if(!p.available)available.set([]);
  }
  if(!active())return;
  untracked(()=>{
   const previous=available();
   const present=new Set([own.key]);
   const replace=(group:Group)=>{
    if(!current())return;
    const updated=[...entries().filter(row=>row.source.key!==group.source.key),group];
    entries.set(updated);
    if(!updated.some(row=>row.failed||row.loading))mirror.save(updated);
   };
   const load=(source:Source)=>{
    if(!current()||mutedSources.has(source.key))return;
    const saved=entries().find(row=>row.source.key===source.key);
    replace({...saved??empty(source),failed:false,loading:true});
    void inspectSource(call,source,range,view,locale,current,replace);
   };
   retrySource=source=>{
    if(present.has(source.key)){load(source);return;}
    entries.set(entries().filter(row=>row.source.key!==source.key));
    reload();
   };
   directoryFailed.set(false);
   load(own);
   void sources(call,current,source=>{
    present.add(source.key);
    load(source);
   }).then(list=>{
    if(!current())return;
    for(const source of previous)if(!present.has(source.key))replace({...empty(source),failed:true});
    available.set([own,...list]);
   }).catch(()=>{
    if(!current())return;
    directoryFailed.set(true);
    entries.set(entries().filter(group=>present.has(group.source.key)));
   });
  });
 });
 cleanup(()=>{mounted=false;gridRequest();if(layers.top()?.key.startsWith("calendar-"))void layers.dismiss("programmatic");});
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
   {center?<View style={{padding:12,gap:8,height:Math.min(480,Math.max(96,windowSize().height-keyboardFrame().height-shellTitlebar()-80))}}>{content(close)}</View>:
    <Scroll style={{flexShrink:1}}><View style={{padding:12,gap:8}}>{content(close)}</View></Scroll>}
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
   <Agenda sources={shown()} locale={p.locale} touch={touch} day={day} call={call} active={active()&&!!detail()}
    render={row=>itemRow(row,row.source===own.key)}/>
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
 const grid={get width(){return width();},get height(){return height();},touch,get locale(){return p.locale;},get span(){return span();},get days(){return summary().days;},get counts(){return summary().counts;},get more(){return summary().more;},show};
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
  {(directoryFailed()||failed().length>0||cold())&&<Scroll horizontal style={{flexGrow:0,height:hit()+4}}>
   <View class="flex-row items-center" style={{gap:10,paddingHorizontal:12}}>
    {directoryFailed()&&<Button variant="text" label={t("calendarSources")+" · "+t("retry")} height={hit()} press={reload}/>}
    {failed().map(({source})=><Button variant="text" label={t("unableToRead")+source.name[p.locale]+" · "+t("retry")} height={hit()} press={()=>retrySource(source)}/>)}
    {cold()&&entries().filter(group=>group.loading).map(({source})=><Text role="status" style={{fontSize:12.13,color:muted()}}>{source.name[p.locale]+" · "+t("loading")}</Text>)}
   </View>
  </Scroll>}
  <View class="flex-1" style={{overflow:"hidden"}} onLayout={event=>{if(event.bounds.size.height>0)height.set(event.bounds.size.height);}}>
   {measured()&&(mode()==="month"||mode()==="year"?<MonthView {...grid} year={mode()==="year"}/>:<Timeline {...grid} week={mode()==="week"}/>)}
  </View>
 </View>;
}
