import {translate, localizedLabels} from '../i18n/messages.mts';
import {registerOperation,registerView,registerEntitySource,invokeApi,openEntitySource,openDialog,openLink,rejectOperation,newId,writeTextFile,readTextFile,readFileChunk,readTextFileChunk,readFileWriteTextChunk,listFiles,recentFiles,filteredFileDisplays,fileBranch,cacheFileDisplays,fileSummaries,fileReferenceSummaries,lookupFile,getViewState,setViewState,listFileConflicts,listFileConflictVersions,readFileConflict,resolveFileConflict,fileConflictOutcome,deleteFile,restoreFile,fileWriteOutcome,reconcileFileWrite,beginFileWrite,appendFileWrite,fileWriteState,readFileWriteChunk,commitFileWrite,prepareTextFileEdits,materializeFile,rebuildFileTextIndex,searchFiles,readConfiguration,writeConfiguration,registerSettings} from '@reeflat/plugin';
import {isReeflatId} from '@reeflat/contracts';
import {mergeNote} from './merge.ts';
import {isDocumentIcon} from '../../../sdk/plugin/document-icon.js';
import {noteNameError,notePaths,notePathSteps,proposedPaths,titleKey,validTopicFolder} from './paths.ts';
import {isNoteFile,matchBodyChunk,searchNotePage} from './search.js';
import {registerResources,referenceEdits,repairReferenceFile,referenceLocation,prepareReferenceLocation} from './resources.js';
import {ReferenceReader} from './reference-reader.ts';
import {markdownReferences} from '../../../packages/markdown/src/references.ts';
import {HeadingReader} from '../../../packages/markdown/src/headings.ts';
import {parseNote,parseNotePrefix,createNote as buildNote,editNote,metadataEdits,formatTimestamp,utf8Length} from './markdown.ts';

function noteFields(note) {
  return {id:note.fields.id,title:note.fields.title,tags:note.fields.tags,parentId:note.fields.parentId ?? null,icon:note.fields.icon ?? null,
    updated:formatTimestamp(note.fields.updated),
    bodyOffset:utf8Length(note.source.slice(0,note.bodyStart))};
}
function inspectHeader(prefix,complete,changes) {
  const note = parseNotePrefix(prefix,complete);
  if (!note) return {pending:true};
  return {fields:noteFields(note),...(changes ? {sourceEdits:metadataEdits(note,changes,new Date().toISOString())} : {})};
}
function registerNotes(key, handler) {
  registerOperation(key, async input => {
    try { return await handler(input); }
    catch (error) {
      if (typeof error?.code === 'string') rejectOperation(error.code);
      if (error instanceof Error && (error.message.startsWith('notes_') || error.message === 'Invalid Markdown frontmatter')) rejectOperation('invalid_argument');
      throw error;
    }
  });
}
function inspect(source, fileId) {
  const fields = noteFields(parseNote(source,fileId));
  if (fields.id !== fileId) throw new Error('notes_identity_mismatch');
  return fields;
}
function boundedSource(source, fileId) {

  const encoded = JSON.stringify(source);
  let bytes = 0, jsonBytes = 0;
  for (const char of source) {
    const point = char.codePointAt(0);
    if (point >= 0xd800 && point <= 0xdfff) throw new Error('notes_invalid_unicode');
    bytes += point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
  }
  for (const char of encoded) {
    const point = char.codePointAt(0);
    jsonBytes += point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
  }
  if (bytes > 8192 || jsonBytes > 12000) throw new Error('notes_source_limit');
  inspect(source, fileId);
  return source;
}
function summary(file, fields = inspect(file.text, file.fileId)) {
  if (file.fileExtension !== 'md' || file.mime !== 'text/markdown') throw new Error('notes_file_format');
  if (fields.id !== file.fileId) throw new Error('notes_identity_mismatch');
  return { fileId: file.fileId, versionId:file.versionId, revision: file.revision, title: fields.title.slice(0, 160),
    parentId: fields.parentId, icon: fields.icon, tags: fields.tags.slice(0, 8).map(tag => tag.slice(0, 64)), updated: fields.updated };
}
function pathsFor(tree,candidate) {
  try {return candidate ? proposedPaths(tree.nodes,candidate) : tree.paths??notePaths(tree.nodes);}
  catch (_) {rejectOperation('invalid_argument');}
}
async function checkLocation(tree,fileId,title,parentId,revision) {
  if (tree.nodes.get(fileId)?.conflicted) rejectOperation("conflict");
  for (let id=parentId;id!==null;id=tree.nodes.get(id)?.parentId??null) if(tree.nodes.get(id)?.conflicted)rejectOperation("conflict");
  const paths=pathsFor(tree,{fileId,title,parentId});
  await materializeFile(fileId,{revision,path:paths.get(fileId),checkOnly:true});
}
function publicOutcome(outcome) {
  if (outcome === null || outcome.status === 'superseded') return outcome;
  const { contentBase64, contentSize, expectedRevision, ...result } = outcome;
  return result;
}
async function readAncestors(nodes,fileId) {
  for(let id=fileId;id!==null&&!nodes.has(id);){
    const header=await readNoteHeader(id);
    nodes.set(id,summary(header.file,header.fields));
    id=header.fields.parentId;
  }
}
async function creationPath(fileId,title,parentId) {
  const nodes=new Map([[fileId,{fileId,title,parentId}]]);
  await readAncestors(nodes,parentId);
  const path=pathsFor({nodes}).get(fileId);
  if(path.startsWith('docs/_by-id/'))return pathsFor(await noteTree(),{fileId,title,parentId}).get(fileId);
  return path;
}
async function referenceNodes(fileId,targetId) {
  const nodes=new Map();
  await readAncestors(nodes,fileId);
  if(targetId!==undefined)await readAncestors(nodes,targetId);
  const paths=pathsFor({nodes}),ids=[...nodes.keys()];
  for(let at=0;at<ids.length;at+=5){
    const page=ids.slice(at,at+5),current=await fileSummaries(page);
    if(current.length!==page.length||current.some(file=>file.deleted||nodes.get(file.fileId)?.versionId!==file.versionId))rejectOperation('conflict');
  }
  const indexed=targetId!==undefined&&completeTree&&await currentNoteIndex(completeTree.state);
  return {nodes,paths,titleCounts:indexed?completeTree.titleCounts:undefined};
}
async function createNote(input) {
  const parentId=input.parentId??null;
  const snapshot=parentId===null&&utf8Length(input.title+'.md')<=128?null:await listFiles({limit:1,fileExtension:'md'});
  let title=input.title,path;
  for(let suffix=1;suffix<=512;suffix++){
    path=await creationPath(input.noteId,title,parentId);
    if(!input.autoTitle)break;
    try{await materializeFile(input.noteId,{revision:0,path,checkOnly:true});break;}
    catch(error){if(!input.autoTitle||error?.code!=='conflict'||suffix===512)throw error;title=input.title+' '+(suffix+1);}
  }
  const candidate=buildNote(input.noteId,title,new Date().toISOString(),input.body,input.tags,parentId);
  const source=boundedSource(candidate.source,input.noteId);
  const result=await writeTextFile({fileId:input.noteId,requestId:input.requestId,expectedRevision:0,
    path:'docs/'+input.noteId+'.md',presentationPath:path,fileExtension:'md',mime:'text/markdown',...(snapshot?{expectedState:snapshot.state}:{}),text:source});
  const published=result.status==='committed';
  if(published){
    rememberSummary(result,noteFields(candidate));
    publishedLocations.set(input.noteId,JSON.stringify([result.revision,path]));
  }
  return {...publicOutcome(result),source,published};
}
async function replaceNote(input) {
  const candidate=inspect(input.source,input.fileId);
  const header=await readNoteHeader(input.fileId);
  if(header.file.revision!==input.expectedRevision||input.expectedVersionId!==undefined&&input.expectedVersionId!==header.file.versionId)rejectOperation('conflict');
  let expectedState;
  if(candidate.title!==header.fields.title||candidate.parentId!==header.fields.parentId){
    const tree=await noteTree();
    placement(tree,input.fileId,candidate.parentId);
    await checkLocation(tree,input.fileId,candidate.title,candidate.parentId,input.expectedRevision);
    expectedState=tree.state;
    await prepareReferenceLocation(input.fileId,input.expectedRevision+1,tree);
  }
  const result=await writeTextFile({fileId:input.fileId,requestId:input.requestId,
    expectedRevision:input.expectedRevision,fileExtension:'md',mime:'text/markdown',...(expectedState?{expectedState}:{}),
    text:boundedSource(input.source,input.fileId)});
  if(result.status==='committed')rememberSummary(result,candidate);
  return result;
}
async function readHeader(read, inspectPrefix = inspectHeader) {
  let first, offset = 0, prefix = '';
  for (;;) {
    const chunk = await read(offset);
    first ??= chunk;
    if (chunk.offset !== offset || typeof chunk.text !== 'string' ||
        chunk.fileId !== first.fileId || chunk.revision !== first.revision ||
        chunk.contentHash !== first.contentHash) throw new Error('notes_source_range');
    prefix += chunk.text;
    const result = inspectPrefix(prefix, chunk.nextOffset === null);
    if (result.error) throw new Error('notes_invalid_source');
    if (result.fields) {
      if (result.fields.id !== first.fileId) throw new Error('notes_identity_mismatch');
      const { offset: start, text, nextOffset, ...file } = first;
      return { file, fields: result.fields, ...(result.prefixEdit ? {prefixEdit: result.prefixEdit} : {}),
        ...(result.sourceEdits ? {sourceEdits:result.sourceEdits} : {}) };
    }
    if (!result.pending || !Number.isSafeInteger(chunk.nextOffset) ||
        chunk.nextOffset <= offset || chunk.nextOffset >= chunk.size)
      throw new Error('notes_source_range');
    offset = chunk.nextOffset;
  }
}
async function readNote(fileId, revision) {
  const file = await readTextFile(fileId, revision === undefined ? {} : { revision });
  summary(file);
  return file;
}
const noteSummaries = new Map();
function rememberSummary(file,fields){
  const value=summary(file,fields);
  noteSummaries.delete(file.fileId);noteSummaries.set(file.fileId,{version:summaryVersion(file),contentHash:file.contentHash,value});
  if(noteSummaries.size>512)noteSummaries.delete(noteSummaries.keys().next().value);
  return value;
}
function summaryVersion(file) {
  return JSON.stringify([file.versionId, file.revision, file.contentHash,
    file.deleted, file.fileExtension, file.mime, file.size]);
}
function branchProjection(file, note) {
  return {fileId:file.fileId,versionId:file.versionId,contentHash:file.contentHash,
    title:note.title,icon:note.icon,tags:note.tags,branch:{parentId:note.parentId??'',updated:note.updated}};
}
async function persistBranchProjections(items) {
  if(!items.length)return;
  if(utf8Length(JSON.stringify(items))<14*1024)await cacheFileDisplays(items);
  else for(const item of items)await cacheFileDisplays([item]);
}
async function noteSummary(file, deleted = false) {
  const version = summaryVersion(file), cached = noteSummaries.get(file.fileId);
  if (cached?.version === version) return {...cached.value, tags: [...cached.value.tags]};
  const header = await readNoteHeader(file.fileId, file.revision, undefined, deleted);
  if (summaryVersion(header.file) !== version) rejectOperation('conflict');
  const value = rememberSummary(header.file, header.fields);
  return {...value, tags: [...value.tags]};
}
registerNotes('calendar-items', async ({from,until,fromDay,untilDay,locale,summary,cursor}) => {
  const duration = Date.parse(until)-Date.parse(from);
  if (!(duration>0 && duration<=372*86400000) || !['en','zh'].includes(locale)) rejectOperation('invalid_argument');
  if (summary) {
    const days = (Date.parse(untilDay)-Date.parse(fromDay))/86400000;
    if (cursor || !Number.isInteger(days) || days < 1 || days > 372 || (days > 1 && days*86400000 !== duration)) rejectOperation('invalid_argument');
    const dayBoundaries = Array.from({length:days+1},(_,i)=>i === days ? until : new Date(Date.parse(from)+i*86400000).toISOString());
    const {counts} = await listFiles({fileExtension:'md',dayBoundaries});
    return {items:[],nextCursor:null,counts};
  }
  const filter = {kind:'created',mime:'text/markdown',createdFrom:from,createdUntil:until};
  const plan = {parentId:'',fileExtension:'md',mime:filter.mime,filter,limit:4,...(cursor ? {cursor} : {})};
  let page = await fileBranch(plan);
  if (page.missing.length) {
    const projections = [];
    for (const file of page.missing) {
      const header = await readNoteHeader(file.fileId,file.revision);
      if (header.file.versionId!==file.versionId || header.file.contentHash!==file.contentHash) rejectOperation('conflict');
      projections.push(branchProjection(header.file,rememberSummary(header.file,header.fields)));
    }
    await persistBranchProjections(projections);
    page = await fileBranch(plan);
  }
  const items = page.items.map(file=>({id:file.fileId,title:file.title,start:file.createdAt,label:translate(locale,"notes.created")}));
  return {items,nextCursor:page.nextCursor};
});

