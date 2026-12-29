import {lookupFile, readTextFile, writeTextFile, fileWriteOutcome, reconcileFileWrite, fileReferenceSummaries, recentFiles,
  readTextFileChunk, readFileChunk, beginFileWrite, appendFileWrite, commitFileWrite, fileWriteState,
  invokeApi, newId, registerOperation, registerView, rejectOperation, openEntitySource, openLink} from '@reeflat/plugin';
import {isReeflatId} from '@reeflat/contracts';
import {createAssetService} from '../../../sdk/plugin/assets.js';
import {fitsBody, isSourceUrl, utf8Bytes} from './limits.ts';

const media = 'application/vnd.reeflat.capsule-';
const materialMime = media + 'material+json';
const inboxMime = media + 'inbox+json';
const archivedMime = media + 'archive+json';
const reviewMime = media + 'review+json';
const cardMimes = [inboxMime, archivedMime];
const assets = createAssetService(media + 'resource+json');
const running = new Set();
const knownFailure = new Set(['invalid_argument', 'conflict', 'forbidden', 'not_found', 'capability_unavailable',
  'plugin_unavailable', 'body_too_large', 'protected_input_quota_exceeded']);
const notes = (key, input) => invokeApi('notes', 'notes', 'notes/' + key, input);
const path = (folder, id) => folder + '/' + id + '.json';

function register(key, handler) {
  registerOperation(key, async input => {
    try { return await handler(input); }
    catch (error) {
      if (typeof error?.code === 'string') rejectOperation(error.code);
      throw error;
    }
  });
}

async function readJSON(fileId, mimes, revision) {
  if (!isReeflatId(fileId)) rejectOperation('invalid_argument');
  const file = await readTextFile(fileId, revision === undefined ? {} : {revision});
  if (!mimes.includes(file.mime) || file.deleted) rejectOperation('not_found');
  const data = JSON.parse(file.text);
  if (!data || Array.isArray(data) || typeof data !== 'object') rejectOperation('invalid_argument');
  return {fileId, revision: file.revision, data};
}

async function optional(finder) {
  try { return await finder(); }
  catch (error) {
    if (error?.code !== 'not_found') throw error;
    return null;
  }
}

async function writeJSON({fileId, revision = 0, data}, requestId, mime, newPath) {
  const text = JSON.stringify(data);
  const result = await writeTextFile({fileId, requestId, expectedRevision: revision, fileExtension: 'json',
    mime, text, ...(newPath === undefined ? {} : {path: newPath})});
  if (result?.status !== 'committed' || result.fileId !== fileId || result.requestId !== requestId || result.conflicted) {
    rejectOperation('plugin_outcome_unknown');
  }
  return {fileId, revision: result.revision, data};
}

const textMime = media + 'text';
const pageMime = media + 'page+json';
const textPath = (owner,fileId) => 'texts/'+owner+'/'+fileId+'.txt';

async function textRecord(owner,fileId,offset=0) {
  if (!isReeflatId(owner) || !isReeflatId(fileId)) rejectOperation('invalid_argument');
  const frame = await readTextFileChunk(fileId,{offset,revision:1,maxTextBytes:1024});
  if (frame.path !== textPath(owner,fileId) || frame.mime !== textMime || frame.deleted) rejectOperation('conflict');
  return frame;
}

async function stageText({owner,fileId,requestId,totalBytes,revision,offset,text}) {
  if (![owner,fileId,requestId].every(isReeflatId)) rejectOperation('invalid_argument');
  const location = textPath(owner,fileId);
  if (totalBytes !== undefined) {
    return beginFileWrite({requestId,fileId,expectedRevision:0,fileExtension:'txt',mime:textMime,path:location,totalBytes});
  }
  const state = await fileWriteState(requestId);
  if (state.path !== location || state.fileId !== fileId || state.revision !== revision) rejectOperation('conflict');
  if (text !== undefined) {
    if (!text || !fitsBody(text) || utf8Bytes(text)>8192) rejectOperation('invalid_argument');
    return appendFileWrite({requestId,revision,offset,text});
  }
  if (!state.ready) rejectOperation('conflict');
  const result = await commitFileWrite({requestId,revision});
  if (result.status !== 'committed' || result.fileId !== fileId || result.conflicted) rejectOperation('plugin_outcome_unknown');
  return {fileId};
}

