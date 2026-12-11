import {localizedLabels} from '../i18n/messages.mts';
import {
  deleteFile, fileWriteOutcome, listCalendarSources, listFiles, newId, openDialog, readCalendarSource,
  readTextFile, registerEntitySource, registerNotificationSource, registerOperation, registerView, rejectOperation, writeTextFile,
} from '@reeflat/plugin';

const pageSize = 5;
let eventCache = {state:null, records:new Map(), ordered:[], latestEnd:[], reminders:[]};
const dateField = (key, message, initial) => ({key, label:localizedLabels(message), kind:'dateTime', initial});
const invalid = () => rejectOperation('invalid_argument');

function operation(key, handle) {
  registerOperation(key, async input => {
    try {
      return await handle(input);
    } catch (error) {
      if (typeof error?.code === 'string') rejectOperation(error.code);
      throw error;
    }
  });
}

function instant(value) {
  if (typeof value !== 'string' || !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{3})?Z$/.test(value)) invalid();
  const date = new Date(value);
  if (!Number.isFinite(date.valueOf()) || date.toISOString() !== (value.length === 20 ? value.slice(0, -1) + '.000Z' : value)) invalid();
  return date.toISOString();
}

function reminderTime(value) {
  if (value === null) return null;
  const valueAt = instant(value);
  if (Date.parse(valueAt) < 0) invalid();
  return valueAt;
}

function windowRange(input) {
  const from = instant(input.from), until = instant(input.until);
  const duration = Date.parse(until) - Date.parse(from);
  if (duration <= 0 || duration > 372 * 86400000) invalid();
  return {from, until};
}

function eventBoundary(length, precedes) {
  let low = 0, high = length;
  while (low < high) {
    const mid = Math.floor((low + high) / 2);
    if (precedes(mid)) low = mid + 1;
    else high = mid;
  }
  return low;
}

async function events(input) {
  const {from, until} = windowRange(input);
  const current = await eventSnapshot();
  const first = eventBoundary(current.ordered.length, index => current.latestEnd[index] <= from);
  const last = eventBoundary(current.ordered.length, index => current.ordered[index].startAt < until);
  const matching = current.ordered.slice(first, last).filter(event => event.endAt > from);
  let offset = 0;
  if (input.cursor) {
    let cursor;
    try { cursor = JSON.parse(input.cursor); } catch { invalid(); }
    if (!cursor || cursor.state !== current.state || cursor.from !== from || cursor.until !== until ||
        !Number.isSafeInteger(cursor.offset) || cursor.offset < 1 || cursor.offset >= matching.length) {
      rejectOperation('conflict');
    }
    offset = cursor.offset;
  }
  const next = offset + pageSize;
  return {items:matching.slice(offset, next), totalCount:matching.length,
    nextCursor:next < matching.length ? JSON.stringify({state:current.state, from, until, offset:next}) : null};
}

async function ownEvent(eventId, metadata) {
  const file = await readTextFile(eventId, metadata ? {revision:metadata.revision} : {});
  if (file.fileExtension !== 'json' || file.mime !== 'application/json' ||
      (metadata && file.versionId !== metadata.versionId)) rejectOperation('conflict');
  let values;
  try { values = JSON.parse(file.text); } catch { invalid(); }
  if (values?.eventId !== eventId || typeof values.title !== 'string' || !values.title.trim() ||
      Array.from(values.title).length > 160) invalid();
  const startAt = instant(values.startAt), endAt = instant(values.endAt), reminderAt = reminderTime(values.reminderAt);
  if (startAt >= endAt) invalid();
  return {eventId, title:values.title, startAt, endAt, reminderAt, revision:file.revision, versionId:file.versionId};
}

async function eventSnapshot() {
  const limit = 16;
  let page = await listFiles({limit});
  const state = page.state;
  if (state === eventCache.state) return eventCache;
  const records = new Map();
  for (;;) {
    if (page.state !== state) rejectOperation('conflict');
    for (const file of page.items) {
      if (file.fileExtension !== 'json' || file.mime !== 'application/json') continue;
      const cached = eventCache.records.get(file.fileId);
      records.set(file.fileId, cached?.versionId === file.versionId ? cached : await ownEvent(file.fileId, file));
    }
    if (!page.nextCursor) break;
    page = await listFiles({limit, cursor:page.nextCursor});
  }
  const ordered = [...records.values()].sort((left, right) => left.startAt.localeCompare(right.startAt) || left.eventId.localeCompare(right.eventId));
  let end = '';
  const latestEnd = [];
  for (const event of ordered) {
    if (event.endAt > end) end = event.endAt;
    latestEnd.push(end);
  }
  const reminders = ordered.filter(event => event.reminderAt !== null)
    .sort((left, right) => left.reminderAt.localeCompare(right.reminderAt) || left.eventId.localeCompare(right.eventId));
  eventCache = {state, records, ordered, latestEnd, reminders};
  return eventCache;
}

