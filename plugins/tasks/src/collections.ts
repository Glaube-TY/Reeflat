import {invalid,object,text,utc,utcMicros,uuid,calendarDay} from './validation.ts';
export type TaskCollection='inbox'|'today'|'plan'|'upcoming'|'all'|'completed'|'someday'|'deferred'|'trash';
export const taskCollections:TaskCollection[]=['inbox','today','plan','upcoming','all','completed','someday','deferred','trash'];
export type TaskSort='created'|'manual'|'title'|'due'|'priority'|'completed';
export interface TaskQuery {collection:TaskCollection;query?:string;from?:string;until?:string;day?:string;cursor?:string;around?:string;window?:boolean;limit?:number;projectId?:string|null;sectionId?:string|null;parentId?:string|null;tagId?:string;priority?:string|null;status?:string;dueFrom?:string;dueUntil?:string;sort?:TaskSort;descending?:boolean;viewId?:string;asOf?:string;group?:'project'|'section'|'priority'|'date'}
export function tagRelation(tagId:unknown){return {typeKey:"tag-page",owner:"bucket",until:"until",prefix:37,field:"members",source:"tagIds",value:uuid(tagId)};}
type Predicate={field:string;op:'eq'|'ne'|'gte'|'lt'|'contains';value:string|number|boolean|null};
export function taskQuery(input:unknown){
 const value=object(input);if(Object.keys(value).some(key=>!['collection','query','from','until','day','cursor','around','window','limit','projectId','sectionId','parentId','tagId','priority','status','dueFrom','dueUntil','sort','descending','viewId','group','asOf'].includes(key))||!taskCollections.includes(value.collection as TaskCollection))return invalid();
 if(value.window!==undefined&&typeof value.window!=='boolean'||value.around!==undefined&&(!value.window||value.cursor!==undefined))return invalid();
 const collection=value.collection as TaskCollection,query=value.query===undefined?'':text(value.query).trim(),limit=value.limit??5;
 if(!Number.isSafeInteger(limit)||Number(limit)<1||Number(limit)>5||query.length>512||value.descending!==undefined&&typeof value.descending!=='boolean')return invalid();
 const filters:Predicate[]=[],anyFilters:Predicate[][]=[];
 if(query)filters.push({field:'title',op:'contains',value:query});
 if(collection==='completed')filters.push({field:'statusKey',op:'eq',value:'completed'});
 else if(!['all','trash'].includes(collection))filters.push({field:'statusKey',op:'eq',value:'open'});
 if(collection==='inbox')filters.push({field:'projectId',op:'eq',value:null});
 if(collection==='someday')filters.push({field:'someday',op:'eq',value:true});
 if(collection==='deferred'){filters.push({field:'deferUntil',op:'gte',value:utc(value.from)});}
 if(collection==='plan'){const day=calendarDay(value.day);if(!day)invalid();filters.push({field:'planDay',op:'eq',value:day});}
 if(collection==='today'||collection==='upcoming'){
  const from=utc(value.from),until=utc(value.until),span=utcMicros(until)-utcMicros(from);if(span<=0n||span>32n*86400000000n)invalid();
  filters.push({field:'someday',op:'eq',value:false});
  for(const field of ['startAt','dueAt'])anyFilters.push([...(collection==='upcoming'?[{field,op:'gte' as const,value:from}]:[]),{field,op:'lt',value:until}]);
  if(collection==='today'){const day=calendarDay(value.day);if(!day)invalid();anyFilters.push([{field:'planDay',op:'eq',value:day}]);}
 }
 for(const field of ['projectId','sectionId','parentId'] as const)if(Object.hasOwn(value,field))filters.push({field,op:'eq',value:value[field]===null?null:uuid(value[field])});
 const relation=value.tagId===undefined?{}:{related:tagRelation(value.tagId)};
 if(value.priority!==undefined)filters.push({field:'priorityKey',op:'eq',value:value.priority===null?null:text(value.priority)});
 if(value.status!==undefined)filters.push({field:'statusKey',op:'eq',value:text(value.status)});
 if(value.dueFrom!==undefined)filters.push({field:'dueAt',op:'gte',value:utc(value.dueFrom)});
 if(value.dueUntil!==undefined)filters.push({field:'dueAt',op:'lt',value:utc(value.dueUntil)});
 if(collection==='today'||collection==='upcoming'){const variants=anyFilters.splice(0);for(const part of variants){anyFilters.push([...part,{field:'deferUntil',op:'eq',value:null}],[...part,{field:'deferUntil',op:'lt',value:utc(value.asOf??value.from)}]);}}
 if(filters.length+anyFilters.flat().length>32)invalid();
 if(value.cursor!==undefined&&(typeof value.cursor!=='string'||!value.cursor||value.cursor.length>4096))invalid();
 const order=value.group?({project:'projectId',section:'sectionId',priority:'priorityOrder',date:'dueAt'}[text(value.group)]??invalid()):{created:'createdAt',manual:'sortKey',title:'title',due:'dueAt',priority:'priorityOrder',completed:'completedAt'}[text(value.sort??(collection==='completed'?'completed':'created'))];if(!order)invalid();
 return {limit:Number(limit),descending:value.group?false:value.descending??['created','completed'].includes(String(value.sort??(collection==='completed'?'completed':'created'))),orderBy:order,deleted:collection==='trash',filters,...relation,...(value.group?{grouped:true}:{}),...(value.window?{window:true}:{}),...(value.around===undefined?{}:{around:uuid(value.around)}),...(anyFilters.length?{anyFilters}:{}),...(value.cursor===undefined?{}:{cursor:value.cursor as string})};
}
export function localDay(now=new Date()){const pad=(n:number)=>String(n).padStart(2,'0');return now.getFullYear()+'-'+pad(now.getMonth()+1)+'-'+pad(now.getDate());}
export function taskDueState(dueAt:string|null,status:string,now=new Date()):'today'|'overdue'|undefined{
 if(!dueAt||status!=='open')return;
 const due=new Date(dueAt);if(!Number.isFinite(due.valueOf()))return;
 return due<=now?'overdue':localDay(due)===localDay(now)?'today':undefined;
}
export function collectionWindow(collection:TaskCollection,now=new Date()):Pick<TaskQuery,'from'|'until'|'day'|'asOf'>{
 if(collection==='plan')return {day:localDay(now)};if(collection==='deferred')return {from:new Date(Math.floor(now.valueOf()/1000)*1000).toISOString()};
 if(collection!=='today'&&collection!=='upcoming')return {};const start=collection==='today'?0:1,end=collection==='today'?1:8;
 return {asOf:new Date(Math.floor(now.valueOf()/1000)*1000).toISOString(),from:new Date(now.getFullYear(),now.getMonth(),now.getDate()+start).toISOString(),until:new Date(now.getFullYear(),now.getMonth(),now.getDate()+end).toISOString(),...(collection==='today'?{day:localDay(now)}:{})};
}
export function toLocalInput(value:string|null){
 if(!value)return '';const date=new Date(value),pad=(n:number)=>String(n).padStart(2,'0');
 return `${date.getFullYear()}-${pad(date.getMonth()+1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}
export function fromLocalInput(value:string):string|null {
 if(!value)return null;if(!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/.test(value))return invalid();
 const date=new Date(value);if(!Number.isFinite(date.valueOf())||toLocalInput(date.toISOString())!==value)return invalid();return date.toISOString();
}
