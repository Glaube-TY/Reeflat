import {batchOrder,createTasksClient} from "../../plugins/tasks/src/client";
import {taskQuery} from "../../plugins/tasks/src/collections";
import {taskTags} from "../../plugins/tasks/src/validation";
import {todayTime} from "../../plugins/tasks/src/views/today";
import {needsTaskRefresh,recurrenceZone} from "../../plugins/tasks/src/views/main";
import {expect,open,test} from "nsh/test";
import {resetSelection,selectRange,deadlineDraft} from "../../plugins/tasks/src/Batch";
import {taskError,taskMoment} from "../../plugins/tasks/src/Details";
import {localDate,utcDate} from "./Dialog";

test("今日待办使用本地时间与中英文时制",()=>{
 expect(taskMoment("2026-07-01T09:05",true)).toBe("7月1日 09:05");
 expect(taskMoment("2026-12-21T08:50",false)).toBe("12/21 08:50");
 expect(todayTime(new Date(2026,6,1,9,5),true)).toBe("9:05");
 expect(todayTime(new Date(2026,6,1,0,5),false)).toBe("12:05 AM");
 expect(todayTime(new Date(2026,6,1,12,5),false)).toBe("12:05 PM");
});
test("任务日程保留秒和毫秒，拒绝半截时间和溢出日期",()=>{
 const instant="2026-07-17T06:42:31.045Z";
 expect(utcDate(localDate(instant))).toBe(instant);
 for(const value of ["2026-02-30T14:30","2026-07-17","2026-07-17T08:","2026-07-17T14:30.9"])expect(utcDate(value)).toBe(null);
 expect(utcDate("")).toBe("");
 expect(!!taskError({code:"conflict"},true)).toBe(true);
});
test("按范围选择跨越八条并保留已离窗的选择，周期行不可选",()=>{
 const rows=Array.from({length:13},(_,i)=>({taskId:String(i),seriesId:i===4?"s":null}));
 const first=selectRange(resetSelection(),rows,"1",false);
 const missing=selectRange(first,rows.slice(2),"6",true);
 expect([...missing.checked]).toEqual(["1","6"]);
 const range=selectRange(first,rows,"12",true);
 expect(range.checked.size).toBe(11);
 expect(range.checked.has("4")).toBe(false);
 expect(resetSelection().rangeStart).toBe("");
});
test("任务查询按组定位并保留日期分支、标签与原文子串",()=>{
 const tags=Array.from({length:33},(_,i)=>"01812345-0000-7000-8000-"+String(i+1).padStart(12,"0"));
 expect(taskTags(JSON.stringify(tags))).toEqual(tags);
 const request=taskQuery({collection:"today",query:"eeF",group:"section",window:true,around:tags[0],tagId:tags[16],day:"2026-12-30",from:"2026-12-30T00:00:00.000Z",until:"2026-12-31T00:00:00.000Z"});
 expect(request.anyFilters?.length).toBe(6);
 expect(request.grouped).toBe(true);
 expect(request.around).toBe(tags[0]);
 expect(request.related?.value).toBe(tags[16]);
 expect(request.filters[0]).toEqual({field:"title",op:"contains",value:"eeF"});
});
test("任务批量保留子项顺序，只核对丢失响应的原请求，续办不重发",async()=>{
 const rows=Array.from({length:13},(_,i)=>({taskId:String(i),parentId:i?String(i-1):null,seriesId:null,revision:1}));
 expect(batchOrder(rows,"delete").map(row=>row.taskId)).toEqual(rows.map(row=>row.taskId).reverse());
 expect(batchOrder([...rows].reverse(),"restore")).toEqual(rows);
 let sequence=0;
 const committed=new Map<string,string[]>(),forgotten:string[]=[],progress=new Set<string>();
 const api=createTasksClient(async(operation,input)=>{
  const {requestId,items}=input as {requestId:string;items:{taskId:string}[]};
  if(operation==="forget-write"){forgotten.push(requestId);return;}
  if(operation==="outcome")return {outcome:"confirmed",operation:"commit",mutations:committed.get(requestId)!.map(entityId=>({entityId,typeKey:"task"})),result:committed.get(requestId)!.map(()=>2)};
  if(operation!=="batch"||committed.has(requestId))throw Error("duplicate");
  committed.set(requestId,items.map(item=>item.taskId));
  if(requestId==="frame2")throw Error("lost");
  return {requestId,records:items.map(({taskId})=>({taskId,revision:2}))};
 },{allocateId:async()=>"frame"+ ++sequence});
 const resume=()=>api.batch(rows.filter(row=>!progress.has(row.taskId)),{someday:true},"update",ids=>ids.forEach(id=>progress.add(id)));
 expect(await resume().then(()=>"unexpected",error=>error.message)).toBe("lost");
 expect(api.uncertain).toBe(true);
 await api.reconcile();
 await resume();
 expect([...committed.values()].flat()).toEqual(rows.map(row=>row.taskId));
 expect([...committed.keys()]).toEqual(forgotten);
 expect(progress.size).toBe(13);
});
test("任务批量中断后结清已发帧，拒发申请期间失效的下一帧",async()=>{
 const rows=Array.from({length:9},(_,index)=>({taskId:String(index),parentId:null,seriesId:null,revision:1}));
 const operations:string[]=[],confirmed:string[]=[];
 let allocations=0;
 const api=createTasksClient(async(operation,input)=>{
  operations.push(operation);
  if(operation==="forget-write")return;
  const {requestId,items}=input as {requestId:string;items:{taskId:string}[]};
  return {requestId,records:items.map(({taskId})=>({taskId,revision:2}))};
 },{allocateId:async()=>"frame"+ ++allocations});
 expect(await api.batch(rows,{someday:true},"update",ids=>confirmed.push(...ids),()=>allocations<2)).toBe(false);
 expect(operations).toEqual(["batch","forget-write"]);
 expect(confirmed).toEqual(["0","1","2","3"]);
 expect(api.uncertain).toBe(false);
});
test("批量日期只确认一次，失败保留，换选后不提交",async()=>{
 let scope="one",calls=0;
 const draft=deadlineDraft(()=>scope,async()=>{calls++;return false;});
 draft.change("2026-09-23T08:13");
 expect(calls).toBe(0);
 await Promise.all([draft.confirm(),draft.confirm()]);
 expect(calls).toBe(1);
 expect(draft.value()).toBe("2026-09-23T08:13");
 scope="two";expect(await draft.confirm()).toBe(false);expect(calls).toBe(1);
});

