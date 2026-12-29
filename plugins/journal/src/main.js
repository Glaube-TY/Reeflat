import {
 deleteFile, restoreFile, fileWriteOutcome, fileWriteState, listFiles, lookupData, newId, readTextFile, readTextFileChunk,
 beginFileWrite, appendFileWrite, commitFileWrite, discardFileUpload, rebuildFileTextIndex, searchFiles,
 readFileWriteTextChunk, pendingFileWrites, writeTextFile, loadData, removeData, saveData,
 dataWriteOutcome, forgetScopedData, pendingScopedData, reconcileScopedData, reconcileFileWrite,
 registerOperation, registerView, rejectOperation,
} from '@reeflat/plugin';
import {createAssetService} from '../../../sdk/plugin/assets.js';
import {dateInput, isDay} from './dates.js';

const mime = 'application/vnd.reeflat.journal-entry+json';
const movedMime = 'application/vnd.reeflat.journal-entry-moved+json';
const dateMime = 'application/vnd.reeflat.journal-date+json';
const draftFile = 'draft.json';
const localDraft = {scope: 'device'};
const stagedInput = new Map();
function bytes(text) {
 let total = 0;
 for (const character of text) {
  const point = character.codePointAt(0);
  total += point < 128 ? 1 : point < 2048 ? 2 : point < 65536 ? 3 : 4;
 }
 return total;
}

function chunkEnd(text, offset, maxUnits) {
 const end = Math.min(text.length, offset + maxUnits);
 return end < text.length && /[\uD800-\uDBFF]/.test(text[end - 1]) ? end - 1 : end;
}
const {registerAssets, assetRecord, currentAsset} = createAssetService('application/vnd.reeflat.journal-resource+json');

function register(key, handler) {
 registerOperation(key, async input => {
  try { return await handler(input); }
  catch (error) {
   if (typeof error?.code === 'string') rejectOperation(error.code);
   throw error;
  }
 });
}

function details({day, minutes, mood}) {
 if (!isDay(day) || !Number.isInteger(minutes) || minutes < 0 || minutes > 1439 ||
     mood !== null && !['good', 'calm', 'neutral', 'low', 'tired'].includes(mood)) rejectOperation('invalid_argument');
 return {day, minutes, mood};
}

function fields(input) {
 const {body} = input;
 if (typeof body !== 'string' || !body.isWellFormed() || body.includes(String.fromCharCode(0)) ||
     !body.trim() && input.mood === null) rejectOperation('invalid_argument');
 return {...details(input), body};
}

register('input-frame', async ({transferId, offset, text, start, revision}) => {
 if (!uuid.test(transferId) || typeof text !== 'string' || !text.isWellFormed() || text.includes('\0')) rejectOperation('invalid_argument');
 if (start) {
  if (offset !== 0 || text || start.body || !uuid.test(start.entryId)) rejectOperation('invalid_argument');
  if (typeof start.totalBytes !== 'string' && !Number.isSafeInteger(start.totalBytes) || !/^[1-9]\d{0,18}$/.test(String(start.totalBytes))) rejectOperation('invalid_argument');
  const total = BigInt(start.totalBytes);
  if (start.draft) return beginFileWrite({requestId:transferId, fileId:transferId, expectedRevision:0,
   fileExtension:'txt', mime:'text/plain', path:'drafts/'+transferId+'.txt', totalBytes:String(total)});
  if (start.requestId !== transferId) rejectOperation('invalid_argument');
  const header = JSON.stringify(details(start)) + '\n';
  const identity = await entryIdentity(start, start);
  const upload = await beginFileWrite({...identity,totalBytes:String(total + BigInt(bytes(header)))});
  if (upload.status !== 'uploading' || upload.receivedBytes !== 0) rejectOperation('plugin_outcome_unknown');
  return appendFileWrite({requestId:transferId,revision:upload.revision,offset:0,text:header});
 }
 if (revision !== undefined) {
  if (!text) rejectOperation('invalid_argument');
  return appendFileWrite({requestId:transferId,offset,revision,text});
 }
 if (offset !== 0 || !text || bytes(text) > 8192 || stagedInput.has(transferId)) rejectOperation('conflict');
 if (stagedInput.size >= 8) rejectOperation('busy');
 stagedInput.set(transferId, text);
 return text.length;
});

