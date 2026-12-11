import {lookupFile, readTextFile, writeTextFile, fileWriteOutcome, reconcileFileWrite, fileReferenceSummaries, recentFiles,
  invokeApi, newId, registerOperation, registerView, rejectOperation, openEntitySource, openLink} from '@reeflat/plugin';
import {isReeflatId} from '@reeflat/contracts';
import {createAssetService} from '../../../sdk/plugin/assets.js';
import {attachmentLimit, selectionLimit, reviewBudget, fitsBody, isSourceUrl, utf8Bytes} from './limits.ts';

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
  if (utf8Bytes(text) > 8192) rejectOperation('body_too_large');
  const result = await writeTextFile({fileId, requestId, expectedRevision: revision, fileExtension: 'json',
    mime, text, ...(newPath === undefined ? {} : {path: newPath})});
  if (result?.status !== 'committed' || result.fileId !== fileId || result.requestId !== requestId || result.conflicted) {
    rejectOperation('plugin_outcome_unknown');
  }
  return {fileId, revision: result.revision, data};
}

async function readCard(capsuleId) {
  const {revision, data} = await readJSON(capsuleId, cardMimes);
  if (data.capsuleId !== capsuleId || !isReeflatId(data.materialId)) rejectOperation('invalid_argument');
  return {...data, revision};
}

async function publishCard(raw) {
  const {capsuleId, materialId, requestId, body, source, sourceUrl, sourceTitle, assetIds, createdAt, firstFileName} = raw;
  const preview = (body.trim().replace(/\s+/g, ' ') || sourceTitle || sourceUrl || firstFileName)
    .slice(0, 160).toWellFormed();
  await writeJSON({fileId: capsuleId, data: {
    capsuleId, materialId, requestId, preview, sourceUrl, sourceTitle, createdAt, attachmentCount: assetIds.length,
    archivedAt: null, noteId: null, reviewId: null, source,
  }}, requestId, inboxMime, path('cards', materialId));
  return {status: 'confirmed', capsuleId};
}

