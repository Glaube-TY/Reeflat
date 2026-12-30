import {translate, localizedLabels} from '../i18n/messages.mts';
import {
  openLink, registerOperation, registerNotificationSource, notificationStatus, notificationConflicts, registerView, registerEntitySource, listEntitySources, resolveEntitySource, describeEntitySource, openEntitySource, rejectOperation, newId, openDialog,
  createRecord, updateRecord, deleteRecord, restoreRecord, getRecord, listRecords, aggregateRecords,
  pendingRecordWrites, recordWriteOutcome, forgetRecordWrite, commitRecords, getViewState, setViewState,
} from '@reeflat/plugin';
import {validateTaskValues as values,previewNext,seriesModel} from './model.ts';
import {taskQuery,taskCollections} from './collections.ts';
import {integer,organizationDefaults,uuid,nextTagSnapshot} from './validation.ts';
import {registerOrganization,writableTask,taskSystem,taskDependencies,taskCommit} from './organization-service.js';
import {registerContent} from './content.js';
registerOrganization(registerTask,{query:taskQuery});
registerContent(registerTask);
registerTask('open-link',({uri})=>openLink(uri));

registerEntitySource('task');
registerTask('reference-sources', input => listEntitySources('task-source', input));
registerTask('resolve-reference-source', ({provider, sourceKey, entityId}) =>
  describeEntitySource(provider, sourceKey, entityId));

function registerTask(key, handler) {
  registerOperation(key, async input => {
    try { return await handler(input); }
    catch (error) {
      if (typeof error?.code === 'string') rejectOperation(error.code);
      throw error;
    }
  });
}
function taskValues(task) {
  return writableTask(task);
}
async function task(id, includeDeleted = false) {
  const record = await getRecord('task', id, { includeDeleted });
  if (!record) rejectOperation('not_found');
  return record;
}
async function create(input) {
  await freshRequest(input.requestId);
  const fields = { ...taskSystem(values(input.values)), seriesId: null, recurrencePhaseId: null, occurrenceKey: null };
  const checks=await taskDependencies(input.taskId,fields);
  if (input.source === undefined) {
    const records=await taskCommit(input.requestId,[...checks,{operation:'create',typeKey:'task',entityId:input.taskId,expectedRevision:0,values:fields}]);return records.find(row=>row.taskId===input.taskId);
  }
  const {source} = input, resolved = await resolveEntitySource(source.provider, source.sourceKey, source.entityId);
  if (resolved.status !== 'available') rejectOperation('conflict');
  const records = await taskCommit(input.requestId,[...checks,
    {operation:'create',typeKey:'task',entityId:input.taskId,expectedRevision:0,values:fields},
    {operation:'create',typeKey:sourceReferenceType,entityId:source.relationId,expectedRevision:0,
      values:sourceReferenceFields(source,resolved,input.taskId)},
  ]);
  return records.find(row=>row.taskId===input.taskId);
}
async function update(input) {
  await freshRequest(input.requestId);
  const current = await task(input.taskId);
  const next = taskSystem(values({...taskValues(current),...input.values}),current);
  if (current.seriesId && (current.statusKey !== 'open' || next.statusKey !== 'open')) {
    rejectOperation('conflict');
  }
  const checks=await taskDependencies(input.taskId,next,new Map(),current);
  const records=await taskCommit(input.requestId,[...checks,{operation:'update',typeKey:'task',entityId:input.taskId,expectedRevision:input.expectedRevision,values:next}],new Map([[current.taskId,current]]));return records.find(row=>row.taskId===input.taskId);
}
async function changeDeleted(input, deleted) {
  await freshRequest(input.requestId);
  const current=await task(input.taskId,true);if(current.seriesId)rejectOperation('conflict');
  if(deleted&&(await listRecords('task',{limit:1,orderBy:'parentId',filters:[{field:'parentId',op:'eq',value:input.taskId}]})).totalCount)rejectOperation('conflict');
  const checks=deleted?[]:await taskDependencies(input.taskId,current);const records=await taskCommit(input.requestId,[...checks,{operation:deleted?'delete':'restore',typeKey:'task',entityId:input.taskId,expectedRevision:input.expectedRevision,values:{}}],new Map([[current.taskId,current]]));return records.find(row=>row.taskId===input.taskId);
}
async function list(input) {
  const limit = input.limit ?? 5;
  if (limit < 1 || limit > 5) rejectOperation('invalid_argument');
  return listRecords('task', { ...input, limit });
}

function scheduleItem(record) {
 return Object.fromEntries(Object.entries({
  taskId:record.taskId,revision:record.revision,title:record.title,statusKey:record.statusKey,deleted:!!record.deletedAt,
  startAt:record.startAt,dueAt:record.dueAt,planDay:record.planDay,completedAt:record.completedAt,
  priorityKey:record.priorityKey,projectId:record.projectId,parentId:record.parentId,seriesId:record.seriesId,deferUntil:record.deferUntil,someday:record.someday,
 }).filter(([,value])=>value!==null&&value!==undefined));
}
registerTask('schedule',async input=>{
 if(!input||typeof input!=='object'||Array.isArray(input)||Object.keys(input).some(key=>!['taskId','cursor','limit','deleted'].includes(key)))rejectOperation('invalid_argument');
 if(input.taskId!==undefined){
  if(Object.keys(input).length!==1)rejectOperation('invalid_argument');
  const record=await getRecord('task',input.taskId,{includeDeleted:true});
  return {items:record?[scheduleItem(record)]:[],nextCursor:null,totalCount:record?1:0};
 }
 const page=await list(input);
 return {items:page.items.map(scheduleItem),nextCursor:page.nextCursor,totalCount:page.totalCount};
});