async function externalText(owner,body) {
  const fileId = await newId(), requestId = await newId();
  const ids = {owner,fileId,requestId};
  let state = await stageText({...ids,totalBytes:utf8Bytes(body)});
  for (const text of body.match(/[\s\S]{1,1900}/gu) ?? []) {
    state = await stageText({...ids,offset:state.receivedBytes,revision:state.revision,text});
  }
  await stageText({...ids,revision:state.revision});
  return fileId;
}

async function readPage(owner, kind, pageId) {
  const {data:page} = await readJSON(pageId,[pageMime],1);
  if (page.kind !== kind || page.owner !== owner) rejectOperation('conflict');
  return page;
}

async function storePage(owner,kind,items,next=null) {
  if (!isReeflatId(owner) || !items.length || items.length>6 || !['assets','items'].includes(kind)) rejectOperation('invalid_argument');
  const tail = next ? await readPage(owner,kind,next) : null;
  let firstName = '';
  const entries = [];
  for (const item of items) {
    if (kind === 'assets') {
      if (!isReeflatId(item)) rejectOperation('invalid_argument');
      const asset = await assets.currentAsset(await assets.assetRecord(item));
      firstName ||= asset.name.slice(0,160).toWellFormed();
      entries.push(item);
    } else {
      const {capsuleId,revision} = item;
      const current = await readCard(capsuleId);
      if (current.revision !== revision || current.archivedAt) rejectOperation('conflict');
      entries.push({capsuleId,revision,claimId:await newId(),archiveId:await newId()});
    }
  }
  const count = entries.length + (tail?.count ?? 0);
  if (!Number.isSafeInteger(count)) rejectOperation('invalid_argument');
  const pageId = await newId();
  await writeJSON({fileId:pageId,data:{owner,kind,entries,firstName,count,next}},await newId(),pageMime,path('pages',pageId));
  return pageId;
}

register('text-frame', stageText);
register('material-page',({owner,kind,items,next})=>storePage(owner,kind,items,next));

async function bodyDetails(owner,body,fileId,offset) {
  if (!fileId) {
    if (offset !== undefined) rejectOperation('invalid_argument');
    return {body};
  }
  const frame = await textRecord(owner,fileId,offset);
  return {body:frame.text,nextOffset:frame.nextOffset};
}

async function reviewItems(entries) {
  const items = [];
  for (const entry of entries) {
    const {capsuleId, revision, reviewId, archivedAt, preview} = await readCard(entry.capsuleId);
    items.push({capsuleId,revision,reviewId,archivedAt,preview});
  }
  return items;
}

async function attachments(entries) {
  const result = [];
  for (const assetId of entries) {
    const file = await assets.assetRecord(assetId);
    result.push({assetId,name:file.name.slice(0,160).toWellFormed()});
  }
  return result;
}

register('material-read', async ({owner,kind,pageId})=>{
  const page = await readPage(owner,kind,pageId);
  const items = kind==='assets' ? await attachments(page.entries) : await reviewItems(page.entries);
  return {items,next:page.next};
});

async function externalPage(owner,kind,entries) {
  let next = null;
  for (let end=entries.length; end>0; end-=6) next=await storePage(owner,kind,entries.slice(Math.max(0,end-6),end),next);
  return next;
}

async function sameBody(owner,saved,bodyId,body) {
  if (bodyId || !saved.bodyId) return saved.body === body && (saved.bodyId??null) === bodyId;
  let offset = 0, index = 0;
  do {
    const frame = await textRecord(owner,saved.bodyId,offset);
    if (!body.startsWith(frame.text,index)) return false;
    index += frame.text.length;
    offset = frame.nextOffset;
  } while (offset != null && index < body.length);
  return offset == null && index === body.length;
}

async function sameEntries(owner,kind,saved,pageId,entries) {
  if (pageId) return saved.pageId === pageId && !entries.length;
  let index = 0, cursor = saved.pageId;
  do {
    const page = cursor ? await readPage(owner,kind,cursor) : saved;
    for (const entry of page.entries ?? page.items ?? page.assetIds) {
      const value = entries[index++];
      if (kind==='assets' ? value!==entry : value?.capsuleId!==entry.capsuleId || value.revision!==entry.revision) return false;
    }
    cursor = page.next;
  } while (cursor && index < entries.length);
  return !cursor && index === entries.length;
}

async function readCard(capsuleId) {
  const {revision, data} = await readJSON(capsuleId, cardMimes);
  if (data.capsuleId !== capsuleId || !isReeflatId(data.materialId)) rejectOperation('invalid_argument');
  return {...data, revision};
}

