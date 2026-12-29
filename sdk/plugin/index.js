import {createStorage} from './storage.js';
import {createCollectionStore} from './collection.js';
export {isConflictError,isUnknownOutcomeError,recoverWriteFailure} from './conflict.js';
export function rejectOperation(code) { return globalThis.reeflat.rejectOperation(code); }

export function registerOperation(key, handler) {
  return globalThis.reeflat.registerOperation(key, handler);
}
export function openDialog(prompt, resultOperation, context, completionOperation) {
  return globalThis.reeflat.openDialog(prompt, resultOperation, context, completionOperation);
}
export function registerNotificationSource(operationKey, handler) {
  registerOperation(operationKey, handler);
}
export function notificationStatus() { return globalThis.reeflat.notificationStatus(); }
export function notificationConflicts(input) { return globalThis.reeflat.notificationConflicts(input); }
export function registerView(key) {
  return globalThis.reeflat.registerView(key);
}
export function registerSettings() { return globalThis.reeflat.registerSettings(); }
export function registerInterval(key, handler) { return globalThis.reeflat.registerInterval(key, handler); }

export function newId() { return globalThis.reeflat.newId(); }
export function discoverApi(provider, apiContractKey) {
  return globalThis.reeflat.discoverApi(provider, apiContractKey);
}
export function listCalendarSources(after) { return globalThis.reeflat.listCalendarSources(after); }
export function readCalendarSource(provider, input) { return globalThis.reeflat.readCalendarSource(provider, input); }
export function invokeApi(provider, apiContractKey, operationId, input) {
  return globalThis.reeflat.invokeApi(provider, apiContractKey, operationId, input);
}
export function watchApi(provider, apiContractKey, operationId, input, handler) {
  return globalThis.reeflat.watchApi(provider, apiContractKey, operationId, input, handler);
}
export function readConfiguration(page) { return globalThis.reeflat.readConfiguration(page); }
export function writeConfiguration(requestId, revision, values, patch) {
  return globalThis.reeflat.writeConfiguration(requestId, revision, values, patch);
}
export function onConfigurationChanged(handler) {
  return globalThis.reeflat.onConfigurationChanged(handler);
}

