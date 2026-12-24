import { host } from "nsh";
export const badgeColors=(tokens:{info:string;"info-soft":string})=>({backgroundColor:tokens["info-soft"],color:tokens.info});
export type Feed = "pending" | "upcoming" | "history";
type Labels = Record<"zh" | "en",string>;
export interface Notice {
  jobId:string; provider:string; state:string; fireAt:number; deliveryState:string; status:string; conflictCount?:number;
  payload:{title:Labels;body:Labels};
}
export interface NoticePage {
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
  const pages:Partial<Record<Feed,NoticePage>> = {};
  const reading=new Map<Feed,Promise<NoticePage|undefined>>();
  const epochs:Record<Feed,number> = {pending:0,upcoming:0,history:0};
  function list(feed:Feed,append=false){
    if(append)return query(feed,true);
    const pending=reading.get(feed);
    if(pending)return pending;
    const result=query(feed,false).finally(()=>{if(reading.get(feed)===result)reading.delete(feed);});
    reading.set(feed,result);
    return result;
  }
  async function query(feed:Feed,append:boolean){
    const previous=pages[feed], cursor=append?previous?.nextCursor:undefined;
    if (append&&!cursor) return previous;
    const observed=++epochs[feed];
    const incoming=await invoke<NoticePage>("list",{feed,limit:10,...(cursor?{cursor}:{})});
    if (observed!==epochs[feed]) return pages[feed];
    const prior=append&&previous?previous.items:[];
    const seen=new Set(prior.map(row=>row.jobId));
    pages[feed]={...incoming,items:[...prior,...incoming.items.filter(row=>!seen.has(row.jobId))]};
    return pages[feed];
  }
  return {
    list, current:(feed:Feed)=>pages[feed],
    conflicts:(fireAt:number,provider:string,notificationId:string)=>invoke<{count:number;items:{title:Labels}[]}>("conflicts",{fireAt,excludeProvider:provider,excludeNotificationId:notificationId}),
    async markRead(item:Notice) {
      await invoke("dismiss",{jobId:item.jobId,state:item.state});
      epochs.pending++;reading.delete("pending");
      if (pages.pending) pages.pending={...pages.pending,items:pages.pending.items.filter(row=>row.jobId!==item.jobId)};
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
