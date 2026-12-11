import { newQuickJSWASMModuleFromVariant, newVariant } from 'quickjs-emscripten-core';
import variant from '@jitl/quickjs-singlefile-cjs-release-sync';

export const limits = Object.freeze({
  heap: 16 * 1024 * 1024, stack: 256 * 1024, turnMs: 250,
  payload: 16384, plugins: 16, hostCalls: 8, wallMs: 1000, hostWaitMs: 5000, userWaitMs: 120000, queueMs: 1000,
});

export const operationFailureCodes = Object.freeze([
  'invalid_argument', 'not_found', 'conflict', 'forbidden', 'capability_unavailable',
  'body_too_large', 'plugin_storage_quota_exceeded', 'plugin_index_not_ready',
  'plugin_ui_unavailable', 'plugin_outcome_unknown', 'unknown', 'external_change',
  'protected_input_quota_exceeded', 'grant_limit', 'system_action_pending',
]);

export class OperationRejection extends Error {
  constructor(code) { super('plugin_operation_rejected'); this.code = code; }
}

// Each plugin owns a separate WASM memory, not a Node VM context or a host object.
export class ScriptInstance {
  static async create(source, operations, views, hostCall = async () => ({ error: 'forbidden' }), configuration = false, intervals = [], intervalCancelled = () => {}, ownFiles = false, entitySources = []) {
    if (typeof configuration !== 'boolean' || typeof ownFiles !== 'boolean') throw new Error('plugin_capability_declarations');
    if (!Array.isArray(views)) throw new Error('plugin_view_declarations');
    if (!Array.isArray(entitySources) || entitySources.length > 8 || entitySources.some(k => typeof k !== 'string') || new Set(entitySources).size !== entitySources.length) throw new Error('plugin_entity_source_declarations');
    if (!Array.isArray(intervals) || intervals.length > 8 ||
        intervals.some(i => !i || Object.keys(i).length !== 2 || typeof i.key !== 'string' || !i.key || i.key.length > 64 ||
          !Number.isInteger(i.periodMs) || i.periodMs < 1000 || i.periodMs > 86400000) ||
        new Set(intervals.map(i => i.key)).size !== intervals.length) throw new Error('plugin_interval_declarations');
    // A fixed, private WASM memory is the hard ceiling; it also prevents stale views after growth.
    const memory = new WebAssembly.Memory({ initial: limits.heap / 65536, maximum: limits.heap / 65536 });
    const module = await newQuickJSWASMModuleFromVariant(newVariant(variant.default ?? variant, { wasmMemory: memory }));
    if (module.getWasmMemory() !== memory || memory.buffer.byteLength !== limits.heap) throw new Error('provider_memory_limit_unavailable');
    const runtime = module.newRuntime();
    runtime.setMemoryLimit(limits.heap);
    runtime.setMaxStackSize(limits.stack);
    const instance = new ScriptInstance(runtime, runtime.newContext(), operations);
    instance.memory = memory;
    runtime.setInterruptHandler(() => performance.now() >= instance.deadline);
    try {
      instance.turn(() => {
        const register = instance.context.newFunction('register', (key, handler) => {
          if (instance.context.typeof(key) !== 'string') throw new Error('plugin_registration_rejected');
          const name = instance.context.getString(key);
          const control = configuration && !instance.sdkReady && name === '@configuration.write';
          if (instance.active || !(operations.includes(name) || control) ||
              instance.handlers.has(name) || instance.context.typeof(handler) !== 'function') {
            throw new Error('plugin_registration_rejected');
          }
          instance.handlers.set(name, handler.dup());
          return instance.context.undefined;
        });
        instance.context.setProp(instance.context.global, '__register', register);
        register.dispose();
        const registerView = instance.context.newFunction('registerView', key => {
          if (instance.context.typeof(key) !== 'string') throw new Error('plugin_view_registration_rejected');
          const name = instance.context.getString(key);
          if (instance.active || !views.includes(name) || instance.views.has(name)) throw new Error('plugin_view_registration_rejected');
          instance.views.add(name);
          return instance.context.undefined;
        });
        instance.context.setProp(instance.context.global, '__registerView', registerView);
        registerView.dispose();
        const registerEntitySource = instance.context.newFunction('registerEntitySource', key => {
          if (instance.context.typeof(key) !== 'string') throw new Error('plugin_entity_source_registration_rejected');
          const name = instance.context.getString(key);
          if (instance.active || !entitySources.includes(name) || instance.entitySources.has(name)) throw new Error('plugin_entity_source_registration_rejected');
          instance.entitySources.add(name);
          return instance.context.undefined;
        });
        instance.context.setProp(instance.context.global, '__registerEntitySource', registerEntitySource);
        registerEntitySource.dispose();
        const registerSettings = instance.context.newFunction('registerSettings', () => {
          if (instance.active || !configuration || instance.settingsRegistered) throw new Error('plugin_settings_registration_rejected');
          instance.settingsRegistered = true;
          return instance.context.undefined;
        });
        instance.context.setProp(instance.context.global, '__registerSettings', registerSettings);
        registerSettings.dispose();
        const registerInterval = instance.context.newFunction('registerInterval', (key, handler) => {
          if (instance.active || instance.context.typeof(key) !== 'string' || instance.context.typeof(handler) !== 'function') throw new Error('plugin_interval_registration_rejected');
          const name = instance.context.getString(key), internal = '@interval/' + name;
          if (!intervals.some(i => i.key === name) || instance.handlers.has(internal)) throw new Error('plugin_interval_registration_rejected');
          instance.handlers.set(internal, handler.dup());
          return instance.context.undefined;
        });
        const disposeInterval = instance.context.newFunction('disposeInterval', key => {
          if (instance.context.typeof(key) !== 'string') throw new Error('plugin_interval_disposal_rejected');
          const name = instance.context.getString(key);
          if (!instance.handlers.has('@interval/' + name)) throw new Error('plugin_interval_disposal_rejected');
          if (!instance.cancelledIntervals.has(name)) {
            instance.cancelledIntervals.add(name);
            intervalCancelled(name);
          }
          return instance.context.undefined;
        });
        instance.context.setProp(instance.context.global, '__registerInterval', registerInterval);
        instance.context.setProp(instance.context.global, '__disposeInterval', disposeInterval);
        registerInterval.dispose(); disposeInterval.dispose();
        const registerWatch = instance.context.newFunction('registerWatch', (slot, handler) => {
          if (!instance.active || !instance.invoking || instance.context.typeof(slot) !== 'number' ||
              instance.context.typeof(handler) !== 'function') throw new Error('plugin_watch_registration_rejected');
          const value = instance.context.getNumber(slot), key = '@watch/' + value;
          if (!Number.isInteger(value) || value < 0 || value >= 16 || instance.handlers.has(key))
            throw new Error('plugin_watch_registration_rejected');
          instance.handlers.set(key, handler.dup());
          return instance.context.undefined;
        });
        const releaseWatch = instance.context.newFunction('releaseWatch', slot => {
          if (!instance.active || !instance.invoking || instance.context.typeof(slot) !== 'number')
            throw new Error('plugin_watch_disposal_rejected');
          const value = instance.context.getNumber(slot);
          if (!Number.isInteger(value) || value < 0 || value >= 16)
            throw new Error('plugin_watch_disposal_rejected');
          const key = '@watch/' + value, handler = instance.handlers.get(key);
          instance.handlers.delete(key);
          if (handler) instance.retiredHandlers.add(handler);
          return instance.context.undefined;
        });
        instance.context.setProp(instance.context.global, '__registerWatch', registerWatch);
        instance.context.setProp(instance.context.global, '__releaseWatch', releaseWatch);
        registerWatch.dispose(); releaseWatch.dispose();
        const host = instance.context.newFunction('hostCall', (method, input) => {
          if (!instance.active || !instance.invoking || instance.calls.size >= limits.hostCalls ||
              instance.context.typeof(method) !== 'string' || instance.context.typeof(input) !== 'string') {
            throw new Error('plugin_capability_rejected');
          }
          const operation = instance.context.getString(method), json = instance.context.getString(input);
          if (Buffer.byteLength(json) > limits.payload) throw new Error('plugin_input_limit');
          if (['entities.open', 'system.resources.select', 'system.resources.clear', 'system.resources.open', 'system.resources.menu', 'system.applications.open', 'system.links.open', 'api.event.publish', 'jobs.enqueue', 'jobs.cancel', 'jobs.forget', 'config.write', 'files.write', 'files.delete', 'files.restore', 'files.outcome', 'files.upload.begin', 'files.upload.dialog', 'files.edit.prepare', 'files.upload.append', 'files.upload.state', 'files.upload.commit', 'files.materialize', 'files.candidate.capture', 'api.invoke'].includes(operation)) instance.mayHaveWritten = true;
          const deferred = instance.context.newPromise();
          const ownedWork = operation.startsWith('data.') || ['system.resources.binding', 'system.resources.select', 'system.resources.clear', 'system.resources.list', 'system.resources.icon', 'system.resources.open', 'system.resources.menu', 'system.applications.list', 'system.applications.icon', 'system.applications.open', 'system.links.open', 'files.candidate.capture', 'files.materialize', 'files.upload.begin', 'files.upload.dialog', 'files.edit.prepare', 'files.upload.append', 'files.upload.state', 'files.upload.read', 'files.upload.commit', 'files.read', 'files.read.chunk', 'files.write', 'files.delete', 'files.restore', 'files.list', 'files.pending', 'files.outcome', 'files.index.rebuild', 'files.search', 'api.discover', 'api.invoke', 'api.watch', 'api.event.watch', 'api.event.publish', 'jobs.enqueue', 'jobs.get', 'jobs.list', 'jobs.cancel', 'jobs.forget', 'entities.list', 'entities.resolve', 'entities.describe', 'entities.open', 'notifications.status', 'ui.dialog.open'].includes(operation);
          const interactiveWork = ['system.resources.select','system.resources.menu'].includes(operation);
          const call = { deferred, ready: false, notify: null, ownedWork, interactiveWork,
            deadline: performance.now() + (interactiveWork ? limits.userWaitMs : ownedWork ? limits.hostWaitMs : limits.wallMs) };
          instance.calls.add(call);
          Promise.resolve().then(() => hostCall(operation, JSON.parse(json))).then(
            reply => { call.reply = reply; call.readyAt = performance.now(); call.ready = true; call.notify?.(); },
            () => { call.reply = { error: 'capability_unavailable' }; call.readyAt = performance.now(); call.ready = true; call.notify?.(); },
          );
          return deferred.handle.dup();
        });
        instance.context.setProp(instance.context.global, '__hostCall', host);
        host.dispose();
        instance.evaluate(`(() => {
          const register = globalThis.__register;
          const registerView = globalThis.__registerView;
          const registerEntitySource = globalThis.__registerEntitySource;
          const registerSettings = globalThis.__registerSettings;
          const registerWatch = globalThis.__registerWatch;
          const releaseWatch = globalThis.__releaseWatch;
          const registerInterval = globalThis.__registerInterval;
          const disposeInterval = globalThis.__disposeInterval;
          const host = globalThis.__hostCall;
          delete globalThis.__register;
          delete globalThis.__registerView;
          delete globalThis.__registerEntitySource;
          delete globalThis.__registerSettings;
          delete globalThis.__registerWatch;
          delete globalThis.__releaseWatch;
          delete globalThis.__registerInterval;
          delete globalThis.__disposeInterval;
          delete globalThis.__hostCall;
          const parse = JSON.parse, stringify = JSON.stringify;
          const resolve = Promise.resolve.bind(Promise);
          const freeze = Object.freeze;
          const failures = new WeakMap();
          const rememberFailure = WeakMap.prototype.set.bind(failures);
          const failureCode = WeakMap.prototype.get.bind(failures);
          const acceptsFailure = Set.prototype.has.bind(new Set(${JSON.stringify(operationFailureCodes)}));
          const reject = error => {
            const code = failureCode(error);
            if (!code) throw error;
            return '!' + code;
          };
          const emptyListeners = () => [null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null];
          const listeners = emptyListeners();
          const fileListeners = emptyListeners();
          const watches = emptyListeners();
          const notifyFile = async metadata => {
            const event = freeze({ ...metadata });
            const targets = emptyListeners();
            for (let i = 0; i < 16; i++) targets[i] = fileListeners[i];
            for (let i = 0; i < 16; i++) { const handler = targets[i]; if (handler) await handler(event); }
          };
          const notify = async snapshot => {
            const event = freeze({ ...snapshot, values: freeze({ ...snapshot.values }) });
            const targets = emptyListeners();
            for (let i = 0; i < 16; i++) targets[i] = listeners[i];
            for (let i = 0; i < 16; i++) { const handler = targets[i]; if (handler) await handler(event); }
          };
          const call = async (method, input) => {
            const reply = parse(await host(method, stringify(input)));
            if (reply.error) { const error = new Error(reply.error); error.code = reply.error; throw error; }
            return reply.value;
          };
          const writeRecord = async (method, request) => {
            const reply = await call(method, request);
            if (!reply || typeof reply.changed !== 'boolean' || !reply.result ||
                typeof reply.result !== 'object') throw new Error('plugin_data_reply');
            return reply.result;
          };
          const writeFile = async (method, request) => {
            const reply = await call(method,request);
            if (!reply || typeof reply.changed !== 'boolean' || !reply.outcome ||
                (reply.changed && reply.outcome.status !== 'committed')) throw new Error('plugin_file_reply');
            if (reply.changed) {
              try { await notifyFile(reply.outcome); }
              catch (_) { const error = new Error('plugin_outcome_unknown'); error.code = 'plugin_outcome_unknown'; throw error; }
            }
            return reply.outcome;
          };
          Object.defineProperty(globalThis, 'reeflat', { value: Object.freeze({
            registerView(key) { registerView(key); },
            registerEntitySource(key) { registerEntitySource(key); },
            listEntitySources(intent, options = {}) { return call('entities.list', {intent, ...options}); },
            resolveEntitySource(provider, sourceKey, entityId) { return call('entities.resolve', {provider, sourceKey, entityId}); },
            describeEntitySource(provider, sourceKey, entityId) { return call('entities.describe', {provider, sourceKey, entityId}); },
            openEntitySource(provider, sourceKey, entityId) { return call('entities.open', {provider, sourceKey, entityId}); },
            registerSettings() { registerSettings(); },
            registerInterval(key, handler) {
              if (typeof handler !== 'function') throw new Error('plugin_interval_registration_rejected');
              registerInterval(key, async () => { await handler(); return stringify(true); });
              return () => disposeInterval(key);
            },
            newId() { return call('identity.allocate', null); },
            discoverApi(provider, apiContractKey) {
              return call('api.discover', {provider, apiContractKey});
            },
            enqueueJob(operationKey, request) { return call('jobs.enqueue', {...request, operationKey}); },
            jobStatus(requestId) { return call('jobs.get', {requestId}); },
            listJobs() { return call('jobs.list', null); },
            cancelJob(requestId, revision) { return call('jobs.cancel', {requestId,revision}); },
            forgetJob(requestId, revision) { return call('jobs.forget', {requestId,revision}); },
            notificationStatus() { return call('notifications.status', null); },
            openDialog(prompt, resultOperation, context, completionOperation) {
              return call('ui.dialog.open', {prompt, resultOperation, context,
                ...(completionOperation === undefined ? {} : {completionOperation})});
            },
            invokeApi(provider, apiContractKey, operationId, input) {
              return call('api.invoke', {provider, apiContractKey, operationId, input});
            },
            publishEvent(apiContractKey, operationKey, value) { return call('api.event.publish', {apiContractKey, operationKey, value}); },
            async watchApi(provider, apiContractKey, operationId, input, handler, eventOnly = false) {
              if (typeof handler !== 'function') throw new Error('plugin_watch_registration_rejected');
              let slot = -1;
              for (let i = 0; i < 16; i++) if (watches[i] === null) { slot = i; break; }
              if (slot < 0) throw new Error('plugin_watch_registration_limit');
              const record = { id: null, sequence: 0 };
              watches[slot] = record;
              const release = () => {
                if (watches[slot] !== record) return;
                watches[slot] = null;
                releaseWatch(slot);
              };
              try {
                record.id = await call('identity.allocate', null);
                registerWatch(slot, json => {
                  const incoming = parse(json);
                  if (watches[slot] !== record || incoming.subscriptionId !== record.id ||
                      !Number.isSafeInteger(incoming.sequence) || incoming.sequence <= record.sequence)
                    return stringify(true);
                  if (incoming.kind !== 'changed' && incoming.kind !== 'event' && incoming.kind !== 'closed')
                    throw new Error('plugin_watch_event_rejected');
                  record.sequence = incoming.sequence;
                  if (incoming.kind === 'closed') release();
                  const event = incoming.kind !== 'closed'
                    ? freeze({kind:incoming.kind, sequence:incoming.sequence, value:incoming.value})
                    : freeze({kind:'closed', sequence:incoming.sequence, code:incoming.code});
                  const result = handler(event);
                  return result && typeof result.then === 'function'
                    ? resolve(result).then(() => stringify(true)) : stringify(true);
                });
                const reply = await call(eventOnly ? 'api.event.watch' : 'api.watch', {
                  slot, subscriptionId:record.id, provider, apiContractKey, operationId, input,
                });
                let stopped = false;
                return freeze({
                  value: reply.value,
                  async stop() {
                    if (stopped) return;
                    stopped = true;
                    try { await call('api.unwatch', {slot, subscriptionId:record.id}); }
                    finally { release(); }
                  },
                });
              } catch (error) {
                if (record.id !== null) {
                  try { await call('api.unwatch', {slot, subscriptionId:record.id}); } catch (_) {}
                }
                release();
                throw error;
              }
            },
            captureFileCandidate(request) { return call('files.candidate.capture', request); },
            materializeFile(fileId, options) { return call('files.materialize', {...options, fileId}); },
            beginFileWrite(request) { return call('files.upload.begin', request); },
            prepareFileWriteFromDialog(request) { return call('files.upload.dialog', request); },
            prepareTextFileEdits(request) { return call('files.edit.prepare', request); },
            appendFileWrite(request) { return call('files.upload.append', request); },
            fileWriteState(requestId) { return call('files.upload.state', {requestId}); },
            readFileWriteChunk(requestId, options = {}) { return call('files.upload.read', {...options, requestId}); },
            commitFileWrite(request) { return writeFile('files.upload.commit', request); },
            writeTextFile(request) { return writeFile('files.write', request); },
            writeBase64File(request) { return writeFile('files.write', request); },
            deleteFile(request) { return writeFile('files.delete', request); },
            restoreFile(request) { return writeFile('files.restore', request); },
            onFileChanged(handler) {
              if (!${ownFiles ? 'true' : 'false'} || typeof handler !== 'function') throw new Error('plugin_file_subscription_rejected');
              for (let i = 0; i < 16; i++) if (fileListeners[i] === handler) throw new Error('plugin_file_subscription_rejected');
              for (let i = 0; i < 16; i++) {
                if (fileListeners[i] !== null) continue;
                fileListeners[i] = handler;
                return () => { if (fileListeners[i] === handler) fileListeners[i] = null; };
              }
              throw new Error('plugin_file_subscription_limit');
            },
            readFileChunk(fileId, options = {}) { return call('files.read.chunk', { ...options, fileId }); },
            readTextFile(fileId, options = {}) { return call('files.read', { ...options, fileId, encoding: 'utf8' }); },
            readBase64File(fileId, options = {}) { return call('files.read', { ...options, fileId, encoding: 'base64' }); },
            commitRecords(request) { return writeRecord('data.commit', request); },
            createRecord(typeKey, options) { return writeRecord('data.create', { ...options, typeKey }); },
            updateRecord(typeKey, entityId, options) { return writeRecord('data.update', { ...options, typeKey, entityId }); },
            deleteRecord(typeKey, entityId, options) { return writeRecord('data.delete', { ...options, typeKey, entityId }); },
            restoreRecord(typeKey, entityId, options) { return writeRecord('data.restore', { ...options, typeKey, entityId }); },
            pendingRecordWrites() { return call('data.pending', null); },
            recordWriteOutcome(requestId) { return call('data.outcome', { requestId }); },
            forgetRecordWrite(requestId) { return call('data.forget', { requestId }); },
            listApplications(options = {}) { return call('system.applications.list', options); },
            applicationIcon(applicationKey, pixelSize = 24) { return call('system.applications.icon', {applicationKey, pixelSize}); },
            openApplication(applicationKey) { return call('system.applications.open', {applicationKey}); },
            openLink(uri) { return call('system.links.open', {uri}); },
            viewContext() { return call('system.view', null); },
            getResourceBinding(slot) { return call('system.resources.binding', {slot}); },
            selectResourceDirectory(slot) { return call('system.resources.select', {slot}); },
            clearResourceBinding(slot) { return call('system.resources.clear', {slot}); },
            listResourceDirectory(slot, options = {}) { return call('system.resources.list', {...options, slot}); },
            resourceEntryIcon(slot, entryKey, pixelSize = 24) { return call('system.resources.icon', {slot, entryKey, pixelSize}); },
            openResourceEntry(slot, entryKey) { return call('system.resources.open', {slot, entryKey}); },
            showResourceContextMenu(slot, entryKey) { return call('system.resources.menu', {slot, entryKey}); },
            getRecord(typeKey, entityId, options = {}) { return call('data.get', { ...options, typeKey, entityId }); },
            listRecords(typeKey, options = {}) { return call('data.list', { ...options, typeKey }); },
            listFiles(options = {}) { return call('files.list', options); },
            rebuildFileTextIndex(options = {}) { return call('files.index.rebuild', options); },
            searchFiles(options) { return call('files.search', options); },
            pendingFileWrites() { return call('files.pending', null); },
            fileWriteOutcome(requestId) { return call('files.outcome', { requestId }); },
            readConfiguration() { return call('config.read', null); },
            async writeConfiguration(requestId, revision, values) {
              const reply = await call('config.write', { requestId, revision, values });
              if (!reply || typeof reply.changed !== 'boolean' || !reply.snapshot) throw new Error('plugin_configuration_reply');
              if (reply.changed) await notify(reply.snapshot);
              return reply.snapshot;
            },
            onConfigurationChanged(handler) {
              if (!${configuration ? 'true' : 'false'} || typeof handler !== 'function') throw new Error('plugin_configuration_subscription_rejected');
              for (let i = 0; i < 16; i++) if (listeners[i] === handler) throw new Error('plugin_configuration_subscription_rejected');
              for (let i = 0; i < 16; i++) {
                if (listeners[i] !== null) continue;
                listeners[i] = handler;
                return () => { if (listeners[i] === handler) listeners[i] = null; };
              }
              throw new Error('plugin_configuration_subscription_limit');
            },
            rejectOperation(code) {
              if (typeof code !== 'string' || !acceptsFailure(code)) throw new Error('plugin_invalid_operation_failure');
              const signal = {};
              rememberFailure(signal, code);
              throw signal;
            },
            registerOperation(key, handler) {
              register(key, json => {
                try {
                  const value = handler(parse(json));
                  return value && typeof value.then === 'function' ? resolve(value).then(stringify, reject) : stringify(value);
                } catch (error) { return reject(error); }
              });
            }
          }) });
          ${configuration ? `reeflat.registerOperation('@configuration.write', async input => {
            try { await reeflat.writeConfiguration(input.requestId, input.revision, input.values); return {ok:true}; }
            catch (error) {
              if (error.code === 'conflict' || error.code === 'invalid_argument' || error.code === 'body_too_large' || error.code === 'forbidden') return {error:error.code};
              throw error;
            }
          });` : ''}
        })()`);
        instance.sdkReady = true;
        instance.evaluate(source);
        if (instance.handlers.size !== operations.length + (configuration ? 1 : 0) + intervals.length || instance.views.size !== views.length || instance.entitySources.size !== entitySources.length) {
          throw new Error('plugin_registration_incomplete');
        }
        instance.active = true;
      });
      return instance;
    } catch (error) {
      instance.close();
      throw error;
    }
  }

