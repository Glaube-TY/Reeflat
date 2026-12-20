import {integer,invalid,machineKey,metadata,nullableUtc,object,text,title,utcMicros,uuid,validateTaskValues,organizationValues,organizationDefaults} from './validation.ts';
import {occurrenceAt,occurrenceKey,occurrenceLocal,recurrence,scheduled,weekday,weekdays,type Recurrence} from './recurrence.ts';
import {anchorUtc,firstAfterUtc,firstZoned,occurrenceValues,preview,resolveOccurrence,ruleSet} from './timezone.ts';
export {validateTaskValues};

const taskKeys=['taskId','title','statusKey','priorityKey','startAt','dueAt','seriesId','recurrencePhaseId','occurrenceKey','sortKey',...Object.keys(organizationDefaults),'completedAt','priorityOrder','revision','createdAt','updatedAt','deletedAt'];
export function taskRecord(input:unknown){
 const value=object(input,taskKeys),seriesId=value.seriesId===null?null:uuid(value.seriesId),phaseId=value.recurrencePhaseId===null?null:uuid(value.recurrencePhaseId),key=value.occurrenceKey===null?null:occurrenceKey(occurrenceLocal(value.occurrenceKey)),statusKey=machineKey(value.statusKey);
 if((seriesId===null)!==(phaseId===null)||(seriesId===null)!==(key===null)||seriesId!==null&&!['open','completed','skipped'].includes(statusKey))return invalid();
 return {taskId:uuid(value.taskId),title:title(value.title),statusKey,priorityKey:value.priorityKey===null?null:machineKey(value.priorityKey),startAt:nullableUtc(value.startAt),dueAt:nullableUtc(value.dueAt),seriesId,recurrencePhaseId:phaseId,occurrenceKey:key,sortKey:integer(value.sortKey),...organizationValues(value),completedAt:nullableUtc(value.completedAt),priorityOrder:integer(value.priorityOrder,0,3),...metadata(value)};
}
interface Series {seriesId:string;title:string;priorityKey:string|null;recurrence:Recurrence;activeRecurrencePhaseId:string;activeRecurrenceFirstOccurrenceKey:string;pendingRecurrence:Recurrence|null;pendingAfterOccurrenceKey:string|null;revision:number;createdAt:string;updatedAt:string;deletedAt:string|null}
const seriesKeys=['seriesId','title','priorityKey','recurrence','activeRecurrencePhaseId','activeRecurrenceFirstOccurrenceKey','previousRecurrencePhases','pendingRecurrence','pendingAfterOccurrenceKey','revision','createdAt','updatedAt','deletedAt'];
function parseJSON(input:unknown):unknown {try{return JSON.parse(text(input));}catch{return invalid();}}
function requireOccurrence(series:Series,phaseId:string,key:string){if(phaseId!==series.activeRecurrencePhaseId||key<series.activeRecurrenceFirstOccurrenceKey||!scheduled(series.recurrence,occurrenceLocal(key)))return invalid();}
function seriesRecord(input:unknown):Series {
 const raw=object(input),{phaseOrdinal,...fields}=raw;
 const value=object({...fields,recurrence:parseJSON(raw.recurrence),previousRecurrencePhases:[],pendingRecurrence:raw.pendingRecurrence===null?null:parseJSON(raw.pendingRecurrence)},seriesKeys);
 const definition=recurrence(value.recurrence),first=occurrenceKey(occurrenceLocal(value.activeRecurrenceFirstOccurrenceKey)),pending=value.pendingRecurrence===null?null:recurrence(value.pendingRecurrence),boundary=value.pendingAfterOccurrenceKey===null?null:occurrenceKey(occurrenceLocal(value.pendingAfterOccurrenceKey));
 if(!scheduled(definition,occurrenceLocal(first))||(pending===null)!==(boundary===null))return invalid();
 const result:Series={seriesId:uuid(value.seriesId),title:title(value.title),priorityKey:value.priorityKey===null?null:machineKey(value.priorityKey),recurrence:definition,activeRecurrencePhaseId:uuid(value.activeRecurrencePhaseId),activeRecurrenceFirstOccurrenceKey:first,pendingRecurrence:pending,pendingAfterOccurrenceKey:boundary,...metadata(value)};
 if(pending){requireOccurrence(result,result.activeRecurrencePhaseId,boundary!);if(pending.schedule.timezoneId!==definition.schedule.timezoneId)return invalid();}return result;
}
function current(input:Record<string,unknown>){
 const series=seriesRecord(input.series),task=taskRecord(input.current);
 if(series.deletedAt!==null||task.deletedAt!==null||task.statusKey!=='open'||task.seriesId!==series.seriesId||task.recurrencePhaseId!==series.activeRecurrencePhaseId||series.pendingAfterOccurrenceKey!==null&&series.pendingAfterOccurrenceKey!==task.occurrenceKey)return invalid();
 requireOccurrence(series,task.recurrencePhaseId,task.occurrenceKey!);return {series,task};
}
function phaseId(series:Series,input:unknown):string {const id=uuid(input);return id===series.activeRecurrencePhaseId?invalid():id;}
function promoted(series:Series,definition:Recurrence,id:string,key:string){return {seriesValues:{activeRecurrencePhaseId:id,pendingRecurrence:null,pendingAfterOccurrenceKey:null},phaseValues:{recurrence:JSON.stringify(definition),firstOccurrenceKey:key}};}
function maxInstant(...values:bigint[]){return values.reduce((left,right)=>left>right?left:right);}
function formValues(series:Series){
 const definition=series.pendingRecurrence??series.recurrence,anchor=definition.schedule.anchorLocal,key=occurrenceKey(anchor);
 return {frequency:definition.rule.frequencyKey,interval:definition.rule.interval,date:key.slice(0,10),time:key.slice(11),timezone:definition.schedule.timezoneId,anchor:definition.schedule.anchorKind,'also-due':definition.schedule.dueOffsetMinutes!==null,offset:definition.schedule.dueOffsetMinutes??0,...Object.fromEntries(weekdays.map(day=>[day,definition.rule.frequencyKey==='weekly'?definition.rule.weekdays.includes(day):weekday(anchor)===day]))};
}
function formLocal(form:Record<string,unknown>){const date=text(form.date),time=text(form.time);if(!/^\d{4}-\d{2}-\d{2}$/.test(date)||!/^\d{2}:\d{2}$/.test(time))return invalid();return occurrenceLocal(date+'T'+time);}
const formTimezones:Record<string,string>={utc:'UTC',china:'Asia/Shanghai',japan:'Asia/Tokyo',uk:'Europe/London','central-europe':'Europe/Berlin','us-eastern':'America/New_York','us-pacific':'America/Los_Angeles',sydney:'Australia/Sydney'};
function fromForm(form:Record<string,unknown>,series?:Series){
 const anchor=formLocal(form),frequency=text(form.frequency),kind=text(form.anchor),zone=series?series.recurrence.schedule.timezoneId:formTimezones[text(form.timezone)];if(!zone)return invalid();
 return recurrence({rule:{frequencyKey:frequency,interval:integer(form.interval,1,999),weekdays:frequency==='weekly'?(series?weekdays.filter(day=>form[day]===true):[weekday(anchor)]):[]},schedule:{timezoneId:zone,anchorKind:kind,anchorLocal:anchor,dueOffsetMinutes:kind==='start'&&form['also-due']===true?integer(form.offset):null}});
}
export function previewNext(input:unknown){const value=object(input,['recurrence','afterUtc']);return preview(recurrence(value.recurrence),value.afterUtc);}
export function seriesModel(action:string,input:unknown,observedNow=new Date().toISOString()):unknown {
 if(action==='first'){const value=object(input,['recurrence','phaseId']);uuid(value.phaseId);const definition=recurrence(value.recurrence);return {recurrence:JSON.stringify(definition),...occurrenceValues(firstZoned(definition))};}
 if(action==='current'){current(object(input,['series','current']));return {};}
 if(action==='next'){
  const value=object(input,['series','current','phaseId']),{series,task}=current(value),rules=ruleSet(series.recurrence.schedule.timezoneId),nominal=resolveOccurrence(series.recurrence,occurrenceAt(series.recurrence,task.occurrenceKey!),rules),boundary=maxInstant(utcMicros(observedNow),utcMicros(task.updatedAt),anchorUtc(series.recurrence,nominal)),definition=series.pendingRecurrence??series.recurrence,next=firstAfterUtc(definition,boundary,rules);
  if(!series.pendingRecurrence&&next.occurrenceKey<=task.occurrenceKey!)return invalid();return {...occurrenceValues(next),...(series.pendingRecurrence?promoted(series,definition,phaseId(series,value.phaseId),next.occurrenceKey):{seriesValues:null})};
 }
 if(action==='resume'){
  const value=object(input,['series','phaseId']),series=seriesRecord(value.series);if(series.deletedAt===null)return invalid();const id=phaseId(series,value.phaseId),boundary=maxInstant(utcMicros(observedNow),utcMicros(series.updatedAt),utcMicros(series.deletedAt)),definition=series.pendingRecurrence??series.recurrence,next=firstAfterUtc(definition,boundary);return {...occurrenceValues(next),...promoted(series,definition,id,next.occurrenceKey)};
 }
 if(action==='edit-future'){
  const value=object(input,['series','current','recurrence','clearPending']),{series,task}=current(value);if(typeof value.clearPending!=='boolean'||(value.clearPending===true)===(value.recurrence!==null))return invalid();
  const next=value.clearPending?null:recurrence(value.recurrence),reset=next===null||JSON.stringify(next)===JSON.stringify(series.recurrence);
  if(next&&!reset&&next.schedule.timezoneId!==series.recurrence.schedule.timezoneId)return invalid();if(next)firstZoned(next);
  return {pendingRecurrence:reset?null:JSON.stringify(next),pendingAfterOccurrenceKey:reset?null:task.occurrenceKey};
 }
 if(action==='form-values'){const value=object(input,['series']);return formValues(seriesRecord(value.series));}
 if(action==='future-form'){const value=object(input,['series','form']),series=seriesRecord(value.series),form={...formValues(series),...object(value.form)};return fromForm(form,series);}
 if(action==='form')return fromForm(object(input));
 return invalid();
}
