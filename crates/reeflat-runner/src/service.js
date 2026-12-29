(declaration) => {
  const parse = JSON.parse, stringify = JSON.stringify, freeze = Object.freeze;
  const own = Object.hasOwn, create = Object.create;
  const resolve = Promise.resolve.bind(Promise);
  const failures = new WeakMap(), remember = WeakMap.prototype.set.bind(failures), failure = WeakMap.prototype.get.bind(failures);
  const failureCodes = new Set(['invalid_argument','not_found','conflict','forbidden','capability_unavailable','body_too_large','plugin_storage_quota_exceeded','plugin_index_not_ready','plugin_ui_unavailable','plugin_outcome_unknown','unknown','external_change','protected_input_quota_exceeded','insufficient_storage','grant_limit','system_action_pending']);
  const allowsFailure = Set.prototype.has.bind(failureCodes);
  const handlers = create(null), intervals = create(null), registeredViews = create(null);
  const entitySources = create(null);
  const fileListeners = [], configurationListeners = [], watchSlots = [];
  const pending = new Map(), pendingGet = Map.prototype.get.bind(pending), pendingSet = Map.prototype.set.bind(pending), pendingDelete = Map.prototype.delete.bind(pending);
  let loading = true, invoking = false, sequence = 0, queued = [], completed = null, settings = false;
  const reject = code => {
    if (!allowsFailure(code)) throw Error('operation_rejection');
    const error = new Error(code); error.code = code; remember(error, code); throw error;
  };
  function call(method, input, fileChange = false, configurationChange = false) {
    if (loading || !invoking || pending.size >= 8 || sequence >= 4096) throw Error('sdk_call_rejected');
    const encoded = stringify(input);
    if (typeof encoded !== 'string' || encoded.length > 16384) throw Error('sdk_input_limit');
    const id = ++sequence;
    return new Promise((resolve, reject) => {
      pendingSet(id, { resolve, reject, fileChange, configurationChange });
      queued[queued.length] = { id, method, input: encoded };
    });
  }
  async function notify(listeners, value) {
    const snapshot = [], metadata = freeze(listeners === configurationListeners ? {...value,values:freeze({...value.values})} : {...value});
    for (let index = 0; index < 16; index++) snapshot[index] = listeners[index];
    for (let index = 0; index < 16; index++) {
      const listener = snapshot[index];
      if (listener && listeners[index] === listener) await listener.handler(metadata);
    }
    return value;
  }
  function subscribe(listeners, handler) {
    if (typeof handler !== 'function') throw Error('listener');
    for (let index = 0; index < 16; index++) {
      if (listeners[index]) continue;
      const listener = {handler}; listeners[index] = listener;
      return () => { if (listeners[index] === listener) listeners[index] = null; };
    }
    throw Error('listener_limit');
  }
  async function watchApi(provider, apiContractKey, operationId, input, handler, eventOnly = false, domain = false) {
    if (typeof handler !== 'function') throw Error('watch_handler');
    let slot = 0; while (slot < 16 && watchSlots[slot]) slot++;
    if (slot === 16) reject('capability_unavailable');
    const record = {id:null,handler,sequence:0,closed:false}; watchSlots[slot] = record;
    try {
      record.id = await call('identity.allocate',null);
      const address = {slot,subscriptionId:record.id,provider};
      const result = domain ? await call('api.domain.watch',address) :
        await call(eventOnly ? 'api.event.watch' : 'api.watch',{...address,apiContractKey,operationId,input});
      return freeze({value:result.value,stop:async () => {
        if (watchSlots[slot] !== record || record.closed) return;
        record.closed = true; watchSlots[slot] = null;
        await call('api.unwatch',{slot,subscriptionId:record.id});
      }});
    } catch (error) { if (watchSlots[slot] === record) watchSlots[slot] = null; record.closed = true; throw error; }
  }
  const api = {
    rejectOperation: reject,
    registerOperation(key, handler) {
      if (!loading || typeof key !== 'string' || !declaration.operations.includes(key) || own(handlers,key) || typeof handler !== 'function') throw Error('operation_registration');
      handlers[key] = handler;
    },
    registerView(key) {
      if (!loading || typeof key !== 'string' || !declaration.views.includes(key) || own(registeredViews,key)) throw Error('view_registration');
      registeredViews[key] = true;
    },
    registerEntitySource(key) {
      if (!loading || typeof key !== 'string' || !declaration.entitySources.includes(key) || own(entitySources,key)) throw Error('entity_source_registration');
      entitySources[key] = true;
    },
    listEntitySources(intent, options = {}) { return call('entities.list',{...options,intent}); },
    discoverDatasets(options = {}) { return call('datasets.discover',{version:1,...options}); },
    listDataset(dataset, options = {}) { return call('datasets.list',{dataset,options}); },
    getDataset(dataset, entityId) { return call('datasets.get',{dataset,options:{entityId}}); },
    aggregateDataset(dataset, options) { return call('datasets.aggregate',{dataset,options}); },
    resolveEntitySource(provider, sourceKey, entityId) { return call('entities.resolve',{provider,sourceKey,entityId}); },
    describeEntitySource(provider, sourceKey, entityId, options = {}) { return call('entities.describe',{provider,sourceKey,entityId,rich:options.rich}); },
    openEntitySource(provider, sourceKey, entityId) { return call('entities.open',{provider,sourceKey,entityId}); },
    registerSettings() {
      if (!loading || !declaration.configuration || settings) throw Error('settings_registration');
      settings = true;
    },
    registerInterval(key, handler) {
      if (!loading || typeof key !== 'string' || !declaration.intervals.includes(key) || own(intervals,key) || typeof handler !== 'function') throw Error('interval_registration');
      intervals[key] = handler;
      return () => { intervals[key] = null; };
    },
    openDialog(prompt, resultOperation, context, completionOperation) {
      const request={prompt,resultOperation,context};
      if(completionOperation!==undefined)request.completionOperation=completionOperation;
      return call('ui.dialog.open',request);
    },
    prepareFileWriteFromDialog(request) { return call('files.upload.dialog',request); },
    viewContext() { return call('ui.view.context',null); },
    getViewState(options = {}) { return call('ui.view.state.read',options); },
    setViewState(value,state,options = {}) { return call('ui.view.state.write',{...options,value,state}); },
    getResourceBinding(slot,options = {}) { return call('system.resources.binding',{...options,slot}); },
    setResourceOptions(slot,options) { return call('system.resources.options',{...options,slot}); },
    selectResourceDirectory(slot) { return call('system.resources.select',{slot}); },
    clearResourceBinding(slot,options = {}) { return call('system.resources.clear',{...options,slot}); },
    listResourceDirectory(slot,options = {}) { return call('system.resources.list',{...options,slot}); },
    resourceEntryIcon(slot,entryKey,pixelSize = 24,options = {}) { return call('system.resources.icon',{...options,slot,entryKey,pixelSize}); },
    openResourceEntry(slot,entryKey,options = {}) { return call('system.resources.open',{...options,slot,entryKey}); },
    resourceOpenOutcome(requestId) { return call('system.resources.open-outcome',{requestId}); },
    fileOpenOutcome(requestId) { return call('system.files.open-outcome',{requestId}); },
    launchOutcome(requestId) { return call('system.launch.outcome',{requestId}); },
    showResourceContextMenu(slot,entryKey) { return call('system.resources.menu',{slot,entryKey}); },
    selectPrograms() { return call('system.programs.select',{}); },
    programIcon(targetId,pixelSize=32) { return call('system.programs.icon',{targetId,pixelSize}); },
    openProgram(targetId) { return call('system.programs.open',{targetId}); },
    showProgramContextMenu(targetId) { return call('system.programs.menu',{targetId}); },
    normalizeIcon(pngBase64) { return call('system.icons.normalize',{pngBase64}); },
    websiteIcon(uri) { return call('system.links.icon',{uri}); },
    listDesktopItems(options = {}) { return call('system.desktop.list',options); },
    desktopIcon(entryKey,pixelSize = 32) { return call('system.desktop.icon',{entryKey,pixelSize}); },
    openDesktopItem(entryKey) { return call('system.desktop.open',{entryKey}); },
    showDesktopContextMenu(entryKey) { return call('system.desktop.menu',{entryKey}); },
    listApplications(options = {}) { return call('system.applications.list',options); },
    applicationIcon(applicationKey,pixelSize = 24) { return call('system.applications.icon',{applicationKey,pixelSize}); },
    openApplication(applicationKey) { return call('system.applications.open',{applicationKey}); },
    openFile(fileId,options) { return call('system.files.open',{fileId,...options}); },
    openLink(uri) { return call('system.links.open',{uri}); },
    notificationStatus() { return call('notifications.status',null); },
    notificationConflicts(input) { return call('notifications.conflicts',input); },
    newId() { return call('identity.allocate',null); },
    enqueueJob(operationKey, request) { return call('jobs.enqueue',{...request,operationKey}); },
    jobStatus(requestId) { return call('jobs.get',{requestId}); },
    listJobs() { return call('jobs.list',null); },
    cancelJob(requestId, revision) { return call('jobs.cancel',{requestId,revision}); },
    forgetJob(requestId, revision) { return call('jobs.forget',{requestId,revision}); },
    readPackageResource(key,offset=0,length=8192) { return call('package.resources.read',{key,offset,length}); },
    readConfiguration(page = null) { return call('config.read',page); },
    writeConfiguration(requestId, revision, values, patch = false) { return call('config.write',patch ? {requestId,revision,values,patch} : {requestId,revision,values},false,true); },
    onConfigurationChanged(handler) { return subscribe(configurationListeners,handler); },
    listCalendarSources(after) { return call('api.calendar.sources', after ? {after} : {}); },
    readCalendarSource(provider, input) { return call('api.calendar.items', {provider,input}); },
    discoverApi(provider, apiContractKey) { return call('api.discover',{ provider,apiContractKey }); },
    invokeApi(provider, apiContractKey, operationId, input) { return call('api.invoke',{ provider,apiContractKey,operationId,input }); },
    watchApi,
    watchDomain(provider, handler) { return watchApi(provider,null,null,null,handler,false,true); },
    publishEvent(apiContractKey, operationKey, value) { return call('api.event.publish',{apiContractKey,operationKey,value}); },
    readFileChunk(fileId, options = {}) { return call('files.read.chunk',{...options,fileId}); },
    readTextFile(fileId, options = {}) { return call('files.read',{...options,fileId,encoding:'utf8'}); },
    readBase64File(fileId, options = {}) { return call('files.read',{...options,fileId,encoding:'base64'}); },
    writeAttachmentChunk(request) { return call('data.attachment.write', request); },
    readAttachmentChunk(request) { return call('data.attachment.read', request); },
    importChunkHash(chunk,nextHash) { return call('data.import.hash',{chunk,nextHash}); },
    startRecordImport(jobId,typeKey,sourceHash) { return call('data.import.start',{jobId,typeKey,sourceHash}); },
    recordImportStatus(jobId) { return call('data.import.status',{jobId}); },
    advanceRecordImport(jobId,offset,chunk,nextHash) { return call('data.import.advance',{jobId,offset,chunk,nextHash}); },
    resumeRecordImport(jobId) { return call('data.import.resume',{jobId}); },
    cancelRecordImport(jobId) { return call('data.import.cancel',{jobId}); },
    clearRecordImport(jobId) { return call('data.import.clear',{jobId}); },
    commitRecords(request) { return call('data.commit',request); },
    createRecord(typeKey, options) { return call('data.create',{...options,typeKey}); },
    patchRecord(typeKey, entityId, options) { return call('data.patch',{...options,typeKey,entityId}); },
    updateRecord(typeKey, entityId, options) { return call('data.update',{...options,typeKey,entityId}); },
    deleteRecord(typeKey, entityId, options) { return call('data.delete',{...options,typeKey,entityId}); },
    restoreRecord(typeKey, entityId, options) { return call('data.restore',{...options,typeKey,entityId}); },
    pendingRecordWrites() { return call('data.pending',null); },
    recordWriteOutcome(requestId) { return call('data.outcome',{requestId}); },
    forgetRecordWrite(requestId) { return call('data.forget',{requestId}); },
    getRecord(typeKey, entityId, options = {}) { return call('data.get',{...options,typeKey,entityId}); },
    listRecords(typeKey, options = {}) { return call('data.list',{...options,typeKey}); },
    aggregateRecords(typeKey, options) { return call('data.aggregate',{...options,typeKey}); },
    searchRecords(typeKey, options) { return call('data.search',{...options,typeKey}); },
    systemStatus() { return call('system.status',{}); },
    getEnvironment() { return call('system.environment',{}); },
    storageCall(operation,input) { if(typeof operation!=='string'||!operation.startsWith('files.scoped.')&&operation!=='files.grants.list')throw Error('invalid_argument');return call(operation,input,true); },
    lookupFile(path, options = {}) { return call('files.lookup',{...options,path}); },
    listFiles(options = {}) { return call('files.list',options); },
    recentFiles(options) { return call('files.recent',options); },
    filteredFileDisplays(options) { return call('files.index.filtered',options); },
    fileBranch(options) { return call('files.index.branch',options); },
    cacheFileDisplays(items) { return call('files.index.displays',{items}); },
    fileSummaries(fileIds) { return call('files.index.summaries',{fileIds}); },
    fileReferenceSummaries(options) { return call('files.index.references',options); },
    listFileConflicts(options = {}) { return call('files.conflicts.list',options); },
    listFileConflictVersions(options = {}) { return call('files.conflicts.versions',options); },
    readFileConflict(options = {}) { return call('files.conflicts.read',options); },
    resolveFileConflict(options = {}) { return call('files.conflicts.resolve',options); },
    fileConflictOutcome(options = {}) { return call('files.conflicts.outcome',options); },
    rebuildFileTextIndex(options = {}) { return call('files.index.rebuild',options); },
    searchFiles(options) { return call('files.search',options); },
    captureFileCandidate(request) { return call('files.candidate.capture',request); },
    materializeFile(fileId, options) { return call('files.materialize',{...options,fileId}); },
    prepareTextFileEdits(request) { return call('files.edit.prepare',request); },
    beginFileWrite(request) { return call('files.upload.begin',request); },
    appendFileWrite(request) { return call('files.upload.append',request); },
    fileWriteState(requestId) { return call('files.upload.state',{requestId}); },
    readFileWriteChunk(requestId, options = {}) { return call('files.upload.read',{...options,requestId}); },
    commitFileWrite(request) { return call('files.upload.commit',request,true); },
    discardFileUpload(request) { return call('files.upload.discard',request); },
    writeTextFile(request) { return call('files.write',request,true); },
    writeBase64File(request) { return call('files.write',request,true); },
    deleteFile(request) { return call('files.delete',request,true); },
    restoreFile(request) { return call('files.restore',request,true); },
    onFileChanged(handler) { return subscribe(fileListeners,handler); },
    pendingFileWrites() { return call('files.pending',null); },
    fileWriteOutcome(requestId) { return call('files.outcome',{requestId}); },
    reconcileFileWrite(request) { return call('files.reconcile',request); },
  };
  Object.defineProperty(globalThis,'reeflat',{ value:freeze(api) });
  return freeze({
    seal() {
      if (!loading) throw Error('already_sealed');
      for (const key of declaration.operations) if (!own(handlers,key)) throw Error('missing_operation_handler');
      for (const key of declaration.intervals) if (!own(intervals,key)) throw Error('missing_interval_handler');
      for (const key of declaration.entitySources) if (!own(entitySources,key)) throw Error('missing_entity_source');
      loading = false; return true;
    },
    start(key, encoded, mode) {
      if (loading || invoking || pending.size || queued.length) throw Error('invocation_state');
      sequence = 0;
      const input = parse(encoded);
      let handler;
      if (mode === 'watch' || mode === 'notice') {
        const record = watchSlots[key];
        handler = async () => {
          if (!record || record.closed || record.id !== input.subscriptionId || input.sequence <= record.sequence) return null;
          if (input.kind === 'closed') { record.closed = true; watchSlots[key] = null; }
          else await call('api.watch.current',{slot:+key,subscriptionId:record.id});
          if (input.kind !== 'closed' && (watchSlots[key] !== record || record.closed)) return null;
          record.sequence = input.sequence;
          const event = input.kind === 'closed' ? {kind:'closed',sequence:input.sequence,code:input.code} : {kind:input.kind,sequence:input.sequence,value:input.value};
          await record.handler(freeze(event)); return null;
        };
      } else if (mode === 'interval') handler = async () => {
        if (typeof intervals[key] !== 'function') return false;
        await intervals[key](); return typeof intervals[key] === 'function';
      };
      else if (mode === 'configuration') handler = async () => { await notify(configurationListeners,input); return null; };
      else handler = handlers[key];
      if (typeof handler !== 'function') throw Error('missing_handler');
      completed = null; invoking = true;
      resolve().then(() => handler(input)).then(value => {
        try {
          const result = stringify(value);
          if (typeof result !== 'string' || result.length > 16384 || pending.size) throw Error('operation_result');
          completed = { result }; invoking = false;
        } catch (_) { completed = { code:'execution_failed' }; invoking = false; }
      }, error => { completed = { code:failure(error) || 'execution_failed' }; invoking = false; });
      return true;
    },
    poll() {
      const requests = queued; queued = [];
      return stringify({ requests, completed, pending:pending.size });
    },
    settle(id, encoded) {
      const record = pendingGet(id);
      if (!invoking || !record) throw Error('sdk_reply_state');
      pendingDelete(id);
      const reply = parse(encoded);
      if (reply.code) {
        const code = allowsFailure(reply.code) ? reply.code : 'capability_unavailable';
        const error = new Error(code); error.code = code; remember(error,code); record.reject(error);
      } else { record.resolve(record.fileChange && reply.fileChanged ? notify(fileListeners,reply.value) : record.configurationChange && reply.configurationChanged ? notify(configurationListeners,reply.value) : reply.value); }
      return true;
    },
  });
}
