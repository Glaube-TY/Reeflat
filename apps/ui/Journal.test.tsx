import {test,expect} from "nsh/test";
import {moodColor,moodOptions} from "../../plugins/journal/src/MoodPicker";
import {contrast,controlColors} from "./control-colors";
import {resolveTokens} from "./appearance";
import {dayLabel,monthWeeks,moveMonth,parseDay,parseTime} from "./date-grid";
import {safeAttachmentName,validAttachmentLength} from "./view-resources";
test("attachment lengths cross the host boundary without numeric coercion",()=>{
 for(const edge of [31,32,33,53]){
  for(const delta of [-1n,0n,1n])expect(validAttachmentLength(String((1n<<BigInt(edge))+delta))).toBe(true);
 }
 expect(validAttachmentLength("9223372036854775807")).toBe(true);
 for(const invalid of [1,"","0","01","1.0","-1","+1"," 1","9223372036854775808"])expect(validAttachmentLength(invalid)).toBe(false);
});
import {emptyDay,monthEntries,type MonthPage} from "../../plugins/journal/src/month-entries";
import {fitsBody} from "../../plugins/capsules/src/limits";
import {journalClient,type Entry} from "../../plugins/journal/src/client";
import {captureSource} from "../../plugins/capsules/src/Capture";
import {capsuleClient} from "../../plugins/capsules/src/client";

test("MonthGrid 从周一开始，紧凑模式固定六周，越界留空",()=>{
 expect(monthWeeks(10101)[0][0]).toBe(10101);
 expect(monthWeeks(99991201).at(-1)?.[6]).toBe(null);
 expect(monthWeeks(20210201).length).toBe(4);
 expect(monthWeeks(20261201).length).toBe(5);
 expect(monthWeeks(20260801).length).toBe(6);
 expect(monthWeeks(20210201,true).length).toBe(6);
 expect(dayLabel(20261221,"en")).toBe("Monday, December 21, 2026");
 expect(moveMonth(10101,-1)).toBe(null);
 expect(moveMonth(99991231,1)).toBe(null);
 expect(moveMonth(20240331,-1)).toBe(20240229);
});
test("DateInput 和 TimeInput 拒绝半截、溢出与非闰年日期",()=>{
 expect(parseDay("0001-01-01")).toBe(10101);
 expect(parseDay("9999-12-31")).toBe(99991231);
 expect(parseDay("2000-02-29")).toBe(20000229);
 for(const input of ["0000-12-31","1900-02-29","2024-2-29","2025-13-01"])expect(parseDay(input)).toBe(null);
 expect(parseTime("00:00")).toBe(0);
 expect(parseTime("23:59")).toBe(1439);
 for(const input of ["24:00","0:59","12:60","12:"])expect(parseTime(input)).toBe(null);
});
const entry:Entry={entryId:"a",day:20261221,revision:1,versionId:null,mood:"calm",body:"晴",minutes:590};
test("心情颜色跟随主题语义，短色码与半透明覆盖不依赖表面红通道",()=>{
 for(const mode of ["light","dark"] as const){
  const tokens=resolveTokens(mode,mode);
  expect(moodOptions.map(mood=>moodColor(mood,tokens))).toEqual([tokens.warning,tokens.success,tokens["text-muted"],tokens.info,tokens.danger]);
  for(const mood of moodOptions)expect(contrast(moodColor(mood,tokens),tokens.surface)>=4.5).toBe(true);
 }
 const custom=resolveTokens("light","light",{surface:"#0ff",success:"#023",info:"#fff8"});
 expect(moodColor("calm",custom)).toBe("#002233");
 expect(contrast(moodColor("low",custom),controlColors(custom).surface)>=4.5).toBe(true);
});
test("空日以未筛选的完整月为准，未完成、失败、只读和草稿态禁写",()=>{
 const page:MonthPage={revision:"a",items:[],groups:[[entry.day,[["calm",20]]]],failed:false};
 const empty=(day:number,writable=true,pending=false)=>emptyDay(day,20261201,page,writable,pending);
 expect(empty(20261220)).toBe(true);
 expect(empty(entry.day)).toBe(false);
 expect(empty(20261130)).toBe(false);
 expect(empty(20261220,false)).toBe(false);
 expect(empty(20261220,true,true)).toBe(false);
 for(const state of [undefined,{...page,failed:true}])expect(emptyDay(20261220,20261201,state,true,false)).toBe(false);
});
test("月历只读一次分组摘要，过时响应作废，失败月可重新加载",async()=>{
 const month=20261201;
 let failed=false,calls=0;
 const cache=monthEntries({monthDays:async(from,until)=>{
  calls++;
  expect([from,until]).toEqual([month,20270101]);
  if(failed)throw Error("busy");
  return {items:[{...entry,versionId:"committed"}],groups:[[entry.day,[["calm",10000]]]]};
 }});
 const pending=cache.read(month,"old",null);
 cache.cancel();
 await pending;
 expect(cache.page()).toBe(undefined);
 await cache.read(month,"one",null);
 expect(cache.page()?.items.length).toBe(1);
 expect(cache.page()?.groups[0][1][0][1]).toBe(10000);
 failed=true;
 await cache.read(month,"two",null);
 expect(cache.page()?.failed).toBe(true);
 failed=false;
 await cache.read(month,"three",null);
 expect(cache.page()?.failed).toBe(false);
 expect(calls).toBe(4);
});

