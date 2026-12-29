import {test,expect} from "nsh/test";
import {byDay,period,slots,initialTimelineOffset,readPage,previewRange,inspectSource,generation,sources,heading,identity,summarize,type Entry,type Group,type RecordItem} from "../../plugins/calendar/src/calendar";
import {streamWindow} from "./StreamList";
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
 const year=readPage(call,"journal",period("year",monday),"zh",oldGrid,undefined,true);
 expect((await readPage(call,"journal",period("day",monday),"zh",day)).items.length).toBe(1);
 const current=grid();release();
 expect((await year).items.length).toBe(0);
 expect(day()).toBe(true);
 detail();
 expect(day()).toBe(false);
 expect(current()).toBe(true);
 expect(flags.join()).toBe("true,false");
});
test("来源空窗口续读至有序页，失效后停读并拒绝空页游标环",async()=>{
 const day=period("day",monday),next=generation();
 const call=(async(_:string,{range}:{range:{cursor?:string}})=>{
  const offset=Number(range.cursor??0);
  return offset<3?{items:[],nextCursor:String(offset+1)}:{items:[item("2026-12-21")],nextCursor:"4"};
 }) as Call;
 const window=await readPage(call,"notes",day,"zh",next());
 expect(window.items.length).toBe(1);
 expect(window.nextCursor).toBe("4");
 let attempts=0;
 const stop=(async()=>{attempts++;next();return {items:[],nextCursor:"1"};}) as Call;
 expect((await readPage(stop,"notes",day,"zh",next())).nextCursor).toBe(null);
 expect(attempts).toBe(1);
 let refused=false;
 const loop=(async()=>({items:[],nextCursor:String(++attempts%3)})) as Call;
 try{await readPage(loop,"notes",day,"zh",next());}catch{refused=true;}
 expect(refused).toBe(true);
});
test("日历拒绝循环游标、日期溢出、时间混用与逆序",async()=>{
 let refused=0;
 const always=()=>true;
 try{await sources((async()=>({items:[],nextCursor:"same"})) as Call,always);}catch{refused++;}
 for(const row of [item("2026-02-29"),item("2026-12-21","2026-12-21T06:00:00Z"),item("2026-12-21","2026-12-20"),item("2026-12-21T08:00")]){
  try{await readPage((async()=>({items:[row],nextCursor:null})) as Call,"tasks",period("day",monday),"zh",always);}catch{refused++;}
 }
 expect(refused).toBe(5);
});
test("每次滚动只读一页，超过 257 页后窗口仍有界",async()=>{
 const total=3861,span=period("day",monday),model=streamWindow<Entry>(row=>row.id);
 let calls=0,peak=0,seen=0;
 const call=(async(_:string,input:{cursor?:string})=>{
  const first=Number(input.cursor??0);
  calls++;
  const items=Array.from({length:Math.min(total-first,5)},(_,n)=>({eventId:String(first+n),title:"同刻",
   startAt:new Date(+monday+60000).toISOString(),endAt:new Date(+monday+61000).toISOString()}));
  return {items,nextCursor:first+5<total?String(first+5):null,totalCount:total};
 }) as Call;
 await model.start(({cursor,signal})=>readPage(call,"calendar",span,"zh",()=>!signal.aborted,cursor));
 expect(calls).toBe(1);
 for(;;){
  const page=model.page()!;
  for(const row of page.items)if(Number(row.id)!==seen++)throw Error("skipped_event");
  peak=Math.max(peak,model.rows().length);
  if(!model.more())break;
  await model.next();
  if(model.error())throw Error("page_failed");
 }
 expect([seen,calls,peak]).toEqual([3861,773,25]);
 console.log("CALENDAR_STREAM",JSON.stringify({seen,calls,peak}));
},30000);

test("日桶只取计数与有限预览，全年不追明细游标",async()=>{
 const current=()=>true;
 for(const mode of ["year","month"] as const){
  const range=period(mode,monday);
  let calls=0;
  const call=(async(_:string,input:{boundaries:string[];cursor?:string;preview?:boolean})=>{
   if(input.cursor||input.preview!==(mode==="month"))throw Error("unexpected_cursor");
   calls++;
   return {items:[],nextCursor:null,counts:input.boundaries.slice(1).map(()=>3861)};
  }) as Call;
  const view=await previewRange(call,"calendar",range,mode,"zh",current);
  expect(view.items).toEqual([]);
  expect(Object.keys(view.counts).length).toBe(mode==="year"?365:31);
  expect(view.counts["2026-12-21"]).toBe(3861);
  expect(calls).toBe(mode==="year"?4:8);
 }
});

test("慢来源、停用、卸载与无效响应互不阻塞，按来源与 ID 去重",async()=>{
 const token=generation(),current=token(),range=period("day",monday);
 let resume=()=>{};
 const slow=new Promise<void>(resolve=>{resume=resolve;});
 const groups:Group[]=[];
 const call=(async(_:string,input:{provider:string})=>{
  if(input.provider==="slow")await slow;
  if(input.provider==="disabled")throw {code:"forbidden"};
  if(input.provider==="uninstalled")throw {code:"provider_unavailable"};
  if(input.provider==="malformed")return {items:null,nextCursor:null};
  return {items:[item("2026-12-21"),item("2026-12-21")],nextCursor:null};
 }) as Call;
 const load=(key:string)=>inspectSource(call,{key,name:{en:key,zh:key}},range,"day","zh",current,row=>groups.push(row));
 const stalled=load("slow");
 await load("one");await load("two");
 expect(groups.length).toBe(2);
 const view=summarize(groups,range,"zh");
 expect(view.days.get("2026-12-21")!.map(identity)).toEqual(["one/event","two/event"]);
 expect(view.counts.get("2026-12-21")).toBe(2);
 for(const key of ["disabled","uninstalled","malformed"])await load(key);
 expect(groups.filter(group=>group.failed).map(group=>group.source.key)).toEqual(["disabled","uninstalled","malformed"]);
 expect(summarize(groups,range,"zh").counts.get("2026-12-21")).toBe(2);
 token();resume();await stalled;
 expect(groups.length).toBe(5);
});

test("跨日重叠按本地区间取数，夏令时回拨的同表时刻各保留一次",async()=>{
 const range={start:new Date("2026-11-01T04:00:00Z"),end:new Date("2026-11-02T05:00:00Z")};
 const records=[item("2026-10-31T23:30:00-04:00","2026-11-01T01:30:00-04:00"),
  {...item("2026-11-01T01:30:00-04:00"),id:"first"},{...item("2026-11-01T01:30:00-05:00"),id:"second"}];
 const result=await readPage((async()=>({items:records,nextCursor:null})) as Call,"tasks",range,"zh",()=>true);
 expect(result.items.length).toBe(3);
 expect(Date.parse(result.items[2].start)-Date.parse(result.items[1].start)).toBe(3600000);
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