function takeBody({body, transferId}) {
 if (transferId === undefined) return body;
 const input = stagedInput.get(transferId);
 stagedInput.delete(transferId);
 if (input === undefined || body !== '') rejectOperation('invalid_argument');
 return input;
}

function decodeEntry(text) {
 const line = text.indexOf('\n');
 return line < 0 ? JSON.parse(text) : {...JSON.parse(text.slice(0, line)), body: text.slice(line + 1)};
}

function dayPath(day) {
 const [year, month, date] = dateInput(day).split('-');
 return 'entries/' + month + '/' + date + '/' + year;
}

function filePath(day, minutes, entryId) {
 return dayPath(day) + '/' + String(minutes).padStart(4, '0') + '-' + entryId + '.json';
}

function entryLocation(file) {
 const path = /^entries\/(\d{2})\/(\d{2})\/(\d{4})\/(\d{4}|date)-([0-9a-f-]{36})\.(json|ref)$/.exec(file?.path ?? '');
 if (!path) return null;
 const day = Number(path[3] + path[1] + path[2]);
 if (!isDay(day)) return null;
 if (file.mime === dateMime && path[4] === 'date' && path[6] === 'ref') return {day, entryId: path[5], link: true};
 if (isEntryMime(file.mime) && path[4] !== 'date' && path[6] === 'json' && file.fileId === path[5]) return {day, entryId: file.fileId, link: false};
 return null;
}

const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const isEntryMime = value => value === mime || value === movedMime;
const datePath = (day, entryId) => dayPath(day) + '/date-' + entryId + '.ref';

const readPart = (entryId, options) => readTextFileChunk(entryId, {...options, maxTextBytes: options.offset ? 8192 : 1500});

async function entryFile(entryId, options = {}) {
 try {
  const part = await readPart(entryId, options);
  const location = entryLocation(part);
  if (!location || location.link) return null;
  const file = part.nextOffset !== null && !part.text.includes('\n') ? await readTextFile(entryId, {...options, revision: part.revision}) : part;
  const value = decodeEntry(file.text);
  if ((location.day === value.day) !== (file.mime === mime) || typeof value.body !== 'string') rejectOperation('invalid_argument');
  return {file, value: {...details(value), body: value.body, entryId, revision: file.revision, versionId: file.versionId}, nextOffset: file.nextOffset ?? null};
 } catch (error) {
  if (error?.code === 'not_found') return null;
  throw error;
 }
}

register('entry', async ({entryId, revision, versionId:expectedVersion, deleted = false, offset}) => {
 const options = {...(revision === undefined ? {} : {revision}), ...(deleted ? {deleted} : {})};
 if (offset !== undefined) {
  if (revision === undefined || offset <= 0) rejectOperation('invalid_argument');
  const part = await readTextFileChunk(entryId, {...options,offset,maxTextBytes:expectedVersion?1500:8192});
  if (expectedVersion && part.versionId!==expectedVersion) rejectOperation('conflict');
  if (!entryLocation(part) || !isEntryMime(part.mime)) rejectOperation('not_found');
  const {text, nextOffset, versionId} = part;
  return {text, nextOffset, versionId};
 }
 const record = await entryFile(entryId, options);
 if (!record) return null;
 if (expectedVersion && record.file.versionId!==expectedVersion) rejectOperation('conflict');
 if (record.nextOffset === null) return record.value;
 const header = record.file.text.slice(0, record.file.text.indexOf('\n') + 1);
 return {...record.value, nextOffset:record.nextOffset, bodyBytes:String(BigInt(record.file.size) - BigInt(bytes(header)))};
});

async function datedEntry(file, byDate, deleted) {
 const location = entryLocation(file);
 if (!location || location.link && !byDate || byDate && file.mime === movedMime) return null;
 const record = await entryFile(location.entryId, location.link ? {} : {revision: file.revision, ...(deleted ? {deleted} : {})});
 if (!record || location.link && record.value.day !== location.day) return null;
 if (!location.link && record.file.versionId !== file.versionId) rejectOperation('conflict');
 return record.value;
}

const summary = (entry, around = 0) => ({...entry, body: [...entry.body.slice(Math.max(0, around - 90))].slice(0, 360).join('')});