registerTask('calendar-items', async ({from,until,fromDay,untilDay,locale,summary,cursor}) => {
  const day = 86400000, start = Date.parse(from), end = Date.parse(until), first = Date.parse(fromDay);
  const length = (Date.parse(untilDay) - first) / day;
  if (!(end > start && end-start <= 372*day) || !(length >= 1 && length <= 372) ||
      !/^\d{4}-\d\d-\d\d$/.test(fromDay) || !/^\d{4}-\d\d-\d\d$/.test(untilDay) ||
      !['en','zh'].includes(locale)) rejectOperation('invalid_argument');
  const fields = ['startAt','dueAt','planDay'];
  const offsetMinutes = (first-start)/60000;
  const extra = field => field === 'planDay' ? [{field:'startAt',op:'eq',value:null}] : [];
  const bounds = field => [{field,op:'gte',value:field === 'planDay' ? fromDay : from},
    {field,op:'lt',value:field === 'planDay' ? untilDay : until},...extra(field)];
  if (summary) {
    if (cursor || (length > 1 && end-start !== length*day)) rejectOperation('invalid_argument');
    const counts = Array(length).fill(0);
    for (const field of fields) {
      const irregular = length === 1 && end-start !== day;
      const options = {metrics:[{op:'count',as:'count'}],groupBy:['statusKey','someday'],
        filters:irregular ? bounds(field) : extra(field),
        ...(irregular ? {} : {date:{field,start:fromDay,end:untilDay,interval:'day',
          ...(field === 'planDay' ? {} : {offsetMinutes})}})};
      let next;
      do {
        const result = await aggregateRecords('task', {...options,...(next ? {cursor:next} : {})});
        for (const {key,metrics} of result.groups) {
          if (key.statusKey === 'open' && key.someday === false) {
            counts[irregular ? 0 : (Date.parse(key[field])-first)/day] += metrics.count;
          }
        }
        next = result.nextCursor;
      } while (next);
    }
    return {items:[],nextCursor:null,counts};
  }
  let lanes = [[], [], []];
  if (cursor) {
    try { lanes = JSON.parse(cursor); } catch { rejectOperation('invalid_argument'); }
    if (!Array.isArray(lanes) || lanes.length !== fields.length ||
        lanes.some(value => value !== null && (!Array.isArray(value) || value.length>2 ||
          value.some(part=>typeof part!=='string'||!part)))) rejectOperation('invalid_argument');
  }
  const heads = [], items = [];
  const instant = value => value.length === 10 ? Date.parse(value)-offsetMinutes*60000 : Date.parse(value);
  for (let n = 0; n < 4; n++) {
    for (let index = 0; index < fields.length; index++) {
      if (lanes[index] === null || heads[index]) continue;
      const field = fields[index], [stamp,afterTitle] = lanes[index];
      const [lower,upper,...optional] = bounds(field);
      if (stamp && (stamp<lower.value || stamp>=upper.value)) rejectOperation('invalid_argument');
      const filters = [...optional,{field:'statusKey',op:'eq',value:'open'},{field:'someday',op:'eq',value:false}];
      const tied = value => listRecords('task',{orderBy:'title',window:true,limit:1,
        ...(afterTitle ? {cursor:afterTitle} : {}),filters:[{field,op:'eq',value},...filters]});
      let page = afterTitle ? await tied(stamp) : await listRecords('task',{orderBy:field,window:true,limit:2,
        filters:[stamp ? {field,op:'gt',value:stamp} : lower,upper,...filters]});
      const same = page.items.length>1 && page.items[0][field]===page.items[1][field];
      if (same) page = await tied(page.items[0][field]);
      const row = page.items[0];
      if (!row) { lanes[index] = null; continue; }
      const item = {id:row.taskId+[':start',':due',':day'][index],title:Array.from(row.title).slice(0,160).join(''),
        start:row[field],label:translate(locale,index === 1 ? "tasks.due2" : "tasks.planned2")};
      const next = afterTitle || same ? [row[field],...(page.nextCursor ? [page.nextCursor] : [])] :
        page.items.length>1 || page.nextCursor ? [row[field]] : null;
      heads[index] = {index,item,next};
    }
    const head = heads.filter(Boolean).sort(({item:a},{item:b})=>instant(a.start)-instant(b.start) ||
      (a.title<b.title?-1:a.title>b.title?1:a.id<b.id?-1:1))[0];
    if (!head) break;
    items.push(head.item);
    lanes[head.index] = head.next;
    heads[head.index] = null;
  }
  return {items,nextCursor:lanes.every(value=>value===null) ? null : JSON.stringify(lanes)};
});

const statusLabels = {"open":"tasks.status.open", "completed":"tasks.status.completed", "skipped":"tasks.status.skipped"};
const priorityLabels = {"low":"tasks.priority.low", "medium":"tasks.priority.medium", "high":"tasks.priority.high"};

function taskSubtitle(record, language) {
  const status = statusLabels[record.statusKey];
  const priority = priorityLabels[record.priorityKey];
  return (status ? translate(language, status) : record.statusKey) +
    (record.priorityKey ? ' · ' + (priority ? translate(language, priority) : record.priorityKey) : '') +
    (record.seriesId ? translate(language, "tasks.recurringSuffix") : '');
}

async function browse(input, deleted = false) {
  const page = await list({ ...input, deleted });
  return { items: page.items.map(record => ({
    id: record.taskId, title: record.title,
    subtitle: {en: taskSubtitle(record, 'en'), zh: taskSubtitle(record, 'zh')},
  })), nextCursor: page.nextCursor };
}
const repeatLabels = {"daily":"tasks.repeat.daily", "weekly":"tasks.repeat.weekly", "monthly":"tasks.repeat.monthly", "yearly":"tasks.repeat.yearly"};
const timeZoneLabels = {"utc":"tasks.timeZone.utc", "china":"tasks.timeZone.china", "japan":"tasks.timeZone.japan", "uk":"tasks.timeZone.uk", "central-europe":"tasks.timeZone.central-europe", "us-eastern":"tasks.timeZone.us-eastern", "us-pacific":"tasks.timeZone.us-pacific", "sydney":"tasks.timeZone.sydney"};
const weekdayLabels = {"monday":"tasks.weekday.monday", "tuesday":"tasks.weekday.tuesday", "wednesday":"tasks.weekday.wednesday", "thursday":"tasks.weekday.thursday", "friday":"tasks.weekday.friday", "saturday":"tasks.weekday.saturday", "sunday":"tasks.weekday.sunday"};

function priorityFromChoice(choice, current = null) {
  if (choice === 'none') return null;
  if (['low','medium','high'].includes(choice)) return choice;
  if (choice === 'current' && typeof current === 'string' && !['low','medium','high'].includes(current)) return current;
  rejectOperation('invalid_argument');
}
function editPrompt(record) {
  return { kind: 'form',
    title: record ? localizedLabels("tasks.editTask") : localizedLabels("tasks.newTask"),
    fields: [
      { key: 'title', label: localizedLabels("tasks.title2"), kind: 'text', initial: record?.title ?? '' },
      ...(record?.seriesId || record && !['open','completed'].includes(record.statusKey) ? [] : [{ key: 'completed', label: localizedLabels("tasks.completed"), kind: 'toggle',
        initial: record?.statusKey === 'completed' }]),
      { key: 'priority', label: localizedLabels("tasks.priority"), kind: 'choice',
        initial: record?.priorityKey == null ? 'none' : ['low','medium','high'].includes(record.priorityKey) ? record.priorityKey : 'current',
        choices: [
          { key: 'none', label: localizedLabels("tasks.none") },
          { key: 'low', label: localizedLabels("tasks.low") },
          { key: 'medium', label: localizedLabels("tasks.medium") },
          { key: 'high', label: localizedLabels("tasks.high") },
          ...(record?.priorityKey && !['low','medium','high'].includes(record.priorityKey) ? [{key:'current',label:{en:record.priorityKey,zh:record.priorityKey}}] : []),
        ] },
      { key: 'start', label: localizedLabels("tasks.start"), kind: 'dateTime', initial: record?.startAt ?? '' },
      { key: 'due', label: localizedLabels("tasks.due3"), kind: 'dateTime', initial: record?.dueAt ?? '' },
    ],
  };
}
const dialogTitle=value=>Array.from(value).slice(0,48).join('');
const initialValues = () => ({ title: '', statusKey: 'open', priorityKey: null,
  startAt: null, dueAt: null, sortKey: Date.now(), ...organizationDefaults });
async function confirmDeleted(id, deleted) {
  const record = await task(id, !deleted);
  if (!deleted && record.deletedAt === null) rejectOperation('conflict');
  return openDialog({ kind: 'confirm',
    title: deleted ? localizedLabels("tasks.moveTaskToTrash")
      : localizedLabels("tasks.restoreTask"),
    message: { en: record.title, zh: record.title },
  }, 'change-deleted', { taskId: id, expectedRevision: record.revision,
    requestId: await newId(), deleted }, 'finish-save');
}