test("摘要准备完成才允许空日判断，首屏结果不追尾",async()=>{
 const calls:string[]=[];
 const client=journalClient(async(op,request)=>{
  const query=request as {cursor?:string};
  calls.push(op);
  if(op==="month-days")return query.cursor?{groups:[[entry.day,[["calm",10000]]]],samples:[],nextCursor:null}:{loading:true,nextCursor:"build"};
  if(op==="entries")return {items:[entry],nextCursor:"visible"};
  throw Error(op);
 });
 const cache=monthEntries(client);
 const pending=cache.read(20261201,"live","tired");
 expect(emptyDay(entry.day,20261201,cache.page(),true,false)).toBe(false);
 await pending;
 expect(emptyDay(entry.day,20261201,cache.page(),true,false)).toBe(false);
 expect(emptyDay(20261222,20261201,cache.page(),true,false)).toBe(true);
 expect((await client.entries({day:entry.day})).nextCursor).toBe("visible");
 expect(calls).toEqual(["month-days","month-days","entries"]);
});

test("胶囊先交服务端筛选，首屏不追完后续卡片",async()=>{
 let count=0;
 const client=capsuleClient(async(op,input)=>{
  expect(op).toBe("list");
  expect((input as {query:string}).query).toBe("海");
  return ++count===1?{items:[],loading:true,nextCursor:"build"}:{items:[{capsuleId:"result"}],nextCursor:"more"};
 });
 const page=await client.list(false,undefined,"海");
 expect(page.items[0].capsuleId).toBe("result");
 expect(count).toBe(2);
});
test("捕获区分纯链接与正文，附件下载规避设备名和路径",()=>{
 expect(captureSource(" https://example.org/ ","").body).toBe("");
 expect(captureSource("文本","https://example.org/").body).toBe("文本");
 expect(captureSource("文本","").sourceUrl).toBe("");
 for(const name of ["COM0.txt","lpt²","CONIN$","aux .png"])expect(safeAttachmentName(name)).toBe("_"+name);
 expect(safeAttachmentName("a../b?. ")).toBe("a--b-");
});

test("日记与胶囊分帧保留引号、中文、换行和表情",async()=>{
 const body='"海岸🌊\\笔记\r\n'.repeat(20000);
 const bytes=new TextEncoder().encode(body).length;
 expect(bytes>256*1024).toBe(true);
 expect(fitsBody(body)).toBe(true);
 expect(fitsBody("\ud800")).toBe(false);
 expect(fitsBody("a\0b")).toBe(false);
 const chunks:string[]=[];
 let received=0;
 const client=journalClient(async(op,input)=>{
  const part=input as {text:string;offset:number;start?:{totalBytes:string};transferId:string};
  expect(new TextEncoder().encode(JSON.stringify(input)).length<16384).toBe(true);
  if(op==="save-entry")return {revision:1,versionId:"published"};
  if(op!=="input-frame")throw Error(op);
  if(part.start)expect(part.start.totalBytes).toBe(String(bytes));
  else{
   expect(part.offset).toBe(received);
   received+=new TextEncoder().encode(part.text).length;
   chunks.push(part.text);
  }
  return {receivedBytes:received,revision:chunks.length,ready:received===bytes};
 });
 const result=await client.save({entryId:"entry",revision:0,versionId:null,mood:null,body,day:20261229,minutes:600},"request");
 expect(result.versionId).toBe("published");
 expect(chunks.join("")).toBe(body);
});

test("胶囊正文与关联独立分帧，归档断点原号续办",async()=>{
 const body='  粘贴"海岸🌊\\笔记\r\n'.repeat(900);
 const assets=Array.from({length:13},(_,i)=>"asset"+i);
 const items=Array.from({length:17},(_,i)=>({capsuleId:"card"+i,revision:i+1}));
 const chunks:string[]=[],pages:unknown[]=[];
 const length=(value:string)=>new TextEncoder().encode(value).length;
 let cursor=0,ids=0,round=0;
 const client=capsuleClient(async(key,input)=>{
  const part=input as {items:unknown[];fileId:string;totalBytes?:string;offset:number;text:string;reviewId:string;body:string;bodyId:string;pageId:string};
  expect(length(JSON.stringify(input))<16384).toBe(true);
  if(key==="text-frame"){
   if(part.totalBytes){chunks.length=cursor=0;expect(part.totalBytes).toBe(String(length(body)));}
   else if(part.text){
    expect(part.offset).toBe(cursor);
    chunks.push(part.text);cursor+=length(part.text);
   }else return {fileId:part.fileId};
   return {receivedBytes:cursor,revision:chunks.length,ready:cursor===length(body)};
  }
  if(key==="material-page"){expect(part.items.length<=4).toBe(true);pages.unshift(...part.items);return "page"+pages.length;}
  if(key==="capture"||key==="archive"){
   expect(part.body).toBe("");expect(!!part.bodyId).toBe(true);
   expect(chunks.join("")).toBe(body);
   expect(pages).toEqual(key==="capture"?assets:items);
   pages.length=0;
   return key==="capture"?{status:"confirmed"}:{continuation:"reserve"};
  }
  if(key==="review-reconcile"){
   expect(part.reviewId).toBe("r");
   return ++round===1?{continuation:"finish"}:{reviewId:"r",status:"archived",body:"",items:[]};
  }
  throw Error(key);
 },async()=>"id"+ ++ids);
 expect((await client.capture({capsuleId:"c",materialId:"m",requestId:"req",body,source:"field",sourceUrl:"",assetIds:assets})).status).toBe("confirmed");
 expect((await client.archive({reviewId:"r",mode:"new",title:"title",items,body}))?.status).toBe("archived");
 expect(round).toBe(2);
});