register('entries', async ({day, anniversary, before, cursor, deleted = false, from, through}) => {
 if (day !== undefined && !isDay(day) || anniversary !== undefined && !isDay(20000000 + anniversary) ||
     day !== undefined && anniversary !== undefined || before !== undefined && (!isDay(before) || anniversary === undefined) ||
     (from !== undefined || through !== undefined) && (!isDay(from) || !isDay(through) || from > through || day !== undefined || anniversary !== undefined) ||
     deleted && (day !== undefined || anniversary !== undefined)) rejectOperation('invalid_argument');
 const matching = anniversary === undefined ? null : String(anniversary).padStart(4, '0');
 const sameMonth = !deleted && from !== undefined && Math.floor(from / 100) === Math.floor(through / 100);
 const exactDay = day ?? (sameMonth && from === through ? from : undefined);
 const pathPrefix = exactDay !== undefined ? dayPath(exactDay) : matching ?
  'entries/' + matching.slice(0, 2) + '/' + matching.slice(2) : sameMonth ? 'entries/' + dateInput(from).slice(5, 7) : 'entries';
 const page = await listFiles({pathPrefix, cursor, limit: 6, deleted, newestDeleted: deleted});
 const items = [];
 for (const file of page.items) {
  const location = entryLocation(file);
  if (!location || before !== undefined && location.day >= before) continue;
  if (from !== undefined && (sameMonth || file.mime === mime) && (location.day < from || location.day > through)) continue;
  const value = await datedEntry(file, day !== undefined || !!matching || sameMonth, deleted);
  if (value && (from === undefined || value.day >= from && value.day <= through)) items.push(summary(value));
 }
 return {items, nextCursor: page.nextCursor};
});

register('month-days', async ({from, until, cursor}) => {
 if (!isDay(from) || !isDay(until) && until !== 100000101 || until <= from || from % 100 !== 1)
  rejectOperation('invalid_argument');
 const page = await listFiles({pathPrefix: 'entries/' + dateInput(from).slice(5, 7), cursor, limit: 16});
 const days = new Set();
 for (const file of page.items) {
  const location = entryLocation(file);
  if (!location || location.day < from || location.day >= until || days.has(location.day)) continue;
  if (file.mime === mime || location.link && await datedEntry(file, true, false)) days.add(location.day);
 }
 return {days: [...days], nextCursor: page.nextCursor};
});