registerView('main');
registerView('today');
registerTask('preview-next', previewNext);
registerTask('allocate', async () => {
  const [taskId, requestId] = await Promise.all([newId(), newId()]);
  return { taskId, requestId };
});
registerTask('create', create);
registerTask('update', update);
registerTask('read', ({ taskId, includeDeleted = false }) => task(taskId, includeDeleted));
registerTask('list', list);
async function searchTasks(input) {
  const {query,limit,cursor,entityId,locale='en'}=input;
  if(Object.keys(input).some(key=>!['query','limit','cursor','entityId','locale'].includes(key))||
    typeof query!=='string'||!query.trim()||query.length>256||!['en','zh'].includes(locale)||
    entityId!==undefined&&cursor!==undefined)rejectOperation('invalid_argument');
  const request=taskQuery({collection:'all',query,window:true,limit:Math.min(integer(limit,1,20),5),cursor});
  const one=entityId===undefined?null:await getRecord('task',uuid(entityId));
  const fold=value=>value.replace(/[A-Z]/g,letter=>letter.toLowerCase());
  const {items,nextCursor}=entityId===undefined?await listRecords('task',request):{
    items:one&&fold(one.title).includes(fold(query.trim()))?[one]:[],nextCursor:null
  };
  return {items:items.map(record=>{
    const {taskId,title,revision,completedAt,dueAt,planDay,startAt,createdAt}=record;
    const [date,label]=completedAt?[completedAt]:dueAt?[dueAt,'tasks.due2']:
      planDay?[planDay,'tasks.planned2']:startAt?[startAt,'tasks.start']:[createdAt,'tasks.created'];
    const stamp=date.length===10?date:date.slice(0,16).replace('T',' ')+' UTC';
    const snippet=taskSubtitle(record,locale)+' · '+(label?translate(locale,label)+' ':'')+stamp;
    return {id:taskId,title,field:'title',version:String(revision),snippet};
  }),...(nextCursor?{nextCursor}:{})};
}
registerTask('query', async input=>{
  if(input.collection===undefined)return searchTasks(input);
  let query=input;
  if(input.viewId){
    const view=await getRecord('saved-view',input.viewId);
    if(!view)rejectOperation('not_found');
    query={...JSON.parse(view.query),...input};
    delete query.viewId;
  }
  return listRecords('task',taskQuery(query));
});
registerTask('preferences',input=>getViewState(input.panel?{panel:input.panel}:{}));
registerTask('set-preferences',input=>{if(!input.value||Object.keys(input.value).length!==1||!taskCollections.includes(input.value.collection))rejectOperation('invalid_argument');return setViewState(input.value,input.state,input.panel?{panel:input.panel}:{});});
registerTask('delete', input => changeDeleted(input, true));
registerTask('restore', input => changeDeleted(input, false));
registerTask('pending-writes', pendingRecordWrites);
registerTask('outcome', ({ requestId }) => recordWriteOutcome(requestId));
registerTask('forget-write', ({ requestId }) => forgetRecordWrite(requestId));
registerTask('browse', input => browse(input));
registerTask('browse-trash', input => browse(input, true));
registerTask('new-task', async () => {
  const [taskId, requestId] = await Promise.all([newId(), newId()]);
  return openDialog(editPrompt(), 'save-task', { taskId, requestId, expectedRevision: 0,
    values: initialValues() }, 'finish-save');
});
registerTask('open-task', async ({ id }) => {
  const record = await task(id);
  if (record.seriesId && record.statusKey !== 'open') {
    return openDialog({kind: 'alert', title: {en: dialogTitle(record.title), zh: dialogTitle(record.title)},
      message: localizedLabels("tasks.thisRecurringOccurrenceIsFinishedItsHistoryIs")}, 'dismiss', null, 'dismissed');
  }
  return openDialog(editPrompt(record), 'save-task', { taskId: id, requestId: await newId(),
    expectedRevision: record.revision, values: taskValues(record) }, 'finish-save');
});
registerTask('save-task', async input => {
  if (!input.confirmed) return null;
  const request = { ...input.context, values: { ...input.context.values,
    title: input.values.title, statusKey: input.values.completed === undefined ? input.context.values.statusKey
      : input.values.completed ? 'completed' : 'open',
    priorityKey: priorityFromChoice(input.values.priority, input.context.values.priorityKey),
    startAt: input.values.start || null, dueAt: input.values.due || null } };
  const ack = await (request.expectedRevision === 0 ? create(request) : update(request));
  return {...ack, requestId: request.requestId};
});
registerTask('delete-task', ({ id }) => confirmDeleted(id, true));
registerTask('restore-task', ({ id }) => confirmDeleted(id, false));
registerTask('change-deleted', async input => {
  if (!input.confirmed) return null;
  const ack = await changeDeleted(input.context, input.context.deleted);
  return {...ack, requestId: input.context.requestId};
});
registerTask('finish-save', async input => {
  if (input?.requestId && (Number.isInteger(input.revision) || Array.isArray(input.records))) {
    await forgetRecordWrite(input.requestId);
  }
  return null;
});

const eq = (field, value) => ({field, op: 'eq', value});
async function seriesRecord(id, includeDeleted = false) {
  const record = await getRecord('series', id, {includeDeleted});
  if (!record) rejectOperation('not_found');
  const phase = await getRecord('phase', record.activeRecurrencePhaseId);
  if (!phase || phase.seriesId !== id) rejectOperation('conflict');
  return {...record, recurrence: phase.recurrence,
    activeRecurrenceFirstOccurrenceKey: phase.firstOccurrenceKey, phaseOrdinal: phase.ordinal};
}

