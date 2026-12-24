import {Image,Text,safeAreaInsets,keyboardFrame,View,Scroll,signal,cleanup,effect,windowSize,type ViewRef} from "nsh";
import {appearanceTokens as tokens,semanticIcons} from "./native-appearance";
import {translate,type Language} from "./language";
import {actionFailureText} from "./feedback-copy";
import {layers,presentLayer} from "./LayerHost";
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
 return <View class="absolute" style={{pointerEvents:"box-none",...(props.mobile?{bottom:Math.max(64+safe().bottom,keyboardFrame().height+8)}:{top:(props.titlebar??0)+16}),right:16,gap:8,width:Math.min(parseFloat(tokens()["toast-width"]),windowSize().width-32)}}>
 {visible().map(entry=><View class="flex-row items-center" onMouseEnter={()=>feedback.pause(entry.id,"hover",true)} onMouseLeave={()=>feedback.pause(entry.id,"hover",false)}
  style={{boxShadow:tokens()["toast-shadow"],backgroundColor:entry.tone==="error"?tokens()["danger-soft"]:tokens()["alert-bg"],borderColor:tokens()["alert-border"],borderWidth:parseFloat(tokens()["border-width"]),borderRadius:parseFloat(tokens()["alert-radius"]),paddingVertical:12,paddingHorizontal:16,gap:12}}>
  <Text class="flex-1" style={{fontSize:14,color:entry.tone==="error"?tokens().danger:tokens()["alert-text"]}}>{entry.key?.startsWith("action-")?actionFailureText(props.locale,entry.text):entry.text}</Text>
  {entry.action&&<View testID="feedback-action" role="button" focusable style={{minWidth:44,minHeight:44,justifyContent:"center"}} accessibilityLabel={entry.action.label} onFocus={()=>feedback.pause(entry.id,"focused",true)} onBlur={()=>feedback.pause(entry.id,"focused",false)} onPress={()=>{feedback.close(entry.id);entry.action?.run();}}><Text style={{fontSize:14,color:entry.tone==="error"?tokens().danger:tokens()["alert-text"]}}>{entry.action.label}</Text></View>}
  <View class="items-center justify-center" style={{width:props.mobile?44:32,height:props.mobile?44:32,borderRadius:6}} hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} role="button" focusable accessibilityLabel={translate(props.locale,"ui.dismiss")} onFocus={()=>feedback.pause(entry.id,"focused",true)} onBlur={()=>feedback.pause(entry.id,"focused",false)} onPress={()=>feedback.close(entry.id)}>
   <Image src={semanticIcons()["reeflat-close"]} style={{width:16,height:16,tintColor:entry.tone==="error"?tokens().danger:tokens()["alert-text"]}}/>
  </View>
 </View>)}</View>;
}
export async function presentNotificationCenter(options:{locale:Language;trigger?:ViewRef;compact?:boolean;navigate:(route:NoticeRoute)=>Promise<void>;highlight?:string;invoke?:NoticeInvoke}){
 const key="notification-center";
 if(layers.top()?.key===key){await layers.dismiss("programmatic");return;}
 const measured=await options.trigger?.measure();if(!measured&&!options.compact)return;
 presentLayer({key,kind:"popover",placement:options.compact?"bottom":"anchor-side",
  anchor:measured?{...measured.pagePosition,...measured.bounds.size}:undefined,
  returnFocus:()=>options.trigger?.focus(),content:()=><View style={{width:Math.min(400,windowSize().width-16),maxHeight:windowSize().height*.7,padding:8,borderWidth:1,borderColor:tokens()["popover-border"],borderRadius:10,backgroundColor:tokens()["popover-bg"]}}><NotificationCenter {...options}/></View>});
}
export function NotificationCenter(props:{locale:Language;navigate:(route:NoticeRoute)=>Promise<void>;highlight?:string;invoke?:NoticeInvoke}){
 const recent=sessionProjection<ReturnType<typeof notificationCenter>>("notifications","center");
 const center=props.invoke?notificationCenter(props.invoke):recent.peek()??notificationCenter();
 if(!props.invoke)recent.save(center);
 const history=signal(false),epoch=signal(0),fault=signal(false),busy=signal(false);
 let active=true,revision=0;
 cleanup(()=>{active=false;revision++;});
 const t=(key:string,args?:readonly(string|number)[])=>translate(props.locale,"workbench."+key,args);
 const button=(label:string,run:()=>void,disabled=false)=><View class="justify-center" style={{height:24,paddingHorizontal:4,borderRadius:4}} hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} focusVisibleStyle={{outlineWidth:1,outlineColor:tokens().accent}} role="button" focusable disabled={disabled} accessibilityLabel={label} onPress={run}><Text style={{fontSize:12.13,color:tokens()["text-muted"]}}>{label}</Text></View>;
 async function refresh(past:boolean){
  const order=++revision;fault.set(false);
  try{await Promise.all((past?["history"]:["pending","upcoming"] as Feed[]).map(feed=>center.list(feed as Feed)));}catch{if(active&&revision===order)fault.set(true);}
  if(active&&revision===order)epoch.set(epoch()+1);
 }
 effect(()=>{void refresh(history());});
 async function act(run:()=>Promise<unknown>){
  if(busy())return;busy.set(true);fault.set(false);
  try{await run();}catch{if(active)fault.set(true);}finally{if(active){busy.set(false);epoch.set(epoch()+1);}}
 }
 const reveal=()=>{history.set(false);void refresh(false);};
 function row(item:Notice,feed:Feed){
  const label=delivery[item.deliveryState],source= item.provider==="tasks"?t("notificationSourceTasks"):item.provider==="calendar"?t("calendar"):t("notificationSourceExtension",[item.provider]);
  return <View style={{borderWidth:1,borderColor:tokens().border,borderRadius:6,padding:8,gap:4}}><View role="button" focusable accessibilityLabel={item.payload.title[props.locale]} onPress={()=>void act(()=>center.open({jobId:item.jobId},props.navigate,reveal))}>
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
 return <Scroll><View class="flex-row items-center justify-between"><Text style={{fontSize:15.87,fontWeight:600,color:tokens().text}}>{t("notifications")}</Text>{button(t(history()?"notificationCurrent":"notificationHistory"),()=>history.set(!history()))}</View>
  {fault()&&<View><Text role="alert">{t("notificationStateIsUnconfirmedRefreshToCheck")}</Text>{button(t("retry"),()=>void refresh(history()))}</View>}
  {history()?feedView("history"):<>{feedView("pending")}{feedView("upcoming")}</>}
 </Scroll>;
}
