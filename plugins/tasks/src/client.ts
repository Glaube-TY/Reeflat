import {newReeflatId,OperationError,type Invoke} from '@reeflat/contracts';
import {frameOffset,textBytes,textFrames} from '../../../apps/ui/text-frames';
import {taskRecord,validateTaskValues} from './model.ts';
import type {TaskQuery,TaskCollection} from './collections.ts';
import {createAssetClient,type AssetRuntime} from '../../../sdk/plugin/assets-client';
import {organizationDefaults} from './validation.ts';
import type {NotificationConflicts} from '../../../sdk/plugin';
export type TaskRow=ReturnType<typeof taskRecord>;
export interface TaskWindow {items:TaskRow[];nextCursor:string|null;previousCursor?:string|null}
export interface TaskPage extends TaskWindow {totalCount:number}
export type TaskBatchRow=Pick<TaskRow,'taskId'|'revision'|'seriesId'|'parentId'>;
export function batchOrder<T extends TaskBatchRow>(rows:T[],action:string){
 const byId=new Map(rows.map(row=>[row.taskId,row]));
 if(byId.size!==rows.length||!rows.length||rows.some(row=>!!row.seriesId))throw new OperationError('invalid_argument');
 if(action==='update')return rows;
 const seen=new Set<string>(),ordered:T[]=[];
 for(const row of rows){
  let current:T|undefined=row;
  const chain:T[]=[];
  while(current&&!seen.has(current.taskId)){
   seen.add(current.taskId);chain.push(current);
   current=current.parentId?byId.get(current.parentId):undefined;
  }
  ordered.push(...chain.reverse());
 }
 return action==='delete'?ordered.reverse():ordered;
}
export interface Organization {name:string;color?:string;sortKey:number;favorite?:boolean;archived?:boolean;projectId?:string;sectionId?:string;tagId?:string;attached?:boolean;viewId?:string;query?:string;revision:number;deletedAt:string|null}
export type OrganizationKind='project'|'section'|'tag'|'saved-view';
export interface Activity {activityId:string;taskId:string;kind:string;before:string|null;after:string;undoOf:string|null;createdAt:string;revision:number}
export interface TaskPreferences {value:{collection?:TaskCollection};state:string}
export interface Reminder {reminderId:string;revision:number;anchorKind:'start'|'due';offsetSecondsBefore:number;enabled:boolean;deletedAt:string|null}
export type ReminderOwner={ownerKind:'task'|'series';ownerId:string};
export const object=(value:unknown):value is Record<string,unknown>=>!!value&&typeof value==='object'&&!Array.isArray(value);
const failure=()=>{throw new OperationError('plugin_outcome_unknown');};
const known=(error:unknown)=>error instanceof OperationError&&['invalid_argument','not_found','conflict','forbidden','body_too_large','plugin_storage_quota_exceeded','external_change','protected_input_quota_exceeded','grant_limit'].includes(error.code);
export const isTaskRow=(value:unknown):value is TaskRow=>object(value)&&typeof value.taskId==='string'&&typeof value.title==='string'&&typeof value.statusKey==='string'&&typeof value.revision==='number';
export function taskValues(row:TaskRow){const {title,statusKey,priorityKey,startAt,dueAt,sortKey,projectId,sectionId,parentId,tagIds,planDay,deferUntil,someday}=row;return {title,statusKey,priorityKey,startAt,dueAt,sortKey,projectId,sectionId,parentId,tagIds,planDay,deferUntil,someday};}
export function decodeTaskWindow(value:unknown):TaskWindow {
 const valid=(cursor:unknown)=>cursor===null||typeof cursor==='string'&&cursor.length>0&&cursor.length<=4096;
 if(!object(value)||!Array.isArray(value.items)||value.items.length>5||!valid(value.nextCursor)||value.previousCursor!==undefined&&!valid(value.previousCursor))throw new OperationError('capability_unavailable');
 const rows=value.items.map(taskRecord);if(new Set(rows.map(row=>row.taskId)).size!==rows.length)throw new OperationError('capability_unavailable');
 return {items:rows,nextCursor:value.nextCursor as string|null,previousCursor:value.previousCursor as string|null|undefined};
}
export function decodeTaskPage(value:unknown):TaskPage {
 if(!object(value)||!Number.isSafeInteger(value.totalCount)||Number(value.totalCount)<0)throw new OperationError('capability_unavailable');
 return {...decodeTaskWindow(value),totalCount:Number(value.totalCount)};
}
type Pending={requestId:string;verify:(result:unknown)=>void;finish:()=>Promise<unknown>};
export function createTasksClient(invoke:Invoke,runtime?:AssetRuntime){
 const allocateId=runtime?.allocateId??newReeflatId;
 let calls:Promise<unknown>=Promise.resolve();
 const call=<T>(operation:string,input:unknown={},signal?:AbortSignal):Promise<T>=>{const next=calls.then(()=>{if(signal?.aborted)throw Error('cancelled');return invoke(operation,input) as Promise<T>;});calls=next.catch(()=>{});return next;};
 let pending:Pending|null=null,flight:Promise<unknown>|null=null;
 let bodyPending:{taskId:string;fileId:string;requestId:string;text:string;revision:number;commitSent:boolean}|null=null,bodyFlight:Promise<unknown>|null=null;
 async function consume(result:unknown){
  const original=pending!;original.verify(result);const value=await original.finish();
  await call('forget-write',{requestId:original.requestId});pending=null;return value;
 }
 async function write<T>(operation:string,input:Record<string,unknown>,verify:(value:unknown)=>void,finish:()=>Promise<T>):Promise<T>{
  if(pending||flight||bodyPending||bodyFlight)throw new OperationError('conflict');
  pending={requestId:String(input.requestId),verify,finish};
  const work=(async()=>{
   try{return await consume(await call(operation,input)) as T;}
   catch(error){
    if(known(error)){
     try{const outcome=await call<Record<string,unknown>|null>('outcome',{requestId:input.requestId});
      if(outcome===null)pending=null;
      else if(outcome.outcome==='rejected'){await call('forget-write',{requestId:input.requestId});pending=null;}
     }catch{}
    }
    throw error;
   }
  })();flight=work;try{return await work;}finally{flight=null;}
 }
 const ack=(key:string,id:string,revision:number)=>(value:unknown)=>{if(object(value)&&Array.isArray(value.records))value=value.records.find(row=>object(row)&&row[key]===id);if(!object(value)||value[key]!==id||value.revision!==revision)failure();};
 const read=async(taskId:string,includeDeleted=false)=>taskRecord(await call('read',{taskId,includeDeleted}));
 const organization=(kind:OrganizationKind,cursor?:string,query='',projectId?:string,archived=false,taskId?:string)=>call<{items:Organization[];nextCursor:string|null;totalCount:number}>('organization-list',{kind,query,archived,...(cursor?{cursor}:{}),...(projectId?{projectId}:{}),...(taskId?{taskId}:{})});
 const history=(taskId:string,cursor?:string)=>call<{items:Activity[];nextCursor:string|null}>('task-history',{taskId,...(cursor?{cursor}:{})});
 async function readBody(operation:'body-read'|'body-pending-read',input:Record<string,unknown>){
  let offset=0,revision:number|undefined,fileId:string|null=null,versionId:string|undefined;
  const chunks:string[]=[];
  for(;;){
   const part=await call<{fileId:string|null;revision:number;versionId?:string;text:string;nextOffset:number|string|null}>(operation,{...input,offset,...(operation==='body-read'&&revision!==undefined?{revision}:{})});
   if(typeof part.text!=='string'||part.text.length>8192||chunks.length&&(part.revision!==revision||part.fileId!==fileId||part.versionId!==versionId))failure();
   revision=part.revision;fileId=part.fileId;versionId=part.versionId;chunks.push(part.text);
   if(part.nextOffset===null)return {text:chunks.join(''),revision,fileId};
   const next=frameOffset(part.nextOffset);
   if(next<=offset||next-offset!==textBytes(part.text))failure();
   offset=next;
  }
 }
 const body=(taskId:string)=>readBody('body-read',{taskId});
 async function continueBody(){
  const original=bodyPending!;let state=await call<any>('body-state',{requestId:original.requestId});
  if(state.status==='uploading'&&!original.commitSent){
   if(!state.ready)for(const frame of textFrames(original.text,frameOffset(state.receivedBytes))){
    if(state.ready)failure();
    state=await call('body-append',{requestId:original.requestId,revision:state.revision,offset:frame.offset,text:frame.text});
    if(frameOffset(state.receivedBytes)!==frame.end)failure();
   }
   if(!state.ready)failure();
   original.commitSent=true;
   state=await call('body-commit',{taskId:original.taskId,requestId:original.requestId,revision:state.revision});
  }
  if(state.status==='superseded'){bodyPending=null;return {...await body(original.taskId),superseded:true};}
  if(state.status!=='committed'||state.fileId!==original.fileId)failure();const saved=await body(original.taskId);bodyPending=null;return saved.fileId===original.fileId&&saved.text===original.text&&saved.revision===state.revision?saved:{...saved,superseded:true};
 }
 const assets=createAssetClient(call,runtime);
 async function save(row:TaskRow,patch:Partial<ReturnType<typeof taskValues>>){
  const values=validateTaskValues({...taskValues(row),...patch}),requestId=await allocateId();
  return write('update',{taskId:row.taskId,requestId,expectedRevision:row.revision,values},ack('taskId',row.taskId,row.revision+1),()=>read(row.taskId));
 }
 return {
  page:async(input:TaskQuery)=>decodeTaskPage(await call('query',input)),read,save,organization,history,assets,body,openLink:(uri:string)=>call('open-link',{uri}),
  window:async(input:TaskQuery,signal:AbortSignal)=>decodeTaskWindow(await call('query',{...input,window:true},signal)),
  tags:(taskId:string,cursor?:string,tagId?:string)=>call<{items:string[];nextCursor:string|null}>('task-tags',{taskId,...cursor?{cursor}:{},...tagId?{tagId}:{}}),
  async changeTag(row:TaskRow,tagId:string,attached:boolean){
   const requestId=await allocateId();
   return write('change-tag',{requestId,taskId:row.taskId,expectedRevision:row.revision,tagId,attached},value=>{
    if(!object(value)||value.requestId!==requestId||!Array.isArray(value.records)||!value.records.some(a=>object(a)&&a.taskId===row.taskId))failure();
   },()=>read(row.taskId));
  },
  async recoverBody(taskId:string){
   const ids=await call<string[]>('pending-files');if(!Array.isArray(ids)||ids.length>128)failure();
   for(const requestId of ids){const state=await call<any>('body-state',{requestId});if(state.path!=='docs/'+taskId+'.md'||state.status==='committed')continue;
    const {text}=await readBody('body-pending-read',{requestId,...(state.status==='uploading'?{revision:state.revision}:{})});
    bodyPending={taskId,fileId:state.fileId,requestId,text,revision:state.expectedRevision,commitSent:state.status!=='uploading'};
    return {fileId:state.fileId as string,revision:state.expectedRevision as number,text};
   }return null;
  },
  async saveBody(taskId:string,previous:{revision:number;fileId:string|null},text:string){if(pending||flight||bodyPending||bodyFlight)throw new OperationError('conflict');const totalBytes=textBytes(text);const work=(async()=>{
   const original={taskId,fileId:previous.fileId??await allocateId(),requestId:await allocateId(),revision:previous.revision,text,commitSent:false};bodyPending=original;
   try{await call('body-begin',{taskId,fileId:original.fileId,requestId:original.requestId,expectedRevision:previous.revision,totalBytes});return await continueBody();}catch(error){if(known(error)){const state=await call<any>('body-state',{requestId:original.requestId}).catch(()=>null);if(state?.status==='superseded'){bodyPending=null;return {...await body(taskId),superseded:true};}if(!original.commitSent&&(!state||state.status==='unknown'&&!state.fileId))bodyPending=null;}throw error;}})();bodyFlight=work;try{return await work;}finally{bodyFlight=null;}},
  async writeOrganization(kind:OrganizationKind,row:Organization|null,values:Record<string,unknown>,action='update'){
   const entityId=row?.[kind==='saved-view'?'viewId':kind==='section'?'sectionId':kind==='tag'?'tagId':'projectId']??await allocateId(),requestId=await allocateId();
   return write('write-organization',{kind,entityId,requestId,expectedRevision:row?.revision??0,action:row?action:'create',values},value=>{if(!object(value)||value.requestId!==requestId||!Array.isArray(value.records)||!value.records.some(a=>object(a)&&Object.values(a).includes(entityId)))failure();},async()=>entityId);
  },
  async batch(rows:TaskBatchRow[],values:Partial<ReturnType<typeof taskValues>>,action='update',progress?:(ids:string[])=>void,current=()=>true){
   const ordered=batchOrder(rows,action);
   let offset=0;
   while(offset<ordered.length){
    if(!current())return false;
    const frame=ordered.slice(offset,offset+4);
    const requestId=await allocateId(),items=frame.map(row=>({taskId:row.taskId,expectedRevision:row.revision,action,...(action==='delete'?{}:{values})}));
    if(!current())return false;
    await write('batch',{requestId,items},value=>{
     if(!object(value)||value.requestId!==requestId||!Array.isArray(value.records)||frame.some(row=>!(value.records as unknown[]).some(a=>object(a)&&a.taskId===row.taskId&&(a.revision===row.revision+1||a.revision===row.revision))))failure();
    },async()=>{progress?.(frame.map(item=>item.taskId));});
    offset+=frame.length;
   }
   return true;
  },
  async reorder(first:TaskRow,second:TaskRow){

   if(first.sortKey===second.sortKey)throw new OperationError('task_order_conflict');
   const requestId=await allocateId(),left=second.sortKey,right=first.sortKey;return write('batch',{requestId,items:[{taskId:first.taskId,expectedRevision:first.revision,action:'update',values:{sortKey:left}},{taskId:second.taskId,expectedRevision:second.revision,action:'update',values:{sortKey:right}}]},value=>{if(!object(value)||value.requestId!==requestId)failure();},async()=>read(first.taskId));},
  subtasks:async(taskId:string,cursor?:string,completed=false)=>decodeTaskPage(await call('subtasks',{taskId,completed,...(cursor?{cursor}:{})})),
  async undo(event:Activity){const requestId=await allocateId();return write('undo',{activityId:event.activityId,requestId},value=>{if(!object(value)||value.requestId!==requestId)failure();},()=>read(event.taskId,true));},
  preferences:()=>call<TaskPreferences>('preferences'),
  setPreferences:(value:TaskPreferences['value'],state:string)=>call<TaskPreferences>('set-preferences',{value,state}),
  command:(operation:string,id?:string)=>call(operation,id===undefined?{}:{id}),
  async create(title:string,startAt:string|null=null,organization:Partial<Pick<TaskRow,'projectId'|'sectionId'|'parentId'|'tagIds'|'planDay'|'deferUntil'|'someday'|'priorityKey'|'statusKey'>>={}){
   const taskId=await allocateId(),requestId=await allocateId(),values=validateTaskValues({title,statusKey:'open',priorityKey:null,startAt,dueAt:null,sortKey:Date.now(),...organizationDefaults,...organization});
   return write('create',{taskId,requestId,values},ack('taskId',taskId,1),()=>read(taskId));
  },
  async complete(row:TaskRow){
   if(!row.seriesId)return save(row,{statusKey:row.statusKey==='completed'?'open':'completed'});
   if(row.statusKey!=='open')throw new OperationError('conflict');
   const series=await call<{revision:number}>('read-series',{seriesId:row.seriesId});
   const requestId=await allocateId(),nextTaskId=await allocateId(),nextPhaseId=await allocateId();
   return write('advance-series',{taskId:row.taskId,expectedRevision:row.revision,expectedSeriesRevision:series.revision,requestId,nextTaskId,nextPhaseId,statusKey:'completed'},value=>{
    if(!object(value)||value.requestId!==requestId||!Array.isArray(value.records)||!value.records.some(a=>object(a)&&a.taskId===row.taskId&&a.revision===row.revision+1)||!value.records.some(a=>object(a)&&a.taskId===nextTaskId&&a.revision===1))failure();
   },()=>read(row.taskId));
  },
  reminderConflicts:(fireAt:string,id?:string)=>call<NotificationConflicts>('reminder-conflicts',{fireAt,...(id?{excludeProvider:'tasks',excludeNotificationId:id}:{})}),
  reminders:async(owner:ReminderOwner,cursor?:string)=>{
   const page=await call<{items:Reminder[];nextCursor:string|null}>('list-reminders',{...owner,limit:5,...(cursor?{cursor}:{})});
   if(!Array.isArray(page.items)||page.items.length>5||page.items.some(row=>!row.reminderId||!Number.isSafeInteger(row.revision)||!['start','due'].includes(row.anchorKind)||!Number.isSafeInteger(row.offsetSecondsBefore)||typeof row.enabled!=='boolean'))throw new OperationError('capability_unavailable');
   return page;
  },
  async saveReminder(owner:ReminderOwner,row:Reminder|null,values:{anchorKind:'start'|'due';offsetSecondsBefore:number;enabled:boolean}|null){
   const reminderId=row?.reminderId??await allocateId(),requestId=await allocateId(),revision=row?.revision??0;
   const action=values===null?'delete':row?'update':'create';
   values=values===null?null:{anchorKind:values.anchorKind,offsetSecondsBefore:values.offsetSecondsBefore,enabled:values.enabled};
   return write('write-reminder',{...owner,reminderId,requestId,expectedRevision:revision,action,...(values===null?{}:{values})},ack('reminderId',reminderId,revision+1),()=>call<Reminder>('read-reminder',{ownerKind:owner.ownerKind,reminderId,includeDeleted:true}));
  },
  async reconcile(){
   if(bodyFlight)await bodyFlight.catch(()=>{});if(bodyPending)return continueBody();if(flight)await flight.catch(()=>{});if(!pending)return null;
   const outcome=await call<Record<string,unknown>|null>('outcome',{requestId:pending.requestId});
   if(!outcome||outcome.outcome==='unknown')throw new OperationError('plugin_outcome_unknown');
   if(outcome.outcome==='rejected'){const code=String(outcome.error??'conflict');await call('forget-write',{requestId:pending.requestId});pending=null;throw new OperationError(code);}
   let result=outcome.result;
   if(outcome.operation==='commit'){
    const mutations=outcome.mutations as {typeKey:string;entityId:string}[],revisions=result as number[];
    if(!Array.isArray(mutations)||!Array.isArray(revisions)||mutations.length!==revisions.length)failure();
    result={requestId:pending.requestId,records:mutations.map((mutation,index)=>({[mutation.typeKey==='series'?'seriesId':mutation.typeKey==='phase'?'phaseId':mutation.typeKey==='saved-view'?'viewId':mutation.typeKey==='tag-page'?'pageId':mutation.typeKey==='source-reference'?'relationId':mutation.typeKey+'Id']:mutation.entityId,revision:revisions[index]}))};
   }
   return consume(result);
  },
  get uncertain(){return pending!==null||bodyPending!==null;},
  async settled(){await flight?.catch(()=>{});await bodyFlight?.catch(()=>{});return pending===null&&bodyPending===null;},
 };
}
export type TasksClient=ReturnType<typeof createTasksClient>;