async function freshRequest(requestId) {
  if (await recordWriteOutcome(requestId)) rejectOperation('plugin_outcome_unknown');
}
async function currentSeries(input) {
  const current = await task(input.taskId);
  if (!current.seriesId) rejectOperation('invalid_argument');
  const series = await seriesRecord(current.seriesId);
  if (current.revision !== input.expectedRevision ||
      series.revision !== input.expectedSeriesRevision) rejectOperation('conflict');
  seriesModel('current', {series, current});
  const open = await listRecords('task', {limit: 2, filters: [
    eq('seriesId', series.seriesId), eq('recurrencePhaseId', series.activeRecurrencePhaseId),
    eq('statusKey', 'open'),
  ]});
  if (open.totalCount !== 1 || open.items[0].taskId !== current.taskId) rejectOperation('conflict');
  return {series, current};
}
async function createSeries(input, convert = false) {
  await freshRequest(input.requestId);
  const existing = convert ? await task(input.taskId) : null;
  if (existing && (existing.seriesId !== null || existing.statusKey !== 'open' || existing.revision !== input.expectedRevision)) rejectOperation('conflict');
  const fields = values({...initialValues(), ...(existing ? taskValues(existing) : {}), title: input.title, priorityKey: input.priorityKey});
  const first = seriesModel('first', {recurrence: input.recurrence, phaseId: input.phaseId});
  const records = await taskCommit(input.requestId, [
    ...await taskDependencies(input.taskId,fields,new Map(),existing),
    {operation: 'create', typeKey: 'series', entityId: input.seriesId, expectedRevision: 0,
      values: {title: fields.title, priorityKey: fields.priorityKey,
        activeRecurrencePhaseId: input.phaseId, pendingRecurrence: null, pendingAfterOccurrenceKey: null}},
    {operation: 'create', typeKey: 'phase', entityId: input.phaseId, expectedRevision: 0,
      values: {seriesId: input.seriesId, ordinal: 0, recurrence: first.recurrence,
        firstOccurrenceKey: first.occurrenceKey}},
    {operation: existing ? 'update' : 'create', typeKey: 'task', entityId: input.taskId, expectedRevision: existing?.revision ?? 0,
      values: {...taskSystem(fields,existing), seriesId: input.seriesId, recurrencePhaseId: input.phaseId,
        occurrenceKey: first.occurrenceKey, startAt: first.startAt, dueAt: first.dueAt}},
  ],existing?new Map([[existing.taskId,existing]]):new Map());
  return {requestId: input.requestId, records};
}
async function advanceSeries(input) {
  if (!['completed', 'skipped'].includes(input.statusKey)) rejectOperation('invalid_argument');
  await freshRequest(input.requestId);
  const {series, current} = await currentSeries(input);
  const next = seriesModel('next', {series, current, phaseId: input.nextPhaseId ?? null});
  const filters = [eq('seriesId', series.seriesId),
    eq('recurrencePhaseId', next.seriesValues?.activeRecurrencePhaseId ?? series.activeRecurrencePhaseId),
    ...(next.seriesValues ? [eq('occurrenceKey', next.occurrenceKey)] : [
      {field: 'occurrenceKey', op: 'gt', value: current.occurrenceKey},
      {field: 'occurrenceKey', op: 'lte', value: next.occurrenceKey}])];
  for (const deleted of [false, true]) {
    if ((await listRecords('task', {filters, deleted, limit: 1})).totalCount) rejectOperation('conflict');
  }
  const promotion = next.seriesValues ? [
    newPhaseMutation(series, input.nextPhaseId, next.phaseValues),
    {operation: 'update', typeKey: 'series', entityId: series.seriesId,
      expectedRevision: input.expectedSeriesRevision, values: next.seriesValues},
  ] : [{operation: 'check', typeKey: 'series', entityId: series.seriesId,
      expectedRevision: input.expectedSeriesRevision, values: {}}];
  const records = await taskCommit(input.requestId, [
    ...promotion,
    {operation: 'update', typeKey: 'task', entityId: current.taskId,
      expectedRevision: input.expectedRevision, values: {statusKey: input.statusKey,completedAt:input.statusKey==='completed'?new Date(Math.floor(Date.now()/1000)*1000).toISOString():null}},
    {operation: 'create', typeKey: 'task', entityId: input.nextTaskId, expectedRevision: 0,
      values: {...taskSystem({...taskValues(current),tagIds:nextTagSnapshot(current.tagIds),statusKey:'open',planDay:null,deferUntil:null}), title: series.title, priorityKey: series.priorityKey,
        statusKey: 'open', seriesId: series.seriesId,
        recurrencePhaseId: next.seriesValues?.activeRecurrencePhaseId ?? series.activeRecurrencePhaseId,
        occurrenceKey: next.occurrenceKey, startAt: next.startAt, dueAt: next.dueAt}},
  ],new Map([[current.taskId,current]]));
  return {requestId: input.requestId, records};
}
async function stopSeries(input) {
  await freshRequest(input.requestId);
  const {series, current} = await currentSeries(input);
  const records = await taskCommit(input.requestId, [
    {operation: 'delete', typeKey: 'series', entityId: series.seriesId,
      expectedRevision: input.expectedSeriesRevision, values: {}},
    {operation: 'update', typeKey: 'task', entityId: current.taskId,
      expectedRevision: input.expectedRevision,
      values: {seriesId: null, recurrencePhaseId: null, occurrenceKey: null}},
  ],new Map([[current.taskId,current]]));
  return {requestId: input.requestId, records};
}

function newPhaseMutation(series, nextPhaseId, values) {
  if (typeof nextPhaseId !== 'string' || nextPhaseId === series.activeRecurrencePhaseId)
    rejectOperation('invalid_argument');
  return {operation: 'create', typeKey: 'phase', entityId: nextPhaseId, expectedRevision: 0,
    values: {seriesId: series.seriesId, ordinal: series.phaseOrdinal + 1, ...values}};
}

async function editSeriesTemplate(input) {
  await freshRequest(input.requestId);
  const series = await seriesRecord(input.seriesId);
  const fields = values({...initialValues(), title: input.title, priorityKey: input.priorityKey});
  seriesModel('form-values', {series});
  const result = await updateRecord('series', series.seriesId, {
    requestId: input.requestId, expectedRevision: input.expectedRevision,
    values: {title: fields.title, priorityKey: fields.priorityKey},
  });
  return {requestId: input.requestId, records: [result]};
}
async function editFuture(input) {
  await freshRequest(input.requestId);
  const {series, current} = await currentSeries(input);
  const changed = seriesModel('edit-future', {series, current,
    recurrence: input.recurrence ?? null, clearPending: input.clearPending ?? false});
  const records = await commitRecords({requestId: input.requestId, mutations: [
    {operation: 'check', typeKey: 'task', entityId: current.taskId,
      expectedRevision: input.expectedRevision, values: {}},
    {operation: 'update', typeKey: 'series', entityId: series.seriesId,
      expectedRevision: input.expectedSeriesRevision, values: changed},
  ]});
  return {requestId: input.requestId, records};
}
async function resumeSeries(input) {
  await freshRequest(input.requestId);
  const series = await seriesRecord(input.seriesId, true);
  if (series.revision !== input.expectedRevision) rejectOperation('conflict');
  if (series.deletedAt === null) rejectOperation('conflict');
  if ((await listRecords('task', {limit: 1,
      filters: [eq('seriesId', series.seriesId), eq('statusKey', 'open')]})).totalCount)
    rejectOperation('conflict');
  const next = seriesModel('resume', {series, phaseId: input.nextPhaseId});
  const phase = newPhaseMutation(series, input.nextPhaseId, next.phaseValues);
  const records = await taskCommit(input.requestId, [
    {operation: 'restore', typeKey: 'series', entityId: series.seriesId,
      expectedRevision: input.expectedRevision, values: next.seriesValues},
    phase,
    {operation: 'create', typeKey: 'task', entityId: input.nextTaskId, expectedRevision: 0,
      values: {...taskSystem({...initialValues(),title:series.title,priorityKey:series.priorityKey}),
        seriesId: series.seriesId, recurrencePhaseId: input.nextPhaseId,
        occurrenceKey: next.occurrenceKey, startAt: next.startAt, dueAt: next.dueAt}},
  ]);
  return {requestId: input.requestId, records};
}

