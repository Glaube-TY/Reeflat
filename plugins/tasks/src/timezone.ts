import snapshot from './tzdb-2026d.json' with {type:'json'};
import {integer,invalid,utcMicros,utcString} from './validation.ts';
import {firstOccurrence,fromMillis,localMillis,nextOccurrence,timezoneId,type Local,type LocalOccurrence,type Recurrence} from './recurrence.ts';

interface Rules {timezoneId:string;from:number;until:number;initialOffset:number;transitions:{at:number;offset:number}[];offsets:number[]}
export interface Resolution {utc:bigint;kind:'exact'|'fold-earlier'|'gap-forward';offset:number;gap:number|null;resolvedLocal:Local}
export interface ZonedOccurrence {occurrenceKey:string;timezoneId:string;anchorLocal:Local;start:Resolution|null;due:Resolution|null}
const cached=new Map<string,Rules>();
export function ruleSet(input:string):Rules {
 const id=timezoneId(input),prior=cached.get(id);if(prior)return prior;
 const index=(snapshot.zoneIndex as Record<string,number>)[id];if(!Number.isSafeInteger(index)||index<0||index>=snapshot.rules.length)return invalid();
 const raw=snapshot.rules[index];if(raw.length===0||raw.length%2===0)return invalid();
 const result:Rules={timezoneId:id,from:snapshot.supportedFromEpochSeconds*1000,until:snapshot.supportedUntilEpochSeconds*1000,initialOffset:raw[0]*1000,transitions:[],offsets:[]};
 let previous=result.from,offset=result.initialOffset;const offsets=new Set([offset]);
 for(let at=1;at<raw.length;at+=2){const instant=integer(raw[at])*1000,next=integer(raw[at+1],-86400,86400)*1000;if(instant<=previous||instant>=result.until||next===offset)return invalid();result.transitions.push({at:instant,offset:next});offsets.add(next);previous=instant;offset=next;}
 result.offsets=[...offsets];cached.set(id,result);return result;
}
function contains(rules:Rules,instant:bigint){return instant>=BigInt(rules.from)*1000n&&instant<BigInt(rules.until)*1000n;}
export function offsetAt(rules:Rules,instant:bigint):number {
 if(!contains(rules,instant))return invalid();let low=0,high=rules.transitions.length;
 while(low<high){const middle=Math.trunc((low+high)/2);if(BigInt(rules.transitions[middle].at)*1000n<=instant)low=middle+1;else high=middle;}
 return low===0?rules.initialOffset:rules.transitions[low-1].offset;
}
export function resolveLocal(rules:Rules,requested:Local):Resolution {
 const naive=localMillis(requested),candidates=(at:number)=>rules.offsets.map(offset=>at-offset).filter(utc=>contains(rules,BigInt(utc)*1000n)&&offsetAt(rules,BigInt(utc)*1000n)===at-utc).sort((a,b)=>a-b);
 const resolution=(instant:number,kind:Resolution['kind'],resolvedLocal:Local,gap:number|null):Resolution=>({utc:BigInt(instant)*1000n,kind,resolvedLocal,gap,offset:offsetAt(rules,BigInt(instant)*1000n)});
 const found=candidates(naive);if(found.length===1)return resolution(found[0],'exact',requested,null);if(found.length===2)return resolution(found[0],'fold-earlier',requested,null);if(found.length>2)return invalid();
 let before=rules.initialOffset;
 for(const transition of rules.transitions){const after=transition.offset;if(after>before&&naive>=transition.at+before&&naive<transition.at+after){const gap=after-before,resolved=fromMillis(naive+gap),shifted=candidates(localMillis(resolved));if(shifted.length!==1)return invalid();return resolution(shifted[0],'gap-forward',resolved,gap);}before=after;}
 return invalid();
}
export function resolveOccurrence(definition:Recurrence,value:LocalOccurrence,rules=ruleSet(definition.schedule.timezoneId)):ZonedOccurrence {
 if(rules.timezoneId!==definition.schedule.timezoneId)return invalid();const start=value.startLocal===null?null:resolveLocal(rules,value.startLocal),due=value.dueLocal===null?null:resolveLocal(rules,value.dueLocal);
 if(start&&due&&due.utc<start.utc)return invalid();return {occurrenceKey:value.occurrenceKey,timezoneId:rules.timezoneId,anchorLocal:value.anchorLocal,start,due};
}
export function anchorUtc(definition:Recurrence,value:ZonedOccurrence):bigint {return (definition.schedule.anchorKind==='start'?value.start:value.due)?.utc??invalid();}
export function firstAfterUtc(definition:Recurrence,boundary:bigint,rules=ruleSet(definition.schedule.timezoneId)):ZonedOccurrence {
 if(definition.schedule.timezoneId!==rules.timezoneId)return invalid();offsetAt(rules,boundary);
 const minimum=Math.min(...rules.offsets),maximum=Math.max(...rules.offsets);if(maximum-minimum>=86400000)return invalid();
 let after=fromMillis(Number(boundary/1000n)+minimum);
 for(let attempt=0;attempt<2;attempt++){const next=nextOccurrence(definition,after);if(next===null)return invalid();const zoned=resolveOccurrence(definition,next,rules);if(anchorUtc(definition,zoned)>boundary)return zoned;after=next.anchorLocal;}
 return invalid();
}
export function occurrenceValues(value:ZonedOccurrence){return {occurrenceKey:value.occurrenceKey,startAt:value.start?utcString(value.start.utc):null,dueAt:value.due?utcString(value.due.utc):null};}
export function preview(definition:Recurrence,afterUtc:unknown){const next=firstAfterUtc(definition,utcMicros(afterUtc));return {occurrenceKey:next.occurrenceKey,timezoneId:next.timezoneId,anchorUtc:utcString(anchorUtc(definition,next)),...(next.start?{startAt:utcString(next.start.utc),startResolution:next.start.kind}:{}),...(next.due?{dueAt:utcString(next.due.utc),dueResolution:next.due.kind}:{})};}
export function firstZoned(definition:Recurrence){return resolveOccurrence(definition,firstOccurrence(definition));}