async function eventNotifications(input) {
  const {state, reminders} = await eventSnapshot();
  let offset = 0;
  if (input.cursor) {
    let cursor;
    try { cursor = JSON.parse(input.cursor); } catch { invalid(); }
    if (!cursor || cursor.state !== state || !Number.isSafeInteger(cursor.offset) || cursor.offset < 1 || cursor.offset >= reminders.length) {
      rejectOperation('conflict');
    }
    offset = cursor.offset;
  }
  const next = offset + pageSize;
  return {
    items: reminders.slice(offset, next).map(event => ({
      id:event.eventId, occurrenceKey:'event', fireAt:event.reminderAt,
      title:{en:event.title, zh:event.title}, body:localizedLabels("calendar.reminder"),
      target:{sourceKey:'event', entityId:event.eventId},
    })),
    nextCursor:next < reminders.length ? JSON.stringify({state, offset:next}) : null,
  };
}

async function checkEventVersion(eventId, expectedRevision, expectedVersionId) {
  const current = await ownEvent(eventId);
  if (current.revision !== expectedRevision || current.versionId !== expectedVersionId) rejectOperation('conflict');
  return current;
}

function confirmedEvent(ack, eventId, requestId) {
  if (ack.status !== 'committed' || ack.fileId !== eventId || ack.requestId !== requestId) {
    rejectOperation('plugin_outcome_unknown');
  }
  return {...ack, eventId};
}

async function saveEvent({eventId, requestId, expectedRevision, expectedVersionId, title, startAt, endAt, reminderAt}) {
  title = typeof title === 'string' ? title.trim() : '';
  startAt = instant(startAt);
  endAt = instant(endAt);
  if (!title || Array.from(title).length > 160 || startAt >= endAt || expectedRevision < 0) invalid();
  const {state} = await listFiles({limit:1});
  const existing = expectedRevision ? await checkEventVersion(eventId, expectedRevision, expectedVersionId) : null;
  const reminder = reminderAt === undefined ? existing?.reminderAt ?? null : reminderTime(reminderAt);
  const ack = await writeTextFile({
    fileId:eventId, requestId, expectedRevision, expectedState:state, fileExtension:'json', mime:'application/json',
    ...(expectedRevision === 0 ? {path:'events/' + eventId + '.json'} : {}),
    text:JSON.stringify({eventId, title, startAt, endAt, reminderAt:reminder}),
  });
  return confirmedEvent(ack, eventId, requestId);
}

async function removeEvent({eventId, requestId, expectedRevision, expectedVersionId}) {
  const {state} = await listFiles({limit:1});
  await checkEventVersion(eventId, expectedRevision, expectedVersionId);
  return confirmedEvent(await deleteFile({fileId:eventId, requestId, expectedRevision, expectedState:state}), eventId, requestId);
}

async function openEvent(input) {
  if (input.id !== undefined && input.eventId !== undefined && input.id !== input.eventId) invalid();
  const selected = input.id ?? input.eventId;
  const existing = selected === undefined ? null : await ownEvent(selected);
  const startAt = existing?.startAt ?? instant(input.startAt);
  const endAt = existing?.endAt ?? instant(input.endAt);
  if (startAt >= endAt) invalid();
  const requestId = await newId(), eventId = existing?.eventId ?? await newId();
  return openDialog({
    kind:'form', title:existing ? localizedLabels("calendar.editEvent") : localizedLabels("calendar.newEvent"),
    fields:[
      {key:'title', label:localizedLabels("calendar.title"), kind:'text', initial:existing?.title ?? ''},
      dateField('start', "calendar.startTime", startAt),
      dateField('end', "calendar.endTime", endAt),
      {key:'reminder-enabled', label:localizedLabels("calendar.reminder"), kind:'toggle', initial:existing?.reminderAt != null},
      {...dateField('reminder', "calendar.reminderTime", existing?.reminderAt ?? startAt),
        reminder:{enabledBy:'reminder-enabled',provider:'calendar',notificationId:eventId,registered:existing?.reminderAt != null}},
    ],
  }, 'submit-event', {eventId, requestId, expectedRevision:existing?.revision ?? 0,
    ...(existing ? {expectedVersionId:existing.versionId} : {})});
}

async function confirmDelete({eventId}) {
  const record = await ownEvent(eventId);
  return openDialog({kind:'confirm', title:localizedLabels("calendar.deleteEvent2"), message:{en:record.title,zh:record.title}},
    'submit-event', {eventId, requestId:await newId(), expectedRevision:record.revision,
      expectedVersionId:record.versionId, remove:true});
}

registerView('main');
registerEntitySource('event');
registerNotificationSource('event-notifications', eventNotifications);
operation('events', events);
operation('save-event', saveEvent);
operation('delete-event', removeEvent);
operation('outcome', ({requestId}) => fileWriteOutcome(requestId));
operation('sources', ({after}) => listCalendarSources(after));
operation('source-items', ({provider, range}) => readCalendarSource(provider, range));
operation('open-event', openEvent);
operation('confirm-delete', confirmDelete);
operation('submit-event', input => !input.confirmed ? null : input.context.remove
  ? removeEvent(input.context) : saveEvent({...input.context, title:input.values.title,
    startAt:input.values.start, endAt:input.values.end, reminderAt:input.values['reminder-enabled'] ? input.values.reminder : null}));
