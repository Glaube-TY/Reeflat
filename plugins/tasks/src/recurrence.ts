import {calendarMillis,integer,invalid,object,text} from './validation.ts';

export const weekdays=['monday','tuesday','wednesday','thursday','friday','saturday','sunday'] as const;
export interface Local {year:number;month:number;day:number;hour:number;minute:number}
export interface Recurrence {rule:{frequencyKey:'daily'|'weekly'|'monthly'|'yearly';interval:number;weekdays:string[]};schedule:{timezoneId:string;anchorKind:'start'|'due';anchorLocal:Local;dueOffsetMinutes:number|null}}
const dayMillis=86400000,lastMinute=calendarMillis(9999,12,31,23,59);
export function local(input:unknown):Local {
 const value=object(input,['year','month','day','hour','minute']);const result={year:integer(value.year,1,9999),month:integer(value.month,1,12),day:integer(value.day,1,31),hour:integer(value.hour,0,23),minute:integer(value.minute,0,59)};
 const date=new Date(localMillis(result));if(date.getUTCFullYear()!==result.year||date.getUTCMonth()+1!==result.month||date.getUTCDate()!==result.day)return invalid();return result;
}
export function localMillis(value:Local):number {return calendarMillis(value.year,value.month,value.day,value.hour,value.minute);}
export function fromMillis(value:number):Local {const date=new Date(value);return local({year:date.getUTCFullYear(),month:date.getUTCMonth()+1,day:date.getUTCDate(),hour:date.getUTCHours(),minute:date.getUTCMinutes()});}
export function weekday(value:Local):string {return weekdays[(new Date(localMillis(value)).getUTCDay()+6)%7];}
const pad=(value:number,width=2)=>String(value).padStart(width,'0');
export function occurrenceKey(value:Local):string {return pad(value.year,4)+'-'+pad(value.month)+'-'+pad(value.day)+'T'+pad(value.hour)+':'+pad(value.minute);}
export function occurrenceLocal(input:unknown):Local {const value=text(input);if(value.length!==16||!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/.test(value))return invalid();return local({year:Number(value.slice(0,4)),month:Number(value.slice(5,7)),day:Number(value.slice(8,10)),hour:Number(value.slice(11,13)),minute:Number(value.slice(14,16))});}
export function timezoneId(input:unknown):string {const value=text(input);return value.length<=128&&/^[A-Za-z0-9._+-]+(?:\/[A-Za-z0-9._+-]+)*$/.test(value)?value:invalid();}
export function recurrence(input:unknown):Recurrence {
 const value=object(input,['rule','schedule']),rule=object(value.rule,['frequencyKey','interval','weekdays']),schedule=object(value.schedule,['timezoneId','anchorKind','anchorLocal','dueOffsetMinutes']);
 const frequencyKey=text(rule.frequencyKey);if(!['daily','weekly','monthly','yearly'].includes(frequencyKey)||!Array.isArray(rule.weekdays)||rule.weekdays.some(day=>typeof day!=='string'))return invalid();
 const days=rule.weekdays as string[];if(frequencyKey==='weekly'?(days.length===0||new Set(days).size!==days.length||days.some(day=>!(weekdays as readonly string[]).includes(day))):days.length!==0)return invalid();
 const anchorKind=text(schedule.anchorKind);if(anchorKind!=='start'&&anchorKind!=='due')return invalid();
 const anchorLocal=local(schedule.anchorLocal),dueOffsetMinutes=schedule.dueOffsetMinutes===null?null:integer(schedule.dueOffsetMinutes);
 if(dueOffsetMinutes!==null&&(anchorKind!=='start'||dueOffsetMinutes>(lastMinute-localMillis(anchorLocal))/60000)||frequencyKey==='weekly'&&!days.includes(weekday(anchorLocal)))return invalid();
 return {rule:{frequencyKey:frequencyKey as Recurrence['rule']['frequencyKey'],interval:integer(rule.interval,1,999),weekdays:weekdays.filter(day=>days.includes(day))},schedule:{timezoneId:timezoneId(schedule.timezoneId),anchorKind,anchorLocal,dueOffsetMinutes}};
}
export interface LocalOccurrence {occurrenceKey:string;anchorLocal:Local;startLocal:Local|null;dueLocal:Local|null}
export function materialize(definition:Recurrence,anchor:Local):LocalOccurrence|null {
 const schedule=definition.schedule;if(schedule.anchorKind==='due')return {occurrenceKey:occurrenceKey(anchor),anchorLocal:anchor,startLocal:null,dueLocal:anchor};
 const offset=schedule.dueOffsetMinutes,at=localMillis(anchor);if(offset!==null&&offset>(lastMinute-at)/60000)return null;
 return {occurrenceKey:occurrenceKey(anchor),anchorLocal:anchor,startLocal:anchor,dueLocal:offset===null?null:fromMillis(at+offset*60000)};
}
export function firstOccurrence(definition:Recurrence):LocalOccurrence {return materialize(definition,definition.schedule.anchorLocal)??invalid();}
function dateMillis(value:Local){return calendarMillis(value.year,value.month,value.day);}
function monday(value:Local){return dateMillis(value)-(new Date(dateMillis(value)).getUTCDay()+6)%7*dayMillis;}
function clampDay(day:number,year:number,month:number){return Math.min(day,new Date(calendarMillis(year,month+1,0)).getUTCDate());}
export function nextOccurrence(definition:Recurrence,after:Local):LocalOccurrence|null {
 const anchor=definition.schedule.anchorLocal,rule=definition.rule,at=localMillis(anchor),boundary=localMillis(after);if(boundary<at)return firstOccurrence(definition);let candidate:number|null=null;
 if(rule.frequencyKey==='weekly'){
  const base=monday(anchor),weeks=Math.trunc((monday(after)-base)/dayMillis/7),phase=Math.trunc(weeks/rule.interval);
  outer:for(const activeWeek of [phase,phase+1])for(const day of rule.weekdays){const value=base+(activeWeek*rule.interval*7+weekdays.indexOf(day as typeof weekdays[number]))*dayMillis+anchor.hour*3600000+anchor.minute*60000;if(new Date(value).getUTCFullYear()>9999)return null;if(value>=at&&value>boundary){candidate=value;break outer;}}
 }else{
  const distance=rule.frequencyKey==='daily'?Math.trunc((dateMillis(after)-dateMillis(anchor))/dayMillis):rule.frequencyKey==='monthly'?(after.year-anchor.year)*12+after.month-anchor.month:after.year-anchor.year;
  const phase=Math.trunc(distance/rule.interval);
  for(const count of [phase*rule.interval,(phase+1)*rule.interval]){
   let value:number;if(rule.frequencyKey==='daily')value=at+count*dayMillis;
   else {const year=rule.frequencyKey==='yearly'?anchor.year+count:anchor.year+Math.trunc((anchor.month-1+count)/12),month=rule.frequencyKey==='yearly'?anchor.month:(anchor.month-1+count)%12+1;if(year>9999)return null;value=calendarMillis(year,month,clampDay(anchor.day,year,month),anchor.hour,anchor.minute);}
   if(new Date(value).getUTCFullYear()>9999)return null;if(value>boundary){candidate=value;break;}
  }
 }
 return candidate===null?null:materialize(definition,fromMillis(candidate));
}
export function scheduled(definition:Recurrence,value:Local):boolean {
 const anchor=definition.schedule.anchorLocal,rule=definition.rule;if(localMillis(value)<localMillis(anchor)||value.hour!==anchor.hour||value.minute!==anchor.minute)return false;
 const matches=rule.frequencyKey==='daily'?Math.trunc((dateMillis(value)-dateMillis(anchor))/dayMillis)%rule.interval===0:rule.frequencyKey==='weekly'?Math.trunc((monday(value)-monday(anchor))/dayMillis/7)%rule.interval===0&&rule.weekdays.includes(weekday(value)):rule.frequencyKey==='monthly'?((value.year-anchor.year)*12+value.month-anchor.month)%rule.interval===0&&value.day===clampDay(anchor.day,value.year,value.month):(value.year-anchor.year)%rule.interval===0&&value.month===anchor.month&&value.day===clampDay(anchor.day,value.year,anchor.month);
 return matches&&materialize(definition,value)!==null;
}
export function occurrenceAt(definition:Recurrence,key:string):LocalOccurrence {const value=occurrenceLocal(key);return scheduled(definition,value)?materialize(definition,value)??invalid():invalid();}