register('index', async ({cursor}) => rebuildFileTextIndex({cursor}));
register('find', async ({query, cursor}) => {
 const value = query.trim();
 if (!value || value.length > 160) rejectOperation('invalid_argument');
 const needle = value.split(/["\\]/).reduce((best, word) => word.trim().length > best.length ? word.trim() : best, '') || value;
 const page = await searchFiles({query: needle, literal: true, limit: 5, cursor});
 const items = [];
 for (const hit of page.items) {
  const record = await entryFile(hit.fileId);
  if (!record) continue;
  if (record.file.versionId !== hit.versionId) rejectOperation('conflict');
  let text = record.value.body, offset = record.nextOffset;
  for (;;) {
   const index = text.toLowerCase().indexOf(value.toLowerCase());
   if (index >= 0) { items.push(summary({...record.value, body:text}, index)); break; }
   if (offset === null) break;
   const part = await readPart(hit.fileId, {offset, revision:record.value.revision});
   if (part.versionId !== hit.versionId || part.nextOffset !== null && BigInt(part.nextOffset) <= BigInt(offset)) rejectOperation('conflict');
   text = text.slice(-value.length-90) + part.text;
   offset = part.nextOffset;
  }
 }
 return {items, nextCursor: page.nextCursor};
});

async function checkVersion(input, deleted = false) {
 const {state} = await listFiles({pathPrefix: 'entries', limit: 1});
 const record = await entryFile(input.entryId, deleted ? {deleted} : {});
 if (!record || record.file.revision !== input.revision || record.file.versionId !== input.versionId) rejectOperation('conflict');
 return {state, file: record.file};
}

function confirmed(ack, fileId) {
 if (ack.conflicted || ack.status === 'superseded') rejectOperation('conflict');
 if (ack.status !== 'committed' || ack.fileId !== fileId) rejectOperation('plugin_outcome_unknown');
 return {revision: ack.revision, versionId: ack.versionId};
}

async function hasDate(path) {
 const link = await lookupData(path);
 if (link && (link.deleted || link.mime !== dateMime)) rejectOperation('conflict');
 return !!link;
}

async function createDateLink(path, entryId) {
 const fileId = await newId();
 const requestId = await newId();
 confirmed(await writeTextFile({fileId, requestId, expectedRevision: 0, fileExtension: 'ref', path, mime: dateMime, text: entryId}), fileId);
}

async function writeEntry(identity, value) {
 const inline = JSON.stringify(value);
 if (bytes(inline) <= 4000 && bytes(JSON.stringify(inline)) <= 14800) return writeTextFile({...identity, text: inline});
 const text = JSON.stringify(details(value)) + '\n' + value.body;
 let upload = await beginFileWrite({...identity, totalBytes: bytes(text)});
 if (upload.status !== 'uploading') return upload;
 if (upload.receivedBytes !== 0) rejectOperation('plugin_outcome_unknown');
 for (let offset = 0; offset < text.length;) {
  const end = chunkEnd(text, offset, 1800);
  upload = await appendFileWrite({requestId: identity.requestId, revision: upload.revision, offset: upload.receivedBytes, text: text.slice(offset, end)});
  offset = end;
 }
 return commitFileWrite({requestId: identity.requestId, revision: upload.revision});
}

async function entryIdentity(input, value) {
 const {entryId, requestId, revision} = input;
 let path = filePath(value.day, value.minutes, entryId), expectedState, contentMime = mime;
 if (revision !== 0) {
  let current = await checkVersion(input);
  path = current.file.path;
  if (entryLocation(current.file).day !== value.day) {
   const pathForDay = datePath(value.day, entryId);
   if (!await hasDate(pathForDay)) {
    await createDateLink(pathForDay, entryId);
    current = await checkVersion(input);
    if (!await hasDate(pathForDay)) rejectOperation('conflict');
   }
   contentMime = movedMime;
  }
  expectedState = current.state;
 }
 return {fileId:entryId, requestId, expectedRevision:revision, fileExtension:'json', mime:contentMime, path, expectedState};
}

register('save-entry', async input => {
 const {entryId, requestId, revision} = input;
 if (input.transferId === requestId) {
  const state = await fileWriteState(requestId);
  if (state.status !== 'uploading' || !state.ready || input.body || state.fileId !== entryId ||
      state.expectedRevision !== revision || !entryLocation({...state,mime})) rejectOperation('conflict');
  if (revision) await checkVersion(input);
  const first = await readFileWriteTextChunk(requestId,{revision:state.revision,offset:0});
  if (!first.text.startsWith(JSON.stringify(details(input)) + '\n')) rejectOperation('conflict');
  return confirmed(await commitFileWrite({requestId,revision:state.revision}),entryId);
 }
 const value = fields({...input, body:takeBody(input)});
 return confirmed(await writeEntry(await entryIdentity(input,value),value),entryId);
});

for (const [key, operation, deleted] of [['remove-entry', deleteFile, false], ['restore-entry', restoreFile, true]]) {
 register(key, async input => {
  const {entryId, requestId, revision} = input;
  const {state} = await checkVersion(input, deleted);
  const result = await operation({fileId: entryId, requestId, expectedRevision: revision, expectedState: state});
  return {entryId, revision: confirmed(result, entryId).revision};
 });
}

register('entry-outcome', async ({requestId, entryId, revision, resume = false}) => {
 let state;
 try { state = await fileWriteOutcome(requestId); }
 catch (error) {
  if (error?.code === 'not_found') return null;
  throw error;
 }
 if (state.status === 'unknown' && entryId !== undefined) {
  if (resume) {
   const upload = await fileWriteState(requestId);
   if (upload.status === 'uploading') {
    if (upload.fileId !== entryId || upload.expectedRevision !== revision || !entryLocation({...upload, mime})) rejectOperation('conflict');
    if (upload.ready) state = await commitFileWrite({requestId, revision: upload.revision});
    else {
     const draft = await loadData(draftFile, localDraft);
     if (draft?.entryId === entryId && draft.attempt?.requestId === requestId) {
      await discardFileUpload({requestId, fileId: entryId, revision: upload.revision});
      return {outcome: 'rejected', error: 'upload_incomplete', revision: null, versionId: null};
     }
    }
   }
  }
  if (state.status === 'unknown') state = await reconcileFileWrite({requestId, fileId: entryId, expectedRevision: revision});
 }
 if (state.status === 'committed' && !state.conflicted) return {outcome: 'confirmed', error: null, revision: state.revision, versionId: state.versionId};
 if (state.status === 'superseded' || state.conflicted) return {outcome: 'rejected', error: 'conflict', revision: null, versionId: null};
 return {outcome: 'unknown', error: null, revision: null, versionId: null};
});

async function reconcileDraft() {
 for (const input of await pendingScopedData()) {
  if (input.scope !== 'device' || !input.path.endsWith('/' + draftFile) && input.path !== draftFile) continue;
  const result = await dataWriteOutcome(input.requestId, localDraft);
  if (result?.status === 'uploading' && !result.ready) continue;
  if (result?.status === 'uploading' || result?.status === 'unknown') await reconcileScopedData(input.requestId);
  const checked = await dataWriteOutcome(input.requestId, localDraft);
  if (['committed','rejected','superseded'].includes(checked?.status)) await forgetScopedData(input.requestId);
 }
}

async function recoverableDraft() {
 const draft = await loadData(draftFile, localDraft);
 if (draft) return draft;
 for (const requestId of await pendingFileWrites()) {
  const pending = await fileWriteState(requestId);
  if (!entryLocation(pending) || !isEntryMime(pending.mime) || pending.status !== 'unknown' || pending.deleted) continue;
  const frame = await readFileWriteTextChunk(requestId, {offset:0,maxTextBytes:8192});
  const baseline = pending.expectedRevision ? await entryFile(pending.fileId, {revision: pending.expectedRevision}) : null;
  const value = decodeEntry(frame.text);
  return {
   ...details(value), body:value.body, entryId: pending.fileId, revision: pending.expectedRevision, versionId: baseline?.value.versionId ?? null,
   attempt: {requestId, revision: pending.expectedRevision}, conflict: false,
   ...(frame.nextOffset === null ? {} : {nextOffset:frame.nextOffset,token:requestId})
  };
 }
 return null;
}

async function draftPage(value) {
 if (!value?.uploadId) return value;
 const {uploadId,uploadRevision,...draft} = value;
 const frame = await readFileWriteTextChunk(uploadId,{offset:0,revision:uploadRevision,maxTextBytes:8192});
 return {...draft,body:frame.text,nextOffset:frame.nextOffset,token:uploadId};
}

register('draft', async ({offset, token}) => {
 if (offset === undefined) return draftPage(await recoverableDraft());
 const value = await recoverableDraft();
 if (!token || token !== (value?.uploadId ?? value?.token)) rejectOperation('conflict');
 const options = {offset,maxTextBytes:8192,...(value.uploadId ? {revision:value.uploadRevision} : {})};
 const frame = await readFileWriteTextChunk(token,options);
 return {body:frame.text,nextOffset:frame.nextOffset,token};
});

async function retireDraft(value) {
 if (value?.uploadId) await discardFileUpload({requestId:value.uploadId,fileId:value.uploadId,revision:value.uploadRevision});
}

register('protect-draft', async ({previousEntryId,transferId,...input}) => {
 const previous = await loadData(draftFile, localDraft);
 if (previous && previous.entryId !== input.entryId && previous.entryId !== previousEntryId) rejectOperation('conflict');
 if (transferId) {
  const state = await fileWriteState(transferId);
  if (!state.ready || input.body || state.fileId !== transferId || state.path !== 'drafts/'+transferId+'.txt') rejectOperation('conflict');
  input.uploadId = transferId;
  input.uploadRevision = state.revision;
 }
 await saveData(draftFile, input, localDraft);
 if (previous?.uploadId !== transferId) await retireDraft(previous);
 return null;
});
register('clear-draft', async ({entryId}) => {
 const draft = await loadData(draftFile, localDraft);
 if (draft?.entryId === entryId) {
  await removeData(draftFile, localDraft);
  await retireDraft(draft);
 }
 return null;
});
register('recover-draft', async () => {
 await reconcileDraft();
 return draftPage(await loadData(draftFile, localDraft));
});

registerAssets((key, handler) => {
 if (['asset-begin','asset-append','asset-state','asset-commit','asset-read'].includes(key)) register(key, handler);
});
register('attachment', async ({assetId}) => currentAsset(await assetRecord(assetId)));

register('open-source-entry', async ({id}) => {
 if (!uuid.test(id) || !await entryFile(id)) rejectOperation('not_found');
 return {id};
});
registerView('main');