test("异步分配前锁住正文，分配失败释放，请求失联只核对同一身份",async()=>{
 const calls:string[]=[];
 let attempts=0,committed=false;
 const api=createTasksClient(async(operation,input)=>{
  const fields=input as {requestId?:string};
  calls.push(operation);
  if(operation==="body-begin"){expect(fields.requestId).toBe("id3");return null;}
  if(operation==="body-state")return {status:committed?"committed":"uploading",ready:true,revision:1,fileId:"id2"};
  if(operation==="body-commit"){committed=true;throw Error("lost");}
  if(operation==="body-read")return {fileId:"id2",revision:1,text:"海岸",nextOffset:null};
  throw Error(operation);
 },{allocateId:async()=>{if(++attempts===1)throw Error("allocator");return "id"+attempts;}});
 const save=()=>api.saveBody("a",{fileId:null,revision:0},"海岸");
 const outcome=(work:Promise<unknown>)=>work.then(()=>"unexpected",e=>e.code??e.message);
 expect(await Promise.all([outcome(save()),outcome(save())])).toEqual(["allocator","conflict"]);
 expect(api.uncertain).toBe(false);
 expect(await outcome(save())).toBe("lost");
 expect(api.uncertain).toBe(true);
 expect(await api.reconcile()).toEqual({revision:1,fileId:"id2",text:"海岸"});
 expect(calls).toEqual(["body-begin","body-state","body-commit","body-state","body-read"]);
 expect(await api.settled()).toBe(true);
});
test("宿主附件摘要与八千一百九十二字节边界往返",async()=>{
 const payload=new Uint8Array(8193);payload[8192]=17;
 let ids=0;
 const calls:string[]=[];
 const api=createTasksClient(async(operation,input)=>{
  calls.push(operation);
  if(operation==="asset-begin"){
   expect((input as {ticket:string}).ticket).toBe("clipboard");
   return {status:"reused",asset:{assetId:"id1",hash:"verified",size:"8193"}};
  }
  if(operation==="asset-read")return {fileId:"id1",ticket:"export",revision:1,mime:"text/plain"};
  throw Error(operation);
 },{allocateId:async()=>"id"+ ++ids,paste:async bytes=>{
  expect(bytes[8192]).toBe(17);
  return {size:String(bytes.length),hash:"verified",ticket:"clipboard"};
 },preview:async ticket=>{expect(ticket).toBe("export");return payload;}});
 const asset=await api.assets.importAsset({name:"task.txt",size:8193,arrayBuffer:async()=>payload.buffer} as File);
 expect((await api.assets.readAsset(asset.assetId)).bytes[8192]).toBe(17);
 expect(ids).toBe(4);
 expect(calls).toEqual(["asset-begin","asset-read"]);
 expect(recurrenceZone("Asia/Shanghai")).toBe("china");
 expect(recurrenceZone("America/New_York")).toBe("us-eastern");
 expect(recurrenceZone("unavailable")).toBe("utc");
});