async function publishCard(raw) {
  const {capsuleId, materialId, requestId, body, source, sourceUrl, sourceTitle, assetIds, createdAt, firstFileName} = raw;
  const sample = raw.bodyId ? (await textRecord(capsuleId,raw.bodyId)).text : body;
  const preview = (sample.trim().replace(/\s+/g, ' ') || sourceTitle || sourceUrl || firstFileName)
    .slice(0, 160).toWellFormed();
  await writeJSON({fileId: capsuleId, data: {
    capsuleId, materialId, requestId, preview, sourceUrl, sourceTitle, createdAt, attachmentCount: raw.attachmentCount ?? assetIds.length,
    archivedAt: null, noteId: null, reviewId: null, source,
  }}, requestId, inboxMime, path('cards', materialId));
  return {status: 'confirmed', capsuleId};
}

register('capture', async input => {
  const {capsuleId, materialId, requestId, body, source: label, sourceUrl, sourceTitle = '', assetIds, bodyId=null, pageId=null} = input;
  const source = typeof label === 'string' ? label.trim() : '';
  if (!source || source.length > 160 || [...source].length > 80 || !source.isWellFormed() ||
      /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u.test(label) ||
      ![requestId, capsuleId, materialId].every(isReeflatId) || new Set([requestId, capsuleId, materialId]).size !== 3 ||
      !assetIds.every(isReeflatId) ||
      new Set(assetIds).size !== assetIds.length || sourceTitle.length > 160 || !sourceTitle.isWellFormed() ||
      sourceUrl && !isSourceUrl(sourceUrl) || (!body.trim() && !bodyId && !sourceUrl && !assetIds.length && !pageId) ||
      bodyId && body || pageId && assetIds.length || !fitsBody(body)) rejectOperation('invalid_argument');
  const prior = await optional(() => readJSON(materialId, [materialMime]));
  const original = {capsuleId, materialId, requestId, sourceUrl, sourceTitle, source};
  if (prior) {
    if (Object.keys(original).some(key => original[key] !== prior.data[key]) ||
        !await sameBody(capsuleId,prior.data,bodyId,body) ||
        !await sameEntries(capsuleId,'assets',prior.data,pageId,assetIds)) rejectOperation('conflict');
    const card = await optional(() => readCard(capsuleId));
    return card?.requestId === requestId ? {status: 'confirmed', capsuleId} : completeCapture(prior.data);
  }
  const textId = bodyId ?? (utf8Bytes(JSON.stringify(body))>1024 ? await externalText(capsuleId,body) : null);
  if (textId) await textRecord(capsuleId,textId);
  const head = pageId ?? (assetIds.length>4 ? await externalPage(capsuleId,'assets',assetIds) : null);
  const page = head ? await readPage(capsuleId,'assets',head) : null;
  const linked = page ? [] : await Promise.all(assetIds.map(async id => assets.currentAsset(await assets.assetRecord(id))));
  const raw = {...original, createdAt: new Date().toISOString(), firstFileName: page?.firstName ?? linked[0]?.name ?? '',
    bodyId:textId,body:textId?'':body,pageId:head,assetIds:page?[]:assetIds,attachmentCount:page?.count??assetIds.length};
  await writeJSON({fileId: materialId, data: raw}, capsuleId, materialMime, path('material', capsuleId));
  return publishCard(raw);
});

async function completeCapture(raw) {
  const {requestId, capsuleId} = raw;
  let result = await fileWriteOutcome(requestId);
  if (result.fileId && result.fileId !== capsuleId) rejectOperation('conflict');
  if (result.status === 'unknown' && !result.fileId) return publishCard(raw);
  if (result.fileId === capsuleId && result.status === 'unknown') {
    result = await reconcileFileWrite({requestId, fileId: capsuleId, expectedRevision: 0});
  }
  return {status: result.status === 'committed' && result.fileId === capsuleId && !result.conflicted ? 'confirmed' :
    result.status === 'superseded' ? 'rejected' : 'unknown', capsuleId};
}

