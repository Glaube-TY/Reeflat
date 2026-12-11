import { createHash } from 'node:crypto';
import { ScriptInstance, limits, OperationRejection } from './engine.mjs';

// One trusted provider process serves all plugin runtimes. Guest bytes only enter QuickJS.
const instances = new Map();
const hostCalls = new Map();
const activeInvocations = new Map();
let nextCall = 0;
let pending = Buffer.alloc(0);
const processing = new Map();
const loading = new Set();
const sources = new Map();
const maxSourceBytes = 4 * 1024 * 1024; // Same ceiling as the strictly decoded package.
let queued = 0;
function send(value) { process.stdout.write(JSON.stringify(value) + '\n'); }

function hostCall(run, operation, input) {
  if (hostCalls.size >= limits.hostCalls || !Number.isSafeInteger(nextCall + 1)) {
    return Promise.resolve({ error: 'limit_exceeded' });
  }
  const callId = ++nextCall;
  return new Promise(resolve => {
    hostCalls.set(callId, { run, resolve });
    send({ callId, run, operation, input, invocation: activeInvocations.get(run) });
  });
}

async function dispatch(request) {
  const { id, method, run } = request;
  if (!Number.isSafeInteger(id) || id < 1 || typeof method !== 'string') {
    throw new Error('provider_protocol');
  }
  if (method === 'health') return true;
  if (method === 'stop') {
    for (const instance of instances.values()) instance.close();
    instances.clear();
    sources.clear();
    loading.clear();
    return true;
  }
  if (typeof run !== 'string' || !/^[0-9a-f-]{36}$/.test(run)) {
    throw new Error('provider_run_identity');
  }
  if (method === 'load.abort') {
    sources.delete(run);
    loading.delete(run);
    return true;
  }
  if (method === 'load.begin') {
    if (instances.has(run) || loading.has(run) || instances.size + loading.size >= limits.plugins ||
        !Number.isSafeInteger(request.length) || request.length < 0 || request.length > maxSourceBytes ||
        typeof request.sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(request.sha256) ||
        !Array.isArray(request.operations) ||
        request.operations.length > 64 ||
        request.operations.some(key => typeof key !== 'string') ||
        new Set(request.operations).size !== request.operations.length ||
        typeof request.configuration !== 'boolean' ||
        typeof request.ownFiles !== 'boolean' ||
        !Array.isArray(request.intervals) ||
        !Array.isArray(request.entitySources) || request.entitySources.length > 8 ||
        request.entitySources.some(key => typeof key !== 'string') || new Set(request.entitySources).size !== request.entitySources.length ||
        !Array.isArray(request.views) || request.views.length > 16 ||
        request.views.some(key => typeof key !== 'string') ||
        new Set(request.views).size !== request.views.length) {
      throw new Error('provider_load_rejected');
    }
    const bytes = Buffer.alloc(request.length);
    loading.add(run);
    sources.set(run, { bytes, offset: 0, declaration: request });
    return true;
  }
  if (method === 'load.append' || method === 'load.commit') {
    const transfer = sources.get(run);
    if (!transfer) throw new Error('provider_load_rejected');
    try {
      if (method === 'load.append') {
        if (request.offset !== transfer.offset || typeof request.content !== 'string' ||
            !request.content.length || request.content.length > 10924)
          throw new Error('provider_load_rejected');
        const chunk = Buffer.from(request.content, 'base64');
        if (!chunk.length || chunk.length > 8192 || chunk.toString('base64') !== request.content ||
            transfer.offset + chunk.length > transfer.bytes.length)
          throw new Error('provider_load_rejected');
        chunk.copy(transfer.bytes, transfer.offset);
        transfer.offset += chunk.length;
        return true;
      }
      const { bytes, declaration } = transfer;
      if (transfer.offset !== bytes.length ||
          createHash('sha256').update(bytes).digest('hex') !== declaration.sha256)
        throw new Error('provider_load_rejected');
      const source = bytes.toString('utf8');
      if (!Buffer.from(source, 'utf8').equals(bytes)) throw new Error('provider_load_rejected');
      const instance = await ScriptInstance.create(source, declaration.operations, declaration.views,
        (operation, input) => hostCall(run, operation, input), declaration.configuration, declaration.intervals,
        key => send({ intervalCancelled: key, run }), declaration.ownFiles, declaration.entitySources);
      instances.set(run, instance);
      return instance.settingsRegistered;
    } catch (error) {
      sources.delete(run);
      loading.delete(run);
      throw error;
    } finally {
      if (method === 'load.commit') {
        sources.delete(run);
        loading.delete(run);
      }
    }
  }
  const instance = instances.get(run);
  if (!instance) throw new Error('plugin_operation_unavailable');
  if (method === 'unload') {
    instances.delete(run);
    instance.close();
    return true;
  }
  if (method === 'invoke') {
    activeInvocations.set(run,id);
    try { return await instance.invoke(request.operation, request.input); }
    catch (error) {
      if (!instance.active) {
        instances.delete(run);
        throw new Error(instance.mayHaveWritten ? 'plugin_outcome_unknown' : 'plugin_runtime_failed');
      }
      throw error;
    } finally { activeInvocations.delete(run); }
  }
  throw new Error('provider_protocol');
}

process.stdin.on('data', chunk => {
  pending = Buffer.concat([pending, chunk]);
  if (pending.length > 65536) process.exit(65);
  let newline;
  while ((newline = pending.indexOf(10)) !== -1) {
    const line = pending.subarray(0, newline).toString('utf8');
    pending = pending.subarray(newline + 1);
    // Replies to guest capability calls must bypass the invocation queue they unblock.
    let response;
    try { response = JSON.parse(line); } catch { process.exit(65); }
    if (response && Object.hasOwn(response, 'callId')) {
      if (Object.keys(response).length !== 3 || !Number.isSafeInteger(response.callId) ||
          !(Object.hasOwn(response, 'value') !== Object.hasOwn(response, 'error'))) process.exit(65);
      const call = hostCalls.get(response.callId);
      if (call && call.run === response.run) {
        hostCalls.delete(response.callId);
        call.resolve(Object.hasOwn(response, 'error') ? { error: response.error } : { value: response.value });
      }
      continue;
    }
    if (++queued > 32) process.exit(65);
    const queuedAt = performance.now();
    let request;
    try { request = JSON.parse(line); } catch { process.exit(65); }
    const key = typeof request?.run === 'string' ? request.run : '@control';
    const task = (processing.get(key) || Promise.resolve()).then(async () => {
      try {
        if (request?.method === 'invoke' && performance.now() - queuedAt > limits.queueMs)
          throw new Error('provider_request_expired');
        const value = await dispatch(request);
        send({ id: request.id, value });
        if (request.method === 'stop') process.stdin.destroy();
      } catch (error) {
        // Never stringify guest exceptions, getters, paths or stack traces in the host.
        if (error instanceof OperationRejection) {
          send({ id: request.id, operationError: error.code });
        } else {
          const known = error instanceof Error && /^(plugin_|provider_)[a-z_]+$/.test(error.message);
          send({ id: request?.id, error: known ? error.message : 'plugin_script_failed' });
        }
      } finally { queued--; }
    });
    processing.set(key, task);
    void task.then(() => { if (processing.get(key) === task) processing.delete(key); });
  }
});
process.stdin.on('end', async () => {
  await Promise.allSettled([...processing.values()]);
  for (const instance of instances.values()) instance.close();
  sources.clear();
  loading.clear();
});
send({ ready: 1 });
