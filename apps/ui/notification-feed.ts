import { host,signal } from "nsh";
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
interface Message {id:number; text:string; options:ToastOptions; remaining:number; started?:number; hover:boolean; focused:boolean; alarm?:ReturnType<typeof setTimeout>}
export function instantFeedback(changed:()=>void, clock=Date.now, schedule=setTimeout, cancel=clearTimeout) {
  const entries:Message[]=[]; let counter=0;
  function pause(entry:Message) {
    if(entry.alarm!==undefined) cancel(entry.alarm);
    entry.alarm=undefined;
    if(entry.started!==undefined) entry.remaining=Math.max(0,entry.remaining-(clock()-entry.started));
    entry.started=undefined;
  }
  function render(notify=true) {
    entries.forEach((entry,index)=>{
      if(index>=3||entry.hover||entry.focused){pause(entry);return;}
      if(entry.started!==undefined||entry.remaining<=0)return;
      entry.started=clock();entry.alarm=schedule(()=>close(entry.id),entry.remaining);
    });
    if(notify)changed();
  }
  function close(id:number) {
    const position=entries.findIndex(entry=>entry.id===id);if(position<0)return;
    pause(entries[position]);entries.splice(position,1);render();
  }
  return {
    show(text:string, options:ToastOptions={}) {
      if(!text.trim()||text.length>1024)throw new Error("invalid_notification");
      let item=options.key?entries.find(entry=>entry.options.key===options.key):undefined;
      if(!item){
        const priority=options.key==="workspace-review";
        if(priority&&entries.length>=32){
          const oldest=entries.find(entry=>!entry.options.action&&entry.options.tone!=="progress");
          if(oldest)close(oldest.id);
        }
        if(entries.length>=32)return 0;
        item={id:++counter,text,options,remaining:0,hover:false,focused:false};
        if(priority)entries.unshift(item);else entries.push(item);
      }
      pause(item);item.text=text;item.options={...item.options,...options};
      const duration=item.options.duration??(item.options.tone==="error"||item.options.tone==="progress"?0:4000);
      item.remaining=Number.isFinite(duration)?Math.max(0,Math.min(duration,600000)):4000;
      render();return item.id;
    },
    close,
    pause(id:number,source:"hover"|"focused",active:boolean) {
      const item=entries.find(entry=>entry.id===id);if(item){item[source]=active;render(false);}
    },
    visible:()=>entries.slice(0,3).map(entry=>({id:entry.id,key:entry.options.key,text:entry.text,tone:entry.options.tone??"info",remaining:entry.remaining,action:entry.options.action})),
    dispose(){for(const entry of entries)pause(entry);entries.length=0;}
  };
}