register('capture-outcome', async ({requestId, capsuleId}) => {
  if (![requestId, capsuleId].every(isReeflatId)) rejectOperation('invalid_argument');
  const card = await optional(() => readCard(capsuleId));
  if (card) {
    if (card.requestId !== requestId) rejectOperation('conflict');
    return {status: 'confirmed'};
  }
  let file = await lookupFile(path('material', capsuleId), {logicalOnly: true});
  if (!file) {
    const result = await fileWriteOutcome(capsuleId);
    if (result.status === 'superseded') return {status: 'rejected'};
    if (result.status !== 'unknown' || !result.fileId) return {status: 'unknown'};
    if (result.mime !== materialMime) rejectOperation('conflict');
    const recovered = await reconcileFileWrite({requestId: capsuleId, fileId: result.fileId, expectedRevision: 0});
    if (recovered.status === 'superseded') return {status: 'rejected'};
    if (recovered.status !== 'committed' || recovered.conflicted) return {status: 'unknown'};
    file = await lookupFile(path('material', capsuleId), {logicalOnly: true});
    if (!file) return {status: 'unknown'};
  }
  const {data} = await readJSON(file.fileId, [materialMime], file.revision);
  if (data.capsuleId !== capsuleId || data.requestId !== requestId) rejectOperation('conflict');
  return completeCapture(data);
});

register('list', async ({archived, cursor, query=''}) => {
  if (query.length>320 || query.includes('\0')) rejectOperation('invalid_argument');
  const page = await fileReferenceSummaries({
    pathPrefix:'cards', referenceMime:archived ? archivedMime : inboxMime, fileExtension:'json',
    fileMime:materialMime, sortBy:archived ? 'reference' : 'created', sortOrder:'desc', cursor,
    filter:{fields:['preview','source','sourceTitle','sourceUrl'],query,
      select:['capsuleId','materialId','attachmentCount','createdAt','archivedAt','noteId','reviewId','requestId']},
  });
  if (page.loading) return {items:[],loading:true,nextCursor:page.nextCursor};
  const items = page.items.map(({fileId,reference}) => {
    if (reference.conflicted) return {capsuleId:reference.fileId,revision:reference.revision,conflicted:true};
    const {revision,values:card} = reference;
    if (card.capsuleId!==reference.fileId || card.materialId !== fileId || !!card.archivedAt !== archived)
      rejectOperation('conflict');
    return {...card,revision,sourceUrl:card.sourceUrl?.slice(0,180).toWellFormed()};
  });
  return {items, nextCursor: page.nextCursor};
});

register('recent', async () => {
  const files = await recentFiles({pathPrefix: 'cards', fileExtension: 'json', limit: 3, sortBy: 'created'});
  return Promise.all(files.map(async ({fileId}) => {
    const {capsuleId, preview, createdAt} = await readCard(fileId);
    return {capsuleId, preview, createdAt};
  }));
});

register('read', async ({capsuleId,offset}) => {
  const item = await readCard(capsuleId);
  const {data} = await readJSON(item.materialId, [materialMime]);
  if (data.capsuleId !== capsuleId) rejectOperation('invalid_argument');
  const section = await bodyDetails(capsuleId,data.body,data.bodyId,offset);
  if (offset!==undefined) return section;
  return {...item, ...section, pageId:data.pageId, attachments:await attachments(data.assetIds)};
});
register('open-link', ({uri}) => {
  if (!isSourceUrl(uri)) rejectOperation('invalid_argument');
  return openLink(uri);
});
register('open-note', async ({capsuleId}) => {
  const item = await readCard(capsuleId);
  if (!item.noteId) rejectOperation('not_found');
  return openEntitySource('notes', 'note', item.noteId);
});
register('note-targets', input => notes('workspace', {kind: 'link-targets', ...input}));
register('note-target', async ({fileId}) => {
  const file = await notes('read-chunk', {fileId, offset: 0});
  if (file.fileExtension !== 'md' || file.mime !== 'text/markdown' || file.deleted) rejectOperation('not_found');
  return {fileId, revision: file.revision, versionId: file.versionId};
});

function readReview(id) { return optional(() => readJSON(id, [reviewMime])); }

async function publicReview(review,offset) {
  if (!review || review.continuation) return review;
  const {reviewId, status, mode, title, body, bodyId, parentId, noteId, failure, items, pageId} = review.data;
  const section = await bodyDetails(reviewId,body,bodyId,offset);
  if (offset!==undefined) return section;
  return {reviewId,status,mode,title,...section,parentId,noteId,failure,items:await reviewItems(items),pageId};
}

function updateReview(review, change, requestId) {
  return writeJSON({...review, data: {...review.data, ...change}}, requestId, reviewMime);
}