  constructor(runtime, context) {
    this.runtime = runtime;
    this.context = context;
    this.handlers = new Map();
    this.retiredHandlers = new Set();
    this.views = new Set();
    this.entitySources = new Set();
    this.calls = new Set();
    this.invoking = false;
    this.remaining = limits.turnMs;
    this.deadline = 0;
    this.active = false;
    this.settingsRegistered = false;
    this.cancelledIntervals = new Set();
  }

  turn(action) {
    const start = performance.now();
    if (this.remaining <= 0) throw new Error('plugin_cpu_limit');
    this.deadline = start + this.remaining;
    try { return action(); }
    finally {
      // A watcher can unsubscribe inside its own callback; retain the callee until the VM turn returns.
      for (const handler of this.retiredHandlers) handler.dispose();
      this.retiredHandlers.clear();
      this.remaining -= performance.now() - start; this.deadline = 0;
    }
  }

  evaluate(source) {
    const result = this.context.evalCode(source, 'plugin.js', { type: 'global' });
    if (result.error) {
      result.error.dispose();
      throw new Error('plugin_script_failed');
    }
    result.value.dispose();
    // Activation is synchronous; only operation calls may await owned host work.
    if (this.runtime.hasPendingJob()) throw new Error('plugin_async_unsupported');
  }

