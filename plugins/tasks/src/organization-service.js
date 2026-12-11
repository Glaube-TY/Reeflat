import {getRecord,listRecords,commitRecords,newId,rejectOperation,recordWriteOutcome} from '@reeflat/plugin';
import {validateTaskValues,organizationDefaults,taskTags,uuid,title,integer,text,invalid} from './validation.ts';
const eq=(field,value)=>({field,op:'eq',value});
export const organizationTypes=['project','section','tag','saved-view'];
export const writableTask=task=>Object.fromEntries(['title','statusKey','priorityKey','startAt','dueAt','sortKey',...Object.keys(organizationDefaults)].map(key=>[key,task[key]]));
export const taskSystem=(fields,before=null)=>({...fields,priorityOrder:({high:0,medium:1,low:2}[fields.priorityKey]??3),completedAt:fields.statusKey==='completed'?(before?.statusKey==='completed'?before.completedAt:new Date(Math.floor(Date.now()/1000)*1000).toISOString()):null});
export async function requireRecord(type,id,deleted=false){const row=await getRecord(type,uuid(id),{includeDeleted:deleted});if(!row)rejectOperation('not_found');return row;}
export async function taskDependencies(id,fields,planned=new Map(),previous=null){
 const checks=new Map(),check=(type,row)=>checks.set(row[type==='task'?'taskId':type+'Id'],{operation:'check',typeKey:type,entityId:row[type==='task'?'taskId':type+'Id'],expectedRevision:row.revision,values:{}});
 if(fields.sectionId&&!fields.projectId)rejectOperation('invalid_argument');
 if(fields.projectId&&(!previous||previous.projectId!==fields.projectId)){const row=await requireRecord('project',fields.projectId);if(row.archived)rejectOperation('conflict');check('project',row);}
 if(fields.sectionId&&(!previous||previous.sectionId!==fields.sectionId||previous.projectId!==fields.projectId)){const row=await requireRecord('section',fields.sectionId);if(row.projectId!==fields.projectId)rejectOperation('invalid_argument');check('section',row);}
 for(const tagId of taskTags(fields.tagIds))if(!previous||!taskTags(previous.tagIds).includes(tagId))check('tag',await requireRecord('tag',tagId));
 if(previous&&previous.parentId===fields.parentId)return [...checks.values()];
 const seen=new Set([id]);let parent=fields.parentId;
 for(let depth=0;parent;depth++){if(depth>=16||seen.has(parent))rejectOperation('invalid_argument');seen.add(parent);const row=planned.get(parent)??await requireRecord('task',parent);if(row.deletedAt||row.statusKey==='skipped')rejectOperation('conflict');if(!planned.has(parent))check('task',row);parent=row.parentId;}
 return [...checks.values()];
}
export async function taskCommit(requestId,mutations,before=new Map(),undoOf=null){
 if(await recordWriteOutcome(requestId))rejectOperation('plugin_outcome_unknown');
 const history=[];
 for(const mutation of mutations){if(mutation.typeKey!=='task'||mutation.operation==='check'||mutation.operation==='update'&&!Object.keys(mutation.values).length)continue;const previous=before.get(mutation.entityId)??null;const changed=Object.fromEntries(Object.entries(mutation.values).filter(([key,value])=>previous?.[key]!==value));const next={...previous,...mutation.values,taskId:mutation.entityId,revision:mutation.expectedRevision+1,deletedAt:mutation.operation==='delete'?'deleted':mutation.operation==='restore'?null:previous?.deletedAt??null};
 history.push({operation:'create',typeKey:'activity',entityId:await newId(),expectedRevision:0,values:{taskId:mutation.entityId,kind:undoOf?'undo':previous?.seriesId||mutation.values.seriesId||mutation.operation==='update'&&Object.hasOwn(mutation.values,'seriesId')?'recurrence':mutation.operation,before:previous?JSON.stringify({values:Object.fromEntries(Object.keys(changed).filter(key=>Object.hasOwn(writableTask(previous),key)).map(key=>[key,previous[key]])),completedAt:previous.completedAt,revision:previous.revision,deleted:previous.deletedAt!==null}):null,after:JSON.stringify({revision:next.revision,deleted:next.deletedAt!==null,values:changed}),undoOf}});}
 const touched=new Set(mutations.filter(m=>m.operation!=='check').map(m=>m.entityId)),seen=new Set();mutations=mutations.filter(m=>{if(m.operation==='check'&&touched.has(m.entityId))return false;if(seen.has(m.entityId)){if(m.operation==='check')return false;rejectOperation('invalid_argument');}seen.add(m.entityId);return true;});
 // Touch relationship dependencies so concurrent deletes and ancestor moves fail CAS.
 mutations=mutations.map(m=>m.operation==='check'&&m.typeKey!=='series'?{...m,operation:'update'}:m);
 if(mutations.length+history.length>32)rejectOperation('body_too_large');
 const records=await commitRecords({requestId,mutations:[...mutations,...history]});return records.slice(0,mutations.length);
}
export function registerOrganization(register,{query}){
 register('organization-list',async({kind,cursor,query:needle='',projectId,archived=false,deleted=false})=>{if(!organizationTypes.includes(kind)||typeof needle!=='string'||needle.length>128||typeof deleted!=='boolean')invalid();const filters=[];if(needle)filters.push({field:'name',op:'contains',value:needle});if(kind==='project')filters.push(eq('archived',archived));if(kind==='section'&&projectId)filters.push(eq('projectId',uuid(projectId)));return listRecords(kind,{limit:20,orderBy:'sortKey',deleted,filters,...(cursor?{cursor}:{})});});
 register('write-organization',async({kind,entityId,requestId,expectedRevision,action,values})=>{
  if(await recordWriteOutcome(requestId))rejectOperation('plugin_outcome_unknown');if(!organizationTypes.includes(kind)||!['create','update','delete','restore'].includes(action))invalid();uuid(entityId);integer(expectedRevision);let dependency=null,previous=action==='create'?null:await requireRecord(kind,entityId,true),fields=values??{};
  if(action==='create'||action==='update'||action==='restore'){
   fields={...(previous?Object.fromEntries(Object.keys(previous).filter(key=>!['revision','createdAt','updatedAt','deletedAt',kind==='saved-view'?'viewId':kind+'Id'].includes(key)).map(key=>[key,previous[key]])):{}),...fields};
   const allowed=kind==='project'?['name','color','sortKey','favorite','archived']:kind==='section'?['name','projectId','sortKey']:kind==='tag'?['name','color','sortKey']:['name','query','sortKey'];
   if(Object.keys(fields).some(key=>!allowed.includes(key)))invalid();fields.name=title(fields.name);if(fields.name.length>128)invalid();fields.sortKey=integer(fields.sortKey);if('color'in fields&&!/^(?:|#[0-9a-fA-F]{6})$/.test(text(fields.color)))invalid();if(kind==='project'&&(typeof fields.favorite!=='boolean'||typeof fields.archived!=='boolean'))invalid();
   if(kind==='section')dependency=await requireRecord('project',fields.projectId);if(kind==='saved-view'){let parsed;try{parsed=JSON.parse(text(fields.query));}catch{invalid();}query(parsed);if(fields.query.length>2048)invalid();}
  }else if(Object.keys(fields).length)invalid();
  if(action==='delete'){const field=kind==='project'?'projectId':kind==='section'?'sectionId':null;if(field&&((await listRecords('task',{limit:1,filters:[eq(field,entityId)]})).totalCount||(await listRecords('task',{limit:1,deleted:true,filters:[eq(field,entityId)]})).totalCount))rejectOperation('conflict');if(kind==='project'&&(await listRecords('section',{limit:1,filters:[eq('projectId',entityId)]})).totalCount)rejectOperation('conflict');if(kind==='tag'&&((await listRecords('task',{limit:1,filters:[{field:'tagIds',op:'contains',value:entityId}]})).totalCount||(await listRecords('task',{limit:1,deleted:true,filters:[{field:'tagIds',op:'contains',value:entityId}]})).totalCount))rejectOperation('conflict');}
  const records=await commitRecords({requestId,mutations:[...(dependency?[{operation:'update',typeKey:'project',entityId:dependency.projectId,expectedRevision:dependency.revision,values:{}}]:[]),{operation:action,typeKey:kind,entityId,expectedRevision,values:action==='delete'?{}:fields}]});return {requestId,records};
 });
 register('subtasks',async({taskId,cursor,completed=false})=>{await requireRecord('task',taskId);return listRecords('task',{limit:5,orderBy:'sortKey',filters:[eq('parentId',taskId),...(completed?[eq('statusKey','completed')]:[])],...(cursor?{cursor}:{})});});
 register('task-history',async({taskId,cursor})=>{await requireRecord('task',taskId,true);return listRecords('activity',{limit:2,descending:true,filters:[eq('taskId',taskId)],...(cursor?{cursor}:{})});});
 register('batch',async({requestId,items})=>{
  if(!Array.isArray(items)||!items.length||items.length>8||new Set(items.map(i=>i.taskId)).size!==items.length)invalid();const before=new Map(),planned=new Map(),mutations=[],checks=[];
  for(const item of items){const row=await requireRecord('task',item.taskId,true);if(row.revision!==item.expectedRevision||row.seriesId||!['update','delete','restore'].includes(item.action))rejectOperation('conflict');if(item.action==='delete'&&row.deletedAt||item.action!=='restore'&&row.deletedAt)rejectOperation('conflict');const fields=taskSystem(validateTaskValues({...writableTask(row),...(item.values??{})}),row);before.set(row.taskId,row);planned.set(row.taskId,{...row,...fields,deletedAt:item.action==='delete'?'deleted':null});mutations.push({operation:item.action,typeKey:'task',entityId:row.taskId,expectedRevision:row.revision,values:item.action==='delete'?{}:Object.fromEntries(Object.entries(fields).filter(([key,value])=>row[key]!==value))});}
  for(const row of planned.values()){if(!row.deletedAt)checks.push(...await taskDependencies(row.taskId,row,planned,before.get(row.taskId)?.deletedAt?null:before.get(row.taskId)));else if((await listRecords('task',{limit:1,filters:[eq('parentId',row.taskId)]})).totalCount!==[...planned.values()].filter(child=>child.parentId===row.taskId&&child.deletedAt&&!before.get(child.taskId)?.deletedAt).length)rejectOperation('conflict');}
  return {requestId,records:await taskCommit(requestId,[...checks,...mutations],before)};
 });
 register('undo',async({activityId,requestId})=>{
  const event=await requireRecord('activity',activityId),after=JSON.parse(event.after),before=event.before?JSON.parse(event.before):null,row=await requireRecord('task',event.taskId,true);if(['undo','recurrence'].includes(event.kind)||row.seriesId||row.revision!==after.revision||Boolean(row.deletedAt)!==after.deleted||(await listRecords('activity',{limit:1,filters:[eq('undoOf',activityId)]})).totalCount)rejectOperation('conflict');
  const operation=before===null?'delete':before.deleted?'delete':row.deletedAt?'restore':'update',fields=before?taskSystem(validateTaskValues({...writableTask(row),...before.values}),{...row,statusKey:before.values.statusKey??row.statusKey,completedAt:before.completedAt}):{},checks=operation==='delete'?[]:await taskDependencies(row.taskId,fields);
  if(operation==='delete'&&(await listRecords('task',{limit:1,filters:[eq('parentId',row.taskId)]})).totalCount)rejectOperation('conflict');
  return {requestId,records:await taskCommit(requestId,[...checks,{operation,typeKey:'task',entityId:row.taskId,expectedRevision:row.revision,values:operation==='delete'?{}:fields}],new Map([[row.taskId,row]]),activityId)};
 });
}