function updateCard(card, change, requestId, mime) {
  const {revision, ...data} = card;
  return writeJSON({fileId: card.capsuleId, revision, data: {...data, ...change}}, requestId, mime);
}

async function finish(review) {
  const {items, reviewId, noteId, createdAt, finishId, pageId, phase, cursor} = review.data;
  const page = pageId ? await readPage(reviewId,'items',phase==='finishing'?cursor:pageId) : null;
  for (const entry of page?.entries ?? items) {
    const current = await readCard(entry.capsuleId);
    if (current.reviewId !== reviewId) rejectOperation('conflict');
    if (current.archivedAt && current.noteId === noteId) continue;
    if (current.archivedAt) rejectOperation('conflict');
    await updateCard(current, {archivedAt: createdAt, noteId}, entry.archiveId, archivedMime);
  }
  if (page?.next) {
    await updateReview(review,{phase:'finishing',cursor:page.next},await newId());
    return {continuation:'finish-'+page.next};
  }
  return updateReview(review, {status: 'archived'}, finishId);
}

function failed(review, failure) {
  return updateReview(review, {status: 'rejected', failure}, review.data.failureId);
}

async function observe(review, result) {
  const {noteRequestId, noteId} = review.data;
  if (result?.requestId === noteRequestId) {
    if (result.status === 'committed' && result.fileId === noteId && !result.conflicted) {
      if (review.data.bodyId) return publishNote(await updateReview(review,{phase:'publishing',publication:result.revision},await newId()));
      return finish(review);
    }
    if (result.conflicted) return failed(review,'conflict');
    if (result.status === 'superseded') return failed(review, 'conflict');
  }
  return review;
}

async function reconcileNote(review) {
  const {noteId: fileId, noteRequestId: requestId, baseRevision: expectedRevision} = review.data;
  let result = await notes('outcome', {requestId});
  if (result?.status === 'unknown') {
    const state = await notes('source-state', {requestId});
    if (state?.status === 'uploading' && state.ready && state.fileId === fileId) {
      result = await notes('source-commit', {requestId, revision: state.revision});
    } else if (result.fileId === fileId) {
      result = await notes('reconcile', {requestId, fileId, expectedRevision});
    }
  }
  return observe(review, result);
}

async function streamNote(review, initial) {
  const {noteId:fileId, noteRequestId:requestId, mode, reviewId, bodyId, baseRevision, baseVersionId,
    createdAt, title, parentId} = review.data;
  const source = await textRecord(reviewId,bodyId);
  const bodyBytes = BigInt(source.size);
  let state;
  if (!initial) {
    state = await notes('source-state',{requestId});
    if (state?.status === 'committed' || state?.status === 'superseded') return state;
    if (state?.status !== 'uploading') return null;
  } else {
    const params = {fileId,requestId,expectedRevision:baseRevision};
    if (mode==='append') {
      const original = await notes('read-chunk',{fileId,revision:baseRevision,offset:0});
      if (original.versionId!==baseVersionId || original.deleted) rejectOperation('conflict');
      params.expectedVersionId = baseVersionId;
      params.totalBytes = String(BigInt(original.size)+2n+bodyBytes);
    } else {
      params.newNote = {title:title.trim(),createdAt,...(parentId?{parentId}:{})};
      params.totalBytes = String(bodyBytes);
    }
    state = await notes('source-begin',params);
  }
  if (state?.status !== 'uploading') return state;
  if (state.fileId!==fileId || state.expectedRevision!==baseRevision) rejectOperation('conflict');
  const prefix = BigInt(state.totalBytes)-bodyBytes;
  for (let turn=0;turn<3&&!state.ready;turn++) {
    const offset = BigInt(state.receivedBytes);
    let contentBase64;
    if (offset < prefix) {
      if (mode!=='append' || offset>prefix-2n) rejectOperation('conflict');
      if (offset===prefix-2n) contentBase64 = 'Cgo=';
      else {
        const part = await notes('read-chunk',{fileId,revision:baseRevision,offset:state.receivedBytes});
        if (part.versionId!==baseVersionId || part.deleted || BigInt(part.size)!==prefix-2n) rejectOperation('conflict');
        contentBase64 = part.contentBase64;
      }
    } else {
      const pos = offset-prefix;
      const part = await readFileChunk(bodyId,{revision:1,offset:pos<=BigInt(Number.MAX_SAFE_INTEGER)?Number(pos):String(pos)});
      if (part.versionId!==source.versionId) rejectOperation('conflict');
      contentBase64 = part.contentBase64;
    }
    state=await notes('source-append',{requestId,revision:state.revision,offset:state.receivedBytes,contentBase64});
    if (BigInt(state.receivedBytes)<=offset) rejectOperation('plugin_outcome_unknown');
  }
  if (!state.ready) return {continuation:'text-'+state.receivedBytes};
  return notes('source-commit',{requestId,revision:state.revision});
}

