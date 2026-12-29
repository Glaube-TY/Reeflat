import {allocate,assetRuntime} from '../../../apps/ui/view-resources';
import {frameOffset,textBytes,textFrames} from '../../../apps/ui/text-frames';
import {OperationError, type Invoke} from '../../../packages/contracts/src/index';
import {AssetImportError, createAssetClient} from '../../../sdk/plugin/assets-client';
import {referenceMarkdown} from '../../../packages/markdown/src/reference-title';

export const moods = {
 good: "journal.happy", calm: "journal.calm", neutral: "journal.okay",
 low: "journal.low", tired: "journal.tired",
} as const;
export type Mood = keyof typeof moods;
export type Entry = {
 entryId: string;
 revision: number;
 versionId: string | null;
 day: number;
 minutes: number;
 body: string;
 mood: Mood | null;
};
export type Attempt = {requestId: string; revision: number};
export type Draft = Entry & {attempt: Attempt | null; conflict: boolean};
export type Page<T> = {items:T[];nextCursor:string|null;loading?:boolean};
export type EntryFilter = {day?:number;anniversary?:number;before?:number;deleted?:boolean;from?:number;through?:number;mood?:Mood};
export type DayCounts = [number,[Mood|null,number][]];
type Month = {days:number[];groups:DayCounts[];samples:[string,string,number,number,number,Mood|null,string][];loading?:boolean;nextCursor:string|null};
type Outcome = {outcome: 'confirmed' | 'rejected' | 'unknown'; revision: number | null; versionId: string | null; error: string | null};
export type {Translator as Translate} from '../i18n/messages.mts';
export function draftFrom(entry: Entry): Draft {
 const {entryId, revision, versionId, day, minutes, body, mood} = entry;
 return {entryId, revision, versionId, day, minutes, body, mood, attempt: null, conflict: false};
}

export async function blankEntry(day: number): Promise<Entry> {
 const now = new Date();
 return {entryId: await allocate(), revision: 0, versionId: null, day, minutes: now.getHours() * 60 + now.getMinutes(), body: '', mood: null};
}

export function sameInput(a: Entry, b: Entry) {
 return a.day === b.day && a.minutes === b.minutes && a.body === b.body && a.mood === b.mood;
}


export function isRejected(error: unknown): error is OperationError {
 return error instanceof OperationError && [
  'conflict', 'not_found', 'forbidden', 'invalid_argument', 'body_too_large', 'protected_input_quota_exceeded', 'input_transfer_failed',
 ].includes(error.code);
}