register('capture', async input => {
  const {capsuleId, materialId, requestId, body, source: label, sourceUrl, sourceTitle = '', assetIds} = input;
  const source = typeof label === 'string' ? label.trim() : '';
  if (!source || source.length > 160 || [...source].length > 80 || !source.isWellFormed() ||
      /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u.test(label) ||
      ![requestId, capsuleId, materialId].every(isReeflatId) || new Set([requestId, capsuleId, materialId]).size !== 3 ||
      assetIds.length > attachmentLimit || !assetIds.every(isReeflatId) ||
      new Set(assetIds).size !== assetIds.length || sourceTitle.length > 160 || !sourceTitle.isWellFormed() ||
      sourceUrl && !isSourceUrl(sourceUrl) || !body.trim() && !sourceUrl && !assetIds.length) rejectOperation('invalid_argument');
  if (!fitsBody(body)) rejectOperation('body_too_large');
  const prior = await optional(() => readJSON(materialId, [materialMime]));
  const original = {capsuleId, materialId, requestId, body, sourceUrl, sourceTitle, assetIds, source};
  if (prior) {
    if (Object.keys(original).some(key => JSON.stringify(original[key]) !== JSON.stringify(prior.data[key]))) rejectOperation('conflict');
    const card = await optional(() => readCard(capsuleId));
    return card?.requestId === requestId ? {status: 'confirmed', capsuleId} : completeCapture(prior.data);
  }
  const attachments = await Promise.all(assetIds.map(async id => assets.currentAsset(await assets.assetRecord(id))));
  const raw = {...original, createdAt: new Date().toISOString(), firstFileName: attachments[0]?.name ?? ''};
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

register('list', async ({archived, cursor}) => {
  const page = await fileReferenceSummaries({
    pathPrefix: 'cards', referenceMime: archived ? archivedMime : inboxMime, fileExtension: 'json',
    fileMime: materialMime, sortBy: archived ? 'reference' : 'created', sortOrder: 'desc', ...(cursor ? {cursor} : {}),
  });
  const items = await Promise.all(page.items.map(async ({fileId}) => {
    const card = await lookupFile(path('cards', fileId), {logicalOnly: true});
    if (!card) rejectOperation('conflict');
    const item = await readCard(card.fileId);
    if (item.materialId !== fileId || !!item.archivedAt !== archived) rejectOperation('conflict');
    return item;
  }));
  return {items, nextCursor: page.nextCursor};
});

register('recent', async () => {
  const files = await recentFiles({pathPrefix: 'cards', fileExtension: 'json', limit: 3, sortBy: 'created'});
  return Promise.all(files.map(async ({fileId}) => {
    const {capsuleId, preview, createdAt} = await readCard(fileId);
    return {capsuleId, preview, createdAt};
  }));
});

register('read', async ({capsuleId}) => {
  const item = await readCard(capsuleId);
  const {data} = await readJSON(item.materialId, [materialMime]);
  if (data.capsuleId !== capsuleId) rejectOperation('invalid_argument');
  const attachments = await Promise.all(data.assetIds.map(async id => {
    const attachment = await assets.assetRecord(id);
    return {assetId: id, name: attachment.name.slice(0, 160).toWellFormed()};
  }));
  return {...item, body: data.body, attachments};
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

async function publicReview(review) {
  if (!review) return null;
  const {reviewId, status, mode, title, body, parentId, noteId, failure, items: source} = review.data;
  const items = [];
  for (const entry of source) {
    const {capsuleId, revision, reviewId, archivedAt, preview} = await readCard(entry.capsuleId);
    items.push({capsuleId, revision, reviewId, archivedAt, preview});
  }
  return {reviewId, status, mode, title, body, parentId, noteId, failure, items};
}

function updateReview(review, change, requestId) {
  return writeJSON({...review, data: {...review.data, ...change}}, requestId, reviewMime);
}

function updateCard(card, change, requestId, mime) {
  const {revision, ...data} = card;
  return writeJSON({fileId: card.capsuleId, revision, data: {...data, ...change}}, requestId, mime);
}

async function finish(review) {
  const {items, reviewId, noteId, createdAt, finishId} = review.data;
  for (const entry of items) {
    const current = await readCard(entry.capsuleId);
    if (current.reviewId !== reviewId) rejectOperation('conflict');
    if (current.archivedAt && current.noteId === noteId) continue;
    if (current.archivedAt) rejectOperation('conflict');
    await updateCard(current, {archivedAt: createdAt, noteId}, entry.archiveId, archivedMime);
  }
  return updateReview(review, {status: 'archived'}, finishId);
}

function failed(review, failure) {
  return updateReview(review, {status: 'rejected', failure}, review.data.failureId);
}

async function observe(review, result) {
  const {noteRequestId, noteId} = review.data;
  if (result?.requestId === noteRequestId) {
    if (result.status === 'committed' && result.fileId === noteId && !result.conflicted) return finish(review);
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

async function advance(review) {
  if (!review || review.data.status !== 'pending' || running.has(review.fileId)) return publicReview(review);
  const {reviewId, previousReviewId, phase, mode, items, noteId, noteRequestId, title, body, parentId,
    baseRevision, baseVersionId, startId} = review.data;
  running.add(review.fileId);
  try {
    if (phase === 'writing') return publicReview(await reconcileNote(review));
    try {
      for (const entry of items) {
        const current = await readCard(entry.capsuleId);
        if (current.reviewId === reviewId) continue;
        if (current.archivedAt || current.revision !== entry.revision ||
            current.reviewId && current.reviewId !== previousReviewId) rejectOperation('conflict');
        await updateCard(current, {reviewId}, entry.claimId, inboxMime);
      }
    } catch (error) {
      if (knownFailure.has(error?.code)) return publicReview(await failed(review, error.code));
      throw error;
    }
    if (mode === 'only') return publicReview(await finish(review));
    const started = await updateReview(review, {phase: 'writing'}, startId);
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
  const {reviewId, requestId = reviewId, previousReviewId = null, mode, items, title, body, parentId, fileId, revision, versionId} = input;
  if (!isReeflatId(reviewId) || !isReeflatId(requestId) || !['only', 'new', 'append'].includes(mode) ||
      !items.length || items.length > selectionLimit || new Set(items.map(item => item.capsuleId)).size !== items.length ||
      title.length > 160 || !title.isWellFormed() || mode === 'new' && (!title.trim() || parentId !== undefined && !isReeflatId(parentId)) ||
      mode === 'append' && (!isReeflatId(fileId) || !isReeflatId(versionId) || !Number.isSafeInteger(revision) || revision < 1) ||
      mode !== 'only' && !body.trim()) rejectOperation('invalid_argument');
  if (!fitsBody(body, reviewBudget)) rejectOperation('body_too_large');
  const existing = await readReview(reviewId);
  if (existing) {
    const saved = existing.data;
    if ((saved.requestId ?? reviewId) !== requestId ||
        saved.previousReviewId !== previousReviewId || saved.mode !== mode || saved.title !== title || saved.body !== body ||
        saved.parentId !== (mode === 'new' ? parentId ?? null : null) ||
        mode === 'append' && (saved.noteId !== fileId || saved.baseRevision !== revision || saved.baseVersionId !== versionId) ||
        saved.items.length !== items.length || items.some((item, index) =>
          item.capsuleId !== saved.items[index].capsuleId || item.revision !== saved.items[index].revision)) rejectOperation('conflict');
    return advance(existing);
  }

  const previous = previousReviewId ? (await readReview(previousReviewId))?.data : null;
  if (previousReviewId && (previous?.status !== 'rejected' || previous.items.length !== items.length ||
      previous.items.some(row => !items.some(item => item.capsuleId === row.capsuleId)))) rejectOperation('conflict');
  const selected = [];
  for (const item of items) {
    const current = await readCard(item.capsuleId);
    if (current.archivedAt || current.revision !== item.revision ||
        current.reviewId && current.reviewId !== previousReviewId) rejectOperation('conflict');
    selected.push({capsuleId: item.capsuleId, revision: item.revision, claimId: await newId(), archiveId: await newId()});
  }
  const data = {
    reviewId, requestId, previousReviewId, mode, status: 'pending', phase: 'reserving', items: selected,
    title, body, parentId: mode === 'new' ? parentId ?? null : null, failure: null,
    noteId: mode === 'new' ? await newId() : mode === 'append' ? fileId : null,
    noteRequestId: mode === 'only' ? null : await newId(),
    baseRevision: mode === 'append' ? revision : 0, baseVersionId: mode === 'append' ? versionId : null,
    startId: await newId(), finishId: await newId(), failureId: await newId(), createdAt: new Date().toISOString(),
  };
  return advance(await writeJSON({fileId: reviewId, data}, requestId, reviewMime, path('reviews', reviewId)));
});
register('review', async ({reviewId}) => publicReview(await readReview(reviewId)));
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