export function captureFileCandidate(request) { return globalThis.reeflat.captureFileCandidate(request); }
export function materializeFile(fileId, options) { return globalThis.reeflat.materializeFile(fileId, options); }
export function beginFileWrite(request) { return globalThis.reeflat.beginFileWrite(request); }
export function prepareTextFileEdits(request) { return globalThis.reeflat.prepareTextFileEdits(request); }
export function appendFileWrite(request) { return globalThis.reeflat.appendFileWrite(request); }
export function fileWriteState(requestId) { return globalThis.reeflat.fileWriteState(requestId); }
export function readFileWriteChunk(requestId, options = {}) { return globalThis.reeflat.readFileWriteChunk(requestId, options); }
export function commitFileWrite(request) { return globalThis.reeflat.commitFileWrite(request); }
export function discardFileUpload(request) { return globalThis.reeflat.discardFileUpload(request); }
export function writeTextFile(request) { return globalThis.reeflat.writeTextFile(request); }
export function writeBase64File(request) { return globalThis.reeflat.writeBase64File(request); }
export function deleteFile(request) { return globalThis.reeflat.deleteFile(request); }
export function restoreFile(request) { return globalThis.reeflat.restoreFile(request); }
export function readTextFileChunk(fileId, options = {}) {
  return globalThis.reeflat.readFileChunk(fileId, {...options, encoding: 'utf8'});
}
export function readFileWriteTextChunk(requestId, options = {}) {
  return globalThis.reeflat.readFileWriteChunk(requestId, {...options, encoding: 'utf8'});
}
export function readFileChunk(fileId, options = {}) { return globalThis.reeflat.readFileChunk(fileId, options); }
export function readTextFile(fileId, options = {}) { return globalThis.reeflat.readTextFile(fileId, options); }
export function readBase64File(fileId, options = {}) { return globalThis.reeflat.readBase64File(fileId, options); }
export function writeAttachmentChunk(request) { return globalThis.reeflat.writeAttachmentChunk(request); }
export function readAttachmentChunk(request) { return globalThis.reeflat.readAttachmentChunk(request); }
export function commitRecords(request) { return globalThis.reeflat.commitRecords(request); }
export function createRecord(typeKey, options) { return globalThis.reeflat.createRecord(typeKey, options); }
export function patchRecord(typeKey, entityId, options) { return globalThis.reeflat.patchRecord(typeKey, entityId, options); }
export function readRecordBasis(typeKey, entityId) { return getRecord(typeKey, entityId, {withHeads:true}); }
export function updateRecord(typeKey, entityId, options) { return globalThis.reeflat.updateRecord(typeKey, entityId, options); }
export function deleteRecord(typeKey, entityId, options) { return globalThis.reeflat.deleteRecord(typeKey, entityId, options); }
export function restoreRecord(typeKey, entityId, options) { return globalThis.reeflat.restoreRecord(typeKey, entityId, options); }
export function importChunkHash(chunk,nextHash) { return globalThis.reeflat.importChunkHash(chunk,nextHash); }
export function startRecordImport(jobId,typeKey,sourceHash) { return globalThis.reeflat.startRecordImport(jobId,typeKey,sourceHash); }
export function recordImportStatus(jobId) { return globalThis.reeflat.recordImportStatus(jobId); }
export function advanceRecordImport(jobId,offset,chunk,nextHash) { return globalThis.reeflat.advanceRecordImport(jobId,offset,chunk,nextHash); }
export function resumeRecordImport(jobId) { return globalThis.reeflat.resumeRecordImport(jobId); }
export function cancelRecordImport(jobId) { return globalThis.reeflat.cancelRecordImport(jobId); }
export function clearRecordImport(jobId) { return globalThis.reeflat.clearRecordImport(jobId); }
export function pendingRecordWrites() { return globalThis.reeflat.pendingRecordWrites(); }
export function recordWriteOutcome(requestId) { return globalThis.reeflat.recordWriteOutcome(requestId); }
export function forgetRecordWrite(requestId) { return globalThis.reeflat.forgetRecordWrite(requestId); }
export function getRecord(typeKey, entityId, options = {}) { return globalThis.reeflat.getRecord(typeKey, entityId, options); }
export function listRecords(typeKey, options = {}) { return globalThis.reeflat.listRecords(typeKey, options); }
export function aggregateRecords(typeKey, options) { return globalThis.reeflat.aggregateRecords(typeKey, options); }
export function searchRecords(typeKey, options) { return globalThis.reeflat.searchRecords(typeKey, options); }

export const openCollection = createCollectionStore((operation, input) => {
  if (operation === 'data.pending') return pendingRecordWrites();
  const {typeKey, entityId, ...options} = input;
  switch (operation) {
    case 'data.list': return listRecords(typeKey, options);
    case 'data.aggregate': return aggregateRecords(typeKey, options);
    case 'data.search': return searchRecords(typeKey, options);
    case 'data.get': return getRecord(typeKey, entityId, options);
    case 'data.create': return createRecord(typeKey, {entityId, ...options});
    case 'data.patch': return patchRecord(typeKey, entityId, options);
    case 'data.update': return updateRecord(typeKey, entityId, options);
    case 'data.delete': return deleteRecord(typeKey, entityId, options);
    case 'data.restore': return restoreRecord(typeKey, entityId, options);
    case 'data.outcome': return recordWriteOutcome(options.requestId);
    case 'data.forget': return forgetRecordWrite(options.requestId);
  }
}, newId);
export function listFiles(options = {}) { return globalThis.reeflat.listFiles(options); }
export function recentFiles(options) { return globalThis.reeflat.recentFiles(options); }
export function filteredFileDisplays(options) { return globalThis.reeflat.filteredFileDisplays(options); }
export function fileBranch(options) { return globalThis.reeflat.fileBranch(options); }
export function cacheFileDisplays(items) { return globalThis.reeflat.cacheFileDisplays(items); }
export function fileSummaries(fileIds) { return globalThis.reeflat.fileSummaries(fileIds); }
export function fileReferenceSummaries(options) { return globalThis.reeflat.fileReferenceSummaries(options); }
export function lookupFile(path,options = {}) { return globalThis.reeflat.lookupFile(path,options); }
export function listFileConflicts(options = {}) { return globalThis.reeflat.listFileConflicts(options); }
export function listFileConflictVersions(options = {}) { return globalThis.reeflat.listFileConflictVersions(options); }
export function readFileConflict(options = {}) { return globalThis.reeflat.readFileConflict(options); }
export function resolveFileConflict(options = {}) { return globalThis.reeflat.resolveFileConflict(options); }
export function fileConflictOutcome(options = {}) { return globalThis.reeflat.fileConflictOutcome(options); }
export function pendingFileWrites() { return globalThis.reeflat.pendingFileWrites(); }
export function fileWriteOutcome(requestId) { return globalThis.reeflat.fileWriteOutcome(requestId); }
export function reconcileFileWrite(request) { return globalThis.reeflat.reconcileFileWrite(request); }