test("任务同版本返回保留已呈现列表，首次、变化和失败允许刷新",()=>{
 expect(needsTaskRefresh(undefined,0,false)).toBe(true);
 expect(needsTaskRefresh(2,2,false)).toBe(false);
 expect(needsTaskRefresh(2,3,false)).toBe(true);
 expect(needsTaskRefresh(2,2,true)).toBe(true);
});

test("正文拒绝异版分页、保存后回读换版与两兆以上输入",async()=>{
 let reads=0;
 const mixed=createTasksClient(async()=>({fileId:"f",revision:7,versionId:++reads===1?"a":"b",text:"x",nextOffset:reads===1?1:null}));
 expect(await mixed.body("t").then(()=>false,()=>true)).toBe(true);
 const sent:string[]=[],text="a".repeat(8191)+"🌊\ufeff"+'"\\中🌊\r\n'.repeat(200000);
 const total=new TextEncoder().encode(text).length;
 let received=0;
 expect(total>2*1024*1024).toBe(true);
 const api=createTasksClient(async(operation,input)=>{

  if(operation==="body-begin")return null;
  if(operation==="body-state")return {status:"uploading",revision:1,receivedBytes:0,ready:false};
  if(operation==="body-append"){
   const part=input as {text:string;offset:number};
   expect(part.offset).toBe(received);
   const bytes=new TextEncoder().encode(part.text).length;
   expect(bytes<=8192).toBe(true);
   received+=bytes;
   sent.push(part.text);
   return {status:"uploading",revision:sent.length+1,receivedBytes:String(received),ready:received===total};
  }
  if(operation==="body-commit")return {status:"committed",fileId:"f",revision:8};
  if(operation==="body-read")return {fileId:"f",revision:9,text:"其他正文",nextOffset:null};
  throw Error(operation);
 },{allocateId:async()=>"request"});
 const before={fileId:"f",revision:7};
 const saved=await api.saveBody("t",before,text);
 expect(sent.join("")).toBe(text);
 expect("superseded" in saved&&saved.superseded).toBe(true);
 expect(saved.text).toBe("其他正文");
});

test("任务正文聚焦换版时保留两份，输入追平后继续以已见版保存",async()=>{
 for(const latest of ["B","Ax"]){
  const app=await open("./TaskBodyWitness.tsx",{platform:"windows",width:780,height:700,host:{handlers:{}}});
  try{
   await app.waitFor("text:read 1");await app.press("text:A");
   await app.waitFor("id:markdown-input");await app.keyboard.press("end");
   await app.host.send("external",latest);await app.waitFor("text:read 2");
   await app.type("id:markdown-input","x");
   if(latest==="Ax")await app.type("id:markdown-input","y");
   await app.host.send("flush","");await app.waitUntil(()=>app.texts().some(value=>value.includes("|")));
   expect(app.texts().find(value=>value.includes("|"))).toBe(latest==="Ax"?"true|2|Axy":"false|0|B");
   if(latest==="B")expect(app.texts().includes("Ax")).toBe(true);
  }finally{app.dispose();}
 }
});