async function publishNote(review) {
  const {noteId:fileId,publication:revision,token} = review.data;
  const result = await notes('publish',{fileId,revision,...(token?{continuation:token}:{})});
  if (result.loading) return saveCursor(review,result.loading);
  if (result.status==='conflicted') return failed(review,'conflict');
  if (result.status!=='ready' || result.fileId!==fileId || result.revision!==revision) rejectOperation('plugin_outcome_unknown');
  return finish(review);
}

async function saveCursor(review,loading) {
  if (!loading.cursor || loading.cursor===review.data.token) rejectOperation('plugin_outcome_unknown');
  const saved = await updateReview(review,{token:loading.cursor},await newId());
  return {continuation:review.data.phase+'-'+saved.revision};
}

async function resumeText(review, initial) {
  if (review.data.phase==='preparing') {
    const {token} = review.data;
    const result = await notes('workspace',{kind:'all',...(token?{continuation:token}:{})});
    if (result.loading) return saveCursor(review,result.loading);
    review = await updateReview(review,{phase:'writing',token:null},await newId());
    initial = review.data.initial;
  }
  let result;
  try {
    result = await streamNote(review,initial);
  } catch(error) {
    if (error?.code==='plugin_index_not_ready') {
      const saved = await updateReview(review,{phase:'preparing',initial},await newId());
      return {continuation:'prepare-'+saved.revision};
    }
    if (knownFailure.has(error?.code)) return failed(review,error.code);
    throw error;
  }
  if (!result) return reconcileNote(review);
  return result.continuation ? result : observe(review,result);
}

async function advance(review) {
  if (!review || review.data.status !== 'pending' || running.has(review.fileId)) return publicReview(review);
  const {reviewId, previousReviewId, phase, mode, items, noteId, noteRequestId, title, body, parentId,
    baseRevision, baseVersionId, startId} = review.data;
  running.add(review.fileId);
  try {
    if (phase === 'finishing') return publicReview(await finish(review));
    if (phase === 'publishing') return publicReview(await publishNote(review));
    if ((phase === 'writing' || phase === 'preparing') && review.data.bodyId) return publicReview(await resumeText(review,false));
    if (phase === 'writing') return publicReview(await reconcileNote(review));
    try {
      const {pageId,cursor} = review.data;
      const page = pageId ? await readPage(reviewId,'items',cursor??pageId) : null;
      for (const entry of page?.entries ?? items) {
        const current = await readCard(entry.capsuleId);
        if (current.reviewId === reviewId) continue;
        if (current.archivedAt || current.revision !== entry.revision ||
            current.reviewId && current.reviewId !== previousReviewId) rejectOperation('conflict');
        await updateCard(current, {reviewId}, entry.claimId, inboxMime);
      }
      if (page?.next) {
        await updateReview(review,{cursor:page.next},await newId());
        return {continuation:'claim-'+page.next};
      }
    } catch (error) {
      if (knownFailure.has(error?.code)) return publicReview(await failed(review, error.code));
      throw error;
    }
    if (mode === 'only') return publicReview(await finish(review));
    const started = await updateReview(review, {phase: 'writing'}, startId);
    if (started.data.bodyId) return publicReview(await resumeText(started,true));
    let result;
    try {
      result = mode === 'new'
        ? await notes('create', {noteId, requestId: noteRequestId, title: title.trim(), body, tags: [], parentId})
        : await notes('append-body', {fileId: noteId, requestId: noteRequestId,
          expectedRevision: baseRevision, expectedVersionId: baseVersionId, body});
    } catch (error) {
      if (knownFailure.has(error?.code)) return publicReview(await failed(started, error.code));
      throw error;
    }
    return publicReview(await observe(started, result));
  } finally {
    running.delete(review.fileId);
  }
}

