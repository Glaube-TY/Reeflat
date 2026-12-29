import {isReeflatId} from '@reeflat/contracts';

export class TaskModelError extends Error {readonly code='invalid_argument';constructor(){super('Invalid task model');}}
export function invalid():never {throw new TaskModelError();}
export function object(input:unknown,keys?:readonly string[]):Record<string,unknown>{
 if(!input||typeof input!=='object'||Array.isArray(input))return invalid();
 const value=input as Record<string,unknown>;
 if(keys&&(Object.keys(value).length!==keys.length||Object.keys(value).some(key=>!keys.includes(key))))return invalid();return value;
}
export function text(input:unknown):string {if(typeof input!=='string')return invalid();for(const char of input){const point=char.codePointAt(0)!;if(point>=0xd800&&point<=0xdfff)return invalid();}return input;}
export function integer(input:unknown,min=0,max=Number.MAX_SAFE_INTEGER):number {return typeof input==='number'&&Number.isSafeInteger(input)&&input>=min&&input<=max?input:invalid();}
export function uuid(input:unknown):string {const value=text(input);return isReeflatId(value)?value:invalid();}
export function title(input:unknown):string {const value=text(input).replace(/^[\s\u0085]+|[\s\u0085]+$/g,'');return value.length>0&&value.length<=512?value:invalid();}
export function machineKey(input:unknown):string {const value=text(input);return value===value.trim()&&value.length<=128&&/^[a-z][a-z0-9]*(?:[.-][a-z0-9]+)*$/.test(value)?value:invalid();}
export function calendarMillis(year:number,month:number,day:number,hour=0,minute=0,second=0):number {
 const date=new Date(0);date.setUTCFullYear(year,month-1,day);date.setUTCHours(hour,minute,second,0);return date.getTime();
}
export function utcMicros(input:unknown):bigint {
 const value=text(input),match=/^([+-]\d{6}|\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2}):(\d{2})(?:[.,](\d{1,9}))?([Zz]|[+-]\d{2}:?\d{2})$/.exec(value);if(!match||match[0].length!==value.length)return invalid();
 const [year,month,day,hour,minute,second]=match.slice(1,7).map(Number),wall=calendarMillis(year,month,day,hour,minute,second),date=new Date(wall);
 if(!Number.isFinite(wall)||date.getUTCFullYear()!==year||date.getUTCMonth()+1!==month||date.getUTCDate()!==day||hour>23||minute>59||second>59)return invalid();
 const zone=match[8];let offset=0;
 if(zone.toUpperCase()!=='Z'){const parts=zone.slice(1).replace(':','');const hours=Number(parts.slice(0,2)),minutes=Number(parts.slice(2));if(hours>23||minutes>59)return invalid();offset=(hours*60+minutes)*(zone[0]==='+'?1:-1);}
 return BigInt(wall-offset*60000)*1000n+BigInt((match[7]??'').padEnd(6,'0').slice(0,6));
}
export function utcString(micros:bigint):string {
 const remainder=(micros%1000n+1000n)%1000n,millis=(micros-remainder)/1000n,date=new Date(Number(millis));if(!Number.isFinite(date.getTime()))return invalid();
 const iso=date.toISOString();return remainder?iso.slice(0,-1)+remainder.toString().padStart(3,'0')+'Z':iso;
}
export function utc(input:unknown):string {return utcString(utcMicros(input));}
export function nullableUtc(input:unknown):string|null {return input===null?null:utc(input);}
export const organizationDefaults={projectId:null,sectionId:null,parentId:null,tagIds:'[]',planDay:null,deferUntil:null,someday:false};
export function calendarDay(input:unknown):string|null {if(input===null)return null;const value=text(input);const date=new Date(value+'T00:00:00Z');if(!/^\d{4}-\d{2}-\d{2}$/.test(value)||!Number.isFinite(date.valueOf())||date.toISOString().slice(0,10)!==value)return invalid();return value;}
export function tagBucket(input:unknown){
 const value=text(input);
 if(!value.startsWith('@'))return null;
 uuid(value.slice(1,37));
 if(value.length>37&&!/^#[0-9]{20}$/.test(value.slice(37)))invalid();
 return value;
}
export function nextTagSnapshot(value:string){
 const bucket=tagBucket(value);
 if(!bucket)return value;
 return bucket.slice(0,37)+'#'+(BigInt(bucket.slice(38)||'0')+1n).toString().padStart(20,'0');
}
export function taskTags(input:unknown):string[]{if(tagBucket(input))return [];let parsed;try{parsed=JSON.parse(text(input));}catch{return invalid();}if(!Array.isArray(parsed)||new Set(parsed).size!==parsed.length)return invalid();return parsed.map(uuid).sort();}
export function organizationValues(input:Record<string,unknown>){return {projectId:input.projectId===null?null:uuid(input.projectId),sectionId:input.sectionId===null?null:uuid(input.sectionId),parentId:input.parentId===null?null:uuid(input.parentId),tagIds:tagBucket(input.tagIds)??JSON.stringify(taskTags(input.tagIds)),planDay:calendarDay(input.planDay),deferUntil:nullableUtc(input.deferUntil),someday:typeof input.someday==='boolean'?input.someday:invalid()};}
export const taskValueKeys=['title','statusKey','priorityKey','startAt','dueAt','sortKey'] as const;
export function validateTaskValues(input:unknown){
 const raw=object(input);if(Object.keys(raw).some(key=>!taskValueKeys.includes(key as typeof taskValueKeys[number])&&!Object.hasOwn(organizationDefaults,key)))return invalid();const value:Record<string,unknown>={...organizationDefaults,...raw},statusKey=machineKey(value.statusKey),priorityKey=value.priorityKey===null?null:machineKey(value.priorityKey),startAt=nullableUtc(value.startAt),dueAt=nullableUtc(value.dueAt);
 if(startAt!==null&&dueAt!==null&&utcMicros(dueAt)<utcMicros(startAt))return invalid();
 return {title:title(value.title),statusKey,priorityKey,startAt,dueAt,sortKey:integer(value.sortKey),...organizationValues(value)};
}
export function metadata(value:Record<string,unknown>){
 const revision=integer(value.revision),createdAt=utc(value.createdAt),updatedAt=utc(value.updatedAt),deletedAt=nullableUtc(value.deletedAt);
 if(utcMicros(updatedAt)<utcMicros(createdAt)||deletedAt!==null&&utcMicros(deletedAt)<utcMicros(updatedAt))return invalid();return {revision,createdAt,updatedAt,deletedAt};
}
