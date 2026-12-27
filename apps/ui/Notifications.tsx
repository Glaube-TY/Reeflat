import {Image,Text,safeAreaInsets,keyboardFrame,View,Scroll,signal,cleanup,windowSize,type ViewRef,type ScrollRef} from "nsh";
import {appearanceTokens as tokens,semanticIcons} from "./native-appearance";
import {translate,type Language} from "./language";
import {actionFailureText} from "./feedback-copy";
import {layers,modalActive,presentLayer} from "./LayerHost";
import {sessionProjection} from "./workbench";
import {instantFeedback,notificationCenter,type Feed,type Notice,type NoticeInvoke,type NoticeRoute} from "./notification-feed";

const feedbackEpoch=signal(0);
export const feedback=instantFeedback(()=>feedbackEpoch.set(feedbackEpoch()+1));
const feedNames={pending:"notificationPending",upcoming:"notificationUpcoming",history:"notificationHistory"} as const;
const delivery:Record<string,string>={accepted:"reminderDelivered",unknown:"systemDeliveryUnconfirmed",unavailable:"systemNotificationUnavailableReminderKept",failed:"systemNotificationFailed",missed:"reminderTimePassed","permission-denied":"systemNotificationPermissionDenied",dispatching:"submitting"};
function groupAt(now:Date,stamp:number){
 const day=(offset:number)=>+new Date(now.getFullYear(),now.getMonth(),now.getDate()+offset);
 return stamp<day(1)?"notificationToday":stamp<day(2)?"notificationTomorrow":stamp<day(7-(now.getDay()+6)%7)?"notificationThisWeek":"notificationLater";
}
export function clockLabel(locale:Language,stamp:number){
 const date=new Date(stamp);
 const pad=(value:number)=>String(value).padStart(2,"0");
 return locale==="zh"?date.getMonth()+1+"月"+date.getDate()+"日 "+pad(date.getHours())+":"+pad(date.getMinutes()):new Intl.DateTimeFormat("en",{month:"short",day:"numeric",hour:"2-digit",minute:"2-digit"}).format(date);
}
export function FeedbackHost(props:{locale:Language;titlebar?:number;mobile?:boolean}){
 const safe=safeAreaInsets();
 const visible=()=>{feedbackEpoch();return feedback.visible();};
 return <View class="absolute" importantForAccessibility={modalActive()?"no-hide-descendants":"auto"} accessibilityState={{disabled:modalActive()}} style={{pointerEvents:"box-none",...(props.mobile?{bottom:Math.max(64+safe().bottom,keyboardFrame().height+8)}:{top:(props.titlebar??0)+16}),right:16,gap:8,width:Math.min(parseFloat(tokens()["toast-width"]),windowSize().width-32)}}>
 {visible().map(entry=><View class="flex-row items-center" onMouseEnter={()=>feedback.pause(entry.id,"hover",true)} onMouseLeave={()=>feedback.pause(entry.id,"hover",false)}
  style={{boxShadow:tokens()["toast-shadow"],backgroundColor:entry.tone==="error"?tokens()["danger-soft"]:tokens()["alert-bg"],borderColor:tokens()["alert-border"],borderWidth:parseFloat(tokens()["border-width"]),borderRadius:parseFloat(tokens()["alert-radius"]),paddingVertical:12,paddingHorizontal:16,gap:12}}>
  <Text class="flex-1" style={{fontSize:14,color:entry.tone==="error"?tokens().danger:tokens()["alert-text"]}}>{entry.key?.startsWith("action-")?actionFailureText(props.locale,entry.text):entry.text}</Text>
  {entry.action&&<View testID="feedback-action" role="button" focusable style={{minWidth:44,minHeight:44,justifyContent:"center"}} accessibilityLabel={entry.action.label} onFocus={()=>feedback.pause(entry.id,"focused",true)} onBlur={()=>feedback.pause(entry.id,"focused",false)} onPress={()=>{feedback.close(entry.id);entry.action?.run();}}><Text style={{fontSize:14,color:entry.tone==="error"?tokens().danger:tokens()["alert-text"]}}>{entry.action.label}</Text></View>}
  <View class="items-center justify-center" style={{width:props.mobile?44:32,height:props.mobile?44:32,borderRadius:6}} hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} role="button" focusable accessibilityLabel={translate(props.locale,"ui.dismiss")} onFocus={()=>feedback.pause(entry.id,"focused",true)} onBlur={()=>feedback.pause(entry.id,"focused",false)} onPress={()=>feedback.close(entry.id)}>
   <Image src={semanticIcons()["reeflat-close"]} style={{width:16,height:16,tintColor:entry.tone==="error"?tokens().danger:tokens()["alert-text"]}}/>
  </View>
 </View>)}</View>;
}
type LocateNotice=(jobId:string,permitted?:()=>boolean)=>Promise<void>;
const centers=new WeakMap<object,LocateNotice>();
async function locateNotice(entry:object,jobId:string,permitted?:()=>boolean){
 if(!centers.has(entry))await new Promise<void>(resolve=>requestAnimationFrame(()=>resolve()));
 const locate=centers.get(entry);
 const visible=()=>layers.top()===entry&&(!permitted||permitted());
 if(!locate||!visible())throw Error("cancelled");
 await locate(jobId,visible);
}
export async function presentNotificationCenter(options:{locale:Language;trigger?:ViewRef;compact?:boolean;navigate:(route:NoticeRoute)=>Promise<void>;highlight?:string;invoke?:NoticeInvoke;permitted?:()=>boolean}){
 const key="notification-center";
 const previous=layers.top();
 if(previous?.key===key){
  if(options.highlight)return locateNotice(previous,options.highlight,options.permitted);
  await layers.dismiss("programmatic");return;
 }
 const measured=await options.trigger?.measure();
 if(layers.top()!==previous||!measured&&!options.compact||options.permitted&&!options.permitted())throw Error("cancelled");
 const entry:Parameters<typeof presentLayer>[0]={key,kind:"popover",placement:options.compact?"bottom":"anchor-side",
  anchor:measured?{...measured.pagePosition,...measured.bounds.size}:undefined,
  returnFocus:()=>options.trigger?.focus(),content:()=><View style={{width:Math.min(400,windowSize().width-16),maxHeight:windowSize().height*.7,padding:8,borderWidth:1,borderColor:tokens()["popover-border"],borderRadius:10,backgroundColor:tokens()["popover-bg"]}}><NotificationCenter {...options} bind={locate=>centers.set(entry,locate)}/></View>};
 presentLayer(entry);
 if(options.highlight)await locateNotice(entry,options.highlight,options.permitted);
}
export function NotificationCenter(props:{locale:Language;navigate:(route:NoticeRoute)=>Promise<void>;invoke?:NoticeInvoke;bind?:(locate:LocateNotice)=>void}){
 const recent=sessionProjection<ReturnType<typeof notificationCenter>>("notifications","center");
 const center=props.invoke?notificationCenter(props.invoke):recent.peek()??notificationCenter();
 if(!props.invoke)recent.save(center);
 const history=signal(false),epoch=signal(0),fault=signal(false),busy=signal(false);
 const highlighted=signal("");
 let active=true,revision=0,scroll:ScrollRef,heading:ViewRef,target:ViewRef|undefined;
 cleanup(()=>{active=false;revision++;});
 const t=(key:string,args?:readonly(string|number)[])=>translate(props.locale,"workbench."+key,args);
 const button=(label:string,run:()=>void,disabled=false)=><View class="justify-center" style={{height:24,paddingHorizontal:4,borderRadius:4}} hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} focusVisibleStyle={{outlineWidth:1,outlineColor:tokens().accent}} role="button" focusable disabled={disabled} accessibilityLabel={label} onPress={run}><Text style={{fontSize:12.13,color:tokens()["text-muted"]}}>{label}</Text></View>;
 async function refresh(past:boolean){
  const order=++revision;fault.set(false);highlighted.set("");history.set(past);
  try{await Promise.all((past?["history"]:["pending","upcoming"] as Feed[]).map(feed=>center.list(feed as Feed)));}catch{if(active&&revision===order)fault.set(true);}
  if(active&&revision===order)epoch.set(epoch()+1);
 }
 async function locate(jobId:string,permitted?:()=>boolean){
  const order=++revision;
  const check=()=>{if(!active||order!==revision||permitted&&!permitted())throw Error("cancelled");};
  fault.set(false);highlighted.set("");
  try{
   for(const feed of ["pending","history","upcoming"] as const){
    let page=await center.list(feed);
    check();
    while(page){
     if(page.items.some(item=>item.jobId===jobId)){
      target=undefined;history.set(feed==="history");highlighted.set(jobId);epoch.set(epoch()+1);
      await new Promise<void>(resolve=>requestAnimationFrame(()=>resolve()));
      check();
      const row=target as ViewRef|undefined;
      if(!row)throw Error("view_unavailable");
      const [start,position]=await Promise.all([heading.measure(),row.measure()]);
      check();
      if(!start||!position)throw Error("view_unavailable");
      scroll.scrollTo({y:Math.max(0,position.pagePosition.y-start.pagePosition.y-8),animated:false});
      row.focus();return;
     }
     if(!page.nextCursor)break;
     const count=page.items.length;
     page=await center.list(feed,true);
     check();
     if(!page||page.items.length<=count)break;
    }
   }
   throw Error("not_found");
  }catch(error){if(active&&order===revision&&(!permitted||permitted()))fault.set(true);throw error;}
 }
 props.bind?.(locate);
 void refresh(false);
 async function act(run:()=>Promise<unknown>){
  if(busy())return;busy.set(true);fault.set(false);
  try{await run();}catch{if(active)fault.set(true);}finally{if(active){busy.set(false);epoch.set(epoch()+1);}}
 }
 const reveal=(jobId?:string)=>{if(jobId)void locate(jobId).catch(()=>{});else void refresh(false);};
 function row(item:Notice,feed:Feed){
  const label=delivery[item.deliveryState],source= item.provider==="tasks"?t("notificationSourceTasks"):item.provider==="calendar"?t("calendar"):t("notificationSourceExtension",[item.provider]);
  const selected=item.jobId===highlighted();
  return <View style={{borderWidth:1,borderColor:selected?tokens().accent:tokens().border,backgroundColor:selected?tokens()["accent-soft"]:undefined,borderRadius:6,padding:8,gap:4}}><View ref={node=>{if(selected)target=node;}} testID={selected?"notification-highlight":undefined} role="button" focusable accessibilityLabel={item.payload.title[props.locale]} onPress={()=>void act(()=>center.open({jobId:item.jobId},props.navigate,reveal))}>
   <Text style={{fontSize:12.13,lineHeight:18,color:tokens()["text-muted"]}}>{source}</Text><Text style={{fontSize:14,fontWeight:600,color:tokens().text}}>{item.payload.title[props.locale]}</Text>{feed!=="upcoming"&&!!item.payload.body[props.locale]&&<Text style={{fontSize:12.13,lineHeight:18,color:tokens()["text-muted"]}}>{item.payload.body[props.locale]}</Text>}
   <Text style={{fontSize:12.13,lineHeight:18,color:tokens()["text-muted"]}}>{clockLabel(props.locale,item.fireAt)}</Text>{!!item.conflictCount&&<Text style={{fontSize:12.13,lineHeight:18,color:tokens()["text-muted"]}}>{t("notificationSameTime",[item.conflictCount])}</Text>}{!!label&&<Text style={{fontSize:12.13,lineHeight:18,color:tokens()["text-muted"]}}>{t(label)}</Text>}
  </View>{feed==="pending"&&item.status!=="dispatching"&&button(t("markRead"),()=>void act(()=>center.markRead(item)),busy())}</View>;
 }
 function feedView(feed:Feed){
  epoch();const page=center.current(feed);let prior="";
  return <View role="group" style={{gap:4,marginTop:12}} accessibilityLabel={t(feedNames[feed])}><Text style={{fontSize:14,fontWeight:600,lineHeight:20,color:tokens().text}}>{t(feedNames[feed])}</Text>
   {page&&feed==="upcoming"&&<Text style={{fontSize:12.13,lineHeight:18,color:tokens()["text-muted"]}}>{t("notificationCoverage",[clockLabel(props.locale,page.coverageUntil)])}</Text>}
   {!page&&!fault()&&<Text style={{fontSize:12.13,lineHeight:18,color:tokens()["text-muted"]}}>{t("loadingNotifications")}</Text>}{page&&!page.items.length&&!page.errors.length&&<Text style={{fontSize:12.13,lineHeight:17,color:tokens()["text-muted"]}}>{t(feed==="upcoming"?"notificationNoUpcoming":feed==="history"?"notificationNoHistory":"noUnreadNotifications")}</Text>}
   {page?.items.map(item=>{const next=feed==="upcoming"?groupAt(new Date(),item.fireAt):"",heading=next!==prior?next:"";prior=next;return <>{!!heading&&<Text style={{fontSize:12.13,lineHeight:18,color:tokens()["text-muted"]}}>{t(heading)}</Text>}{row(item,feed)}</>;})}
   {page?.nextCursor&&button(t("moreNotifications"),()=>void act(()=>center.list(feed,true)),busy())}
  </View>;
 }
 return <Scroll ref={node=>scroll=node}><View ref={node=>heading=node} class="flex-row items-center justify-between"><Text style={{fontSize:15.87,fontWeight:600,color:tokens().text}}>{t("notifications")}</Text>{button(t(history()?"notificationCurrent":"notificationHistory"),()=>void refresh(!history()))}</View>
  {fault()&&<View><Text role="alert">{t("notificationStateIsUnconfirmedRefreshToCheck")}</Text>{button(t("retry"),()=>void refresh(history()))}</View>}
  {history()?feedView("history"):<>{feedView("pending")}{feedView("upcoming")}</>}
 </Scroll>;
}
