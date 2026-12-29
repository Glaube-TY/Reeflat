import {translate} from '../i18n/messages.mts';
import {OperationError,isReeflatId,newReeflatId,type Invoke,type FileMetadata,type FileWriteOutcome} from '@reeflat/contracts';
import type {FileWriteProgress,ConfigurationSnapshot,FileConflict,FileConflictVersion,FileConflictSelection,FileConflictOutcome} from '../../../sdk/plugin/index.js';
import {editNote,parseNote,type Note} from './markdown.ts';
import {mergeNote} from './merge.ts';
import {WriteAttemptError} from '../../../sdk/plugin/sync.js';
import {isDocumentIcon} from '../../../sdk/plugin/document-icon.js';
import {noteNameError,type NoteNameError} from './paths.ts';
import {createAssetClient,type AssetRuntime} from './assets.ts';
import type {StagedDocument} from '../../../apps/ui/view-resources';
import {frameOffset,textBytes,textFrames} from '../../../apps/ui/text-frames';
export class NoteTitleError extends Error {constructor(readonly reason:NoteNameError){super(reason);this.name='NoteTitleError';}}
export function titleErrorText(reason:NoteNameError,zh:boolean):string {
 const messages={empty:"notes.enterANoteName",invalid:"notes.theNoteNameContainsAForbiddenCharacterOr",reserved:"notes.thisNameIsReservedChooseAnotherName",long:"notes.theNoteNameIsTooLong",duplicate:"notes.aNoteOrFolderWithThisNameAlready",path:"notes.theNotePathIsTooLongShortenThe"} as const;
 return translate(zh, messages[reason]);
}

export interface NoteRow {fileId:string;revision:number;title:string;parentId:string|null;icon:string|null;tags:string[];updated:string;path?:string;conflicted?:boolean}
export interface NoteListPage {items:NoteRow[];nextCursor:string|null}
export interface NotePage extends NoteListPage {totalCount:number}
export type NoteCollection={kind:'all'}|{kind:'tag';tag:string}|{kind:'search'|'link-targets';query:string}|{kind:'path'|'backlinks'|'outgoing';fileId:string};
export interface SearchRow extends NoteRow {matched?:boolean}
export interface NoteTag {name:string;count:number}
export interface NotesSettings {auto_reveal:boolean;show_tag_counts:boolean}
export type NotesSettingsSnapshot=Omit<ConfigurationSnapshot,'values'>&{values:NotesSettings};
export function validSettings(value:unknown):value is NotesSettingsSnapshot {
 const s=value as NotesSettingsSnapshot;
 return !!s&&Number.isSafeInteger(s.revision)&&s.revision>=0&&(s.requestId===null&&s.revision===0||typeof s.requestId==='string'&&isReeflatId(s.requestId)&&s.revision>0)&&!!s.values&&Object.keys(s.values).length===2&&['auto_reveal','show_tag_counts'].every(key=>typeof s.values[key as keyof NotesSettings]==='boolean');
}
export class NoteMergeError extends Error {constructor(){super('Concurrent note edits overlap');this.name='NoteMergeError';}}
export interface NoteMutation {fileId:string;requestId:string;expectedRevision:number;parentId?:string|null}
interface FavoriteState {favorite:boolean;favoriteId:string|null;revision:number}
type FavoriteAttempt = {fileId:string;favoriteId:string;requestId:string;expectedRevision:number;favorite:boolean};
export function isKnownRejection(error:unknown):boolean {return error instanceof OperationError&&['conflict','not_found','invalid_argument','forbidden','body_too_large','plugin_storage_quota_exceeded','external_change','protected_input_quota_exceeded','grant_limit'].includes(error.code);}
export interface OpenNote {file:Pick<FileMetadata,'fileId'|'revision'>&{versionId?:string;requestId?:string};note:Note;baseline?:Note;conflict?:FileConflict}
export type Recovery = {conflict:FileConflict;base:Note;versions:{version:FileConflictVersion;value:OpenNote}[];at:number};
export type NoteComparison = {base:Note;local:OpenNote;remote:OpenNote;recovery?:Recovery};
export class NoteSyncConflictError extends NoteMergeError {constructor(readonly conflict:FileConflict){super();this.name="NoteSyncConflictError";}}
export interface CreateNoteInput {noteId:string;requestId:string;title:string;body:string;tags:string[];parentId:string|null;autoTitle?:boolean}
const published=new Set<(value:FileWriteOutcome)=>void>();
const announced=new Set<string>();

