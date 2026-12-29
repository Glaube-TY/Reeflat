import {getRecord,listRecords,commitRecords,newId,rejectOperation,recordWriteOutcome} from '@reeflat/plugin';
import {validateTaskValues,organizationDefaults,taskTags,tagBucket,uuid,title,integer,text,invalid} from './validation.ts';
import {tagRelation} from './collections.ts';
const eq=(field,value)=>({field,op:'eq',value});
const tagRange=bucket=>[{field:'bucket',op:'gte',value:bucket.slice(0,37)},{field:'bucket',op:'lte',value:bucket},{field:'until',op:'gt',value:bucket}];
const tagPage=async(bucket,members,pageId)=>({operation:'create',typeKey:'tag-page',entityId:pageId??await newId(),expectedRevision:0,values:{bucket,until:bucket.slice(0,37)+'~',members,version:await newId()}});
export const organizationTypes=['project','section','tag','saved-view'];
export const writableTask=task=>Object.fromEntries(['title','statusKey','priorityKey','startAt','dueAt','sortKey',...Object.keys(organizationDefaults)].map(key=>[key,task[key]]));
export const taskSystem=(fields,before=null)=>({...fields,priorityOrder:({high:0,medium:1,low:2}[fields.priorityKey]??3),completedAt:fields.statusKey==='completed'?(before?.statusKey==='completed'?before.completedAt:new Date(Math.floor(Date.now()/1000)*1000).toISOString()):null});
export async function requireRecord(type,id,deleted=false){const row=await getRecord(type,uuid(id),{includeDeleted:deleted});if(!row)rejectOperation('not_found');return row;}
export async function taskDependencies(id,fields,planned=new Map(),previous=null){
 const checks=new Map(),check=(type,row)=>checks.set(row[type==='task'?'taskId':type+'Id'],{operation:'check',typeKey:type,entityId:row[type==='task'?'taskId':type+'Id'],expectedRevision:row.revision,values:{}});
 if(fields.sectionId&&!fields.projectId)rejectOperation('invalid_argument');
 if(fields.projectId&&(!previous||previous.projectId!==fields.projectId)){const row=await requireRecord('project',fields.projectId);if(row.archived)rejectOperation('conflict');check('project',row);}
 if(fields.sectionId&&(!previous||previous.sectionId!==fields.sectionId||previous.projectId!==fields.projectId)){const row=await requireRecord('section',fields.sectionId);if(row.projectId!==fields.projectId)rejectOperation('invalid_argument');check('section',row);}
 const priorTags=new Set(previous?taskTags(previous.tagIds):[]);
 for(const tagId of taskTags(fields.tagIds))if(!priorTags.has(tagId))check('tag',await requireRecord('tag',tagId));
 if(previous&&previous.parentId===fields.parentId)return [...checks.values()];
 const seen=new Set([id]);let parent=fields.parentId;
 for(let depth=0;parent;depth++){if(depth>=16||seen.has(parent))rejectOperation('invalid_argument');seen.add(parent);const row=planned.get(parent)??await requireRecord('task',parent);if(row.deletedAt||row.statusKey==='skipped')rejectOperation('conflict');if(!planned.has(parent))check('task',row);parent=row.parentId;}
 return [...checks.values()];
}
export async function taskCommit(requestId,mutations,before=new Map(),undoOf=null){
 if(await recordWriteOutcome(requestId))rejectOperation('plugin_outcome_unknown');
 const pages=[];
 for(const mutation of mutations){
  const tags=mutation.values.tagIds;
  if(mutation.typeKey!=='task'||!tags)continue;
  if(tagBucket(tags)){
   if(!undoOf&&mutation.operation!=='restore'&&before.get(mutation.entityId)?.tagIds!==tags&&!(mutation.operation==='create'&&mutation.values.seriesId))invalid();
   continue;
  }
  if(tags.length<=625)continue;
  const pageId=await newId(),bucket='@'+pageId;
  pages.push(await tagPage(bucket,tags,pageId));
  mutation.values={...mutation.values,tagIds:bucket};
 }
 mutations.push(...pages);
 const history=[];
 for(const mutation of mutations){if(mutation.typeKey!=='task'||mutation.operation==='check'||mutation.operation==='update'&&!Object.keys(mutation.values).length)continue;const previous=before.get(mutation.entityId)??null;const changed=Object.fromEntries(Object.entries(mutation.values).filter(([key,value])=>previous?.[key]!==value));const next={...previous,...mutation.values,taskId:mutation.entityId,revision:mutation.expectedRevision+1,deletedAt:mutation.operation==='delete'?'deleted':mutation.operation==='restore'?null:previous?.deletedAt??null};
 history.push({operation:'create',typeKey:'activity',entityId:await newId(),expectedRevision:0,values:{taskId:mutation.entityId,kind:undoOf?'undo':previous?.seriesId||mutation.values.seriesId||mutation.operation==='update'&&Object.hasOwn(mutation.values,'seriesId')?'recurrence':mutation.operation,before:previous?JSON.stringify({values:Object.fromEntries(Object.keys(changed).filter(key=>Object.hasOwn(writableTask(previous),key)).map(key=>[key,previous[key]])),completedAt:previous.completedAt,revision:previous.revision,deleted:previous.deletedAt!==null}):null,after:JSON.stringify({revision:next.revision,deleted:next.deletedAt!==null,values:changed}),undoOf}});}
 const touched=new Set(mutations.filter(m=>m.operation!=='check').map(m=>m.entityId)),seen=new Set();mutations=mutations.filter(m=>{if(m.operation==='check'&&touched.has(m.entityId))return false;if(seen.has(m.entityId)){if(m.operation==='check')return false;rejectOperation('invalid_argument');}seen.add(m.entityId);return true;});

 mutations=mutations.map(m=>m.operation==='check'&&m.typeKey!=='series'?{...m,operation:'update'}:m);
 if(mutations.length+history.length>32)rejectOperation('body_too_large');
 const records=await commitRecords({requestId,mutations:[...mutations,...history]});return records.slice(0,mutations.length);
}
export function registerOrganization(register,{query}){
 register('task-tags',async({taskId,cursor,tagId})=>{
  const row=await requireRecord('task',taskId,true),bucket=tagBucket(row.tagIds);
  if(tagId!==undefined)uuid(tagId);
  const selected=id=>tagId===undefined||tagId===id;
  if(!bucket){if(cursor)invalid();return {items:taskTags(row.tagIds).filter(selected),nextCursor:null};}
  const filters=tagRange(bucket);
  if(tagId)filters.push({field:'members',op:'contains',value:tagId});
  const page=await listRecords('tag-page',{orderBy:'bucket',filters,limit:1,window:true,...cursor?{cursor}:{}});
  return {items:page.items.flatMap(record=>taskTags(record.members)).filter(selected),nextCursor:page.nextCursor};
 });
 register('change-tag',async({taskId,requestId,expectedRevision,tagId,attached})=>{
  if(typeof attached!=='boolean')invalid();
  const row=await requireRecord('task',taskId),tag=await requireRecord('tag',tagId);
  if(row.revision!==expectedRevision||row.seriesId&&row.statusKey!=='open')rejectOperation('conflict');
  const bucket=tagBucket(row.tagIds),before=new Map([[taskId,row]]);
  const mutations=[{operation:'update',typeKey:'tag',entityId:tagId,expectedRevision:tag.revision,values:{}}];
  if(!bucket){
   const members=new Set(taskTags(row.tagIds));
   if(members.has(tagId)===attached)rejectOperation('conflict');
   if(attached)members.add(tagId);else members.delete(tagId);
   mutations.push({operation:'update',typeKey:'task',entityId:taskId,expectedRevision,values:{tagIds:JSON.stringify([...members].sort())}});
  }else{
   const anchor=await requireRecord('tag-page',bucket.slice(1,37));
   if(anchor.bucket!==bucket.slice(0,37))rejectOperation('conflict');
   const matches=await listRecords('tag-page',{limit:1,window:true,orderBy:'bucket',filters:[...tagRange(bucket),{field:'members',op:'contains',value:tagId}]});
   const stored=matches.items[0];
   if(Boolean(stored)===attached)rejectOperation('conflict');
   const control={operation:'update',typeKey:'tag-page',entityId:anchor.pageId,expectedRevision:anchor.revision,values:{version:await newId()}};
   mutations.push({operation:'update',typeKey:'task',entityId:taskId,expectedRevision,values:{}},control);
   const members=taskTags((stored??anchor).members);
   if(attached){
    if(anchor.bucket===bucket&&members.length<32)control.values.members=JSON.stringify([...members,tagId].sort());
    else mutations.push(await tagPage(bucket,JSON.stringify([tagId])));
   }else{
    const remaining=members.filter(id=>id!==tagId);
    const changed=stored.pageId===anchor.pageId?control:{operation:'update',typeKey:'tag-page',entityId:stored.pageId,expectedRevision:stored.revision,values:{}};
    if(stored.bucket!==bucket){
     changed.values.until=bucket;
     if(remaining.length)mutations.push(await tagPage(bucket,JSON.stringify(remaining)));
    }else if(remaining.length||changed===control)changed.values.members=JSON.stringify(remaining);
    else changed.operation='delete';
    if(changed!==control)mutations.push(changed);
   }
  }
  return {requestId,records:await taskCommit(requestId,mutations,before)};
 });
 register('organization-list',async({kind,cursor,query:needle='',projectId,archived=false,deleted=false,taskId})=>{
  if(!organizationTypes.includes(kind)||typeof needle!=='string'||needle.length>128||typeof deleted!=='boolean'||taskId!==undefined&&kind!=='tag')invalid();
  const filters=[];
  if(needle)filters.push({field:'name',op:'contains',value:needle});
  if(kind==='project')filters.push(eq('archived',archived));
  if(kind==='section'&&projectId)filters.push(eq('projectId',uuid(projectId)));
  const row=taskId===undefined?null:await requireRecord('task',taskId,true);
  const page=await listRecords(kind,{limit:row?8:20,orderBy:'sortKey',deleted,filters,...(cursor?{cursor}:{})});
  if(!row||!page.items.length)return page;
  const bucket=tagBucket(row.tagIds);
  const members=new Set(taskTags(row.tagIds));
  if(bucket){
   const anyFilters=page.items.map(tag=>[{field:'members',op:'contains',value:tag.tagId}]);
   const links=await listRecords('tag-page',{orderBy:'bucket',filters:tagRange(bucket),anyFilters,limit:page.items.length,window:true});
   if(links.nextCursor)rejectOperation('conflict');
   for(const link of links.items)for(const id of taskTags(link.members))members.add(id);
  }
  return {...page,items:page.items.map(tag=>({...tag,attached:members.has(tag.tagId)}))};
 });
 register('write-organization',async({kind,entityId,requestId,expectedRevision,action,values})=>{
  if(await recordWriteOutcome(requestId))rejectOperation('plugin_outcome_unknown');if(!organizationTypes.includes(kind)||!['create','update','delete','restore'].includes(action))invalid();uuid(entityId);integer(expectedRevision);let dependency=null,previous=action==='create'?null:await requireRecord(kind,entityId,true),fields=values??{};
  if(action==='create'||action==='update'||action==='restore'){
   fields={...(previous?Object.fromEntries(Object.keys(previous).filter(key=>!['revision','createdAt','updatedAt','deletedAt',kind==='saved-view'?'viewId':kind+'Id'].includes(key)).map(key=>[key,previous[key]])):{}),...fields};
   const allowed=kind==='project'?['name','color','sortKey','favorite','archived']:kind==='section'?['name','projectId','sortKey']:kind==='tag'?['name','color','sortKey']:['name','query','sortKey'];
   if(Object.keys(fields).some(key=>!allowed.includes(key)))invalid();fields.name=title(fields.name);if(fields.name.length>128)invalid();fields.sortKey=integer(fields.sortKey);if('color'in fields&&!/^(?:|#[0-9a-fA-F]{6})$/.test(text(fields.color)))invalid();if(kind==='project'&&(typeof fields.favorite!=='boolean'||typeof fields.archived!=='boolean'))invalid();
   if(kind==='section')dependency=await requireRecord('project',fields.projectId);if(kind==='saved-view'){let parsed;try{parsed=JSON.parse(text(fields.query));}catch{invalid();}query(parsed);if(fields.query.length>2048)invalid();}
  }else if(Object.keys(fields).length)invalid();
  if(action==='delete'){const field=kind==='project'?'projectId':kind==='section'?'sectionId':null;if(field&&((await listRecords('task',{limit:1,filters:[eq(field,entityId)]})).totalCount||(await listRecords('task',{limit:1,deleted:true,filters:[eq(field,entityId)]})).totalCount))rejectOperation('conflict');if(kind==='project'&&(await listRecords('section',{limit:1,filters:[eq('projectId',entityId)]})).totalCount)rejectOperation('conflict');if(kind==='tag'&&((await listRecords('task',{limit:1,related:tagRelation(entityId)})).totalCount||(await listRecords('task',{limit:1,deleted:true,related:tagRelation(entityId)})).totalCount))rejectOperation('conflict');}
  const records=await commitRecords({requestId,mutations:[...(dependency?[{operation:'update',typeKey:'project',entityId:dependency.projectId,expectedRevision:dependency.revision,values:{}}]:[]),{operation:action,typeKey:kind,entityId,expectedRevision,values:action==='delete'?{}:fields}]});return {requestId,records};
 });
 register('subtasks',async({taskId,cursor,completed=false})=>{await requireRecord('task',taskId);return listRecords('task',{limit:5,orderBy:'sortKey',filters:[eq('parentId',taskId),...(completed?[eq('statusKey','completed')]:[])],...(cursor?{cursor}:{})});});
 register('task-history',async({taskId,cursor})=>{await requireRecord('task',taskId,true);return listRecords('activity',{limit:2,descending:true,filters:[eq('taskId',taskId)],...(cursor?{cursor}:{})});});
 register('batch',async({requestId,items})=>{
  if(!Array.isArray(items)||!items.length||new Set(items.map(i=>i.taskId)).size!==items.length)invalid();const before=new Map(),planned=new Map(),mutations=[],checks=[];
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