registerTask('allocate-series', async () => {
  const [seriesId, phaseId, taskId, requestId] = await Promise.all([newId(), newId(), newId(), newId()]);
  return {seriesId, phaseId, taskId, requestId};
});
registerTask('create-series', createSeries);
registerTask('convert-series', input=>createSeries(input,true));
registerTask('read-series', async ({seriesId, includeDeleted = false}) => {
  const record = await seriesRecord(seriesId, includeDeleted);
  return {...record, recurrence: JSON.parse(record.recurrence),
    pendingRecurrence: record.pendingRecurrence === null ? null : JSON.parse(record.pendingRecurrence)};
});
registerTask('advance-series', advanceSeries);
registerTask('stop-series', stopSeries);
registerTask('edit-series-template', editSeriesTemplate);
registerTask('edit-future', editFuture);
registerTask('resume-series', resumeSeries);
registerTask('list-phases', input => listRecords('phase', {limit: 5,
  ...(input.cursor ? {cursor: input.cursor} : {}), filters: [eq('seriesId', input.seriesId)]}));
registerTask('read-phase', async ({seriesId, phaseId}) => {
  const phase = await getRecord('phase', phaseId);
  if (!phase || phase.seriesId !== seriesId) rejectOperation('not_found');
  return {...phase, recurrence: JSON.parse(phase.recurrence)};
});
registerTask('new-series', async input => {
  const existing = input.id ? await task(input.id) : null;
  if (existing && (existing.seriesId !== null || existing.statusKey !== 'open')) rejectOperation('conflict');
  const [seriesId, phaseId, allocatedTaskId, requestId] = await Promise.all([newId(), newId(), newId(), newId()]);
  const taskId = existing?.taskId ?? allocatedTaskId;
  const ordinary = editPrompt(existing).fields;
  return openDialog({kind: 'form', title: localizedLabels("tasks.newRecurringTask"), fields: [
    ordinary.find(field => field.key === 'title'),
    ordinary.find(field => field.key === 'priority'),
    {key: 'frequency', kind: 'choice', label: localizedLabels("tasks.repeat"), initial: 'daily',
      choices: Object.entries(repeatLabels).map(([key, message]) => ({key, label: localizedLabels(message)}))},
    {key: 'interval', kind: 'number', label: localizedLabels("tasks.everyNPeriods"), initial: 1},
    {key: 'timezone', kind: 'choice', label: localizedLabels("tasks.timeZone"), initial: input.timezone ?? 'utc',
      choices: Object.entries(timeZoneLabels).map(([key, message]) => ({key, label: localizedLabels(message)}))},
    {key: 'date', kind: 'text', label: localizedLabels("tasks.firstDateYyyyMmDd"),
      initial: input.date ?? new Date().toISOString().slice(0, 10)},
    {key: 'time', kind: 'text', label: localizedLabels("tasks.localTimeHhMm"), initial: input.time ?? '09:00'},
    {key: 'anchor', kind: 'choice', label: localizedLabels("tasks.timeMeans"), initial: existing?.startAt ? 'start' : 'due',
      choices: [{key: 'start', label: localizedLabels("tasks.plannedTime")}, {key: 'due', label: localizedLabels("tasks.deadline")}]},
    {key: 'also-due', kind: 'toggle', label: localizedLabels("tasks.alsoSetADeadlineAfterThePlannedTime"), initial: !!(existing?.startAt && existing?.dueAt)},
    {key: 'offset', kind: 'number', label: localizedLabels("tasks.minutesFromPlannedTimeToDeadline"), initial: existing?.startAt && existing?.dueAt ? Math.round((Date.parse(existing.dueAt)-Date.parse(existing.startAt))/60000) : 0},
  ]}, 'save-series', {seriesId, phaseId, taskId, requestId, ...(existing ? {expectedRevision: existing.revision} : {})}, 'finish-save');
});
registerTask('save-series', async input => {
  if (!input.confirmed) return null;
  return createSeries({...input.context, title: input.values.title,
    priorityKey: priorityFromChoice(input.values.priority),
    recurrence: seriesModel('form', input.values)}, input.context.expectedRevision !== undefined);
});
registerTask('series-actions', async ({id}) => {
  const current = await task(id);
  if (!current.seriesId || current.statusKey !== 'open') {
    return openDialog({kind: 'alert', title: localizedLabels("tasks.recurringTask"),
      message: localizedLabels("tasks.chooseAnOpenRecurringTask")}, 'dismiss', null, 'dismissed');
  }
  const series = await seriesRecord(current.seriesId);
  const [nextTaskId, nextPhaseId, requestId] = await Promise.all([newId(), newId(), newId()]);
  return openDialog({kind: 'form', title: {en: current.title, zh: current.title},
    message: localizedLabels("tasks.completeOrSkipCreatesTheNextFutureOccurrence"),
    fields: [{key: 'action', kind: 'choice', label: localizedLabels("tasks.action"), initial: 'completed',
      choices: [{key: 'completed', label: localizedLabels("tasks.completeNext")},
        {key: 'skipped', label: localizedLabels("tasks.skipNext")},
        {key: 'stop', label: localizedLabels("tasks.stopRecurring")},
        {key: 'times', label: localizedLabels("tasks.futureScheduleTimes")}]}]},
    'apply-series-action', {taskId: id, expectedRevision: current.revision,
      expectedSeriesRevision: series.revision, nextTaskId, nextPhaseId, requestId}, 'finish-save');
});
registerTask('apply-series-action', async input => {
  if (!input.confirmed) return null;
  if (input.values.action === 'times') {
    await editFuturePrompt(input.context.taskId, true);
    return null;
  }
  return input.values.action === 'stop' ? stopSeries(input.context)
    : advanceSeries({...input.context, statusKey: input.values.action});
});
async function editableSeries(id) {
  const current = await task(id);
  if (!current.seriesId || current.statusKey !== 'open') rejectOperation('conflict');
  const series = await seriesRecord(current.seriesId);
  seriesModel('current', {series, current});
  return {series, current};
}
registerTask('series-template', async ({id}) => {
  const {series, current} = await editableSeries(id);
  const fields = editPrompt({...current, title: series.title, priorityKey: series.priorityKey})
    .fields.filter(field => ['title', 'priority'].includes(field.key));
  return openDialog({kind: 'form', title: localizedLabels("tasks.futureTaskDefaults"),
    message: localizedLabels("tasks.changesApplyToFutureOccurrencesOnly"),
    fields}, 'save-series-template', {seriesId: series.seriesId,
      expectedRevision: series.revision, priorityKey: series.priorityKey, requestId: await newId()}, 'finish-save');
});
registerTask('save-series-template', async input => {
  if (!input.confirmed) return null;
  return editSeriesTemplate({...input.context, title: input.values.title,
    priorityKey: priorityFromChoice(input.values.priority, input.context.priorityKey)});
});
function futureFields(initial, times) {
  const date = {key: 'date', kind: 'text',
    label: localizedLabels("tasks.anchorDateYyyyMmDd"), initial: initial.date};
  if (times) return [date,
    {key: 'time', kind: 'text', label: localizedLabels("tasks.localTimeHhMm"), initial: initial.time},
    {key: 'anchor', kind: 'choice', label: localizedLabels("tasks.timeMeans"), initial: initial.anchor,
      choices: [{key: 'start', label: localizedLabels("tasks.start2")}, {key: 'due', label: localizedLabels("tasks.due2")}]},
    {key: 'also-due', kind: 'toggle', label: localizedLabels("tasks.alsoSetDueTimeWhenUsingStart"), initial: initial['also-due']},
    {key: 'offset', kind: 'number', label: localizedLabels("tasks.minutesFromStartToDue"), initial: initial.offset},
  ];
  return [
    {key: 'frequency', kind: 'choice', label: localizedLabels("tasks.repeat"), initial: initial.frequency,
      choices: Object.entries(repeatLabels).map(([key, message]) => ({key, label: localizedLabels(message)}))},
    {key: 'interval', kind: 'number', label: localizedLabels("tasks.everyNPeriods"), initial: initial.interval},
    date,
    {key: 'reset-pending', kind: 'toggle',
      label: localizedLabels("tasks.discardProposedChanges"), initial: false},
    ...Object.entries(weekdayLabels).map(([key, message]) => ({
      key, kind: 'toggle', label: localizedLabels(message), initial: initial[key]})),
  ];
}
async function editFuturePrompt(id, times) {
  const {series, current} = await editableSeries(id);
  const initial = seriesModel('form-values', {series});
  return openDialog({kind: 'form',
    title: times ? localizedLabels("tasks.futureScheduleTimes") : localizedLabels("tasks.futureRepeatRule"),
    message: localizedLabels(times ? "tasks.futureScheduleHint" : "tasks.futureRepeatRuleHint", [initial.timezone]),
    fields: futureFields(initial, times)}, 'save-future', {
      series, taskId: current.taskId, expectedRevision: current.revision,
      expectedSeriesRevision: series.revision, requestId: await newId(),
    }, 'finish-save');
}
registerTask('future-rule', ({id}) => editFuturePrompt(id, false));
registerTask('future-times', ({id}) => editFuturePrompt(id, true));
registerTask('save-future', async input => {
  if (!input.confirmed) return null;
  const {series, ...request} = input.context;
  return editFuture({...request, ...(input.values['reset-pending'] === true ?
    {clearPending: true} : {recurrence: seriesModel('future-form', {series, form: input.values})})});
});
registerTask('browse-stopped-series', async input => {
  const page = await listRecords('series', {deleted: true, limit: 5,
    ...(input.cursor ? {cursor: input.cursor} : {})});
  return {items: page.items.map(series => ({id: series.seriesId, title: series.title})),
    nextCursor: page.nextCursor};
});
registerTask('resume-series-prompt', async ({id}) => {
  const series = await seriesRecord(id, true);
  if (series.deletedAt === null) rejectOperation('conflict');
  const [nextPhaseId, nextTaskId, requestId] = await Promise.all([newId(), newId(), newId()]);
  return openDialog({kind: 'confirm',
    title: localizedLabels("tasks.resumeRecurringTasks"),
    message: localizedLabels("tasks.createANewFutureOccurrencePreviouslyDetachedTasks")}, 'confirm-resume-series', {
        seriesId: id, expectedRevision: series.revision, nextPhaseId, nextTaskId, requestId,
      }, 'finish-save');
});
registerTask('confirm-resume-series', input => input.confirmed ? resumeSeries(input.context) : null);

