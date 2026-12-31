import {showForm,closeForm,activeRequest,type FormRequest} from "./FormRequests";
import {Overlay,lifecycle,Image,Text,safeAreaInsets,keyboardFrame,View,signal,cleanup,windowSize,effect,untracked,type ViewRef} from "nsh";
import {Button,Toast,ToastStack} from "nsh/base";
import {StreamList} from "./StreamList";
import {appearanceTokens as tokens,semanticIcons} from "./native-appearance";
import {translate,type Language} from "./language";
import {actionFailureText} from "./feedback-copy";
import {sessionProjection} from "./workbench";
import {touch} from "./FormControls";
import {createFeedback,notificationCenter,noticeRevision,type Feed,type Notice,type NoticeInvoke,type NoticeRoute} from "./notification-feed";

export const feedback=createFeedback();
const feedNames={pending:"notificationPending",upcoming:"notificationUpcoming",history:"notificationHistory"} as const;
const delivery:Record<string,string>={accepted:"reminderDelivered",unknown:"systemDeliveryUnconfirmed",unavailable:"systemNotificationUnavailableReminderKept",failed:"systemNotificationFailed",missed:"reminderTimePassed","permission-denied":"systemNotificationPermissionDenied",dispatching:"submitting"};
const targetSize=()=>touch()?48:44;
const outline=()=>({outlineWidth:1,outlineColor:tokens()["focus-color"],outlineOffset:2});
function groupAt(now:Date,stamp:number){
 const day=(offset:number)=>+new Date(now.getFullYear(),now.getMonth(),now.getDate()+offset);
 return stamp<day(1)?"notificationToday":stamp<day(2)?"notificationTomorrow":stamp<day(7-(now.getDay()+6)%7)?"notificationThisWeek":"notificationLater";
}
const monthDay=(date:Date)=>date.getMonth()+1+"月"+date.getDate()+"日";
export function clockLabel(locale:Language,stamp:number){
 const date=new Date(stamp);
 const pad=(value:number)=>String(value).padStart(2,"0");
 return locale==="zh"?monthDay(date)+" "+pad(date.getHours())+":"+pad(date.getMinutes()):new Intl.DateTimeFormat("en",{month:"short",day:"numeric",hour:"2-digit",minute:"2-digit"}).format(date);
}
export function FeedbackHost(props:{locale:Language;titlebar?:number;mobile?:boolean}){
 const safe=safeAreaInsets();
 let expanded=false,focused=false;
 effect(()=>{
  if(lifecycle()!=="active"||!feedback.ticking())return;
  untracked(()=>feedback.advance(true));
  const timer=setInterval(()=>feedback.advance(expanded||focused),100);
  return ()=>clearInterval(timer);
 });
 return <Overlay style={{pointerEvents:"box-none",...(props.mobile?{bottom:Math.max(64+safe().bottom,keyboardFrame().height+8)}:{top:(props.titlebar??0)+16}),right:16,width:Math.min(parseFloat(tokens()["toast-width"]),Math.max(0,windowSize().width-32))}}>
  <ToastStack placement={props.mobile?"bottomRight":"topRight"} motion={feedback.motion} closeOnEscape={false}
   onExpandedChange={event=>expanded=event.expanded} onFocusIn={()=>focused=true} onFocusOut={()=>focused=false}>
   <Each of={feedback.mounted()} key={entry=>entry.id}>{entry=>{
    const message=()=>entry().key.startsWith("action-")?actionFailureText(props.locale,entry().text):entry().text;
    const color=()=>entry().tone==="error"?tokens().danger:tokens()["alert-text"];
    const ending=()=>entry().status==="ending";
    return <Toast class="flex-row items-center" role={entry().tone==="error"||entry().tone==="warning"?"alert":"status"}
     accessibilityLabel={message()} transitionStatus={entry().status} startingClass="opacity-0" endingClass="opacity-0" swipingClass="transition-none"
     onDismissRequest={()=>feedback.close(entry().id)}
     style={{transitionProperty:"opacity",transitionDuration:140,transitionTimingFunction:"ease-out",boxShadow:tokens()["toast-shadow"],backgroundColor:entry().tone==="error"?tokens()["danger-soft"]:tokens()["alert-bg"],borderColor:tokens()["alert-border"],borderWidth:parseFloat(tokens()["border-width"]),borderRadius:parseFloat(tokens()["alert-radius"]),paddingVertical:12,paddingHorizontal:16,gap:12}}>
     <Text class="flex-1" style={{fontSize:14,color:color()}}>{message()}</Text>
     {entry().action&&<Button testID="feedback-action" disabled={ending()} focusVisibleStyle={outline()} class="items-center justify-center"
      style={{minWidth:targetSize(),minHeight:targetSize()}} accessibilityLabel={entry().action?.label} onPress={()=>feedback.activate(entry())}>
      <Text style={{fontSize:14,color:color()}}>{entry().action?.label}</Text>
     </Button>}
     <Button class="items-center justify-center" disabled={ending()} style={{width:targetSize(),height:targetSize(),borderRadius:parseFloat(tokens()["button-radius"])}}
      hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} focusVisibleStyle={outline()} accessibilityLabel={translate(props.locale,"sdk.dismissNotification")} onPress={()=>feedback.close(entry().id)}>
      <Image src={semanticIcons()["reeflat-close"]} style={{width:16,height:16,tintColor:color()}}/>
     </Button>
    </Toast>;
   }}</Each>
  </ToastStack>
 </Overlay>;
}
type LocateNotice=(jobId:string,permitted?:()=>boolean)=>Promise<void>;
const centers=new WeakMap<object,LocateNotice>();
async function locateNotice(entry:object,jobId:string,permitted?:()=>boolean){
 if(!centers.has(entry))await new Promise<void>(resolve=>requestAnimationFrame(()=>resolve()));
 const locate=centers.get(entry);
 const visible=()=>activeRequest()===entry&&(!permitted||permitted());
 if(!locate||!visible())throw Error("cancelled");
 await locate(jobId,visible);
}
export async function presentNotificationCenter(options:{locale:Language;trigger?:ViewRef;compact?:boolean;navigate:(route:NoticeRoute)=>Promise<void>;highlight?:string;invoke?:NoticeInvoke;permitted?:()=>boolean}){
 const key="notification-center";
 const previous=activeRequest();
 if(previous?.key===key){
  if(options.highlight)return locateNotice(previous,options.highlight,options.permitted);
  if(options.permitted)return;
  await closeForm();return;
 }
 const measured=await options.trigger?.measure();
 if(activeRequest()!==previous||!measured&&!options.compact||options.permitted&&!options.permitted())throw Error("cancelled");
 const entry:FormRequest={key,sheet:options.compact?"bottom":undefined,side:"right",
  anchor:options.compact?undefined:options.trigger,
  returnFocus:()=>options.trigger?.focus(),content:()=><NotificationCenter {...options} bind={locate=>centers.set(entry,locate)}/>};
 showForm(entry);
 if(options.highlight)await locateNotice(entry,options.highlight,options.permitted);
}
type NoticeCell={key:string;feed:Feed;kind:"heading"|"row"|"next"|"previous";notice?:Notice;group?:string};
export function NotificationCenter(props:{locale:Language;compact?:boolean;highlight?:string;navigate:(route:NoticeRoute)=>Promise<void>;invoke?:NoticeInvoke;bind?:(locate:LocateNotice)=>void}){
 const safe=safeAreaInsets();
 const recent=sessionProjection<ReturnType<typeof notificationCenter>>("notifications","center");
 const center=props.invoke?notificationCenter(props.invoke):recent.peek()??notificationCenter();
 if(!props.invoke)recent.save(center);
 const history=signal(false),fault=signal(false),busy=signal(false);
 const highlighted=signal("");
 let active=true,revision=0,scroll:((index:number)=>void)|undefined,target:ViewRef|undefined;
 cleanup(()=>{active=false;revision++;center.cancel();});
 const t=(key:string,args?:readonly(string|number)[])=>translate(props.locale,"workbench."+key,args);
 const button=(label:string,run:()=>void,disabled=false)=><View class="items-center justify-center" style={{minHeight:targetSize(),minWidth:targetSize(),paddingHorizontal:8,borderRadius:parseFloat(tokens()["button-radius"])}} hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} focusVisibleStyle={outline()} role="button" focusable={!disabled} disabled={disabled} accessibilityLabel={label} onPress={run}><Text style={{fontSize:14,color:disabled?tokens()["text-muted"]:tokens().accent}}>{label}</Text></View>;
 const lanes=():Feed[]=>history()?["history"]:["pending","upcoming"];
 async function refresh(past:boolean){
  const changed=past!==history();
  const order=++revision;fault.set(false);highlighted.set("");history.set(past);
  try{await Promise.all(lanes().map(feed=>center.list(feed)));}
  catch{if(active&&revision===order)fault.set(true);}
  if(changed&&active&&revision===order)scroll?.(0);
 }
 async function locate(jobId:string,permitted?:()=>boolean){
  const order=++revision;
  const check=()=>{if(!active||order!==revision||permitted&&!permitted())throw Error("cancelled");};
  fault.set(false);target=undefined;
  try{
   const feed=await center.around(jobId,check);
   check();history.set(feed==="history");highlighted.set(jobId);
   if(feed!=="history"){
    const other=feed==="pending"?"upcoming":"pending";
    if(!center.current(other))await center.list(other);
   }
   check();
   await new Promise<void>(resolve=>requestAnimationFrame(()=>resolve()));
   check();
   const index=cells().findIndex(cell=>cell.notice?.jobId===jobId);
   if(index<0)throw Error("not_found");
   scroll?.(index);
   await new Promise<void>(resolve=>requestAnimationFrame(()=>resolve()));
   check();
   const selected=target as ViewRef|undefined;
   if(!selected)throw Error("view_unavailable");
   selected.focus();
  }catch(error){if(active&&order===revision&&(!permitted||permitted()))fault.set(true);throw error;}
 }
 props.bind?.(locate);
 if(!props.highlight)void refresh(false);
 let prior=noticeRevision();
 effect(()=>{
  const current=noticeRevision();
  if(prior===current)return;
  prior=current;
  untracked(()=>{if(active)void refresh(history());});
 });
 async function act(run:()=>Promise<unknown>){
  if(busy())return;busy.set(true);fault.set(false);
  try{await run();}catch{if(active)fault.set(true);}finally{if(active)busy.set(false);}
 }
 const reveal=(jobId?:string)=>{if(jobId)void locate(jobId).catch(()=>{});else void refresh(false);};
 function row(item:Notice,feed:Feed,first:boolean){
  const label=delivery[item.deliveryState],source=item.providerLabel?.[props.locale]??t("notificationSourceExtension",[item.provider]);
  const selected=item.jobId===highlighted();
  return <View class="flex-row items-center" style={{borderTopWidth:first?0:1,borderColor:tokens()["border-soft"],backgroundColor:selected?tokens()["accent-soft"]:undefined,paddingVertical:6,paddingHorizontal:4,gap:8}}>
   <View ref={node=>{if(selected)target=node;}} testID={selected?"notification-highlight":undefined} class="flex-1 justify-center" style={{minHeight:targetSize(),gap:3,padding:4,borderRadius:parseFloat(tokens()["button-radius"])}} hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} role="button" focusable focusVisibleStyle={outline()} accessibilityLabel={item.payload.title[props.locale]} onPress={()=>void act(()=>center.open({jobId:item.jobId},props.navigate,reveal))}>
   <Text style={{fontSize:13,color:tokens()["text-secondary"]}}>{source} · {clockLabel(props.locale,item.fireAt)}</Text><Text style={{fontSize:15,fontWeight:600,color:tokens().text}}>{item.payload.title[props.locale]}</Text>{feed!=="upcoming"&&!!item.payload.body[props.locale]&&<Text style={{fontSize:14,color:tokens().text}}>{item.payload.body[props.locale]}</Text>}
   {!!item.conflictCount&&<Text style={{fontSize:13,color:tokens()["text-secondary"]}}>{t("notificationSameTime",[item.conflictCount])}</Text>}{!!label&&<Text style={{fontSize:13,color:tokens()["text-muted"]}}>{t(label)}</Text>}
  </View>{feed==="pending"&&item.status!=="dispatching"&&button(t("markRead"),()=>void act(()=>center.markRead(item)),busy())}</View>;
 }
 function cells(){
  const result:NoticeCell[]=[];
  const now=new Date();
  for(const feed of lanes()){
   const page=center.current(feed);
   result.push({key:feed,feed,kind:"heading"});
   if(page?.hasPrevious)result.push({key:feed+"-back",feed,kind:"previous"});
   let prior="";
   for(const notice of page?.items??[]){
    const date=new Date(notice.fireAt);
    const group=feed==="upcoming"?t(groupAt(now,notice.fireAt)):date.toDateString()===now.toDateString()?t("notificationToday"):props.locale==="zh"?date.getFullYear()+"年"+monthDay(date):date.toLocaleDateString(props.locale);
    result.push({key:notice.jobId+(notice.jobId===highlighted()?"-selected":""),feed,kind:"row",notice,group:group===prior?undefined:group});
    prior=group;
   }
   if(page?.hasNext)result.push({key:feed+"-next",feed,kind:"next"});
  }
  return result;
 }
 function renderCell(cell:NoticeCell){
  const {feed,notice,kind}=cell;
  const page=center.current(feed);
  return <View style={{paddingHorizontal:16}}>
   {kind==="heading"?<View role="group" style={{gap:4,marginTop:16}} accessibilityLabel={t(feedNames[feed])}>
    <Text role="header" style={{fontSize:15,fontWeight:600,color:tokens().text}}>{t(feedNames[feed])}</Text>
    {page&&feed==="upcoming"&&<Text style={{fontSize:13,color:tokens()["text-muted"]}}>{t("notificationCoverage",[clockLabel(props.locale,page.coverageUntil)])}</Text>}
    {!page&&!fault()&&<Text style={{fontSize:14,color:tokens()["text-muted"]}}>{t("loadingNotifications")}</Text>}
    {page&&!page.items.length&&!page.errors?.length&&<Text style={{fontSize:14,color:tokens()["text-muted"]}}>{t(feed==="upcoming"?"notificationNoUpcoming":feed==="history"?"notificationNoHistory":"noUnreadNotifications")}</Text>}
    {!!page?.errors?.length&&!fault()&&retry()}
   </View>:notice?<>{cell.group&&<Text style={{fontSize:13,fontWeight:600,marginTop:8,color:tokens()["text-secondary"]}}>{cell.group}</Text>}{row(notice,feed,!!cell.group)}</>
   :button(t("moreNotifications"),()=>void act(()=>kind==="previous"?center.feeds[feed].previous():center.list(feed,true)),busy())}
  </View>;
 }
 function visible(key:string){
  for(const feed of lanes()){
   const lane=center.feeds[feed],items=lane.rows();
   const index=items.findIndex(item=>item.jobId===key);
   if(index<0)continue;
   lane.mark(key);
   if(lane.more()&&items.length>=8&&index>=items.length-5)void act(()=>center.list(feed,true));
   else if(lane.back()&&index<=1)void act(()=>lane.previous());
  }
 }
 const retry=()=><View class="flex-row items-center" style={{gap:8}}><Text class="flex-1" role="alert" style={{fontSize:14,color:tokens().danger}}>{t("notificationStateIsUnconfirmedRefreshToCheck")}</Text>{button(t("retry"),()=>void refresh(history()),busy())}</View>;
 const radius=()=>parseFloat(tokens()[props.compact?"mobile-sheet-radius":"popover-radius"]);
 return <View testID="notification-surface" style={{width:Math.min(props.compact?560:400,windowSize().width-(props.compact?0:16)),height:Math.min(windowSize().height*.8,Math.max(240,cells().length*84+80)),paddingBottom:props.compact?Math.max(8,safe().bottom):8,borderWidth:1,borderColor:tokens()["popover-border"],borderRadius:props.compact?0:radius(),borderTopLeftRadius:radius(),borderTopRightRadius:radius(),backgroundColor:tokens()["popover-bg"]}}>
  <View class="flex-row items-center" style={{paddingLeft:16,paddingRight:8,paddingVertical:4,gap:8,borderBottomWidth:1,borderColor:tokens()["border-soft"]}}>
   <Text class="flex-1" role="header" style={{fontSize:17,fontWeight:600,color:tokens().text}}>{t("notifications")}</Text>
   {button(t(history()?"notificationCurrent":"notificationHistory"),()=>void refresh(!history()))}
   <View testID="notification-close" class="items-center justify-center" style={{width:targetSize(),height:targetSize(),borderRadius:parseFloat(tokens()["button-radius"])}} role="button" focusable accessibilityLabel={translate(props.locale,"sdk.dismissNotification")} hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} focusVisibleStyle={outline()} onPress={()=>void closeForm()}>
    <Image src={semanticIcons()["reeflat-close"]} style={{width:18,height:18,tintColor:tokens().text}}/>
   </View>
  </View>
  {fault()&&<View style={{paddingHorizontal:16}}>{retry()}</View>}
  <StreamList testID="notification-stream" rows={cells()} identify={cell=>cell.key} render={renderCell}
   estimatedItemSize={84} onVisible={visible} bind={move=>scroll=move}
   onEnd={()=>{const feed=lanes().at(-1)!;if(center.feeds[feed].rows().length>=8)void act(()=>center.list(feed,true));}}
   onStart={()=>{const lane=center.feeds[lanes()[0]!];if(lane.back())void act(()=>lane.previous());}}/>
 </View>;
}
