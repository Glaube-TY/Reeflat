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
import {emptyDay,monthEntries} from "../../plugins/journal/src/month-entries";
import {fitsBody,reviewBudget} from "../../plugins/capsules/src/limits";
import {contentLimit,type Entry} from "../../plugins/journal/src/client";
import {captureSource} from "../../plugins/capsules/src/Capture";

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
 const page={revision:"a",items:[entry],failed:false,cursor:null};
 const empty=(day:number,writable=true,pending=false)=>emptyDay(day,20261201,page,writable,pending);
 expect(empty(20261220)).toBe(true);
 expect(empty(entry.day)).toBe(false);
 expect(empty(20261130)).toBe(false);
 expect(empty(20261220,false)).toBe(false);
 expect(empty(20261220,true,true)).toBe(false);
 for(const state of [undefined,{...page,failed:true},{...page,cursor:"b"}])expect(emptyDay(20261220,20261201,state,true,false)).toBe(false);
});
test("月份分页跨页加载，过时响应作废，失败月可重新加载",async()=>{
 const month=20261201;
 let failed=false;
 const cache=monthEntries({entries:async(_,cursor)=>{
  if(failed)throw Error("busy");
  return {items:[cursor?{...entry,entryId:"b"}:entry],nextCursor:cursor?null:"next"};
 }});
 const pending=cache.read([month],"old");
 cache.cancel();
 await pending;
 expect(cache.pages().size).toBe(0);
 await cache.read([month],"one");
 expect(cache.pages().get(month)?.items.length).toBe(2);
 failed=true;
 await cache.read([month],"two");
 expect(cache.pages().get(month)?.failed).toBe(true);
 failed=false;
 await cache.read([month],"three");
 cache.update("a");
 expect(cache.pages().get(month)?.items[0]?.entryId).toBe("b");
});
test("捕获区分纯链接与正文，附件下载规避设备名和路径",()=>{
 expect(captureSource(" https://example.org/ ","").body).toBe("");
 expect(captureSource("文本","https://example.org/").body).toBe("文本");
 expect(captureSource("文本","").sourceUrl).toBe("");
 for(const name of ["COM0.txt","lpt²","CONIN$","aux .png"])expect(safeAttachmentName(name)).toBe("_"+name);
 expect(safeAttachmentName("a../b?. ")).toBe("a--b-");
 expect(contentLimit({body:"字".repeat(21845)+"a"})).toBe(false);
 expect(contentLimit({body:"字".repeat(21846)})).toBe(true);
});

test("日记与胶囊独立检查 UTF-8、码元及转义预算",()=>{
 const entry="🌊".repeat(16384),body="中".repeat(1732)+"\n";
 expect(contentLimit({body:entry})).toBe(false);
 expect(contentLimit({body:entry+"a"})).toBe(true);
 expect(fitsBody("a".repeat(4096),reviewBudget)).toBe(true);
 expect(fitsBody("a".repeat(4097),reviewBudget)).toBe(false);
 expect(fitsBody(body,reviewBudget)).toBe(true);
 expect(fitsBody(body+"a",reviewBudget)).toBe(false);
});
