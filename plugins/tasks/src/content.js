import {lookupData,readTextFileChunk,beginFileWrite,appendFileWrite,fileWriteState,commitFileWrite,materializeFile,readFileWriteTextChunk,pendingFileWrites,rejectOperation} from '@reeflat/plugin';
import {createAssetService} from '../../../sdk/plugin/assets.js';
import {referenceMarkdown,relativeReference,resolveRelative,referenceTitle} from '../../../packages/markdown/src/references.ts';
import {uuid} from './validation.ts';
import {requireRecord} from './organization-service.js';
const path=id=>'docs/'+id+'.md';
const {registerAssets,assetRecord,currentAsset,assetPath}=createAssetService('application/vnd.reeflat.task-resource+json');
export function registerContent(register){
 registerAssets(register);
 register('pending-files',pendingFileWrites);
 register('body-read',async({taskId,offset=0,revision})=>{await requireRecord('task',taskId,true);const file=await lookupData(path(taskId));if(!file||file.deleted)return {fileId:null,revision:0,text:'',nextOffset:null};return readTextFileChunk(file.fileId,{offset,maxTextBytes:8192,...(revision===undefined?{}:{revision})});});
 register('body-begin',async input=>{const task=await requireRecord('task',input.taskId);if(task.seriesId&&task.statusKey!=='open')rejectOperation('conflict');const existing=await lookupData(path(input.taskId));if((existing?.revision??0)!==input.expectedRevision||existing&&existing.fileId!==input.fileId)rejectOperation('conflict');return beginFileWrite({fileId:input.fileId,requestId:input.requestId,expectedRevision:input.expectedRevision,totalBytes:input.totalBytes,path:path(input.taskId),fileExtension:'md',mime:'text/markdown'});});
 register('body-append',input=>appendFileWrite(input));
 register('body-state',({requestId})=>fileWriteState(requestId));
 register('body-pending-read',({requestId,offset=0,revision})=>readFileWriteTextChunk(requestId,{offset,maxTextBytes:8192,...(revision===undefined?{}:{revision})}));
 register('body-commit',async({taskId,requestId,revision})=>{const task=await requireRecord('task',taskId);if(task.seriesId&&task.statusKey!=='open')rejectOperation('conflict');const state=await fileWriteState(requestId);if(state.path!==path(taskId))rejectOperation('forbidden');const result=state.status==='uploading'?await commitFileWrite({requestId,revision}):state;if(result.status==='superseded')return result;if(result.status!=='committed')rejectOperation('plugin_outcome_unknown');await materializeFile(result.fileId,{revision:result.revision,path:path(taskId)});return result;});
 register('resolve-reference',async input=>{await requireRecord('task',input.fileId,true);let id=input.targetId;if(input.reference){const ref=referenceTitle(input.reference);if(!ref||ref[1]!=='asset')rejectOperation('invalid_argument');id=ref[2];}if(!id){const target=resolveRelative(path(input.fileId),input.href),match=/^(?:images|attachments)\/[0-9a-f]{2}\/([0-9a-f-]{36})\.[a-z0-9]{1,16}$/.exec(target??'');if(!match)rejectOperation('not_found');id=match[1];}const asset=await currentAsset(await assetRecord(uuid(id))),href=relativeReference(path(input.fileId),assetPath(asset));return {kind:'asset',id,title:asset.name,...asset,href,markdown:referenceMarkdown(id,asset.name,href,asset.mime.startsWith('image/'))};});
}