async function readNoteHeader(fileId, revision, inspectPrefix, deleted = false) {
  let pinned = revision,ticket;
  const header = await readHeader(async offset => {
    const chunk = await readTextFileChunk(fileId, { offset, ...(pinned === undefined ? {} : { revision: pinned }), ...(ticket?{readTicket:ticket}:{}), ...(deleted ? {deleted:true} : {}) });
    pinned ??= chunk.revision;
    ticket ??= chunk.readTicket;
    return chunk;
  }, inspectPrefix);
  summary(header.file, header.fields);
  return header;
}
function progress(value) {
  return value?.status === 'uploading' ? value : publicOutcome(value);
}
async function commitSource(input) {
  const state = await fileWriteState(input.requestId);

  if (state?.status !== 'uploading') return publicOutcome(state);
  if (!state.ready || state.revision !== input.revision) rejectOperation('conflict');
  const header = await readHeader(offset => readFileWriteTextChunk(input.requestId,
    { offset, revision: input.revision }));
  if (header.fields.id !== state.fileId) throw new Error('notes_identity_mismatch');
  const original=state.expectedRevision>0?await readNoteHeader(state.fileId):null;
  if(!original||original.fields.title!==header.fields.title||original.fields.parentId!==header.fields.parentId){
    const tree=await noteTree();placement(tree,state.fileId,header.fields.parentId);
    if(state.expectedState!==undefined&&state.expectedState!==tree.state||state.expectedState===undefined&&(!original||original.fields.parentId!==header.fields.parentId))rejectOperation('conflict');
    await checkLocation(tree,state.fileId,header.fields.title,header.fields.parentId,state.expectedRevision);
    if(original)await prepareReferenceLocation(state.fileId,state.expectedRevision+1,tree);
  }
  const result=await commitFileWrite(input);
  if(result?.status==='committed')rememberSummary(result,header.fields);
  return publicOutcome(result);
}
async function listNotes(input) {
  const limit = input.limit ?? 5;
  if (limit < 1 || limit > 5) throw new Error('notes_page_limit');
  const page = await listFiles({ ...input, limit, fileExtension:'md' });
  const items = [];
  for (const file of page.items) {
    if(isNoteFile(file))items.push(await noteSummary(file, input.deleted === true));
  }
  return { items, nextCursor: page.nextCursor };
}
async function searchNotes(input) {
  if (input.locale !== undefined || input.entityId !== undefined) return searchNotePage(input);
  const limit = input.limit ?? 5;
  if (limit < 1 || limit > 5) throw new Error('notes_page_limit');
  const page = await searchFiles({ ...input, limit, literal: /\p{Script=Han}/u.test(input.query) });
  if (!page.items.length) return page;
  const files = await fileSummaries(page.items.map(hit => hit.fileId));
  const filesById = new Map(files.map(file => [file.fileId, file]));
  const items = [];
  for (const hit of page.items) {
    const file = filesById.get(hit.fileId);
    if (file?.versionId === hit.versionId && isNoteFile(file)) items.push(await noteSummary(file));
  }
  return { items, nextCursor: page.nextCursor };
}
async function editBody(input) {
  const file = await readNote(input.fileId,input.expectedRevision);
  return replaceNote({...input,source:editNote(parseNote(file.text,input.fileId),{},input.body,new Date().toISOString()).source});
}
async function appendBody({fileId,requestId,expectedRevision,expectedVersionId,body}) {
  if (!body.trim() || !body.isWellFormed() || body.includes('\0') || utf8Length(body) > 8192) rejectOperation('invalid_argument');
  const header = await readNoteHeader(fileId,undefined,(prefix,complete)=>inspectHeader(prefix,complete,{}));
  const file = header.file;
  if (file.revision !== expectedRevision || file.versionId !== expectedVersionId) rejectOperation('conflict');
  const state = await prepareTextFileEdits({fileId,requestId,expectedRevision,expectedVersionId,edits:[
    ...header.sourceEdits,
    {start:file.size,end:file.size,text:(file.size === header.fields.bodyOffset ? '' : '\n\n')+body},
  ]});
  return commitSource({requestId,revision:state.revision});
}
async function editMetadata(input) {
  const header = await readNoteHeader(input.fileId,undefined,
    (prefix,complete)=>inspectHeader(prefix,complete,Object.fromEntries(
      ['title','tags','parentId','icon'].filter(key=>Object.hasOwn(input,key)).map(key=>[key,input[key]]))));
  if (header.file.revision !== input.expectedRevision) rejectOperation('conflict');
  const title=input.title??header.fields.title,parentId=Object.hasOwn(input,'parentId')?input.parentId:header.fields.parentId;
  let expectedState=input.expectedState;
  if(title!==header.fields.title||parentId!==header.fields.parentId){
    const tree=await noteTree();
    placement(tree,input.fileId,parentId);await checkLocation(tree,input.fileId,title,parentId,input.expectedRevision);
    expectedState??=tree.state;
    await prepareReferenceLocation(input.fileId,input.expectedRevision+1,tree);
  }
  const state = await prepareTextFileEdits({fileId:input.fileId,requestId:input.requestId,
    expectedRevision:header.file.revision,edits:header.sourceEdits,
    ...(expectedState===undefined?{}:{expectedState})});
  return publicOutcome(await commitFileWrite({requestId:input.requestId,revision:state.revision}));
}
async function deleteNote(input) {
  const tree = await noteTree();
  if ([...tree.nodes.values()].some(node => node.parentId === input.fileId)) rejectOperation('conflict');
  return deleteFile({...input, expectedState: tree.state});
}
async function restoreNote(input) {
  const tree = await noteTree();
  const header = await readNoteHeader(input.fileId, input.expectedRevision, undefined, true);
  placement(tree, input.fileId, header.fields.parentId);
  await checkLocation(tree,input.fileId,header.fields.title,header.fields.parentId,input.expectedRevision);
  return restoreFile({...input, expectedState: tree.state});
}
let completeTree;
const treeBuilds = new Map();
function addTreeNode(build, node) {
  if (build.nodes.has(node.fileId)) rejectOperation('conflict');
  build.nodes.set(node.fileId, node);
  const name=titleKey(node.title);
  build.titleCounts.set(name,(build.titleCounts.get(name)??0)+1);
}
function treePending(build, scope) {
  const cursor = JSON.stringify({source: scope, done: build.scanned});
  if (cursor.length > 4096) rejectOperation('body_too_large');
  return {build, loading: {cursor, completed: build.scanned}};
}
function* sortRows(rows,compare) {
  if(rows.length<=128){
    rows.sort(compare);
    if(rows.length>=64)yield;
    return;
  }
  const middle=rows.length>>1,left=rows.slice(0,middle),right=rows.slice(middle);
  yield* sortRows(left,compare);
  yield* sortRows(right,compare);
  for(let at=0,a=0,b=0;at<rows.length;at++){
    rows[at]=b===right.length||a<left.length&&compare(left[a],right[b])<=0?left[a++]:right[b++];
    if(at%256===255)yield;
  }
}
function compareLabels(left,right){
 const a=foldedTitle(left),b=foldedTitle(right);
 if(a===b)return 0;
 if(!/[\uD800-\uDFFF]/.test(a)&&!/[\uD800-\uDFFF]/.test(b))return a<b?-1:1;
 const x=a[Symbol.iterator](),y=b[Symbol.iterator]();
 for(;;){
  const i=x.next(),j=y.next();
  if(i.done||j.done)return i.done?-1:1;
  const diff=i.value.codePointAt(0)-j.value.codePointAt(0);
  if(diff)return diff;
 }
}
const compareSummaries=(a,b)=>compareLabels(a.title??a.name,b.title??b.name)||compareLabels(a.fileId??a.name,b.fileId??b.name);
let firstNotePage;
async function currentNoteIndex(state) {
  if(!firstNotePage?.nextCursor||firstNotePage.state!==state)return false;
  try{
    const page=await listFiles({limit:1,fileExtension:'md',cursor:firstNotePage.nextCursor});
    return page.state===state;
  }catch(error){if(error?.code!=='conflict')throw error;return false;}
}
async function noteIndex() {
  if(!await currentNoteIndex(firstNotePage?.state))firstNotePage=await listFiles({limit:1,fileExtension:'md'});
  return firstNotePage;
}
async function prepareTree(continuation) {
  const started = Date.now(), first = await noteIndex();
  if (typeof first.state !== 'string') rejectOperation('capability_unavailable');
  const scope = first.nextCursor ?? first.state;
  let requestedProgress;
  if (continuation !== undefined) {
    let input;
    try { input = JSON.parse(continuation); } catch (_) { rejectOperation('invalid_argument'); }
    if (!input || Object.keys(input).length !== 2 || input.source !== scope ||
        !Number.isSafeInteger(input.done) || input.done < 0)
      rejectOperation('conflict');
    requestedProgress = input.done;
  }
  if (completeTree?.state === first.state)
    return {tree: {...completeTree, sourceCursor: first.nextCursor}};
  let build = treeBuilds.get(scope);

  if (continuation !== undefined && (!build || requestedProgress > build.scanned))
    rejectOperation('conflict');
  if (!build) {

    if (treeBuilds.size >= 8) treeBuilds.delete(treeBuilds.keys().next().value);
    build = {state: first.state, nodes: new Map(), titleCounts:new Map(), page: null, at: 0, next: undefined, scanned:0, conflicts:null, conflictAt:0, conflictNext:undefined};
    treeBuilds.set(scope, build);
  }

  let inspected = 0, missed = 0;
  let projections = [];
  while (inspected < 20) {
    if (build.page === null || build.at >= build.page.length) {
      if (build.page !== null && build.next === null) break;
      const page = await listFiles({limit: 20,fileExtension:'md', ...(build.next ? {cursor: build.next} : {})});
      if (page.state !== build.state) rejectOperation('conflict');
      build.page = page.items; build.at = 0; build.next = page.nextCursor;
      if (!build.page.length) break;
    }
    const file = build.page[build.at];
    if(!isNoteFile(file)){build.at++;build.scanned++;inspected++;continue;}
    const previous=completeTree?.nodes.get(file.fileId);
    const retained=previous&&!previous.conflicted&&previous.versionId===file.versionId&&previous.revision===file.revision?previous:undefined;
    const cached = retained||noteSummaries.get(file.fileId)?.version === summaryVersion(file);
    if (!cached && missed >= 4 || inspected > 0 && Date.now() - started >= 100) break;
    const node = retained??await noteSummary(file);
    addTreeNode(build, node);
    if(!retained)projections.push(branchProjection(file,node));
    if(projections.length===5){
      await persistBranchProjections(projections).catch(()=>{});
      projections=[];
    }
    build.at++;build.scanned++; inspected++;
    if (!cached) missed++;
  }
  await persistBranchProjections(projections).catch(()=>{});
  const final = await noteIndex();
  if (final.state !== build.state) {
    treeBuilds.delete(scope);
    rejectOperation('conflict');
  }
  if (build.at < build.page.length || build.next !== null) return treePending(build, scope);
  if (first.conflictCount > 0) {
    if (build.conflicts===null || build.conflictAt>=build.conflicts.length) {
      if (build.conflictNext!==null) {
        const page=await listFileConflicts({limit:5,...(build.conflictNext?{cursor:build.conflictNext}:{})});
        build.conflicts=page.items;build.conflictAt=0;build.conflictNext=page.nextCursor;
      }
    }
    const conflict=build.conflicts?.[build.conflictAt];
    if (conflict) {
      let selection={base:true};
      if (!conflict.base) {const page=await listFileConflictVersions({fileId:conflict.fileId,fingerprint:conflict.fingerprint,limit:1});if(!page.items[0])rejectOperation("conflict");selection={transactionId:page.items[0].transactionId};}
      const read=offset=>readFileConflict({fileId:conflict.fileId,fingerprint:conflict.fingerprint,...selection,encoding:"utf8",offset});
      const prefix=await read(0);
      if(isNoteFile(prefix)){
        const header=await readHeader(offset=>offset===0?prefix:read(offset));
        addTreeNode(build,{...summary(header.file,header.fields),conflicted:true});
      }
      build.conflictAt++;build.scanned++;
    }
    const checked=await noteIndex();
    if(checked.state!==build.state){
      treeBuilds.delete(scope);
      rejectOperation('conflict');
    }
    if(build.conflictAt<build.conflicts.length || build.conflictNext!==null) return treePending(build, scope);
  }
  build.pathSteps??=notePathSteps(build.nodes);
  let paths,steps=0;
  try{
    do{
      const next=build.pathSteps.next();
      if(next.done){paths=next.value;break;}
      build.scanned++;
    }while(++steps<4&&Date.now()-started<40);
  }catch(_){treeBuilds.delete(scope);rejectOperation('invalid_argument');}
  if(!paths)return treePending(build,scope);
  completeTree = {nodes:build.nodes,state:build.state,paths,titleCounts:build.titleCounts,completed:build.scanned};
  treeBuilds.delete(scope);
  return {tree: {...completeTree, sourceCursor: final.nextCursor}};
}
async function noteTree() {
  let prepared = await prepareTree();
  if(!prepared.tree)prepared = await prepareTree(prepared.loading.cursor);
  if (!prepared.tree) rejectOperation('plugin_index_not_ready');
  return prepared.tree;
}
function placement(tree, fileId, parentId) {
  let id = parentId;
  while (id !== null) {
    if (id === fileId) rejectOperation('conflict');
    const node = tree.nodes.get(id);
    if (!node) rejectOperation('not_found');
    id = node.parentId;
  }
}
function noteLocation(tree, parentId) {
  const names = [];
  for (let id = parentId; id !== null;) {
    const node = tree.nodes.get(id);
    if (!node) rejectOperation('not_found');
    names.unshift(node.title);
    id = node.parentId;
  }
  return {en: (translate('en', "notes.breadcrumbRoot") + (names.length ? ' / ' + names.join(' / ') : '')).slice(0,512),
    zh: (translate('zh', "notes.breadcrumbRoot") + (names.length ? ' / ' + names.join(' / ') : '')).slice(0,512)};
}
const branchLocations = new Map();
function branchHeader(file){
 return file.selection?readHeader(offset=>readFileConflict({...file.selection,encoding:'utf8',offset})):readNoteHeader(file.fileId,file.revision);
}
async function ancestorSummary(id){
 try{
  const header=await readNoteHeader(id);
  return summary(header.file,header.fields);
 }catch(error){
  if(!['not_found','conflict'].includes(error?.code))throw error;
  const page=await indexedChildren(null,1,{around:id},{kind:'all'});
  if(page.items[0]?.fileId!==id)rejectOperation('conflict');
  return page.items[0];
 }
}
async function indexedBranchLocation(state, parentId) {
  if(parentId===null)return noteLocation({nodes:new Map()}, null);
  const key=id=>JSON.stringify([state,id]);
  const chain=[],visited=new Set();
  let id=parentId;
  while(id!==null&&!branchLocations.has(key(id))){
    if(visited.has(id))rejectOperation('invalid_argument');
    visited.add(id);
    const node=await ancestorSummary(id);
    chain.push({id,title:node.title});
    id=node.parentId;
  }
  let location=branchLocations.get(key(id))??noteLocation({nodes:new Map()},null);
  for(const node of chain.reverse()){
    location={en:(location.en+' / '+node.title).slice(0,512),zh:(location.zh+' / '+node.title).slice(0,512)};
    if(branchLocations.size>=64)branchLocations.delete(branchLocations.keys().next().value);
    branchLocations.set(key(node.id),location);
  }
  return location;
}
async function indexedChildren(parentId,limit,input,filter) {
  const plan={parentId:parentId??'',fileExtension:'md',mime:'text/markdown',limit,
    ...(input.cursor?{cursor:input.cursor}:{}),...(input.around?{around:input.around}:{}),
    filter:{...filter,mime:'text/markdown',withConflicts:true}};
  let page=await fileBranch(plan);
  if(page.missing.length){
    const projections=[];
    for(const file of page.missing){
      const header=await branchHeader(file);
      if(!file.selection&&(header.file.versionId!==file.versionId||header.file.contentHash!==file.contentHash))rejectOperation('conflict');
      const note=file.selection?summary(header.file,header.fields):rememberSummary(header.file,header.fields);
      const projection=branchProjection(header.file,note);
      if(file.selection)projection.selection=file.selection;
      projections.push(projection);
    }
    await persistBranchProjections(projections);
    page=await fileBranch(plan);
    if(page.conflicted)rejectOperation('conflict');
    if(page.missing.length){
      const completed=(input.continuation?Number(input.continuation.slice(7)):0)+projections.length;
      if(!Number.isSafeInteger(completed)||completed<=0)rejectOperation('conflict');
      return {items:[],totalCount:null,nextCursor:null,location:localizedLabels('notes.notes'),loading:{cursor:'branch:'+completed,completed}};
    }
  }
  const location=await indexedBranchLocation(page.catalog,parentId);
  return {items:filter?.kind==='tags'?page.items:page.items.map(row=>({...row,parentId:row.parentId||null})),
    totalCount:page.totalCount,location,nextCursor:page.nextCursor,previousCursor:page.previousCursor,backward:page.backward};
}
async function children(input) {
  const parentId = input.parentId ?? null, limit = input.limit ?? 5, previewOffset = input.previewOffset;
  if (!Number.isInteger(limit) || limit < 1 || limit > 5 ||
      previewOffset !== undefined && (!Number.isSafeInteger(previewOffset) || previewOffset < 0 || input.cursor))
    rejectOperation('invalid_argument');
  if(input.continuation&&!/^branch:[0-9]+$/.test(input.continuation))rejectOperation('invalid_argument');
  return indexedChildren(parentId,limit,input);
}
async function moveNote(input) {
  const tree = await noteTree(), parentId = input.parentId ?? null;
  const node = tree.nodes.get(input.fileId);
  if (!node) rejectOperation('not_found');
  if (node.revision !== input.expectedRevision) rejectOperation('conflict');
  placement(tree, node.fileId, parentId);
  return editMetadata({...input, parentId, expectedState: tree.state});
}