registerTask('dismiss', () => null);

registerTask('dismissed', () => null);

const sourceReferenceType = 'source-reference';
function sourceReferenceFields(source,resolved,taskId) {
  return {sourceProvider:source.provider,sourceKey:source.sourceKey,sourceKind:'entity',
    sourceDomainKey:resolved.address.ownerDomainKey,sourceEntityTypeKey:resolved.address.entityTypeKey,
    sourceId:source.entityId,relationTypeKey:'task-reference',targetKind:'task',
    targetDomainKey:'tasks',targetEntityTypeKey:'task',targetId:taskId};
}
async function linkSource(input) {
  await freshRequest(input.requestId);
  const resolved = await resolveEntitySource(input.provider, input.sourceKey, input.entityId);
  const fields = sourceReferenceFields(input,resolved,input.taskId);
  const filters = ['sourceKind', 'sourceId', 'relationTypeKey', 'targetKind', 'targetId']
    .map(key => eq(key, fields[key]));
  const page = await listRecords(sourceReferenceType, {limit: 1, filters});
  const existing = page.items[0];
  if (existing && (existing.sourceProvider !== input.provider || existing.sourceKey !== input.sourceKey)) {
    rejectOperation('conflict');
  }
  if (!existing && resolved.status !== 'available') rejectOperation('conflict');
  const [ack] = await commitRecords({requestId: input.requestId, mutations: [existing
    ? {operation: 'check', typeKey: sourceReferenceType, entityId: existing.relationId,
      expectedRevision: existing.revision, values: {}}
    : {operation: 'create', typeKey: sourceReferenceType, entityId: input.relationId,
      expectedRevision: 0, values: fields}]});
  return ack;
}
async function sourceReferences(input) {
  if (input.limit !== undefined && (!Number.isInteger(input.limit) || input.limit < 1 || input.limit > 5)) {
    rejectOperation('invalid_argument');
  }
  const bySource=input.source!==undefined;
  if(bySource===(input.taskId!==undefined))rejectOperation('invalid_argument');
  if(bySource){
    const source=await resolveEntitySource(input.source.provider,input.source.sourceKey,input.source.entityId);
    const page=await listRecords(sourceReferenceType,{limit:input.limit??5,cursor:input.cursor,deleted:input.deleted??false,
      filters:Object.entries({sourceProvider:input.source.provider,sourceKey:input.source.sourceKey,
        sourceId:input.source.entityId,relationTypeKey:'task-reference',targetKind:'task'}).map(([key,value])=>eq(key,value))});
    return {...page,items:await Promise.all(page.items.map(async reference=>{
      const target=await getRecord('task',reference.targetId,{includeDeleted:true});
      return {...reference,sourceStatus:source.status,targetStatus:!target?'missing':target.deletedAt===null?'available':'deleted',
        target:target?{taskId:target.taskId,revision:target.revision,title:target.title,statusKey:target.statusKey,deletedAt:target.deletedAt}:null};
    }))};
  }
  const page = await listRecords(sourceReferenceType, {
    limit: input.limit ?? 5, cursor: input.cursor, deleted: input.deleted ?? false,
    filters: [eq('targetId', input.taskId)],
  });
  return {...page, items: await Promise.all(page.items.map(async reference => {
    const source = await describeEntitySource(reference.sourceProvider, reference.sourceKey, reference.sourceId);
    const target = await getRecord('task', reference.targetId, {includeDeleted: true});
    return {...reference, sourceStatus: source.status,
      title: source.title ?? null, sourceName: source.sourceName, canOpen: source.canOpen,
      targetStatus: !target ? 'missing' : target.deletedAt === null ? 'available' : 'deleted'};
  }))};
}
async function changeSourceReference(input, deleted) {
  return (deleted ? deleteRecord : restoreRecord)(sourceReferenceType, input.relationId, {
    requestId: input.requestId, expectedRevision: input.expectedRevision,
  });
}
registerTask('link-source', linkSource);
registerTask('list-source-references', sourceReferences);
registerTask('unlink-source', input => changeSourceReference(input, true));
registerTask('restore-source', input => changeSourceReference(input, false));

