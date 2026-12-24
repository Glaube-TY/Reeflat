import {test,expect} from "nsh/test";
import {byDay,period,slots,initialTimelineOffset,read,generation,sources,heading,type RecordItem} from "../../plugins/calendar/src/calendar";
import {previewReminder,utcDate} from "./Dialog";
import type {ViewSession} from "./view-host";
import type {invoke} from "./workbench";

test("日历首次滚动受可用高度限制",()=>{
 expect(initialTimelineOffset(550)).toBe(280);
 expect(initialTimelineOffset(740)).toBe(220);
 expect(initialTimelineOffset(1020)).toBe(0);
});

type Call=ViewSession["operation"];
const monday=new Date(2026,11,21);
const item=(start:string,end?:string):RecordItem=>({source:"calendar",sourceName:"日程",id:"event",title:"例会",start,end});
const wait=(ms:number)=>new Promise(resolve=>setTimeout(resolve,ms));

test("日历按本地周一分段，跨日摘要不包含结束午夜",()=>{
 const span=period("week",new Date(2026,11,27));
 expect(+span.start).toBe(+monday);
 expect(heading("week",span,"zh",true)).toBe("12月21日 – 27日");
 expect(heading("week",period("week",new Date(2027,0,1)),"zh",false)).toBe("2026年12月28日 – 2027年1月3日");
 const days=byDay([item("2026-12-20","2026-12-23"),item("2026-12-22")],span);
 expect(days.get("2026-12-22")?.length).toBe(2);
 expect(days.size).toBe(2);
});
test("密集周历按最小热区分列，后续独立事件恢复整列",()=>{
 const at=(minute:number)=>new Date(2026,11,21,9,minute).toISOString();
 const blocks=slots([item(at(0)),item(at(15)),item(at(30)),item(at(150))],monday,true);
 expect(blocks.map(block=>block.count).join()).toBe("3,3,3,1");
 expect(blocks.map(block=>block.column).join()).toBe("0,1,2,0");
 expect(blocks.every(block=>block.height>=44)).toBe(true);
});
test("独立摘要和详情代次丢弃旧页，来源停用时不再翻页",async()=>{
 const grid=generation(),detail=generation(),oldGrid=grid(),day=detail();
 const flags:boolean[]=[];
 let release=()=>{};
 const blocker=new Promise<void>(resolve=>{release=resolve;});
 const call=(async(_:string,input:{range:{summary?:boolean}})=>{
  const summary=!!input.range.summary;
  flags.push(summary);
  if(summary)await blocker;
  return {items:[item("2026-12-21")],nextCursor:summary?"second":null};
 }) as Call;
 const year=read(call,"journal",period("year",monday),"zh",oldGrid,true);
 expect((await read(call,"journal",period("day",monday),"zh",day)).length).toBe(1);
 const current=grid();release();
 expect((await year).length).toBe(0);
 expect(day()).toBe(true);
 detail();
 expect(day()).toBe(false);
 expect(current()).toBe(true);
 expect(flags.join()).toBe("true,false");
});
test("日历拒绝循环游标、日期溢出、时间混用与逆序",async()=>{
 let refused=0;
 const always=()=>true;
 try{await sources((async()=>({items:[],nextCursor:"same"})) as Call,always);}catch{refused++;}
 for(const row of [item("2026-02-29"),item("2026-12-21","2026-12-21T06:00:00Z"),item("2026-12-21","2026-12-20"),item("2026-12-21T08:00")]){
  try{await read((async()=>({items:[row],nextCursor:null})) as Call,"tasks",period("day",monday),"zh",always);}catch{refused++;}
 }
 expect(refused).toBe(5);
});
test("冲突预览防抖并排除自身，关闭后迟到的查询不再更新",async()=>{
 const reminder={enabledBy:"enabled",provider:"calendar",notificationId:"a",registered:true};
 const stamp=utcDate("2026-12-21T09:30")!;
 const sent:string[]=[];
 let updates=0,release=()=>{};
 const pending=new Promise<void>(resolve=>{release=resolve;});
 const call=(async(key:string,input:object)=>{
  sent.push(key+JSON.stringify(input));
  await pending;
  return {count:1,items:[]};
 }) as typeof invoke;
 const show=()=>updates++;
 previewReminder(stamp,reminder,show,call)();
 const stop=previewReminder(stamp,reminder,show,call);
 await wait(90);
 expect(sent.length).toBe(0);
 await wait(110);
 expect(sent.join()).toBe("platform.notifications.conflicts"+JSON.stringify({fireAt:stamp,excludeProvider:"calendar",excludeNotificationId:"a"}));
 stop();release();await wait(10);
 expect(updates).toBe(0);
});