registerNotes('open-link',async({uri})=>{await openLink(uri);return null;});
registerEntitySource('note');
registerNotes('source-describe',async ({id})=>{
  const header = await readNoteHeader(id);
  return {title:header.fields.title,revision:header.file.revision};
});
registerNotes('open-source-note',async ({id})=>({id:(await readNoteHeader(id)).file.fileId}));

const tasksApi=(key,input={})=>invokeApi('tasks','tasks','tasks/'+key,input);
const taskSource=noteId=>({provider:'notes',sourceKey:'note',entityId:noteId});
const taskLabel=title=>Array.from(title??'').slice(0,48).join('')||'…';
async function linkedTasks({noteId,deleted=false,cursor}) {
  await readNoteHeader(noteId);
  const page=await tasksApi('list-source-references',{source:taskSource(noteId),deleted,limit:5,...(cursor?{cursor}:{})});
  const items=page.items.map(ref=>({relationId:ref.relationId,revision:ref.revision,targetId:ref.targetId,
    targetStatus:ref.targetStatus,title:taskLabel(ref.target?.title)}));
  return openDialog({kind:'form',title:deleted?localizedLabels("notes.removedTaskLinks"):localizedLabels("notes.linkedTasks"),
    fields:[{key:'selection',kind:'choice',label:localizedLabels("notes.task"),initial:'done',
      choices:[...items.map((item,i)=>({key:'ref'+i,label:{en:item.title+(item.targetStatus==='available'?'':translate('en', "notes.unavailableSuffix")),zh:item.title+(item.targetStatus==='available'?'':translate('zh', "notes.unavailableSuffix"))}})),
        ...(!deleted?[{key:'new',label:localizedLabels("notes.newTask")},{key:'link',label:localizedLabels("notes.linkExistingTask")}]:[]),
        ...(page.nextCursor?[{key:'next',label:localizedLabels("notes.nextPage")}]:[]),
        {key:'switch',label:deleted?localizedLabels("notes.activeLinks"):localizedLabels("notes.removedLinks")},
        {key:'done',label:localizedLabels("notes.done")}]}]},
    'task-link-select',{noteId,deleted,items,nextCursor:page.nextCursor});
}
async function taskCandidates({noteId,cursor}) {
  await readNoteHeader(noteId);
  const page=await tasksApi('list',{limit:5,...(cursor?{cursor}:{})});
  const items=page.items.map(task=>({taskId:task.taskId,title:taskLabel(task.title)}));
  return openDialog({kind:'form',title:localizedLabels("notes.linkExistingTask"),
    fields:[{key:'selection',kind:'choice',label:localizedLabels("notes.task"),initial:'done',
      choices:[...items.map((item,i)=>({key:'ref'+i,label:{en:item.title,zh:item.title}})),
        ...(page.nextCursor?[{key:'next',label:localizedLabels("notes.nextPage")}]:[]),
        {key:'done',label:localizedLabels("notes.cancel")}]}]},
    'task-candidate-select',{noteId,items,nextCursor:page.nextCursor});
}
registerNotes('task-links',({id})=>linkedTasks({noteId:id}));
registerNotes('task-link-select',async input=>{
  if(!input.confirmed||input.values.selection==='done')return null;
  const context=input.context,selection=input.values.selection;
  if(selection==='next'){
    if(!context.nextCursor)rejectOperation('invalid_argument');
    return linkedTasks({...context,cursor:context.nextCursor});
  }
  if(selection==='switch')return linkedTasks({noteId:context.noteId,deleted:!context.deleted});
  if(selection==='link')return taskCandidates(context);
  if(selection==='new'){
    const header=await readNoteHeader(context.noteId),ids=await tasksApi('allocate');
    return openDialog({kind:'form',title:localizedLabels("notes.newLinkedTask"),
      fields:[{key:'title',kind:'text',label:localizedLabels("notes.title"),initial:header.fields.title}]},
      'task-link-save',{action:'create',noteId:context.noteId,...ids,relationId:await newId()},'task-link-finish');
  }
  const index=context.items.findIndex((_,i)=>selection==='ref'+i);
  if(index<0)rejectOperation('invalid_argument');
  const item=context.items[index],record=item.targetStatus==='missing'?null:await tasksApi('read',{taskId:item.targetId,includeDeleted:true});
  return openDialog({kind:'form',title:{en:item.title,zh:item.title},...(record?{message:{en:record.title,zh:record.title}}:{}),
    fields:[{key:'action',kind:'choice',label:localizedLabels("notes.action"),initial:'done',
      choices:[...(item.targetStatus==='available'?[{key:'open',label:localizedLabels("notes.openTask")}]:[]),
        {key:'change',label:context.deleted?localizedLabels("notes.restoreLink"):localizedLabels("notes.removeLink")},
        {key:'done',label:localizedLabels("notes.cancel")}]}]},
    'task-link-action',{noteId:context.noteId,deleted:context.deleted,...item});
});
registerNotes('task-candidate-select',async input=>{
  if(!input.confirmed||input.values.selection==='done')return null;
  const context=input.context;
  if(input.values.selection==='next'){
    if(!context.nextCursor)rejectOperation('invalid_argument');
    return taskCandidates({...context,cursor:context.nextCursor});
  }
  const index=context.items.findIndex((_,i)=>input.values.selection==='ref'+i);
  if(index<0)rejectOperation('invalid_argument');
  const item=context.items[index],record=await tasksApi('read',{taskId:item.taskId});
  return openDialog({kind:'confirm',title:localizedLabels("notes.linkThisTask"),message:{en:record.title,zh:record.title}},
    'task-link-save',{action:'link',noteId:context.noteId,taskId:item.taskId,relationId:await newId(),requestId:await newId()},'task-link-finish');
});
registerNotes('task-link-action',async input=>{
  if(!input.confirmed||input.values.action==='done')return null;
  const context=input.context;
  await readNoteHeader(context.noteId);
  if(input.values.action==='open')return openEntitySource('tasks','task',context.targetId);
  if(input.values.action!=='change')rejectOperation('invalid_argument');
  return openDialog({kind:'confirm',title:context.deleted?localizedLabels("notes.restoreThisLink"):localizedLabels("notes.removeThisLink"),
    message:{en:context.title,zh:context.title}},
    'task-link-save',{...context,action:context.deleted?'restore':'delete',requestId:await newId()},'task-link-finish');
});
registerNotes('task-link-save',async input=>{
  if(!input.confirmed)return null;
  const context=input.context;
  await readNoteHeader(context.noteId);
  let result;
  if(context.action==='create'){
    result=await tasksApi('create',{taskId:context.taskId,requestId:context.requestId,
      values:{title:input.values.title,statusKey:'open',priorityKey:null,startAt:null,dueAt:null,sortKey:Date.now()},
      source:{...taskSource(context.noteId),relationId:context.relationId}});
  } else if(context.action==='link'){
    result=await tasksApi('link-source',{...taskSource(context.noteId),taskId:context.taskId,relationId:context.relationId,requestId:context.requestId});
  } else if(context.action==='delete'||context.action==='restore'){
    result=await tasksApi(context.action==='delete'?'unlink-source':'restore-source',
      {relationId:context.relationId,expectedRevision:context.revision,requestId:context.requestId});
  } else rejectOperation('invalid_argument');
  return {...result,requestId:context.requestId};
});
registerNotes('task-link-finish',async input=>{
  if(input?.requestId&&Number.isInteger(input.revision))await tasksApi('forget-write',{requestId:input.requestId});
  return null;
});
registerView('main');
registerView('recent');
registerView('favorites');
registerView('topic');
const recentCounts=[5,10,15,20,50],recentFields=['updated','created'],favoriteFields=['favorited',...recentFields],sortOrders=['desc','asc'];
async function displayNote({fileId,versionId,contentHash,revision,display},requireTags=false){
 if(!requireTags&&typeof display?.title==='string'&&isDocumentIcon(display.icon))return display;
 const cached=noteSummaries.get(fileId);
 if(cached?.value.versionId===versionId&&cached.value.revision===revision&&cached.contentHash===contentHash)return cached.value;
 const header=await readNoteHeader(fileId,revision);
 if(header.file.revision!==revision||header.file.versionId!==versionId||header.file.contentHash!==contentHash)rejectOperation('conflict');
 return rememberSummary(header.file,header.fields);
}
async function displayNotes(files){
 return Promise.all(files.map(async file=>{
  const {title,icon}=await displayNote(file);
  return {fileId:file.fileId,title,icon};
 }));
}
async function recentNotes(options){
 const files=await recentFiles({pathPrefix:'docs',fileExtension:'md',...options,includeDisplay:true});
 return datedNotes(files);
}
const displaySources=files=>files.map(({fileId,source})=>({fileId,...source}));
async function datedNotes(files){
 const items=await displayNotes(displaySources(files));
 return items.map((item,index)=>({...item,updated:files[index].updatedAt,created:files[index].createdAt}));
}