const referenceStatusLabels = {"available":"tasks.referenceStatus.available", "missing":"tasks.referenceStatus.missing", "deleted":"tasks.referenceStatus.deleted"};

async function referencePrompt(input) {
  const page = await sourceReferences({...input, limit: 5});
  const deleted = input.deleted ?? false;
  return openDialog({kind: 'form', title: deleted
    ? localizedLabels("tasks.removedSources") : localizedLabels("tasks.taskSources"),
    fields: [{key: 'selection', kind: 'choice', label: localizedLabels("tasks.source"), initial: 'done',
      choices: [...page.items.map((ref, i) => ({key: 'ref' + i, label: {
        en: dialogTitle(ref.title || ref.sourceName.en) + ' · ' + translate('en', referenceStatusLabels[ref.sourceStatus]),
        zh: dialogTitle(ref.title || ref.sourceName.zh) + ' · ' + translate('zh', referenceStatusLabels[ref.sourceStatus]),
      }})), ...(page.nextCursor ? [{key: 'next', label: localizedLabels("tasks.nextPage")}] : []),
      {key: 'switch', label: deleted ? localizedLabels("tasks.activeSources") : localizedLabels("tasks.removedSources")},
      {key: 'done', label: localizedLabels("tasks.done")}]}]},
    'select-source-reference', {taskId: input.taskId, deleted, items: page.items,
      nextCursor: page.nextCursor}, 'dismissed');
}
registerTask('open-source-references', ({id}) => referencePrompt({taskId: id}));
registerTask('select-source-reference', async input => {
  if (!input.confirmed || input.values.selection === 'done') return null;
  const context = input.context;
  if (input.values.selection === 'next') {
    if (!context.nextCursor) rejectOperation('invalid_argument');
    return referencePrompt({taskId: context.taskId, deleted: context.deleted, cursor: context.nextCursor});
  }
  if (input.values.selection === 'switch') return referencePrompt({taskId: context.taskId, deleted: !context.deleted});
  const index = context.items.findIndex((_, i) => input.values.selection === 'ref' + i);
  if (index < 0) rejectOperation('invalid_argument');
  const reference = context.items[index];
  return openDialog({kind:'form',title:reference.title
    ? {en:dialogTitle(reference.title),zh:dialogTitle(reference.title)} : reference.sourceName,
    ...(reference.title?{message:{en:reference.title,zh:reference.title}}:{}),
    fields:[{key:'action',kind:'choice',label:localizedLabels("tasks.action"),initial:'done',
      choices:[...(reference.canOpen ? [{key:'open',label:localizedLabels("tasks.openSource")}] : []),
        {key:'change',label:context.deleted ? localizedLabels("tasks.restoreLink") : localizedLabels("tasks.removeLink")},
        {key:'done',label:localizedLabels("tasks.cancel")}]}]},
    'source-reference-action',{reference,deleted:context.deleted},'dismissed');
});
registerTask('change-source-reference', async input => {
  if (!input.confirmed) return null;
  return {...await changeSourceReference(input.context, input.context.deleted),
    requestId: input.context.requestId};
});

registerTask('describe-source', async ({id}) => {
  const record = await task(id);
  return {title:Array.from(record.title).slice(0,256).join(''),revision:record.revision};
});
registerTask('source-reference-action', async input => {
  if (!input.confirmed || input.values.action === 'done') return null;
  const {reference,deleted} = input.context;
  if (input.values.action === 'open') {
    return openEntitySource(reference.sourceProvider,reference.sourceKey,reference.sourceId);
  }
  if (input.values.action !== 'change') rejectOperation('invalid_argument');
  return openDialog({kind:'confirm', title:deleted
    ? localizedLabels("tasks.restoreThisSourceLink")
    : localizedLabels("tasks.removeThisSourceLink"),
    message:reference.title ? {en:reference.title,zh:reference.title} : reference.sourceName},
    'change-source-reference',{relationId:reference.relationId,expectedRevision:reference.revision,
      deleted:!deleted,requestId:await newId()},'finish-save');
});

function reminderType(kind) {
  if (kind !== 'task' && kind !== 'series') rejectOperation('invalid_argument');
  return kind === 'task' ? 'reminder' : 'series-reminder';
}
async function reminderOwner(kind, id) {
  reminderType(kind);
  return kind === 'task' ? task(id, true) : seriesRecord(id, true);
}
function reminderValues(input) {
  if (!input || Object.keys(input).length !== 3 ||
      !['start', 'due'].includes(input.anchorKind) ||
      !Number.isSafeInteger(input.offsetSecondsBefore) || input.offsetSecondsBefore < 0 ||
      input.offsetSecondsBefore > 31536000 || typeof input.enabled !== 'boolean') {
    rejectOperation('invalid_argument');
  }
  const {anchorKind, offsetSecondsBefore, enabled} = input;
  return {anchorKind, offsetSecondsBefore, enabled};
}
async function remindersList(input) {
  await reminderOwner(input.ownerKind, input.ownerId);
  const limit = input.limit ?? 5;
  if (!Number.isInteger(limit) || limit < 1 || limit > 5) rejectOperation('invalid_argument');
  return listRecords(reminderType(input.ownerKind), {limit, cursor: input.cursor,
    deleted: input.deleted ?? false, filters: [eq(input.ownerKind + 'Id', input.ownerId)]});
}
async function reminderRead(input) {
  const record = await getRecord(reminderType(input.ownerKind), input.reminderId,
    {includeDeleted: input.includeDeleted ?? false});
  if (!record) rejectOperation('not_found');
  return record;
}
async function reminderWrite(input) {
  const typeKey = reminderType(input.ownerKind), ownerField = input.ownerKind + 'Id';
  if (!['create', 'update', 'delete', 'restore'].includes(input.action)) rejectOperation('invalid_argument');
  await freshRequest(input.requestId);
  const record = input.action === 'create' ? null : await reminderRead({...input, includeDeleted: true});
  if (record && record[ownerField] !== input.ownerId) rejectOperation('invalid_argument');
  const owner = await reminderOwner(input.ownerKind, input.ownerId);
  if (input.action === 'create' && input.ownerKind === 'task' &&
      (owner.deletedAt !== null || owner.seriesId !== null)) rejectOperation('conflict');
  if ((input.action === 'update' || input.action === 'restore') &&
      input.ownerKind === 'task' && owner.seriesId !== null) rejectOperation('conflict');
  if (input.action === 'delete' && input.values !== undefined) rejectOperation('invalid_argument');
  const fields = input.action === 'delete' ? {} : reminderValues(input.values);
  const [,ack] = await commitRecords({requestId: input.requestId, mutations: [
    {operation: 'check', typeKey: input.ownerKind, entityId: input.ownerId,
      expectedRevision: owner.revision, values: {}},
    {operation: input.action, typeKey, entityId: input.reminderId, expectedRevision: input.expectedRevision,
      values: input.action === 'create' ? {[ownerField]: input.ownerId, ...fields} : fields},
  ]});
  return {...ack, requestId: input.requestId};
}
registerTask('list-reminders', remindersList);
registerTask('read-reminder', reminderRead);
registerTask('write-reminder', reminderWrite);

