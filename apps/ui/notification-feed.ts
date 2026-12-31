import { host,signal } from "nsh";
import {ToastManager,type ToastEntry} from "nsh/base";
import {streamWindow,type WindowRequest} from "./StreamList";
export const noticeRevision=signal("");
export const badgeColors=(tokens:{info:string;"info-soft":string})=>({backgroundColor:tokens["info-soft"],color:tokens.info});
export type Feed = "pending" | "upcoming" | "history";
type Labels = Record<"zh" | "en",string>;
export interface Notice {
  jobId:string; provider:string; providerLabel?:Labels; state:string; fireAt:number; deliveryState:string; status:string; conflictCount?:number;
  payload:{title:Labels;body:Labels};
}
export interface NoticePage {
  feed?:Feed; previousCursor?:string|null;
  items:Notice[]; unreadCount:number; unconfirmedCount:number; nextCursor:string|null; coverageUntil:number;
  errors:{provider:string;code:string}[];
}
export interface NoticeRoute {center?:boolean;jobId?:string;moduleKey?:string;viewKey?:string;detail?:{operationKey:string;entityId:string}}
export type NoticeInvoke = <T>(operation:string,input:Record<string,unknown>)=>Promise<T>;
let sequence = 0;
export const invokeNotification: NoticeInvoke = async <T>(operation:string,input:Record<string,unknown>) => {
  const packet = {format:1,id:"notification-"+(++sequence),operationId:"platform.notifications."+operation,input};
  const reply = JSON.parse(await host.call<string>("command",JSON.stringify(packet))) as {ok:boolean;code?:string;result:T};
  if (!reply.ok) throw new Error(reply.code ?? "capability_unavailable");
  return reply.result;
};

export function notificationCenter(invoke:NoticeInvoke = invokeNotification) {
  const windowFor=()=>streamWindow<Notice,NoticePage>(notice=>notice.jobId);
  const feeds={pending:windowFor(),history:windowFor(),upcoming:windowFor()};
  const dismissed=signal(new Set<string>());
  const request=(feed:Feed,first?:NoticePage)=>async({cursor,around}:WindowRequest)=>{
    if(around&&first){const page=first;first=undefined;return page;}
    const incoming=await invoke<NoticePage>("list",{feed,limit:10,...(cursor?{cursor}:{}),...(around?{around}:{})});
    if(!cursor)return incoming;
    const prior=new Set(feeds[feed].rows().map(notice=>notice.jobId));
    return {...incoming,items:incoming.items.filter(item=>!prior.has(item.jobId))};
  };
  function current(feed:Feed){
    const lane=feeds[feed],page=lane.page();
    if(!page)return undefined;
    const items=feed==="pending"?lane.rows().filter(item=>!dismissed().has(item.jobId)):lane.rows();
    return {...page,items,hasPrevious:lane.back(),hasNext:lane.more()};
  }
  async function list(feed:Feed,append=false){
    const lane=feeds[feed];
    if(!append){
      if(feed==="pending")dismissed.set(new Set());
      await lane.start(request(feed));
    }else if(lane.error())await lane.retry();
    else await lane.next();
    if(lane.error())throw lane.error();
    return current(feed);
  }
  async function around(jobId:string,check:()=>void){
    const page=await invoke<NoticePage>("list",{around:jobId,limit:10});
    check();
    const feed=page.feed;
    if(!feed||!page.items.some(item=>item.jobId===jobId))throw Error("not_found");
    const lane=feeds[feed];
    await lane.start(request(feed,page),jobId);
    check();
    if(lane.error())throw lane.error();
    return feed;
  }
  return {
    list,current,around,feeds,
    cancel(){for(const lane of Object.values(feeds))lane.cancel();},
    conflicts:(fireAt:number,provider:string,notificationId:string)=>invoke<{count:number;items:{title:Labels}[]}>("conflicts",{fireAt,excludeProvider:provider,excludeNotificationId:notificationId}),
    async markRead(item:Notice) {
      await invoke("dismiss",{jobId:item.jobId,state:item.state});
      dismissed.set(new Set([...dismissed(),item.jobId]));
    },
    async open(input:{jobId:string}|{token:string}, navigate:(route:NoticeRoute)=>Promise<void>, reveal:(jobId?:string)=>void){
      const route=await invoke<NoticeRoute>("open",input);
      if (route.center) reveal(route.jobId); else await navigate(route);
    }
  };
}

type Tone = "info" | "success" | "warning" | "error" | "progress";
interface ToastOptions {key?:string;tone?:Tone;duration?:number;action?:{label:string;run:()=>void}}
interface FeedbackContent {key:string;text:string;tone:Tone;timed:boolean}
interface FeedbackEntry extends FeedbackContent {id:number;status:ToastEntry["status"];action?:ToastOptions["action"]}
export function createFeedback(){
 const motion={duration:180,exitDuration:140,expandedGap:8};
 const manager=new ToastManager(motion);
 const actions=new Map<number,NonNullable<ToastOptions["action"]>>();
 const mounted=signal<FeedbackEntry[]>([]),ticking=signal(false);
 let sequence=0;
 const content=(entry:ToastEntry)=>entry.value as FeedbackContent;
 function refresh(){
  const entries=manager.entries();
  const priority=(entry:ToastEntry)=>content(entry).key==="workspace-review"?2:actions.has(Number(entry.id))?1:0;
  const visible=entries.filter(entry=>entry.status!=="ending").sort((left,right)=>priority(left)-priority(right)).slice(-3);
  const rows=[...entries.filter(entry=>entry.status==="ending"),...visible];
  mounted.set(rows.map(entry=>({...content(entry),id:Number(entry.id),status:entry.status,action:actions.get(Number(entry.id))})));
  ticking.set(entries.some(entry=>entry.status!=="present"||content(entry).timed));
 }
 function close(id:number){
  if(!manager.dismiss(String(id)))return false;
  refresh();
  return true;
 }
 return {
  motion,mounted,ticking,close,
  visible:()=>mounted().filter(entry=>entry.status!=="ending"),
  show(text:string,options:ToastOptions={}){
   if(!text.trim()||text.length>1024)throw Error("invalid_notification");
   const current=manager.entries().filter(entry=>entry.status!=="ending");
   const previous=options.key?current.find(entry=>content(entry).key===options.key):undefined;
   if(!previous&&current.length>=32){
    const replaceable=options.key==="workspace-review"&&current.find(entry=>!actions.has(Number(entry.id))&&content(entry).tone!=="progress");
    if(!replaceable)return 0;
    manager.dismiss(replaceable.id);
   }
   const id=previous?Number(previous.id):++sequence;
   const tone=options.tone??"info";
   const duration=options.duration??(tone==="error"||tone==="progress"?0:4000);
   const timeout=Number.isFinite(duration)?Math.max(0,Math.min(duration,600000)):4000;
   manager.push(String(id),{text,key:options.key??"",tone,timed:timeout>0},{timeout:timeout||null});
   if(options.action)actions.set(id,options.action);else actions.delete(id);
   refresh();
   return id;
  },
  activate({id,action}:FeedbackEntry){
   if(action&&actions.get(id)===action&&close(id))action.run();
  },
  advance(paused:boolean){
   const update=manager.advance(paused);
   for(const entry of update.removed)actions.delete(Number(entry.id));
   if(update.changed)refresh();
  },
  dispose(){actions.clear();manager.dispose();}
 };
}