function announce(value:FileWriteOutcome){if(value.status!=='committed'||announced.has(value.requestId))return;announced.add(value.requestId);if(announced.size>1024)announced.delete(announced.values().next().value!);for(const listener of published)try{listener(value);}catch{}}
function validRow(row:NoteRow):boolean{return !!row&&isReeflatId(row.fileId)&&Number.isSafeInteger(row.revision)&&row.revision>0&&typeof row.title==='string'&&isDocumentIcon(row.icon)&&(row.parentId===null||isReeflatId(row.parentId))&&typeof row.updated==='string'&&Array.isArray(row.tags)&&row.tags.every(tag=>typeof tag==='string');}
const invalid=():never=>{throw new OperationError('capability_unavailable');};

export function createNotesClient(invoke:Invoke,syncPolicy:'local'|'hub-authoritative'='local',runtime?:AssetRuntime) {
 const allocateId=runtime?.allocateId??newReeflatId;
 const call=<T>(operation:string,input:unknown):Promise<T>=>{if(new TextEncoder().encode(JSON.stringify(input)).length>12000)return Promise.reject(new OperationError('body_too_large'));return invoke(operation,input) as Promise<T>;};
 async function children(parentId:string|null,cursor?:string,onPreview?:(items:readonly NoteRow[])=>void,signal?:AbortSignal):Promise<NotePage> {
  const preview:NoteRow[]=[],seen=new Set<string>();
  let continuation:string|undefined,completed=-1;
  for(;;){
   signal?.throwIfAborted();
   const page=await call<NotePage&{loading?:{cursor:string;completed:number};preview?:NoteRow[]}>('list-children',{
    parentId,limit:5,...(cursor?{cursor}:{}),...(continuation?{continuation}:{}),...(onPreview?{previewOffset:preview.length}:{}),
   });
   signal?.throwIfAborted();
   if(!Array.isArray(page.items)||page.items.length>5||page.items.some(row=>!validRow(row)||row.parentId!==parentId))invalid();
   if(!page.loading){
    if(page.preview!==undefined||!Number.isSafeInteger(page.totalCount)||page.totalCount<0||page.nextCursor!==null&&(typeof page.nextCursor!=='string'||page.nextCursor.length>4096||page.nextCursor===cursor))invalid();
    return page;
   }
   if(page.items.length||page.nextCursor!==null||page.totalCount!==null||typeof page.loading.cursor!=='string'||page.loading.cursor.length>4096||!Number.isSafeInteger(page.loading.completed)||page.loading.completed<=completed)invalid();
   if(page.preview!==undefined){
    if(!onPreview||!Array.isArray(page.preview)||!page.preview.length||page.preview.length>5)invalid();
    for(const row of page.preview){
     if(!validRow(row)||row.parentId!==parentId||seen.has(row.fileId))invalid();
     seen.add(row.fileId);preview.push(row);
    }
    onPreview?.(preview);
   }
   continuation=page.loading.cursor;completed=page.loading.completed;
  }
 }

 async function preparedCall<T>(operation:string,input:unknown):Promise<T>{
  for(let attempt=0;;attempt++){
   try{return await call<T>(operation,input);}
   catch(cause){
    if(!(cause instanceof OperationError)||cause.code!=='plugin_index_not_ready')throw cause;
    try{if(attempt>=2)throw cause;await collection({kind:'all'});}
    catch(failure){if(operation==='create')throw new WriteAttemptError('not-submitted',failure);throw failure;}
   }
  }
 }
 async function findConflict(fileId:string):Promise<FileConflict|undefined>{
  let cursor:string|undefined,loaded=0;
  for(;;){
   const page=await call<{items:FileConflict[];nextCursor:string|null;totalCount:number}>("conflicts",{limit:5,...(cursor?{cursor}:{})});
   if(!Array.isArray(page.items)||page.items.length>5||!Number.isSafeInteger(page.totalCount)||page.totalCount<loaded+page.items.length)invalid();
   const found=page.items.find(item=>item.fileId===fileId);
   if(found){if(!/^sha256:[0-9a-f]{64}$/.test(found.fingerprint)||!Number.isSafeInteger(found.versionCount)||found.versionCount<2)invalid();return found;}
   if(page.nextCursor===null)return;
   loaded+=page.items.length;
   if(typeof page.nextCursor!=='string'||!page.nextCursor||page.nextCursor.length>4096||page.nextCursor===cursor||!page.items.length||loaded>=page.totalCount)invalid();
   cursor=page.nextCursor;
  }
 }
 async function readConflict(conflict:FileConflict,version?:FileConflictVersion,signal?:AbortSignal):Promise<OpenNote>{
  const value=await readSource(conflict.fileId,undefined,signal,{fingerprint:conflict.fingerprint,...(version?{transactionId:version.transactionId}:{base:true})});
  if(version&&(value.file.versionId!==version.versionId||value.file.revision!==version.revision))invalid();return {...value,conflict};
 }
 async function read(fileId:string,revision?:number,signal?:AbortSignal):Promise<OpenNote>{
  try{return await readSource(fileId,revision,signal);}catch(cause){
   if(revision!==undefined||!(cause instanceof OperationError)||cause.code!=="conflict")throw cause;
   const conflict=await findConflict(fileId);if(!conflict)throw cause;
   if(conflict.base)return readConflict(conflict,undefined,signal);
   const page=await call<{items:FileConflictVersion[]}>("conflict-versions",{fileId,fingerprint:conflict.fingerprint,limit:1});if(!page.items[0]||page.items[0].deleted)throw cause;
   return readConflict(conflict,page.items[0],signal);
  }
 }
 async function currentIsMissing(fileId:string,signal?:AbortSignal):Promise<boolean>{
  try{
   signal?.throwIfAborted();
   const current=await call<FileMetadata>('read-chunk',{fileId,offset:0});
   signal?.throwIfAborted();
   if(current?.fileId!==fileId||current.deleted)invalid();
   return false;
  }catch(cause){
   signal?.throwIfAborted();
   if(cause instanceof OperationError&&cause.code==='not_found')return true;
   throw cause;
  }
 }
 async function readSource(fileId:string,revision?:number,signal?:AbortSignal,conflict?:{fingerprint:string;transactionId?:string;base?:boolean}):Promise<OpenNote>{
  const decoder=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true});
  type Chunk=FileMetadata&{offset:number;contentBase64:string;nextOffset:number|null;readTicket?:string};
  let source='',offset=0,first:Chunk|undefined;
  for(;;){
   signal?.throwIfAborted();
   const ticket=first?.readTicket;
   const part:Chunk=await call<Chunk>(conflict?'conflict-read':'read-chunk',{fileId,offset,...(ticket?{readTicket:ticket}:{}),...(conflict??(revision===undefined?{}:{revision}))});
   signal?.throwIfAborted();
   first??=part;revision??=part.revision;
   const size=frameOffset(part.size);
   if(part.fileId!==fileId||!Number.isSafeInteger(part.revision)||part.revision<1||part.revision!==revision||part.versionId!==first.versionId||part.contentHash!==first.contentHash||part.size!==first.size||frameOffset(part.offset)!==offset||part.fileExtension!=='md'||part.mime!=='text/markdown'||part.deleted||typeof part.contentBase64!=='string'||part.contentBase64.length>10924)invalid();
   const bytes=Uint8Array.from(atob(part.contentBase64),char=>char.charCodeAt(0));
   if(bytes.length>8192||offset+bytes.length>size)invalid();
   const done=part.nextOffset===null;source+=decoder.decode(bytes,{stream:!done});
   if(part.nextOffset===null){if(offset+bytes.length!==size)invalid();const note=parseNote(source,fileId);return {file:part,note,baseline:note};}
   const next=frameOffset(part.nextOffset);
   if(next!==offset+bytes.length||next<=offset||next>=size)invalid();
   offset=next;
  }
 }
 function receipt(value:FileWriteOutcome,fileId:string,requestId:string,expectedRevision:number):FileWriteOutcome {
  if(value.requestId===requestId&&value.status==='superseded')throw new WriteAttemptError('rejected',new OperationError('conflict'));
  if(value.requestId!==requestId||value.fileId!==undefined&&value.fileId!==fileId||value.status==='committed'&&(value.revision!==expectedRevision+1||!isReeflatId(value.versionId))||value.status!=='committed'&&value.status!=='unknown')throw new OperationError('plugin_outcome_unknown');
  return value;
 }
 const favoriteAttempts=new Map<string,FavoriteAttempt>();
 function confirmFavorite(input:FavoriteAttempt,value:FileWriteOutcome){
  if(value.requestId===input.requestId&&value.status==='superseded'){
   favoriteAttempts.delete(input.fileId);
   throw new OperationError('conflict');
  }
  const result=receipt(value,input.favoriteId,input.requestId,input.expectedRevision);
  if(result.status!=='committed'||result.deleted===input.favorite)throw new OperationError('plugin_outcome_unknown');
  favoriteAttempts.delete(input.fileId);
  if(result.conflicted)throw new OperationError('conflict');
 }
 async function favoriteState(fileId:string){
  const pending=favoriteAttempts.get(fileId);
  if(pending){
   try{confirmFavorite(pending,await call<FileWriteOutcome>('outcome',{requestId:pending.requestId}));}
   catch(error){if(favoriteAttempts.has(fileId))throw error;}
  }
  const state=await call<FavoriteState>('favorite-state',{fileId});
  if(!state||typeof state.favorite!=='boolean'||!Number.isSafeInteger(state.revision)||state.revision<0||
    (state.revision===0?state.favoriteId!==null||state.favorite:typeof state.favoriteId!=='string'||!isReeflatId(state.favoriteId)))return invalid();
  return state;
 }
 async function setFavorite(fileId:string,state:FavoriteState){
  if(favoriteAttempts.has(fileId))throw new OperationError('plugin_outcome_unknown');
  const input={fileId,favoriteId:state.favoriteId??await allocateId(),requestId:await allocateId(),expectedRevision:state.revision,favorite:!state.favorite};
  favoriteAttempts.set(fileId,input);
  try{confirmFavorite(input,await call<FileWriteOutcome>('set-favorite',input));}
  catch(cause){
   if(isKnownRejection(cause)){favoriteAttempts.delete(fileId);throw cause;}
   confirmFavorite(input,await call<FileWriteOutcome>('outcome',{requestId:input.requestId}));
  }
 }
 async function prepareLayout(operation='prepare-layout',input:Record<string,unknown>={}) {
  let continuation:string|undefined,completed=-1;
  for(let step=0;step<=24000;step++){
   const result=await call<{status?:string;fileId?:string;revision?:number;currentRevision?:number;loading?:{cursor:string;completed:number}}>(operation,{...input,...(continuation?{continuation}:{})});
   if(!result.loading){if(result.status!=='ready'&&result.status!=='conflicted')invalid();return result;}
   if(typeof result.loading.cursor!=='string'||!Number.isSafeInteger(result.loading.completed)||result.loading.completed<=completed||result.loading.completed>30000)invalid();
   continuation=result.loading.cursor;completed=result.loading.completed;
  }return invalid();
 }
 async function checkTitle(fileId:string,title:string,parentId:string|null){
  const result=await preparedCall<{error:NoteNameError|null}>('check-title',{fileId,title,parentId});
  if(result.error!==null&&!['empty','invalid','reserved','long','duplicate','path'].includes(result.error))return invalid();
  if(result.error)throw new NoteTitleError(result.error);
 }
 async function suggestTitle(title:string,parentId:string|null){const result=await preparedCall<{title:string}>('suggest-title',{title,parentId});if(typeof result.title!=='string')return invalid();return result.title;}
 async function acknowledge(value:FileWriteOutcome):Promise<FileWriteOutcome&{publishedRevision?:number}>{
  let publishedRevision:number|undefined;
  if(value.status==='committed'){
   if(value.conflicted){announce(value);return value;}
   try{const ready=await prepareLayout('publish',{fileId:value.fileId,revision:value.revision});
    if(ready.status==='conflicted'){const result={...value,conflicted:true};announce(result);return result;}
    if(ready.status!=='ready'||ready.fileId!==value.fileId||ready.revision!==value.revision||ready.currentRevision!==undefined&&(!Number.isSafeInteger(ready.currentRevision)||ready.currentRevision<value.revision))throw Error('Unconfirmed publication');publishedRevision=ready.currentRevision;
   }catch(cause){throw new WriteAttemptError('committed',cause);}
  }
  announce(value);return {...value,...(publishedRevision===undefined?{}:{publishedRevision})};
 }
 function nextComparison(recovery:Recovery,local:OpenNote):NoteComparison{
  while(recovery.at<recovery.versions.length){const remote=recovery.versions[recovery.at++].value;
   if(remote.file.versionId===local.file.versionId)continue;
   const note=mergeNote(recovery.base,local.note,remote.note);
   if(!note)return {base:recovery.base,local,remote,recovery:{...recovery}};
   local={...local,note};
  }return {base:recovery.base,local,remote:{...local,note:recovery.base},recovery:{...recovery}};
 }
 async function compareEdit(value:OpenNote):Promise<NoteComparison>{
  const current=await read(value.file.fileId);
  if(current.conflict){
   const conflict=current.conflict,base=conflict.base?(await readConflict(conflict)).note:(value.baseline??value.note),versions:Recovery["versions"]=[];
   let cursor:string|undefined;for(let step=0;step<512;step++){const page=await call<{items:FileConflictVersion[];nextCursor:string|null;totalCount:number}>("conflict-versions",{fileId:conflict.fileId,fingerprint:conflict.fingerprint,limit:8,...(cursor?{cursor}:{})});
    if(!Array.isArray(page.items)||page.items.length>8||page.totalCount!==conflict.versionCount)invalid();
    for(const version of page.items){if(!isReeflatId(version.transactionId)||!isReeflatId(version.versionId)||version.deleted)throw new NoteSyncConflictError(conflict);versions.push({version,value:await readConflict(conflict,version)});}
    if(!page.nextCursor)break;if(page.nextCursor===cursor)invalid();cursor=page.nextCursor;
   }if(versions.length!==conflict.versionCount)invalid();
   return nextComparison({conflict,base,versions,at:0},value);
  }
  let base=value.baseline;
  if(!base){const original=await read(value.file.fileId,value.file.revision);if(value.file.versionId&&original.file.versionId!==value.file.versionId)throw new NoteMergeError();base=original.note;}
  return {base,local:value,remote:current};
 }
 async function prepareEdit(value:OpenNote):Promise<OpenNote>{
  if(syncPolicy==='hub-authoritative')return value;
  const {base,remote:latest,recovery}=await compareEdit(value);
  if(recovery)throw new NoteSyncConflictError(recovery.conflict);
  if(latest.file.versionId===value.file.versionId&&latest.file.revision===value.file.revision)return value;
  const note=mergeNote(base,value.note,latest.note);if(!note)throw new NoteMergeError();
  return {...latest,note};
 }
 async function resolveRecovery(comparison:NoteComparison,candidate:OpenNote,request:FileConflictSelection):Promise<OpenNote>{
  const recovery=comparison.recovery;if(!recovery||request.fileId!==recovery.conflict.fileId||request.conflictFingerprint!==recovery.conflict.fingerprint)return invalid();
  let result=await call<FileConflictOutcome>("conflict-outcome",request);
  if(result.status==="not-found"||result.status==="committed"&&!result.published)result=await call<FileConflictOutcome>("conflict-resolve",request);
  if(result.status!=="committed"||!result.published||result.requestId!==request.requestId||!result.selection||(["fileId","transactionId","conflictFingerprint"] as const).some(key=>result.selection![key]!==request[key]))throw new OperationError("plugin_outcome_unknown");
  const selected=recovery.versions.find(item=>item.version.transactionId===request.transactionId);if(!selected)return invalid();
  const canonical=await read(request.fileId);if(canonical.conflict)throw new NoteSyncConflictError(canonical.conflict);
  const note=mergeNote(selected.value.note,candidate.note,canonical.note);if(!note)throw new NoteMergeError();return {...canonical,note};
 }
 async function create(input:CreateNoteInput){
  try{const value=await call<FileWriteOutcome&{source:string;published:boolean}>('create',input);receipt(value,input.noteId,input.requestId,0);if(typeof value.source!=='string'||typeof value.published!=='boolean')throw new OperationError('plugin_outcome_unknown');return value;}
  catch(cause){if(cause instanceof WriteAttemptError)throw cause;throw new WriteAttemptError(cause instanceof OperationError&&cause.code==='plugin_index_not_ready'?'not-submitted':isKnownRejection(cause)?'rejected':'unknown',cause);}
 }
 async function importDocument(staged:StagedDocument){
  const {fileId,requestId,revision,contentHash,totalBytes}=staged;
  if(!isReeflatId(fileId)||!isReeflatId(requestId)||!Number.isSafeInteger(revision)||revision<0||!/^[a-f0-9]{64}$/.test(contentHash))return invalid();
  const result=receipt(await preparedCall<FileWriteOutcome>('source-commit',{requestId,revision}),fileId,requestId,0);
  if(result.status!=='committed'||result.contentHash!==contentHash||String(result.size)!==String(totalBytes)||result.deleted)throw new OperationError('plugin_outcome_unknown');
  await acknowledge(result);
  return result;
 }
 async function writeSource(fileId:string,requestId:string,expectedRevision:number,source:string,expectedVersionId?:string,baseline?:Note){
  let submitted=false;
  try{
  const parsed=parseNote(source,fileId),nameError=noteNameError(String(parsed.fields.title));
  if(nameError)throw new NoteTitleError(nameError);
  const totalBytes=textBytes(source),encoder=new TextEncoder();
  const locationChanged=!baseline||parsed.fields.title!==baseline.fields.title||parsed.fields.parentId!==baseline.fields.parentId;
  if(locationChanged){await collection({kind:'all'});await checkTitle(fileId,String(parsed.fields.title),(parsed.fields.parentId as string|null)??null);}
  const complete=(result:FileWriteOutcome)=>{
   const verified=receipt(result,fileId,requestId,expectedRevision);
   if(!locationChanged){announce(verified);return verified;}
   return acknowledge(verified);
  };
  let result:FileWriteOutcome;
  submitted=true;
  const direct={fileId,requestId,expectedRevision,source,...(expectedVersionId?{expectedVersionId}:{})};
  if(expectedRevision>0&&totalBytes<=8192&&encoder.encode(JSON.stringify(direct)).length<=12000){
   result=await preparedCall<FileWriteOutcome>('replace',direct);
  }else{
   const started=await preparedCall<FileWriteProgress|FileWriteOutcome>('source-begin',{fileId,requestId,expectedRevision,totalBytes,...(expectedVersionId?{expectedVersionId}:{})});
   if(started.status!=='uploading')return await complete(started);
   let progress:FileWriteProgress=started;
   if(progress.fileId!==fileId||progress.requestId!==requestId||progress.expectedRevision!==expectedRevision||frameOffset(progress.totalBytes)!==totalBytes||frameOffset(progress.receivedBytes)!==0||progress.ready)throw new OperationError('plugin_outcome_unknown');
   for(const {offset,text,end} of textFrames(source)){
    const piece=encoder.encode(text),previous=progress.revision;
    const next=await call<FileWriteProgress>('source-append',{requestId,revision:previous,offset,contentBase64:btoa(String.fromCharCode(...piece))});
    if(next.status!=='uploading'||next.fileId!==fileId||next.requestId!==requestId||next.revision!==previous+1||frameOffset(next.receivedBytes)!==end||frameOffset(next.totalBytes)!==totalBytes||next.ready!==(end===totalBytes))throw new OperationError('plugin_outcome_unknown');
    progress=next;
   }
   if(!progress.ready)throw new OperationError('plugin_outcome_unknown');
   result=await preparedCall<FileWriteOutcome>('source-commit',{requestId,revision:progress.revision});
  }
  return await complete(result);
  }catch(cause){if(cause instanceof NoteTitleError||cause instanceof WriteAttemptError)throw cause;throw new WriteAttemptError(!submitted?'not-submitted':isKnownRejection(cause)?'rejected':'unknown',cause);}
 }
 async function workspace<T>(input:NoteCollection|{kind:'tags';query:string},valid:(item:T)=>boolean,cursor?:string,onProgress?:(count:number)=>void,signal?:AbortSignal):Promise<{items:T[];totalCount:number;nextCursor:string|null}>{
  let continuation:string|undefined,completed=-1;
  for(;;){
   signal?.throwIfAborted();
   const page=await call<{items:T[];totalCount:number;nextCursor:string|null;loading?:{cursor:string;completed:number}}>('workspace',{...input,...(cursor?{cursor}:{}),...(continuation?{continuation}:{})});
   signal?.throwIfAborted();
   if(!Array.isArray(page.items)||page.items.length>5)invalid();
   if(!page.loading){if(!Number.isSafeInteger(page.totalCount)||page.totalCount<0||page.nextCursor!==null&&(typeof page.nextCursor!=='string'||page.nextCursor.length>4096||page.nextCursor===cursor)||page.items.some(row=>!valid(row)))invalid();return page;}
   if(page.items.length||page.nextCursor!==null||page.totalCount!==null||typeof page.loading.cursor!=='string'||page.loading.cursor.length>4096||page.loading.cursor===continuation||!Number.isSafeInteger(page.loading.completed)||page.loading.completed<=completed)invalid();
   continuation=page.loading.cursor;completed=page.loading.completed;onProgress?.(completed);
  }
 }
 const collection=(input:NoteCollection,cursor?:string,onProgress?:(count:number)=>void,signal?:AbortSignal)=>workspace<SearchRow>(input,row=>validRow(row)&&(input.kind!=='search'||typeof row.matched==='boolean')&&(input.kind!=='link-targets'||typeof row.path==='string'),cursor,onProgress,signal);
 const tags=(query:string,cursor?:string,onProgress?:(count:number)=>void,signal?:AbortSignal)=>workspace<NoteTag>({kind:'tags',query},row=>!!row&&typeof row.name==='string'&&Number.isSafeInteger(row.count)&&row.count>0,cursor,onProgress,signal);
 async function readSettings():Promise<NotesSettingsSnapshot>{const value=await call<unknown>('settings-read',{});if(!validSettings(value))return invalid();return value;}
 async function writeSettings(requestId:string,revision:number,values:NotesSettings):Promise<NotesSettingsSnapshot>{
  const value=await call<unknown>('settings-write',{requestId,revision,values});
  if(!validSettings(value)||value.requestId!==requestId||value.revision!==revision+1||Object.keys(values).some(key=>value.values[key as keyof NotesSettings]!==values[key as keyof NotesSettings]))throw new OperationError('plugin_outcome_unknown');
  return value;
 }
 async function list(deleted:boolean,cursor?:string,signal?:AbortSignal):Promise<NoteListPage>{
  signal?.throwIfAborted();const page=await call<NoteListPage>('list',{deleted,limit:5,...(cursor?{cursor}:{})});signal?.throwIfAborted();
  if(!Array.isArray(page.items)||page.items.length>5||page.items.some(row=>!validRow(row))||page.nextCursor!==null&&(typeof page.nextCursor!=='string'||page.nextCursor.length>4096||page.nextCursor===cursor))invalid();return page;
 }
 async function search(query:string,cursor?:string,onProgress?:(count:number)=>void,signal?:AbortSignal):Promise<NoteListPage>{
  if(!query.trim())return collection({kind:'all'},cursor,onProgress,signal);
  if(!cursor){let next:string|undefined,completed=0;
   for(let step=0;step<=4096;step++){signal?.throwIfAborted();
    const progress=await call<{indexed:number;excludedBinary:string[];complete:boolean;nextCursor:string|null}>('rebuild',next?{cursor:next}:{});
    signal?.throwIfAborted();if(!Number.isSafeInteger(progress.indexed)||progress.indexed<0||!Array.isArray(progress.excludedBinary))invalid();
    completed+=progress.indexed+progress.excludedBinary.length;onProgress?.(completed);
    if(progress.complete)break;if(!progress.nextCursor||progress.nextCursor===next||step===512)invalid();next=progress.nextCursor??invalid();
   }
  }
  signal?.throwIfAborted();const page=await call<NoteListPage>('search',{query:query.trim(),limit:5,...(cursor?{cursor}:{})});signal?.throwIfAborted();
  if(!Array.isArray(page.items)||page.items.length>5||page.items.some(row=>!validRow(row))||page.nextCursor!==null&&(typeof page.nextCursor!=='string'||page.nextCursor===cursor))invalid();return page;
 }
 async function mutate(operation:'move'|'delete'|'restore',input:NoteMutation):Promise<FileWriteOutcome>{
  await collection({kind:'all'});const result=receipt(await preparedCall<FileWriteOutcome>(operation,input),input.fileId,input.requestId,input.expectedRevision);
  if(result.status==='committed'&&result.deleted!==(operation==='delete'))throw new OperationError('plugin_outcome_unknown',result);
  return acknowledge(result);
 }
  return {...createAssetClient(call,runtime),importDocument,favoriteState,setFavorite,openLink:(uri:string)=>call<null>('open-link',{uri}),subscribe:(handler:(value:FileWriteOutcome)=>void)=>{published.add(handler);return()=>{published.delete(handler);};},prepareLayout,compareEdit,nextComparison,resolveRecovery,findConflict,prepareEdit,checkTitle,suggestTitle,children,collection,tags,readSettings,writeSettings,list,search,mutate,read,currentIsMissing,create,writeSource,outcome:(requestId:string)=>call<FileWriteOutcome>('outcome',{requestId}),reconcile:(input:NoteMutation)=>call<FileWriteOutcome|{status:'superseded';requestId:string;fileId:string;expectedRevision:number;currentRevision:number}>('reconcile',input),acknowledge};
}

export type NotesClient=ReturnType<typeof createNotesClient>;