const favoritePrefix='favorites',favoriteMIME='application/vnd.reeflat.note-favorite+json';
const favoritePath=id=>favoritePrefix+'/'+id+'.json';
async function favoriteFile(fileId){
 if(!isReeflatId(fileId))rejectOperation('invalid_argument');
 const path=favoritePath(fileId),file=await lookupFile(path,{logicalOnly:true});
 if(file&&(file.path!==path||file.mime!==favoriteMIME))rejectOperation('conflict');
 return file;
}
registerNotes('favorite-state',async({fileId})=>{
 const file=await favoriteFile(fileId);
 return {favorite:!!file&&!file.deleted,favoriteId:file?.fileId??null,revision:file?.revision??0};
});
registerNotes('set-favorite',async({fileId,favoriteId,requestId,expectedRevision,favorite})=>{
 if(!isReeflatId(favoriteId)||favoriteId===fileId||!isReeflatId(requestId)||!Number.isSafeInteger(expectedRevision)||expectedRevision<0||typeof favorite!=='boolean')rejectOperation('invalid_argument');
 const file=await favoriteFile(fileId);
 if(file?.requestId===requestId&&file.fileId===favoriteId&&file.revision===expectedRevision+1&&file.deleted===!favorite)
  return publicOutcome(await fileWriteOutcome(requestId));
 if((file?.revision??0)!==expectedRevision||file&&file.fileId!==favoriteId||favorite===(!!file&&!file.deleted))rejectOperation('conflict');
 const change={fileId:favoriteId,requestId,expectedRevision};
 if(!favorite)return publicOutcome(await deleteFile(change));
 const [target]=await fileSummaries([fileId]);
 if(!target||!isNoteFile(target))rejectOperation('not_found');
 if(file)return publicOutcome(await restoreFile(change));
 return publicOutcome(await writeTextFile({...change,path:favoritePath(fileId),fileExtension:'json',mime:favoriteMIME,text:'{}'}));
});
registerNotes('favorites-page',async({cursor,sortBy='favorited',sortOrder='desc'})=>{
 if(!favoriteFields.includes(sortBy)||!sortOrders.includes(sortOrder))rejectOperation('invalid_argument');
 const page=await fileReferenceSummaries({
  pathPrefix:favoritePrefix,referenceMime:favoriteMIME,fileExtension:'md',fileMime:'text/markdown',
  sortBy:sortBy==='favorited'?'reference':sortBy,sortOrder,...(cursor===undefined?{}:{cursor}),
 });
 return {items:await displayNotes(page.items),nextCursor:page.nextCursor};
});
function favoritePreferences(value){
 return {sortBy:favoriteFields.includes(value.favoriteSortBy)?value.favoriteSortBy:'favorited',
  sortOrder:sortOrders.includes(value.favoriteSortOrder)?value.favoriteSortOrder:'desc'};
}
registerNotes('favorite-preferences',async()=>favoritePreferences((await getViewState()).value));
registerNotes('set-favorite-preferences',async(patch)=>{
 const {value,state}=await getViewState(),before=favoritePreferences(value);
 const {sortBy,sortOrder}={...before,...patch};
 if(!favoriteFields.includes(sortBy)||!sortOrders.includes(sortOrder))rejectOperation('invalid_argument');
 if(sortBy===before.sortBy&&sortOrder===before.sortOrder)return before;
 const saved=await setViewState({...value,favoriteSortBy:sortBy,favoriteSortOrder:sortOrder},state);
 return favoritePreferences(saved.value);
});
registerNotes('recent',async ({limit})=>(await recentNotes({limit})).map(({created,...row})=>row));
registerNotes('recent-page',async ({offset,state,count=50,sortBy='updated',sortOrder='desc'})=>{
 if(!recentCounts.includes(count)||!recentFields.includes(sortBy)||!sortOrders.includes(sortOrder)||
    !Number.isInteger(offset)||offset<0||offset>=count||offset%5!==0||(offset===0)!==(state===undefined))rejectOperation('invalid_argument');
 const before=await listFiles({limit:1,fileExtension:'md'});
 const snapshot=JSON.stringify([before.state,count,sortBy,sortOrder]);
 if(typeof before.state!=='string'||state!==undefined&&state!==snapshot)rejectOperation('conflict');
 const items=await recentNotes({limit:5,offset,sortBy,ascendingWindow:sortOrder==='asc'?count:0});
 if((await listFiles({limit:1,fileExtension:'md'})).state!==before.state)rejectOperation('conflict');
 return {items,state:snapshot};
});
function recentPreferences(value){
 return {count:recentCounts.includes(value.recentCount)?value.recentCount:5,
  sortBy:recentFields.includes(value.recentSortBy)?value.recentSortBy:'updated',
  sortOrder:sortOrders.includes(value.recentSortOrder)?value.recentSortOrder:'desc'};
}
async function readRecentPreferences(){return recentPreferences((await getViewState()).value);}
async function writeRecentPreferences(patch){
 const {value,state}=await getViewState(),before=recentPreferences(value);
 const {count,sortBy,sortOrder}={...before,...patch};
 if(!recentCounts.includes(count)||!recentFields.includes(sortBy)||!sortOrders.includes(sortOrder))rejectOperation('invalid_argument');
 if(count===before.count&&sortBy===before.sortBy&&sortOrder===before.sortOrder)return before;
 const saved=await setViewState({...value,recentCount:count,recentSortBy:sortBy,recentSortOrder:sortOrder},state);
 return recentPreferences(saved.value);
}
registerNotes('recent-count',async ()=>(await readRecentPreferences()).count);
registerNotes('set-recent-count',async ({count})=>(await writeRecentPreferences({count})).count);
registerNotes('recent-preferences',readRecentPreferences);
registerNotes('set-recent-preferences',writeRecentPreferences);
function topicFilters({folder='',keyword='',tag=''}){
 if(typeof folder!=='string'||typeof keyword!=='string'||typeof tag!=='string'||
    Array.from(keyword).length>160||Array.from(tag).length>64||!validTopicFolder(folder))rejectOperation('invalid_argument');
 return {folder,keyword,tag};
}
function topicPreferences(value){
 const saved=value.topic??{};
 return {...topicFilters(saved),count:recentCounts.includes(saved.count)?saved.count:5,
  sortBy:recentFields.includes(saved.sortBy)?saved.sortBy:'updated',
  sortOrder:sortOrders.includes(saved.sortOrder)?saved.sortOrder:'desc'};
}
registerNotes('topic-preferences',async()=>topicPreferences((await getViewState()).value));
registerNotes('set-topic-preferences',async patch=>{
 const {value,state}=await getViewState();
 const before=topicPreferences(value),next={...before,...patch};
 topicFilters(next);
 if(!recentCounts.includes(next.count)||!recentFields.includes(next.sortBy)||!sortOrders.includes(next.sortOrder))rejectOperation('invalid_argument');
 if(Object.keys(before).every(key=>before[key]===next[key]))return before;
 return topicPreferences((await setViewState({...value,topic:next},state)).value);
});
const topicScans=new Map();
const foldedTitle=value=>value.replace(/[A-Z]/g,letter=>letter.toLowerCase());
registerNotes('topic-page',async input=>{
 const {offset,state,count=5,sortBy='updated',sortOrder='desc'}=input;
 if(!recentCounts.includes(count)||!recentFields.includes(sortBy)||!sortOrders.includes(sortOrder)||
    !Number.isInteger(offset)||offset<0||offset>=count||offset%5!==0||offset>0&&state===undefined)rejectOperation('invalid_argument');
 const {folder,keyword,tag}=topicFilters(input);
 if(!folder&&!keyword&&!tag)return {items:[],state:'unfiltered',pending:false};
 const request={pathPrefix:folder?'docs/'+folder:'docs',fileExtension:'md',limit:5,sortBy};
 const filter={title:keyword,tag,mime:'text/markdown'};
 const snapshot=version=>{
  const key=JSON.stringify([version,count,sortBy,sortOrder,folder,keyword,tag]);
  if(state!==undefined&&state!==key)rejectOperation('conflict');
  return key;
 };
 if(!keyword&&!tag){
  const page=await filteredFileDisplays({...request,offset,ascendingWindow:sortOrder==='asc'?count:0,filter});
  return {state:snapshot(page.state),items:await datedNotes(page.items),pending:false};
 }
 const ascending=sortOrder==='asc',needed=ascending?count:offset+5;
 let scan=topicScans.get(state);
 if(state!==undefined&&!scan)rejectOperation('conflict');
 if(!scan||!scan.done&&scan.items.length<needed){
  const page=await filteredFileDisplays({...request,filter:{...filter,scanAfter:scan?.after??{}}});
  const key=snapshot(page.state);
  if(!scan&&topicScans.has(key))return topicResult(key,topicScans.get(key));
  const missing=new Set(page.missing.map(row=>row.fileId));
  const rows=await Promise.all(page.items.map(async({fileId,source,updatedAt,createdAt})=>{
   const verify=missing.has(fileId);
   const {title,icon,tags}=await displayNote({fileId,...source},verify);
   if(verify&&(!foldedTitle(title).includes(foldedTitle(keyword))||tag&&!tags.includes(tag)))return null;
   return {fileId,title,icon,updated:updatedAt,created:createdAt};
  }));
  const items=[...(scan?.items??[]),...rows.filter(Boolean)].slice(0,count);
  const last=page.items[page.items.length-1];
  scan={items,done:page.items.length<5||items.length===count,
   after:last&&{at:sortBy==='created'?last.createdAt:last.updatedAt,fileId:last.fileId}};
  topicScans.delete(key);
  topicScans.set(key,scan);
  if(topicScans.size>8)topicScans.delete(topicScans.keys().next().value);
  return topicResult(key,scan);
 }
 return topicResult(snapshot((await listFiles({limit:1,fileExtension:'md'})).state),scan);
 function topicResult(key,scan){
  const pending=!scan.done&&scan.items.length<needed;
  const ordered=ascending?pending?[]:scan.items.slice().reverse():scan.items;
  return {items:ordered.slice(offset,offset+5),state:key,pending};
 }
});
registerNotes('allocate',async()=>{const [noteId,requestId]=await Promise.all([newId(),newId()]);return {noteId,requestId};});
registerNotes('create',createNote);
registerNotes('replace',replaceNote);
registerNotes('rebase',async({fileId,baseRevision,baseVersionId,source})=>{
 boundedSource(source,fileId);
 const header=await readNoteHeader(fileId),conflict={status:'conflict',revision:header.file.revision,versionId:header.file.versionId};
 let base;
 try{base=parseNote(await readCompleteSource(fileId,baseRevision,baseVersionId),fileId);}
 catch(error){if(error?.code==='not_found')return conflict;throw error;}
 const latest=parseNote(await readCompleteSource(fileId,header.file.revision,header.file.versionId),fileId),merged=mergeNote(base,parseNote(source,fileId),latest);
 if(!merged)return conflict;
 return {status:'ready',revision:header.file.revision,versionId:header.file.versionId,source:boundedSource(merged.source,fileId)};
});
registerNotes('rename',editMetadata);
registerNotes('set-tags',editMetadata);
registerNotes('set-icon',editMetadata);
registerNotes('read',async ({fileId})=>{const file=await readNote(fileId);boundedSource(file.text,fileId);return file;});
registerNotes('read-chunk',async input=>{
  const chunk=await readFileChunk(input.fileId,{offset:input.offset??0,...(input.revision===undefined?{}:{revision:input.revision}),...(input.readTicket?{readTicket:input.readTicket}:{})});
  if(!input.includeTitle)return chunk;
  return {...chunk,title:(await noteSummary(chunk)).title};
});
registerNotes('source-begin',async input=>{
  const snapshot=await listFiles({limit:1,fileExtension:'md'}),original=input.expectedRevision>0?await readNoteHeader(input.fileId):null;
  if(original&&(original.file.revision!==input.expectedRevision||input.expectedVersionId!==undefined&&input.expectedVersionId!==original.file.versionId))rejectOperation('conflict');
  const {expectedVersionId,newNote,patch,...request}=input;
  if(patch){
    if(!original||newNote||!expectedVersionId||patch.start<original.fields.bodyOffset||patch.end<patch.start||patch.end>original.file.size)rejectOperation('invalid_argument');
    const prefix=parseNote(patch.header,input.fileId);
    if(prefix.body||patch.text.includes('\0')||utf8Length(patch.header)+utf8Length(patch.text)+Number(original.file.size)-original.fields.bodyOffset-(patch.end-patch.start)!==Number(request.totalBytes))rejectOperation('invalid_argument');
    return progress(await prepareTextFileEdits({fileId:input.fileId,requestId:input.requestId,expectedRevision:input.expectedRevision,expectedVersionId,
      expectedState:snapshot.state,edits:[{start:0,end:original.fields.bodyOffset,text:patch.header},{start:patch.start,end:patch.end,text:patch.text}]}));
  }
  let prefix='',headerBytes=0;
  if(newNote){
    if(original||expectedVersionId!==undefined||noteNameError(newNote.title)||!/^(0|[1-9]\d*)$/.test(String(request.totalBytes)))rejectOperation('invalid_argument');
    const parentId=newNote.parentId??null;
    const path=await creationPath(request.fileId,newNote.title,parentId);
    await materializeFile(request.fileId,{revision:0,path,checkOnly:true});
    prefix=buildNote(request.fileId,newNote.title,newNote.createdAt,'',[],parentId).source;
    headerBytes=utf8Length(prefix);
    request.totalBytes=String(BigInt(request.totalBytes)+BigInt(headerBytes));
  }
  const state=progress(await beginFileWrite({...request,...(request.expectedRevision===0?{path:'docs/'+request.fileId+'.md'}:{}),expectedState:snapshot.state,fileExtension:'md',mime:'text/markdown'}));
  if(!prefix||state.status!=='uploading')return state;
  if(state.receivedBytes===0)return {...await appendFileWrite({requestId:input.requestId,revision:state.revision,offset:0,text:prefix}),headerBytes};
  const first=await readFileWriteTextChunk(input.requestId,{offset:0,revision:state.revision,maxTextBytes:headerBytes});
  if(first.text!==prefix)rejectOperation('conflict');
  return {...state,headerBytes};
});
registerNotes('source-append',input=>appendFileWrite(input));
registerNotes('source-state',async ({requestId})=>progress(await fileWriteState(requestId)));
registerNotes('source-input',({requestId,...options})=>readFileWriteChunk(requestId,options));
registerNotes('source-commit',commitSource);
registerNotes('list',listNotes);
registerNotes('list-children',children);
registerNotes('move',moveNote);
registerNotes('edit-body',editBody);
registerNotes('append-body',appendBody);
registerNotes('delete',deleteNote);
registerNotes('restore',restoreNote);
registerNotes('outcome',async ({requestId})=>publicOutcome(await fileWriteOutcome(requestId)));
registerNotes('reconcile',async input=>publicOutcome(await reconcileFileWrite(input)));
const publishedLocations=new Map();
let layoutWork;
async function publishLayout(input) {
  const prepared=await prepareTree(input.continuation?.startsWith('tree:')?input.continuation.slice(5):undefined);
  if(!prepared.tree)return {loading:{cursor:'tree:'+prepared.loading.cursor,completed:prepared.loading.completed}};
  const tree=prepared.tree, paths=pathsFor(tree);
  if(input.continuation?.startsWith('layout:')) {
    if(!layoutWork || layoutWork.state!==tree.state || input.continuation!==layoutWork.token)rejectOperation('conflict');
  } else {
    if(input.continuation && !input.continuation.startsWith('tree:'))rejectOperation('invalid_argument');
    layoutWork={id:await newId(),state:tree.state,at:0,items:Array.from(paths.keys(),id=>tree.nodes.get(id)).filter(node=>!hasConflictAncestor(tree,node))};
  }
  const work=layoutWork,started=Date.now();let count=0;
  while(work.at<work.items.length) {
    const node=work.items[work.at],path=paths.get(node.fileId),key=JSON.stringify([node.revision,path]);
    if(publishedLocations.get(node.fileId)!==key) {
      await materializeFile(node.fileId,{revision:node.revision,path});publishedLocations.set(node.fileId,key);count++;
    }
    work.at++;
    if(count>=4 || Date.now()-started>=100)break;
  }
  if(work.at<work.items.length){work.token='layout:'+JSON.stringify({id:work.id,at:work.at});return {loading:{cursor:work.token,completed:tree.completed+work.at}};}
  for(const id of publishedLocations.keys())if(!tree.nodes.has(id))publishedLocations.delete(id);
  return {status:'ready'};
}
function hasConflictAncestor(tree,node){for(let id=node.fileId;id!==null;id=tree.nodes.get(id)?.parentId??null)if(tree.nodes.get(id)?.conflicted)return true;return false;}
const completeSources=new Map();
async function readCompleteSource(fileId,revision,versionId){
 const first=await readTextFileChunk(fileId,{revision,offset:0});
 if(versionId!==undefined&&first.versionId!==versionId)rejectOperation('conflict');
 const key=first.versionId,cached=completeSources.get(key);if(cached!==undefined)return cached;
 let source='',offset=0;
 for(;;){
  const chunk=offset===0?first:await readTextFileChunk(fileId,{revision,offset,...(first.readTicket?{readTicket:first.readTicket}:{})});
  if(chunk.versionId!==first.versionId||chunk.contentHash!==first.contentHash||chunk.size!==first.size||chunk.fileId!==fileId||chunk.revision!==first.revision||chunk.offset!==offset)rejectOperation('conflict');
  source+=chunk.text;
  if(chunk.nextOffset===null){if(source.length<=131072){let units=[...completeSources.values()].reduce((sum,value)=>sum+value.length,0);while(completeSources.size>=8||units+source.length>262144){const oldest=completeSources.keys().next().value;units-=completeSources.get(oldest).length;completeSources.delete(oldest);}completeSources.set(key,source);}return source;}
  if(!Number.isSafeInteger(chunk.nextOffset)||chunk.nextOffset<=offset||chunk.nextOffset>=first.size)rejectOperation('conflict');offset=chunk.nextOffset;
 }
}
registerResources(registerNotes,{tree:prepareTree,referenceNodes});
const outlinePages=new Map();
registerNotes('outline',async({fileId,revision,offset=0,continuation})=>{
 if(!Number.isSafeInteger(offset)||offset<0)rejectOperation('invalid_argument');
 const slot=continuation?.split(':')[0]??fileId;
 let page=outlinePages.get(slot);
 if(continuation&&(!page||page.file.fileId!==fileId||continuation!==page.cursor||revision!==undefined&&page.file.revision!==revision))rejectOperation('conflict');
 if(!continuation){
  const header=await readNoteHeader(fileId,revision);
  if(page?.file.versionId!==header.file.versionId||!page.complete){
   page={file:header.file,reader:new HeadingReader(),byte:header.fields.bodyOffset,token:await newId(),complete:false};
   if(outlinePages.size>=4)outlinePages.delete(outlinePages.keys().next().value);
   outlinePages.set(page.token,page);
  }
 }
 const file=page.file;
 if(!page.complete){
  const part=await readTextFileChunk(fileId,{offset:page.byte,revision:file.revision,...(page.ticket?{readTicket:page.ticket}:{})});
  if(part.versionId!==file.versionId||page.byte!==part.offset||part.nextOffset!==null&&part.nextOffset<=page.byte)rejectOperation('conflict');
  page.ticket=part.readTicket;
  page.complete=part.nextOffset===null;
  page.reader.push(part.text,page.complete);
  if(!page.complete){
   page.byte=part.nextOffset;
   page.cursor=page.token+':'+page.byte;
   return {revision:file.revision,items:[],nextOffset:null,loading:{completed:page.byte,total:file.size,continuation:page.cursor}};
  }
  page.cursor=undefined;
  outlinePages.delete(page.token);
  if(revision===undefined&&(await readNoteHeader(fileId)).file.versionId!==file.versionId)rejectOperation('conflict');
  outlinePages.set(fileId,page);
 }
 const headings=page.reader.headings;
 return {revision:file.revision,items:headings.slice(offset,offset+5),nextOffset:offset+5<headings.length?offset+5:null};
});
function pendingReferences(){
 return fileBranch({parentId:'',fileExtension:'md',mime:'text/markdown',limit:1,filter:{kind:'pending',mime:'text/markdown'}});
}
async function applyLinks(work,tree,inspectOnly){
 const paths=tree.paths;
 if(work.moves){
  const changed=[];
  for(let step=0;step<128&&changed.length<5;step++){
   const next=work.moves.next();
   if(next.done){work.moves=undefined;break;}
   const node=next.value;
   if(work.location.paths.get(node.fileId)!==paths.get(node.fileId))changed.push(node);
  }
  if(changed.length){
   const records=await fileSummaries(changed.map(node=>node.fileId));
   await persistBranchProjections(changed.map(node=>{
    const file=records.find(record=>record.fileId===node.fileId);
    if(file?.versionId!==node.versionId)rejectOperation('conflict');
    return {...branchProjection(file,node),links:{relocated:work.location.version}};
   }));
  }
  if(work.moves||changed.length)return false;
 }
 const page=await pendingReferences();
 if(page.conflicted)rejectOperation('conflict');
 if(page.missing.length){
  const projections=[];
  for(const file of page.missing){
   const header=await readNoteHeader(file.fileId,file.revision);
   if(file.versionId!==header.file.versionId)rejectOperation('conflict');
   projections.push(branchProjection(header.file,rememberSummary(header.file,header.fields)));
  }
  await persistBranchProjections(projections);
  return false;
 }
 if(!page.items.length)return true;
 const file=page.items[0],prior=tree.nodes.get(file.fileId);
 if(inspectOnly&&(referenceWork||file.cause!==file.versionId))rejectOperation('conflict');
 if(!prior||hasConflictAncestor(tree,prior))rejectOperation('conflict');
 const node=prior.versionId===file.versionId?prior:await noteSummary(file);
 if(prior.title!==node.title||prior.parentId!==node.parentId)rejectOperation('conflict');
 if(!work.scan||work.scan.version!==file.versionId){
  const header=await readNoteHeader(file.fileId,file.revision);
  if(header.file.versionId!==file.versionId)rejectOperation('conflict');
  const offset=header.file.noReferenceMarkers===true?file.size:header.fields.bodyOffset;
  work.scan={version:file.versionId,offset,reader:new ReferenceReader(offset,markdownReferences)};
 }
 const scan=work.scan;
 if(scan.offset<file.size){
  const part=await readTextFileChunk(file.fileId,{revision:file.revision,offset:scan.offset,maxTextBytes:8192,...(scan.ticket?{readTicket:scan.ticket}:{})});
  if(part.versionId!==file.versionId||part.offset!==scan.offset||part.contentHash!==file.contentHash)rejectOperation('conflict');
  scan.reader.push(part.text,part.nextOffset===null);
  if(part.nextOffset!==null){
   if(!Number.isSafeInteger(part.nextOffset)||part.nextOffset<=scan.offset)rejectOperation('conflict');
   scan.offset=part.nextOffset;
   scan.ticket=part.readTicket;
   return false;
  }
 }
 const links=scan.reader.links,targets=new Set(),before=node===prior?work.location?.paths:undefined;
 work.scan=undefined;
 if(inspectOnly)await referenceEdits(node,paths,links,undefined,targets,true);
 else if(await repairReferenceFile(node,paths,links,before,targets))return false;
 const ids=Array.from(targets);
 for(let offset=0;;offset+=128){
  const links={targets:ids.slice(offset,offset+128),start:offset===0,complete:offset+128>=ids.length};
  await cacheFileDisplays([{...branchProjection(file,node),links}]);
  if(links.complete)break;
 }
 return false;
}
let referenceWork;
async function publishReferences(input){
 const continuation=input.continuation?.startsWith('refs:')?input.continuation:undefined;
 if(continuation){
  if(!referenceWork||referenceWork.token!==continuation||referenceWork.fileId!==input.fileId||referenceWork.revision!==input.revision)rejectOperation('conflict');
 }else{
  const tree=await noteTree(),location=await referenceLocation(input,tree);
  if(!location)return {status:'ready'};
  await pendingReferences();
  referenceWork={id:await newId(),step:0,fileId:input.fileId,revision:input.revision,tree,location,moves:tree.nodes.values()};
 }
 const work=referenceWork;
 if(await applyLinks(work,work.tree,false)){
  await work.location.finish();
  referenceWork=undefined;
  return {status:'ready'};
 }
 work.step++;
 work.token='refs:'+work.id+':'+work.step;
 return {loading:{cursor:work.token,completed:work.tree.completed+work.tree.nodes.size+work.step}};
}
registerNotes('conflicts',input=>listFileConflicts(input));
registerNotes('conflict-versions',input=>listFileConflictVersions(input));
registerNotes('conflict-read',input=>readFileConflict(input));
registerNotes('conflict-resolve',input=>resolveFileConflict(input));
registerNotes('conflict-outcome',input=>fileConflictOutcome(input));
registerNotes('prepare-layout',publishLayout);
registerNotes('publish',async input=>{
  if(!input.continuation&&input.revision===1){
    const header=await readNoteHeader(input.fileId);
    if(header.file.revision===1){
      const path=await creationPath(input.fileId,header.fields.title,header.fields.parentId);
      await materializeFile(input.fileId,{revision:1,path});
      publishedLocations.set(input.fileId,JSON.stringify([1,path]));
      return {status:'ready',fileId:input.fileId,revision:1,currentRevision:1};
    }
  }
  if(!input.continuation||input.continuation.startsWith('publish:')){
    const prepared=await prepareTree(input.continuation?.slice(8));
    if(!prepared.tree)return {loading:{cursor:'publish:'+prepared.loading.cursor,completed:prepared.loading.completed}};
    input={...input,continuation:undefined};
    const tree=prepared.tree,node=tree.nodes.get(input.fileId);
    if(node?.conflicted)return {status:'conflicted',fileId:input.fileId,revision:input.revision};
    let header;
    try{header=await readNoteHeader(input.fileId);}catch(error){if(error?.code!=='not_found')throw error;}
    const revision=Math.max(input.revision,header?.file.revision??input.revision);

    if(input.revision===1&&revision===1&&header&&header.file.size===header.fields.bodyOffset&&node&&!hasConflictAncestor(tree,node)){
      const path=pathsFor(tree).get(input.fileId);
      await materializeFile(input.fileId,{revision,path});
      publishedLocations.set(input.fileId,JSON.stringify([revision,path]));
      return {status:'ready',fileId:input.fileId,revision,currentRevision:revision};
    }
    await materializeFile(input.fileId,{revision});
  }
  if(!input.continuation?.startsWith('refs:')){const layout=await publishLayout(input);if(layout.loading)return layout;}
  const result=await publishReferences(input);
  if(result.loading)return result;let currentRevision=input.revision;try{currentRevision=(await readNoteHeader(input.fileId)).file.revision;}catch(error){if(error?.code!=='not_found')throw error;}return {status:'ready',fileId:input.fileId,revision:input.revision,currentRevision};
});
registerNotes('check-title',async input=>{
  const tree=await noteTree();placement(tree,input.fileId,input.parentId);
  let paths;
  try{paths=proposedPaths(tree.nodes,{fileId:input.fileId,title:input.title,parentId:input.parentId});}
  catch(error){return {error:error.message};}
  try{await materializeFile(input.fileId,{revision:tree.nodes.get(input.fileId)?.revision ?? 0,path:paths.get(input.fileId),checkOnly:true});}
  catch(error){if(error?.code==='conflict')return {error:'duplicate'};if(error?.code==='invalid_argument')return {error:'path'};throw error;}
  return {error:null};
});
registerNotes('suggest-title',async({title,parentId})=>{
  const tree=await noteTree(),used=new Set([...tree.nodes.values()].filter(node=>node.parentId===parentId).map(node=>titleKey(node.title)));
  let value=title;for(let index=2;used.has(titleKey(value));index++)value=title+' '+index;
  return {title:value};
});
registerNotes('rebuild',input=>rebuildFileTextIndex(input));
registerNotes('search',searchNotes);