export function rebuildFileTextIndex(options = {}) { return globalThis.reeflat.rebuildFileTextIndex(options); }
export function searchFiles(options) { return globalThis.reeflat.searchFiles(options); }

export function onFileChanged(handler) { return globalThis.reeflat.onFileChanged(handler); }

export function viewContext() { return globalThis.reeflat.viewContext(); }
export {resourceDisplay,defaultResourceDisplay} from './resource-display.js';
export function getViewState(options = {}) { return globalThis.reeflat.getViewState(options); }
export function setViewState(value, state, options = {}) { return globalThis.reeflat.setViewState(value, state, options); }
export function getResourceBinding(slot, options = {}) { return globalThis.reeflat.getResourceBinding(slot, options); }
export function setResourceOptions(slot, options) { return globalThis.reeflat.setResourceOptions(slot, options); }
export function selectResourceDirectory(slot) { return globalThis.reeflat.selectResourceDirectory(slot); }
export function clearResourceBinding(slot, options) { return globalThis.reeflat.clearResourceBinding(slot, options); }
export function listResourceDirectory(slot, options = {}) { return globalThis.reeflat.listResourceDirectory(slot, options); }

export function resourceEntryIcon(slot, entryKey, pixelSize = 24, options = {}) { return globalThis.reeflat.resourceEntryIcon(slot, entryKey, pixelSize, options); }
export function openResourceEntry(slot, entryKey, options) { return globalThis.reeflat.openResourceEntry(slot, entryKey, options); }
export function resourceOpenOutcome(requestId) { return globalThis.reeflat.resourceOpenOutcome(requestId); }
export function fileOpenOutcome(requestId) { return globalThis.reeflat.fileOpenOutcome(requestId); }
export function launchOutcome(requestId) { return globalThis.reeflat.launchOutcome(requestId); }
export function showResourceContextMenu(slot, entryKey) { return globalThis.reeflat.showResourceContextMenu(slot, entryKey); }

export function listDesktopItems(options = {}) { return globalThis.reeflat.listDesktopItems(options); }
export function desktopIcon(entryKey, pixelSize = 32) { return globalThis.reeflat.desktopIcon(entryKey, pixelSize); }
export function openDesktopItem(entryKey) { return globalThis.reeflat.openDesktopItem(entryKey); }
export function showDesktopContextMenu(entryKey) { return globalThis.reeflat.showDesktopContextMenu(entryKey); }
export function listApplications(options = {}) { return globalThis.reeflat.listApplications(options); }
export function applicationIcon(applicationKey, pixelSize = 24) { return globalThis.reeflat.applicationIcon(applicationKey, pixelSize); }
export function openApplication(applicationKey) { return globalThis.reeflat.openApplication(applicationKey); }
export function openFile(fileId, options) { return globalThis.reeflat.openFile(fileId, options); }
export function openLink(uri) { return globalThis.reeflat.openLink(uri); }