function reminderLabel(record) {
  const labels = localizedLabels(record.anchorKind === 'start' ? "tasks.reminderBeforeStart" : "tasks.reminderBeforeDue", [record.offsetSecondsBefore]);
  return record.enabled ? labels : {
    en: translate('en', "tasks.reminderDisabled", [labels.en]),
    zh: translate('zh', "tasks.reminderDisabled", [labels.zh]),
  };
}
async function reminderPrompt(context) {
  const page = await remindersList({...context, limit: 4});
  const owner = await reminderOwner(context.ownerKind, context.ownerId);
  const deleted = context.deleted ?? false;
  const delivery = await notificationStatus();
  return openDialog({kind: 'form', title: context.ownerKind === 'series'
    ? localizedLabels("tasks.recurringTaskReminders") : localizedLabels("tasks.taskReminders"),
    message: delivery.configurationState === 'unreadable' ? localizedLabels("tasks.notificationSettingsCouldNotBeReadCheckSettings")
      : !delivery.supported ? localizedLabels("tasks.remindersAreKeptInTheNotificationCenterOn")
      : !delivery.enabled ? localizedLabels("tasks.notificationsArePausedEnableThemInSettingsGeneral")
      : localizedLabels("tasks.remindersAppearInTheNotificationCenterWhileReeflat"),
    fields: [{key: 'selection', kind: 'choice', label: localizedLabels("tasks.reminder"), initial: 'done',
      choices: [...page.items.map((row, i) => ({key: 'reminder' + i, label: reminderLabel(row)})),
        ...(!deleted && (context.ownerKind === 'series' || owner.deletedAt === null) ? [{key: 'new', label: localizedLabels("tasks.addReminder")}] : []),
        ...(page.nextCursor ? [{key: 'next', label: localizedLabels("tasks.nextPage")}] : []),
        {key: 'switch', label: deleted ? localizedLabels("tasks.activeReminders") : localizedLabels("tasks.deletedReminders")},
        {key: 'done', label: localizedLabels("tasks.done")}]}]},
    'select-reminder', {...context, deleted, items: page.items, nextCursor: page.nextCursor}, 'dismissed');
}
registerTask('open-stopped-reminders', ({id}) => reminderPrompt({ownerKind: 'series', ownerId: id}));
registerTask('open-reminders', async input => {
  if (input.seriesId) return reminderPrompt({ownerKind: 'series', ownerId: input.seriesId});
  const current = await task(input.id, true);
  return reminderPrompt({ownerKind: current.seriesId ? 'series' : 'task',
    ownerId: current.seriesId ?? current.taskId});
});
registerTask('select-reminder', async input => {
  if (!input.confirmed || input.values.selection === 'done') return null;
  const {ownerKind, ownerId, deleted, items, nextCursor} = input.context;
  if (input.values.selection === 'switch') return reminderPrompt({ownerKind, ownerId, deleted: !deleted});
  if (input.values.selection === 'next') {
    if (!nextCursor) rejectOperation('invalid_argument');
    return reminderPrompt({ownerKind, ownerId, deleted, cursor: nextCursor});
  }
  const isNew = input.values.selection === 'new';
  const record = isNew ? null : items.find((_, i) => input.values.selection === 'reminder' + i);
  if (!isNew && !record || isNew && deleted) rejectOperation('invalid_argument');
  const reminderId = record?.reminderId ?? await newId();
  const seconds = record?.offsetSecondsBefore ?? 600;
  return openDialog({kind: 'form', title: isNew ? localizedLabels("tasks.addReminder")
    : deleted ? localizedLabels("tasks.restoreReminder") : localizedLabels("tasks.editReminder"),
    fields: [
      {key: 'anchor', kind: 'choice', label: localizedLabels("tasks.relativeTo"), initial: record?.anchorKind ?? 'due',
        choices: [{key: 'start', label: localizedLabels("tasks.start2")}, {key: 'due', label: localizedLabels("tasks.due2")}]},
      {key: 'seconds', kind: 'number', label: localizedLabels("tasks.secondsBefore2"), initial: seconds},
      {key: 'enabled', kind: 'toggle', label: localizedLabels("tasks.enabled"), initial: record?.enabled ?? true},
      ...(!isNew && !deleted ? [{key: 'remove', kind: 'toggle',
        label: localizedLabels("tasks.deleteThisReminder"), initial: false}] : []),
    ]}, 'save-reminder', {ownerKind, ownerId, reminderId, expectedRevision: record?.revision ?? 0,
      requestId: await newId(), action: isNew ? 'create' : deleted ? 'restore' : 'update'}, 'finish-save');
});
registerTask('save-reminder', async input => {
  if (!input.confirmed) return null;
  const action = input.values.remove === true ? 'delete' : input.context.action;
  return reminderWrite({...input.context, action, ...(action === 'delete' ? {} : {values: {
    anchorKind: input.values.anchor, offsetSecondsBefore: Number(input.values.seconds), enabled: input.values.enabled,
  }})});
});

async function notificationPlan(kind, input) {
  const ownerField = kind + 'Id';
  const related = {
    typeKey:'task', owner:ownerField, ...(kind === 'series' ? {match:'seriesId'} : {}),
    timing:{active:'enabled', offset:'offsetSecondsBefore', choose:'anchorKind',
      columns:{start:'startAt', due:'dueAt'}, condition:'statusKey', equals:'open',
      fromMs:input.fromMs ?? 0, untilMs:input.untilMs ?? 253402300800000},
  };
  const page = await listRecords(reminderType(kind), {window:true, related, limit:5, cursor:input.cursor});
  const items = [];
  for (const reminder of page.items) {
    if (!reminder.enabled) continue;
    let owner;
    try {
      owner = await getRecord(kind, reminder[ownerField], {includeDeleted: true});
    } catch (error) {
      if (error?.code === 'not_found') continue;
      throw error;
    }
    if (!owner || owner.deletedAt != null) continue;
    let current = owner;
    if (kind === 'task') {
      if (owner.seriesId) continue;
    } else {
      const tasks = await listRecords('task', {limit: 2, filters: [
        eq('seriesId', reminder[ownerField]), eq('statusKey', 'open'),
      ]});
      if (tasks.totalCount > 1) rejectOperation('conflict');
      current = tasks.items[0];
    }
    if (!current || current.statusKey !== 'open') continue;
    const anchor = reminder.anchorKind === 'start' ? current.startAt : current.dueAt;
    if (!anchor) continue;
    const fire = new Date(Date.parse(anchor) - reminder.offsetSecondsBefore * 1000);
    let title = current.title.slice(0, 512);
    if (/[\uD800-\uDBFF]$/.test(title)) title = title.slice(0, -1);
    items.push({id: reminder.reminderId, occurrenceKey: current.taskId + "@" + fire.toISOString(), fireAt: fire.toISOString(),
      title: {en: title, zh: title}, target: {sourceKey:"task", entityId:current.taskId},
      body: localizedLabels(reminder.anchorKind === 'start' ? "tasks.reminderStartsSoon" : "tasks.reminderDueSoon", [reminder.offsetSecondsBefore])});
  }
  return {items, nextCursor: page.nextCursor};
}
registerTask('reminder-conflicts', notificationConflicts);
registerNotificationSource('ordinary-notifications', input => notificationPlan('task', input));
registerNotificationSource('series-notifications', input => notificationPlan('series', input));