function* orderWorkspace(build,tree,kind) {
  if(kind==='link-targets'){
    yield* sortRows(build.items,(a,b)=>build.ranks.get(a.fileId)-build.ranks.get(b.fileId)||compareLabels(tree.paths.get(a.fileId),tree.paths.get(b.fileId)));
    build.ranks.clear();
  }else yield* sortRows(build.items,compareSummaries);
}
const viewQueries = new Map();
const matchesByVersion=new Map();
async function matchingWindow(input,needle){
 const tags=input.kind==='tags';
 const key=JSON.stringify([input.kind,needle,input.cursor,input.around]);
 let scan=viewQueries.get(key);
 if(input.continuation){
  if(!scan||scan.token!==input.continuation)rejectOperation('conflict');
 }else{
  if(viewQueries.size>=8)viewQueries.delete(viewQueries.keys().next().value);
  scan={id:await newId(),step:0,items:[],cursor:input.cursor,around:input.around};
  viewQueries.set(key,scan);
 }
 if(!scan.page){
  const page=await indexedChildren(null,5,{cursor:scan.cursor,around:scan.around,continuation:scan.branch},
    {kind:tags?'tags':'all',query:needle});
  if(page.loading)scan.branch=page.loading.cursor;
  else{
   scan.page=page;scan.at=0;scan.branch=undefined;
   scan.snapshot=await noteIndex();
  }
 }
 const started=Date.now();
 for(let inspected=0;scan.page&&scan.at<scan.page.items.length&&inspected<5;inspected++){
  const row=scan.page.items[scan.at];
  const version=tags?undefined:row.versionId+'|'+needle;
  let match=tags?titleKey(row.name).includes(needle):matchesByVersion.get(version);
  if(match===undefined){
   if(!scan.range){
    const header=await branchHeader(row);
    if(header.file.versionId!==row.versionId)rejectOperation('conflict');
    match=titleKey(header.fields.title).includes(needle);
    if(!match&&header.fields.bodyOffset<header.file.size)scan.range={offset:header.fields.bodyOffset,tail:''};
   }
   if(scan.range){
    const part=await matchBodyChunk(row,scan.range,needle);
    scan.range=part.next;
    if(scan.range)break;
    match=part.snippet!==undefined;
   }
   if(matchesByVersion.size>=4096)matchesByVersion.delete(matchesByVersion.keys().next().value);
   matchesByVersion.set(version,match);
  }
  if(match)scan.items.push(tags?row:{...row,matched:true});
  scan.at++;
  if(Date.now()-started>=80)break;
 }
 if(scan.page&&scan.at===scan.page.items.length){
  if((await noteIndex()).state!==scan.snapshot.state)rejectOperation('conflict');
  const {nextCursor,previousCursor,backward}=scan.page;
  const more=backward?previousCursor:nextCursor;
  if(scan.items.length||!more){
   viewQueries.delete(key);
   return {items:scan.items,totalCount:!previousCursor&&!nextCursor?scan.items.length:null,nextCursor,previousCursor};
  }
  scan.cursor=more;
  scan.around=undefined;
  scan.page=undefined;
 }
 scan.token='scan:'+scan.id+':'+(++scan.step);
 return {items:[],totalCount:null,nextCursor:null,loading:{cursor:scan.token,completed:scan.step}};
}
async function ancestorPage(input) {
  const record=await noteIndex(),token=input.cursor??input.continuation;
  if(input.cursor&&input.continuation)rejectOperation('invalid_argument');
  let listing;
  if(token){
    listing=viewQueries.get(token);
    if(!listing||listing.fileId!==input.fileId||listing.state!==record.state||!!input.cursor!==(listing.parent===null))rejectOperation('conflict');
    viewQueries.delete(token);
  }else{
    listing={fileId:input.fileId,state:record.state,parent:input.fileId,seen:new Set(),items:[],next:0};
  }
  if(listing.parent!==null){
    for(let count=0;count<5&&listing.parent!==null;count++){
      if(listing.seen.has(listing.parent))rejectOperation('conflict');
      listing.seen.add(listing.parent);
      const node=await ancestorSummary(listing.parent);
      listing.items.push(node);
      listing.parent=node.parentId;
    }
    if((await noteIndex()).state!==record.state)rejectOperation('conflict');
    if(listing.parent===null)listing.items.reverse();
  }
  if(viewQueries.size>=8)viewQueries.delete(viewQueries.keys().next().value);
  if(listing.parent!==null){
    const cursor='ancestors:'+await newId();
    viewQueries.set(cursor,listing);
    return {items:[],totalCount:null,nextCursor:null,loading:{cursor,completed:listing.items.length}};
  }
  const start=listing.next;
  listing.next+=5;
  const nextCursor=listing.next<listing.items.length?await newId():null;
  if(nextCursor)viewQueries.set(nextCursor,listing);
  return {items:listing.items.slice(start,listing.next),totalCount:listing.items.length,nextCursor};
}
registerNotes('workspace', async input => {
  const {kind,tag,fileId} = input, query = input.query ?? '';
  if (!['all','tag','search','tags','path','backlinks','outgoing','link-targets'].includes(kind) ||
      (kind === 'tag' ? typeof tag !== 'string' || !tag.length : tag !== undefined) ||
      (['path','backlinks','outgoing'].includes(kind) ? typeof fileId !== 'string' : fileId !== undefined) ||
      typeof query !== 'string' || query.length > 256 || !['search','tags','link-targets'].includes(kind) && input.query !== undefined || kind === 'search' && !query.trim()) rejectOperation('invalid_argument');
  const continuation = input.continuation;
  if(kind==='path')return ancestorPage(input);
  if(kind==='search'||kind==='tags'&&query)return matchingWindow(input,titleKey(query.trim()));
  if(kind==='tag'||kind==='tags')return indexedChildren(null,5,input,{kind,...(tag?{tag}:{})});
  if (continuation !== undefined && (typeof continuation !== 'string' || !/^[tf]:/.test(continuation))) rejectOperation('invalid_argument');
  const prepared = await prepareTree(continuation?.startsWith('t:') ? continuation.slice(2) : undefined);
  if (!prepared.tree) {
    if (continuation?.startsWith('f:') || input.cursor) rejectOperation('conflict');
    return {items:[],totalCount:null,nextCursor:null,loading:{...prepared.loading,cursor:'t:'+prepared.loading.cursor}};
  }
  const tree = prepared.tree, paths=pathsFor(tree), scope = tree.sourceCursor ?? tree.state;
  if(kind==='backlinks'||kind==='outgoing'){
    if(!tree.nodes.has(fileId))rejectOperation('not_found');
    const relationKey=JSON.stringify([tree.state,kind,fileId,'references']);
    let work=viewQueries.get(relationKey);
    if(continuation?.startsWith('f:')){
      if(!work||work.token!==continuation)rejectOperation('conflict');
    }else{
      if(viewQueries.size>=8)viewQueries.delete(viewQueries.keys().next().value);
      work={id:await newId(),step:0};
      viewQueries.set(relationKey,work);
    }
    if(!await applyLinks(work,tree,true)){
      work.token='f:'+work.id+':'+(++work.step);
      return {items:[],totalCount:null,nextCursor:null,loading:{cursor:work.token,completed:tree.completed+work.step}};
    }
    viewQueries.delete(relationKey);
    return indexedChildren(null,5,input,{kind,fileId});
  }
  const key = JSON.stringify([tree.state,scope,kind,tag,fileId,query]);
  let build = viewQueries.get(key);
  if (continuation?.startsWith('f:') && (!build || continuation !== build.continuation)) rejectOperation('conflict');
  if (!build) {
    if (input.cursor) rejectOperation('conflict');
    if (viewQueries.size >= 8) viewQueries.delete(viewQueries.keys().next().value);
    build = {id:await newId(),nodes:[...tree.nodes.values()],items:[],at:0,work:0,state:tree.state};
    if(kind==='link-targets')build.ranks=new Map();
    viewQueries.set(key,build);
  }
  if (build.state !== tree.state) rejectOperation('conflict');
  const started = Date.now(), needle = kind==='link-targets'?titleKey(query.trim()):query.trim().toLowerCase();
  let inspected = 0;
  while (build.at < build.nodes.length && inspected < 20) {
    const node = build.nodes[build.at];
    let matches = kind === 'all';
    if(kind==='link-targets'){
      matches=titleKey(paths.get(node.fileId)).includes(needle);
      if(matches){
        const title=titleKey(node.title);
        build.ranks.set(node.fileId,title===needle?0:title.startsWith(needle)?1:title.includes(needle)?2:3);
      }
    }
    if (matches) build.items.push(node);
    build.at++;
    inspected++;build.work++;
    if (Date.now()-started >= 100) break;
  }
  if(build.at===build.nodes.length&&!build.finished){
    build.order??=orderWorkspace(build,tree,kind);
    for(let step=0;step<4;step++){
      if(build.order.next().done){build.finished=true;break;}
      build.work++;
      if(Date.now()-started>=40)break;
    }
  }
  if(!build.finished){
    build.continuation='f:'+JSON.stringify({id:build.id,done:build.work});
    return {items:[],totalCount:null,nextCursor:null,loading:{cursor:build.continuation,completed:tree.completed+build.work}};
  }
  let offset = 0;
  if (input.cursor !== undefined) {
    let cursor;try {cursor=JSON.parse(input.cursor);} catch (_) {rejectOperation('invalid_argument');}
    if (!cursor || Object.keys(cursor).length !== 4 || cursor.query !== build.id || cursor.state !== tree.state || cursor.source !== tree.sourceCursor || !Number.isSafeInteger(cursor.offset) || cursor.offset < 0 || cursor.offset >= build.items.length) rejectOperation('conflict');
    if (cursor.source) await listFiles({limit:1,fileExtension:'md',cursor:cursor.source});
    offset=cursor.offset;
  }
  const final=await noteIndex();if (final.state!==tree.state) rejectOperation('conflict');
  return {items:build.items.slice(offset,offset+5).map(row=>(kind==='link-targets'||kind!=='tags'&&tree.titleCounts.get(titleKey(row.title))>1)?{...row,path:paths.get(row.fileId)}:row),totalCount:build.items.length,nextCursor:offset+5<build.items.length ? JSON.stringify({query:build.id,state:tree.state,source:tree.sourceCursor,offset:offset+5}) : null};
});
registerSettings();
registerNotes('settings-read',()=>readConfiguration());
registerNotes('settings-write',({requestId,revision,values})=>writeConfiguration(requestId,revision,values));
