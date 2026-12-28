import {isUnknownOutcomeError} from './conflict.js';

const validTypeKey = /^[a-z][a-z0-9]*(?:[._-][a-z0-9]+)*$/;
const validRevision = revision => Number.isSafeInteger(revision) && revision > 0;

export function createCollectionStore(call, allocate) {
  const collections = new Map();
  return function openCollection(typeKey) {
    if (typeof typeKey !== 'string' || typeKey.length > 126 || !validTypeKey.test(typeKey))
      throw Object.assign(new Error('invalid_argument'), {code:'invalid_argument'});
    if (collections.has(typeKey)) return collections.get(typeKey);

    const known = new Map(), pending = new Map(), writing = new Set();
    function requireSettled(entityId) {
      const blocked = pending.get(entityId);
      if (blocked) throw Object.assign(new Error('unknown'), {...blocked, code:'unknown', outcome:'unknown'});
    }
    function remember(record) {
      if (typeof record?.entityId === 'string' && validRevision(record.revision) && !pending.has(record.entityId))
        known.set(record.entityId, {revision:record.revision, deleted:record.deletedAt != null});
    }
    function release(requestId) {
      for (const [entityId, original] of pending) {
        if (original.requestId !== requestId) continue;
        pending.delete(entityId);
        known.delete(entityId);
      }
    }
    async function write(operation, entityId, values, options) {
      requireSettled(entityId);
      const creating = operation === 'create';
      const expectedRevision = creating ? 0 : options.expectedRevision ?? known.get(entityId)?.revision;
      const identity = {typeKey, entityId, operation, expectedRevision};
      if (!creating && !validRevision(expectedRevision))
        throw Object.assign(new Error('conflict'), {...identity, code:'conflict', reason:'missing_revision'});
      if (writing.has(entityId))
        throw Object.assign(new Error('conflict'), {...identity, code:'conflict', reason:'write_in_progress'});
      writing.add(entityId);
      try {
        const requestId = options.requestId ?? await allocate();
        const request = {typeKey, entityId, requestId};
        if (!creating) request.expectedRevision = expectedRevision;
        if (creating || operation === 'update') request.values = values;
        if (operation === 'update' && options.replace) request.replace = true;
        try {
          const result = await call('data.' + operation, request);
          if (!validRevision(result?.revision) || (result.entityId !== undefined && result.entityId !== entityId))
            throw Object.assign(new Error('plugin_outcome_unknown'), {code:'plugin_outcome_unknown'});
          known.set(entityId, {revision:result.revision, deleted:operation === 'delete'});
          return result;
        } catch (cause) {
          const original = {...identity, requestId};
          const code = cause?.code;
          const unknown = isUnknownOutcomeError(cause) || code === 'view_unavailable' || code === 'capability_unavailable';
          if (unknown) pending.set(entityId, original);
          if (unknown || code === 'conflict') known.delete(entityId);
          throw Object.assign(new Error(cause?.message ?? code ?? 'unknown'), original, {
            cause, code, ...(unknown ? {outcome:'unknown'} : {}),
          });
        }
      } finally {
        writing.delete(entityId);
      }
    }
    const collection = Object.freeze({
      aggregate(options) { return call('data.aggregate', {...options, typeKey}); },
      search(options) { return call('data.search', {...options, typeKey}); },
      async list(options = {}) {
        const page = await call('data.list', {...options, typeKey});
        for (const record of page.items) remember(record);
        return page;
      },
      async get(entityId, options = {}) {
        requireSettled(entityId);
        const record = await call('data.get', {...options, typeKey, entityId});
        requireSettled(entityId);
        if (record === null) known.delete(entityId);
        else remember({...record, entityId});
        return record;
      },
      remember,
      async create(values, options = {}) {
        return write('create', options.entityId ?? await allocate(), values, options);
      },
      update: (entityId, values, options = {}) => write('update', entityId, values, options),
      remove: (entityId, options = {}) => write('delete', entityId, undefined, options),
      restore: (entityId, options = {}) => write('restore', entityId, undefined, options),
      async outcome(requestId) {
        const result = await call('data.outcome', {requestId});
        if (result?.typeKey !== typeKey) return null;
        if (result.requestId === requestId && (result.outcome === 'confirmed' || result.outcome === 'rejected')) release(requestId);
        return result;
      },
      pending: () => call('data.pending', null),
      localPending: () => [...pending.values()].map(original => Object.freeze({...original})),
      async forget(requestId) {
        const pendingWrite = [...pending.values()].find(original => original.requestId === requestId);
        const writeConflict = () => Object.assign(new Error('conflict'), {...pendingWrite, code:'conflict'});
        if (pendingWrite && writing.has(pendingWrite.entityId)) throw writeConflict();
        try {
          await call('data.forget', {requestId});
        } catch (error) {
          if (error?.code !== 'not_found' || !pendingWrite) throw error;
          const result = await call('data.outcome', {requestId});
          const currentPendingWrite = pending.get(pendingWrite.entityId);
          if (result !== null || writing.has(pendingWrite.entityId) || currentPendingWrite && currentPendingWrite !== pendingWrite)
            throw writeConflict();
        }
        release(requestId);
      },
    });
    collections.set(typeKey, collection);
    return collection;
  };
}
