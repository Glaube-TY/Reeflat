import {dayKey,addDays} from "./dates.js";
import {months,weekdays} from "../../../apps/ui/date-grid";
import type {Language} from "../../../apps/ui/language";
import type {ViewSession} from "../../../apps/ui/view-host";

export const modes=["day","week","month","year"] as const;
export type Mode=typeof modes[number];
export type Period={start:Date;end:Date};
export type Source={key:string;name:Record<Language,string>};
export type Entry={id:string;title:string;start:string;end?:string;label?:string};
export type RecordItem=Entry&{source:string;sourceName:string};
type Invoke=ViewSession["operation"];
type Page<T>={items:T[];nextCursor:string|null};
type Appointment={eventId:string;title:string;startAt:string;endAt:string};
export const dateValue=(value:string)=>new Date(value.length===10?value+"T00:00:00":value);
export function period(mode:Mode,date:Date):Period{
 const start=addDays(date,mode==="week"?-((date.getDay()+6)%7):0);
 if(mode==="day"||mode==="week")return {start,end:addDays(start,mode==="day"?1:7)};
 start.setDate(1);
 if(mode==="year")start.setMonth(0);
 return {start,end:new Date(start.getFullYear(),start.getMonth()+(mode==="month"?1:12),1)};
}
export function heading(mode:Mode,span:Period,locale:Language,mobile:boolean){
 const a=span.start,b=addDays(span.end,-1),year=a.getFullYear(),sameYear=year===b.getFullYear(),sameMonth=sameYear&&a.getMonth()===b.getMonth();
 const short=(day:Date)=>months[day.getMonth()].slice(0,3);
 if(mode==="year")return String(year);
 if(mode==="month")return locale==="zh"?year+"年"+(a.getMonth()+1)+"月":short(a)+" "+year;
 if(locale==="zh"){
  const first=(a.getMonth()+1)+"月"+a.getDate()+"日";
  if(mode==="day")return first+" · 周"+"日一二三四五六"[a.getDay()];
  return (mobile&&sameYear?"":year+"年")+first+" – "+(sameYear?"":b.getFullYear()+"年")+(sameMonth?"":(b.getMonth()+1)+"月")+b.getDate()+"日";
 }
 const first=short(a)+" "+a.getDate();
 if(mode==="day")return first+" · "+weekdays[(a.getDay()+6)%7].slice(0,3);
 return first+(sameYear?"":", "+year)+" – "+(sameMonth?"":short(b)+" ")+b.getDate()+", "+b.getFullYear();
}
const pad=(value:number)=>String(value).padStart(2,"0");
function clock(value:string){
 const date=dateValue(value);
 return pad(date.getHours())+":"+pad(date.getMinutes());
}
export function entryText(item:Entry){
 const time=item.start.length===10?"":clock(item.start)+(item.end?"–"+clock(item.end):"");
 return [item.label,time].filter(Boolean).join(" ");
}
function normalize(item:Entry){
 const time=(value:string)=>typeof value==="string"&&Number.isFinite(+dateValue(value))&&
  (value.length===10?/^\d{4}-\d\d-\d\d$/.test(value)&&dayKey(dateValue(value))===value:/(?:Z|[+-]\d\d:\d\d)$/.test(value));
 if(!item||typeof item.id!=="string"||!item.id||item.id.length>128||typeof item.title!=="string"||!item.title.trim()||item.title.length>512||
  !time(item.start)||item.end!==undefined&&(!time(item.end)||(item.start.length===10)!==(item.end.length===10)||dateValue(item.end)<=dateValue(item.start))||
  item.label!==undefined&&(typeof item.label!=="string"||item.label.length>96))throw Error("invalid_calendar_item");
 const {id,title,start,end,label}=item;
 return {id,title,start,end,label};
}
export function generation(){
 let revision=0;
 return ()=>{const issued=++revision;return ()=>issued===revision;};
}
async function pages<T>(call:(cursor:string|null)=>Promise<Page<T>>,current:()=>boolean){
 const items:T[]=[],seen=new Set<string>();
 let cursor:string|null=null;
 do{
  if(!current())return [];
  const page:Page<T>=await call(cursor);
  if(!current())return [];
  cursor=page?.nextCursor;
  if(!Array.isArray(page?.items)||cursor!==null&&(typeof cursor!=="string"||!cursor||cursor.length>4096||seen.has(cursor)||seen.size>=256))throw Error("invalid_calendar_page");
  items.push(...page.items);
  if(cursor)seen.add(cursor);
 }while(cursor);
 return items;
}
export function sources(call:Invoke,current:()=>boolean){
 return pages<Source>(after=>call("sources",after?{after}:{}),current);
}
export async function read(call:Invoke,provider:string,span:Period,locale:Language,current:()=>boolean,summary=false){
 const payload={from:span.start.toISOString(),until:span.end.toISOString()};
 const continuation=(cursor:string|null)=>cursor?{cursor}:{};
 if(provider==="calendar"){
  const events=await pages<Appointment>(cursor=>call("events",{...payload,...continuation(cursor)}),current);
  return events.map(row=>normalize({id:row.eventId,start:row.startAt,end:row.endAt,title:row.title}));
 }
 const records=await pages<Entry>(cursor=>call("source-items",{provider,range:{...payload,fromDay:dayKey(span.start),untilDay:dayKey(span.end),locale,...(summary?{summary}:{}),...continuation(cursor)}}),current);
 return records.map(normalize);
}
export function byDay(records:RecordItem[],span:Period){
 const days=new Map<string,RecordItem[]>();
 for(const row of records){
  const first=addDays(dateValue(row.start),0),end=row.end?dateValue(row.end):addDays(first,1);
  for(let day=first<span.start?span.start:first;day<span.end&&day<end;day=addDays(day,1)){
   const key=dayKey(day),list=days.get(key)??[];
   list.push(row);days.set(key,list);
  }
 }
 for(const list of days.values())list.sort((a,b)=>+dateValue(a.start)-+dateValue(b.start)||a.title.localeCompare(b.title));
 return days;
}
export const hour=40;
export function initialTimelineOffset(viewport:number){
 return Math.min(7*hour,Math.max(0,24*hour-viewport));
}
export function slots(items:RecordItem[],day:Date,touch:boolean){
 const minutes=(date:Date)=>date<day?0:date>=addDays(day,1)?1440:date.getHours()*60+date.getMinutes();
 const blocks=items.filter(item=>item.start.length!==10).map(item=>{
  const start=minutes(dateValue(item.start)),end=item.end?minutes(dateValue(item.end)):start+30;
  const min=touch?44:27,top=Math.min(start*hour/60,24*hour-min);
  return {item,top,height:Math.min(24*hour-top,Math.max(min,end*hour/60-top)),column:0,count:1};
 }).sort((a,b)=>a.top-b.top||b.height-a.height);
 let until=0,begin=0;
 const ends:number[]=[];
 function finish(index:number){
  for(let i=begin;i<index;i++)blocks[i].count=ends.length;
  ends.length=0;begin=index;
 }
 blocks.forEach((block,index)=>{
  if(block.top>=until)finish(index);
  const free=ends.findIndex(end=>end<=block.top);
  block.column=free<0?ends.length:free;
  ends[block.column]=block.top+block.height;
  until=Math.max(until,ends[block.column]);
 });
 finish(blocks.length);
 return blocks;
}
