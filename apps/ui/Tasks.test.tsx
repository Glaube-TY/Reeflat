import {createTasksClient} from "../../plugins/tasks/src/client";
import {todayTime} from "../../plugins/tasks/src/views/today";
import {needsTaskRefresh,recurrenceZone} from "../../plugins/tasks/src/views/main";
import {expect,test} from "nsh/test";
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
test("切换范围清空锚点，分页后不从负下标选择，周期行不可选",()=>{
 const rows=Array.from({length:13},(_,i)=>({taskId:String(i),seriesId:i===4?"s":null}));
 const first=selectRange(resetSelection(),rows,"1",false);
 const missing=selectRange(first,rows.slice(2),"6",true);
 expect([...missing.checked]).toEqual(["6"]);
 const range=selectRange(first,rows,"12",true);
 expect(range.checked.size).toBe(8);
 expect(range.checked.has("4")).toBe(false);
 expect(resetSelection().rangeStart).toBe("");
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
 let ids=0,digests=0;
 const chunks:string[]=[];
 const api=createTasksClient(async(operation,input)=>{
  const part=input as {offset:number;contentBase64:string;requestId:string;revision:number};
  const progress={fileId:"id1",requestId:"id3",totalBytes:8193,status:"uploading"};
  if(operation==="asset-begin")return {status:"uploading",asset:{assetId:"id1"},progress:{...progress,revision:1,receivedBytes:0,ready:false}};
  if(operation==="asset-append"){
   chunks.push(part.contentBase64);
   return {...progress,receivedBytes:part.offset+atob(part.contentBase64).length,revision:part.revision+1,ready:chunks.length===2};
  }
  if(operation==="asset-commit")return {status:"ready",asset:{assetId:"id1",hash:"verified"}};
  if(operation==="asset-read")return {fileId:"id1",revision:1,mime:"text/plain",contentHash:"verified",size:8193,offset:part.offset,contentBase64:chunks[part.offset?1:0],nextOffset:part.offset?null:8192};
  throw Error(operation);
 },{allocateId:async()=>"id"+ ++ids,sha256:async bytes=>{digests++;return bytes.length===8193&&bytes[8192]===17?"verified":"incorrect";}});
 const asset=await api.assets.importAsset({name:"task.txt",size:8193,arrayBuffer:async()=>payload.buffer} as File);
 expect((await api.assets.readAsset(asset.assetId)).bytes[8192]).toBe(17);
 expect([ids,digests,...chunks.map(chunk=>atob(chunk).length)]).toEqual([4,2,8192,1]);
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