  async invoke(operation, input) {
    if (!this.active || this.invoking || !this.handlers.has(operation) ||
        operation === '@configuration.write' && !this.settingsRegistered ||
        operation.startsWith('@interval/') && this.cancelledIntervals.has(operation.slice(10))) {
      throw new Error('plugin_operation_unavailable');
    }
    const json = JSON.stringify(input);
    if (Buffer.byteLength(json) > limits.payload) throw new Error('plugin_input_limit');
    this.invoking = true;
    this.mayHaveWritten = false;
    this.remaining = limits.turnMs;
    let deadline = performance.now() + limits.wallMs;
    let hostWaitRemaining = limits.hostWaitMs;
    let userWaitRemaining = limits.userWaitMs;
    let root;
    try {
      root = this.turn(() => {
        const argument = this.context.newString(json);
        try {
          const result = this.context.callFunction(
            this.handlers.get(operation), this.context.undefined, argument,
          );
          if (result.error) {
            result.error.dispose();
            throw new Error('plugin_script_failed');
          }
          return result.value;
        } finally { argument.dispose(); }
      });
      for (;;) {
        if (!this.active) throw new Error('plugin_operation_unavailable');
        if (performance.now() >= deadline) throw new Error('plugin_wait_limit');
        const result = this.turn(() => {
          for (const call of this.calls) {
            if (call.ready ? call.readyAt >= call.deadline : performance.now() >= call.deadline)
              throw new Error('plugin_wait_limit');
            if (!call.ready) continue;
            const encoded = JSON.stringify(call.reply);
            if (Buffer.byteLength(encoded) > limits.payload) throw new Error('plugin_output_limit');
            const value = this.context.newString(encoded);
            try { call.deferred.resolve(value); }
            finally { value.dispose(); call.deferred.dispose(); this.calls.delete(call); }
          }
          if (this.runtime.hasPendingJob()) {
            const jobs = this.runtime.executePendingJobs(32);
            if (jobs.error) { jobs.error.dispose(); throw new Error('plugin_script_failed'); }
          }
          const state = this.context.getPromiseState(root);
          if (state.type === 'rejected') { state.error.dispose(); throw new Error('plugin_script_failed'); }
          if (state.type === 'pending') return null;
          try {
            if (this.calls.size) throw new Error('plugin_detached_host_call');
            if (this.runtime.hasPendingJob()) return null;
            if (this.context.typeof(state.value) !== 'string') throw new Error('plugin_output_invalid');
            const output = this.context.getString(state.value);
            if (Buffer.byteLength(output) > limits.payload) throw new Error('plugin_output_limit');
            if (output.startsWith('!')) {
              const code = output.slice(1);
              if (!operationFailureCodes.includes(code)) throw new Error('plugin_output_invalid');
              throw new OperationRejection(code);
            }
            return { value: JSON.parse(output) };
          } finally { if (!state.notAPromise) state.value.dispose(); }
        });
        if (result) return result.value;
        if (this.runtime.hasPendingJob() || [...this.calls].some(c => c.ready)) {
          await new Promise(resolve => setImmediate(resolve));
        } else if (this.calls.size) {
          const waiting = [...this.calls].filter(call => !call.ready);
          const ownedWait = waiting.some(call => call.ownedWork);
          const interactiveWait = waiting.some(call => call.interactiveWork);
          const remainingWait = interactiveWait ? userWaitRemaining : hostWaitRemaining;
          if (ownedWait && (interactiveWait ? userWaitRemaining : hostWaitRemaining) <= 0) throw new Error('plugin_wait_limit');
          const waitStarted = performance.now();
          const waitMs = Math.max(0, Math.min(
            ownedWait ? remainingWait : deadline - waitStarted,
            ...waiting.map(call => call.deadline - waitStarted)));
          let timer;
          try {
            await Promise.race([
              ...[...this.calls].map(call => new Promise(resolve => { call.notify = resolve; })),
              new Promise(resolve => { timer = setTimeout(resolve, waitMs); }),
            ]);
          } finally {
            clearTimeout(timer);
            for (const call of this.calls) call.notify = null;
            const waited = performance.now() - waitStarted;
            if (ownedWait) {
              if (interactiveWait) userWaitRemaining -= waited;
              else hostWaitRemaining -= waited;
              deadline += waited;
            }
          }
          if (ownedWait && (interactiveWait ? userWaitRemaining : hostWaitRemaining) <= 0) throw new Error('plugin_wait_limit');
        } else throw new Error('plugin_async_pending');
      }
    } catch (error) {
      root?.dispose();
      root = null;
      if (!(error instanceof OperationRejection)) this.close();
      throw error;
    } finally {
      root?.dispose();
      this.invoking = false;
      if (this.stopRequested) this.close();
    }
  }

  close() {
    this.active = false;
    if (this.invoking) {
      this.stopRequested = true;
      for (const call of this.calls) call.notify?.();
      return;
    }
    if (!this.context.alive) return;
    for (const handle of this.handlers.values()) handle.dispose();
    this.handlers.clear();
    this.views.clear();
    for (const call of this.calls) { call.notify?.(); call.deferred.dispose(); }
    this.calls.clear();
    this.context.dispose();
    this.runtime.dispose();
  }
}
