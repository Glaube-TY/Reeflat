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
type Page<T>={items:T[];nextCursor:string|null;previousCursor?:string|null;counts?:number[];totalCount?:number};
export type Preview={items:Entry[];counts:Record<string,number>;more:string[]};
export type Group=Preview&{source:Source;failed?:boolean;loading?:boolean};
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
function checkPage<T>(page:Page<T>,cursor?:string){
 const token=page?.nextCursor;
 if(!Array.isArray(page?.items)||token!==null&&(typeof token!=="string"||!token||token.length>4096||token===cursor))throw Error("invalid_calendar_page");
}
export async function sources(call:Invoke,current:()=>boolean,found?:(row:Source)=>void){
 const list:Source[]=[];
 let after:string|undefined;
 while(current()){
  const page=await call<Page<Source>>("sources",after?{after}:{});
  if(!current())break;
  checkPage(page,after);
  for(const source of page.items){
   if(!source?.key||typeof source.name?.en!=="string"||typeof source.name.zh!=="string"||source.key<=(list.at(-1)?.key??""))throw Error("invalid_calendar_source");
   list.push(source);found?.(source);
  }
  if(!page.nextCursor)break;
  if(page.nextCursor!==page.items.at(-1)?.key)throw Error("invalid_calendar_page");
  after=page.nextCursor;
 }
 return list;
}
function midnights(span:Period){
 const bounds=[span.start];
 for(let date=span.start;date<span.end;){
  date=addDays(date,1);
  bounds.push(date);
 }
 return bounds;
}
export const identity=(row:RecordItem)=>row.source+"/"+row.id;
const lexical=(a:string,b:string)=>a<b?-1:a>b?1:0;
export const ordered=(a:RecordItem,b:RecordItem)=>+dateValue(a.start)-+dateValue(b.start)||lexical(a.title,b.title)||lexical(a.source,b.source)||lexical(a.id,b.id);
export async function readPage(call:Invoke,provider:string,span:Period,locale:Language,current:()=>boolean,cursor?:string,summary=false,preview=false):Promise<Page<Entry>>{
 const payload={from:span.start.toISOString(),until:span.end.toISOString(),...(cursor?{cursor}:{})};
 const empty={items:[],nextCursor:null};
 let page:Page<Entry>;
 if(!current())return empty;
 if(provider==="calendar"){
  const request={...payload,...(summary?{boundaries:midnights(span).map(day=>day.toISOString()),preview}:{})};
  for(;;){
   const result=await call<Page<Appointment>&{pending?:boolean}>("events",request);
   if(!current())return empty;
   if(result.pending){await new Promise(resolve=>setTimeout(resolve,0));if(!current())return empty;continue;}
   checkPage(result,cursor);
   page={...result,items:result.items.map(row=>({id:row.eventId,start:row.startAt,end:row.endAt,title:row.title}))};
   break;
  }
 }else{
  const range={...payload,fromDay:dayKey(span.start),untilDay:dayKey(span.end),locale,...(summary?{summary}:{})};
  let checkpoint=cursor,distance=0,spanSize=1;
  for(;;){
   page=await call<Page<Entry>>("source-items",{provider,range:{...range}});
   if(!current())return empty;
   checkPage(page,range.cursor);
   if(page.items.length||page.counts!==undefined||!page.nextCursor)break;
   if(page.nextCursor===checkpoint)throw Error("invalid_calendar_page");
   range.cursor=page.nextCursor;
   if(++distance===spanSize){checkpoint=range.cursor;spanSize*=2;distance=0;}
   await new Promise(resolve=>setTimeout(resolve,0));
   if(!current())return empty;
  }
 }
 const unique=new Map<string,Entry>();
 for(const raw of page.items){
  const item=normalize(raw);
  if(dateValue(item.start)>=span.end||(item.end?dateValue(item.end)<=span.start:dateValue(item.start)<span.start))throw Error("outside_calendar_range");
  unique.set(item.id,item);
 }
 if(page.counts!==undefined&&(!Array.isArray(page.counts)||page.counts.length&&(page.counts.length!==midnights(span).length-1||!page.counts.every(n=>Number.isSafeInteger(n)&&n>=0))))throw Error("invalid_calendar_summary");
 return {...page,items:[...unique.values()]};
}
export async function previewRange(call:Invoke,source:string,span:Period,mode:Mode,locale:Language,current:()=>boolean):Promise<Preview>{
 const bounds=midnights(span),items=new Map<string,Entry>(),counts:Record<string,number>={},more:string[]=[];
 const summary=mode==="month"||mode==="year",local=source==="calendar";
 async function sample(first:number,last:number):Promise<void>{
  if(!current())return;
  const range={start:bounds[first]!,end:bounds[last]!};
  const page=await readPage(call,source,range,locale,current,undefined,summary,mode==="month");
  if(!current())return;
  if(page.nextCursor&&last-first>1){
   const middle=Math.floor((first+last)/2);
   await sample(first,middle);
   await sample(middle,last);
   return;
  }
  if(page.counts?.length){
   page.counts.forEach((n,i)=>{counts[dayKey(bounds[first+i]!)]=n;});
  }else if(last===first+1&&page.nextCursor){
   const day=dayKey(range.start);
   if(Number.isSafeInteger(page.totalCount)&&page.totalCount!>=page.items.length)counts[day]=page.totalCount!;
   else more.push(day);
  }
  for(const item of page.items)items.set(item.id,item);
 }
 const length=(i:number)=>+bounds[i+1]!-+bounds[i]!;
 for(let first=0;first<bounds.length-1&&current();){
  const budget=!summary?7:local?(mode==="month"?4:120):32;
  let last=Math.min(first+budget,bounds.length-1);
  if(!local&&summary){
   for(let i=first;i<last;i++){
    if(length(i)!==86400000){last=Math.max(first+1,i);break;}
   }
  }
  await sample(first,last);
  first=last;
 }
 return {items:[...items.values()],counts,more};
}
export async function inspectSource(call:Invoke,source:Source,span:Period,mode:Mode,locale:Language,current:()=>boolean,show:(group:Group)=>void){
 for(let attempt=0;current();attempt++){
  try{
   const preview=await previewRange(call,source.key,span,mode,locale,current);
   if(current())show({source,...preview});
   return;
  }catch(error){
   if(!current())return;
   const reason=(error as {code?:string})?.code??(error instanceof Error?error.message:"");
   if(reason==="cancelled"||reason==="view_unavailable")return;
   if(!attempt&&!["provider_unavailable","forbidden","permission_denied","unauthorized","revoked"].includes(reason)){
    await new Promise(resolve=>setTimeout(resolve,80));
    continue;
   }
   show({source,items:[],counts:{},more:[],failed:true});
   return;
  }
 }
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
 for(const list of days.values())list.sort(ordered);
 return days;
}
export function summarize(groups:Group[],span:Period,locale:Language){
 const days=new Map<string,RecordItem[]>(),counts=new Map<string,number>(),more=new Set<string>();
 for(const group of groups){
  if(group.failed)continue;
  const records=group.items.map(row=>({...row,source:group.source.key,sourceName:group.source.name[locale]}));
  const bucket=byDay(records,span);
  for(const key of group.more)more.add(key);
  for(const key of new Set([...bucket.keys(),...Object.keys(group.counts)])){
   const entries=bucket.get(key)??[];
   const total=group.counts[key]??entries.length;
   if(total)counts.set(key,(counts.get(key)??0)+total);
   if(entries.length)days.set(key,[...(days.get(key)??[]),...entries].sort(ordered));
  }
 }
 return {days,counts,more};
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