register('archive', async input => {
  const {reviewId, requestId = reviewId, previousReviewId = null, mode, items, pageId=null, title, body, bodyId=null, parentId, fileId, revision, versionId} = input;
  if (!isReeflatId(reviewId) || !isReeflatId(requestId) || !['only', 'new', 'append'].includes(mode) ||
      (pageId ? !!items.length : !items.length) || new Set(items.map(item => item.capsuleId)).size !== items.length ||
      title.length > 160 || !title.isWellFormed() || mode === 'new' && (!title.trim() || parentId !== undefined && !isReeflatId(parentId)) ||
      mode === 'append' && (!isReeflatId(fileId) || !isReeflatId(versionId) || !Number.isSafeInteger(revision) || revision < 1) ||
      mode !== 'only' && !bodyId && !body.trim() || bodyId && body || !fitsBody(body)) rejectOperation('invalid_argument');
  const existing = await readReview(reviewId);
  if (existing) {
    const saved = existing.data;
    if ((saved.requestId ?? reviewId) !== requestId ||
        saved.previousReviewId !== previousReviewId || saved.mode !== mode || saved.title !== title || !await sameBody(reviewId,saved,bodyId,body) ||
        saved.parentId !== (mode === 'new' ? parentId ?? null : null) ||
        mode === 'append' && (saved.noteId !== fileId || saved.baseRevision !== revision || saved.baseVersionId !== versionId) ||
        !await sameEntries(reviewId,'items',saved,pageId,items)) rejectOperation('conflict');
    return advance(existing);
  }

  const textId = bodyId ?? (utf8Bytes(JSON.stringify(body))>1024 ? await externalText(reviewId,body) : null);
  if (textId) await textRecord(reviewId,textId);
  const head = pageId ?? (items.length>6 ? await externalPage(reviewId,'items',items) : null);
  const count = head ? (await readPage(reviewId,'items',head)).count : items.length;
  const previous = previousReviewId ? (await readReview(previousReviewId))?.data : null;
  if (previousReviewId && (previous?.status !== 'rejected' || (previous.count??previous.items.length) !== count ||
      !head && previous.items.some(row => !items.some(item => item.capsuleId === row.capsuleId)))) rejectOperation('conflict');
  const selected = [];
  for (const item of head ? [] : items) {
    const current = await readCard(item.capsuleId);
    if (current.archivedAt || current.revision !== item.revision ||
        current.reviewId && current.reviewId !== previousReviewId) rejectOperation('conflict');
    selected.push({capsuleId: item.capsuleId, revision: item.revision, claimId: await newId(), archiveId: await newId()});
  }
  const data = {
    reviewId, requestId, previousReviewId, mode, status: 'pending', phase: 'reserving', items: selected,
    title, body:textId?'':body, bodyId:textId, pageId:head, count, parentId: mode === 'new' ? parentId ?? null : null, failure: null,
    noteId: mode === 'new' ? await newId() : mode === 'append' ? fileId : null,
    noteRequestId: mode === 'only' ? null : await newId(),
    baseRevision: mode === 'append' ? revision : 0, baseVersionId: mode === 'append' ? versionId : null,
    startId: await newId(), finishId: await newId(), failureId: await newId(), createdAt: new Date().toISOString(),
  };
  return advance(await writeJSON({fileId: reviewId, data}, requestId, reviewMime, path('reviews', reviewId)));
});
register('review', async ({reviewId,offset}) => publicReview(await readReview(reviewId),offset));
register('review-reconcile', async ({reviewId}) => advance(await readReview(reviewId)));
register('archive-outcome', async ({reviewId, requestId}) => {
  if (!isReeflatId(reviewId) || !isReeflatId(requestId)) rejectOperation('invalid_argument');
  const review = await readReview(reviewId);
  if (!review) return {requestId, outcome: 'unknown'};
  if ((review.data.requestId ?? reviewId) !== requestId) rejectOperation('conflict');
  const {status, failure, noteId} = review.data;
  return {requestId, outcome: status === 'archived' ? 'confirmed' : status === 'rejected' ? 'rejected' : 'unknown', error: failure, reviewId, noteId};
});
assets.registerAssets((key, handler) => {
  if (['asset-begin', 'asset-append', 'asset-state', 'asset-commit', 'asset-read'].includes(key)) register(key, handler);
});
register('open-source-capsule', async ({id}) => {
 if (!isReeflatId(id)) rejectOperation('invalid_argument');
 await readCard(id);
 return {id};
});
registerView('main');