export function registerEntitySource(key) { globalThis.reeflat.registerEntitySource(key); }
export function listEntitySources(intent, options = {}) { return globalThis.reeflat.listEntitySources(intent, options); }
export function watchDomain(provider, handler) { return globalThis.reeflat.watchDomain(provider, handler); }
export function discoverDatasets(options = {}) { return globalThis.reeflat.discoverDatasets(options); }
export function listDataset(dataset, options = {}) { return globalThis.reeflat.listDataset(dataset, options); }
export function getDataset(dataset, entityId) { return globalThis.reeflat.getDataset(dataset, entityId); }
export function aggregateDataset(dataset, options) { return globalThis.reeflat.aggregateDataset(dataset, options); }
export function resolveEntitySource(provider, sourceKey, entityId) { return globalThis.reeflat.resolveEntitySource(provider, sourceKey, entityId); }

export function openEntitySource(provider, sourceKey, entityId) { return globalThis.reeflat.openEntitySource(provider, sourceKey, entityId); }

export function describeEntitySource(provider, sourceKey, entityId, options = {}) { return globalThis.reeflat.describeEntitySource(provider, sourceKey, entityId, options); }

export function publishEvent(apiContractKey, operationKey, value) { return globalThis.reeflat.publishEvent(apiContractKey, operationKey, value); }
export async function subscribeEvent(provider, apiContractKey, operationId, handler) {
  const subscription = await globalThis.reeflat.watchApi(provider, apiContractKey, operationId, null, handler, true);
  return Object.freeze({stop: () => subscription.stop()});
}



export function enqueueJob(operationKey, request) { return globalThis.reeflat.enqueueJob(operationKey, request); }
export function jobStatus(requestId) { return globalThis.reeflat.jobStatus(requestId); }
export function listJobs() { return globalThis.reeflat.listJobs(); }
export function cancelJob(requestId, revision) { return globalThis.reeflat.cancelJob(requestId, revision); }
export function forgetJob(requestId, revision) { return globalThis.reeflat.forgetJob(requestId, revision); }

const storage=createStorage((operation,input)=>{
 if(operation.startsWith('files.scoped.')||operation==='files.grants.list')return globalThis.reeflat.storageCall(operation,input);
 if(operation==='files.lookup')return globalThis.reeflat.lookupFile(input.path);
 if(operation==='files.outcome')return globalThis.reeflat.fileWriteOutcome(input.requestId);
 const methods={'files.read.chunk':'readFileChunk','files.write':'writeTextFile','files.upload.begin':'beginFileWrite','files.upload.append':'appendFileWrite','files.upload.commit':'commitFileWrite','files.delete':'deleteFile'};
 const method=methods[operation];if(!method)throw Error('capability_unavailable');
 if(operation==='files.read.chunk'){const {fileId,...options}=input;return globalThis.reeflat.readFileChunk(fileId,options);}
 return globalThis.reeflat[method](input);
},()=>globalThis.reeflat.newId());
export const {lookupData,loadData,saveData,removeData,dataWriteOutcome,listFileGrants,pendingScopedData,forgetScopedData,cancelScopedData,reconcileScopedData}=storage;

export function getEnvironment(){return globalThis.reeflat.getEnvironment();}
export function systemStatus(){return globalThis.reeflat.systemStatus();}

export function selectPrograms(){return globalThis.reeflat.selectPrograms();}
export function programIcon(targetId,pixelSize=32){return globalThis.reeflat.programIcon(targetId,pixelSize);}
export function openProgram(targetId){return globalThis.reeflat.openProgram(targetId);}
export function showProgramContextMenu(targetId){return globalThis.reeflat.showProgramContextMenu(targetId);}
export function websiteIcon(uri){return globalThis.reeflat.websiteIcon(uri);}

export function normalizeIcon(pngBase64){return globalThis.reeflat.normalizeIcon(pngBase64);}