export function journalClient(invoke: Invoke) {
 const call = <T>(operation: string, input: unknown = {}) => invoke(operation, input) as Promise<T>;
 const assets = createAssetClient(call, assetRuntime);
 async function prepared<T extends {loading?:boolean;nextCursor:string|null}>(operation:string,input:object,cursor?:string,signal?:AbortSignal) {
  for (;;) {
   signal?.throwIfAborted();
   const response=await call<T>(operation,{...input,...(cursor?{cursor}:{})});
   signal?.throwIfAborted();
   if (!response.loading) return response;
   if (!response.nextCursor || response.nextCursor===cursor) throw Error("index_stalled");
   cursor=response.nextCursor;
  }
 }
 const entries=(filter:EntryFilter,cursor?:string,signal?:AbortSignal)=>prepared<Page<Entry>>('entries',filter,cursor,signal);
 async function entry(entryId: string, revision?: number, deleted = false) {
  const first = await call<(Entry & {nextOffset?: number|string}) | null>('entry', {
   entryId, ...(revision === undefined ? {} : {revision}), ...(deleted ? {deleted} : {}),
  });
  if (!first) return null;
  const {nextOffset, ...head} = first;
  const chunks = [head.body];
  let offset = nextOffset ?? null;
  while (offset !== null) {
   const part = await call<{text: string; nextOffset: number | string | null; versionId: string}>('entry', {
    entryId, revision: head.revision, offset, ...(deleted ? {deleted} : {}),
   });
   if (part.versionId !== head.versionId || part.nextOffset !== null && frameOffset(part.nextOffset) <= frameOffset(offset)) throw Error('conflict');
   chunks.push(part.text);
   offset = part.nextOffset;
  }
  return {...head,body:chunks.join('')};
 }

 async function writeBody<T>(operation: string, input: {body: string} & Record<string, unknown>) {
  const {body,...metadata} = input;
  const totalBytes = textBytes(body);
  if (!body || totalBytes <= 3500 && textBytes(JSON.stringify(input)) <= 11000) return call<T>(operation,input);
  const draft = operation === 'protect-draft';
  const transferId = draft ? await allocate() : input.requestId as string;
  type Progress = {revision:number;receivedBytes:number|string;ready:boolean};
  const start = {...metadata,draft,totalBytes:String(totalBytes)};
  let state = await call<Progress>('input-frame',{transferId,start,offset:0,text:''});
  const prefix = frameOffset(state.receivedBytes);
  for (const frame of textFrames(body)) {
   if (state.ready) throw new OperationError('input_transfer_failed');
   state = await call<Progress>('input-frame',{transferId,revision:state.revision,offset:state.receivedBytes,text:frame.text});
   if (frameOffset(state.receivedBytes) !== prefix + frame.end) throw new OperationError('input_transfer_failed');
  }
  if (!state.ready) throw new OperationError('input_transfer_failed');
  return call<T>(operation, {...metadata,body:'',transferId});
 }

 type DraftPage = Draft & {nextOffset?: number | string | null; token?: string};
 async function readDraft(operation: 'draft' | 'recover-draft') {
  const first = await call<DraftPage | null>(operation);
  if (!first) return null;
  const {token, nextOffset, ...draft} = first;
  const chunks = [draft.body];
  let offset = nextOffset ?? null;
  while (offset !== null) {
   const part = await call<DraftPage>('draft', {token, offset});
   if (part.token !== token || part.nextOffset === undefined || part.nextOffset !== null && frameOffset(part.nextOffset) <= frameOffset(offset)) throw Error('conflict');
   chunks.push(part.body);
   offset = part.nextOffset;
  }
  return {...draft,body:chunks.join('')};
 }
 async function monthDays(from:number,until:number,mood:Mood|null,signal:AbortSignal){
  const page=await prepared<Month>('month-days',{from,until,...(mood?{mood}:{})},undefined,signal);
  if(page.nextCursor || !page.groups || !page.samples)throw Error("incomplete_month");
  const items=page.samples.map(([entryId,versionId,revision,day,minutes,mood,body])=>({entryId,versionId,revision,day,minutes,mood,body}));
  return {items,groups:page.groups};
 }
 async function find(query:string,cursor?:string,signal?:AbortSignal) {
  if (!query) return {items:[],nextCursor:null};
  if (!cursor) await prepared<{loading?:boolean;nextCursor:string|null}>('index',{},undefined,signal);
  for (;;) {
   signal?.throwIfAborted();
   const page = await call<Page<Entry>>('find',{query,...(cursor?{cursor}:{})});
   signal?.throwIfAborted();
   if (page.items.length || !page.nextCursor) return page;
   if (cursor === page.nextCursor) throw Error("index_stalled");
   cursor = page.nextCursor;
  }
 }
 async function importAttachment(file: import("../../../sdk/plugin/assets-client").ImportFile, original?: AssetImportError) {
  const asset = await assets.importAsset(file, original?.identity);
  return referenceMarkdown(asset.assetId, asset.name, 'attachments/' + asset.assetId + '.' + asset.extension, asset.mime.startsWith('image/'));
 }
 return {
  entries, monthDays, importAttachment, find,
  importAsset: (file: import("../../../sdk/plugin/assets-client").ImportFile, original?: AssetImportError) => assets.importAsset(file, original?.identity),
  entry,
  save: ({entryId, revision, versionId, day, minutes, body, mood}: Entry, requestId: string) =>
   writeBody<{revision: number; versionId: string}>('save-entry', {entryId, revision, versionId, day, minutes, body, mood, requestId}),
  remove: ({entryId, revision, versionId, day, minutes}: Entry, requestId: string) =>
   call('remove-entry', {entryId, revision, versionId, day, minutes, requestId}),
  restore: ({entryId, revision, versionId}: Entry, requestId: string) =>
   call('restore-entry', {entryId, revision, versionId, requestId}),
  outcome: (requestId: string, item: Entry, revision = item.revision, resume = false) =>
   call<Outcome | null>('entry-outcome', {requestId, entryId: item.entryId, revision, ...(resume ? {resume} : {})}),
  readDraft: () => readDraft('draft'),
  recoverDraft: () => readDraft('recover-draft'),
  protectDraft: (item: Draft, previousEntryId?: string) => writeBody('protect-draft', {...item, ...(previousEntryId ? {previousEntryId} : {})}),
  clearDraft: (entryId: string) => call('clear-draft', {entryId}),
  attachment: (assetId: string) => call<{name: string; extension: string; mime: string; revision: number; size: number}>('attachment', {assetId}),
  readAttachment: assets.readAsset,
  exportAsset: assets.exportAsset,
 };
}
export type JournalClient = ReturnType<typeof journalClient>;
export {AssetImportError};
