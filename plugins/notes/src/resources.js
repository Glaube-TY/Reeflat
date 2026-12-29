import {openFile,newId,rejectOperation,beginFileWrite,appendFileWrite,fileWriteState,readFileWriteChunk,commitFileWrite,readFileChunk,readTextFile,writeTextFile,materializeFile,prepareTextFileEdits,listFiles,loadData,saveData,pendingScopedData,reconcileScopedData,cancelScopedData,forgetScopedData} from '@reeflat/plugin';
import {referenceTitle,referenceMarkdown,relativeReference,resolveRelative} from '../../../packages/markdown/src/references.ts';
import {proposedPaths,titleKey} from './paths.ts';
import {isReeflatId} from '../../../packages/contracts/src/index.ts';
import {resolveWiki,wikiTarget,wikiMarkdown,validWikiTarget,rewrittenWikiTarget} from '../../../packages/markdown/src/wikilinks.ts';
import {utf8Length} from './markdown.ts';
import {createAssetService} from '../../../sdk/plugin/assets.js';
const {registerAssets,assetRecord,currentAsset,assetPath}=createAssetService('application/vnd.reeflat.note-resource+json');
async function reconcileRepairs(){for(const value of await pendingScopedData()){if(value.scope!=='device'||!value.path.startsWith('reference-rewrites/')&&!value.path.startsWith('reference-locations/'))continue;if(value.status==='uploading')await cancelScopedData(value.requestId);else {const outcome=await reconcileScopedData(value.requestId);if(outcome?.status!=='committed'&&outcome?.status!=='rejected')rejectOperation('plugin_outcome_unknown');await forgetScopedData(value.requestId);}}}
export function registerResources(register,{tree,referenceNodes}){
 registerAssets(register);
 register('resolve-reference',async input=>{
  let kind=input.kind,id=input.targetId;
  const reference=input.reference===undefined?null:referenceTitle(input.reference);
  if(input.reference!==undefined&&!reference)rejectOperation('invalid_argument');
  if(reference){kind=reference[1];id=reference[2];}
  const direct=input.wiki===undefined&&id!==undefined;
  if(direct&&kind!=='asset'&&kind!=='note')rejectOperation('invalid_argument');
  const prepared=direct?{tree:await referenceNodes(input.fileId,kind==='note'?id:undefined)}:await tree(input.continuation);
  if(prepared.loading)return {loading:prepared.loading};
  const current=prepared.tree,paths=current.paths,source=paths.get(input.fileId);
  if(!source)rejectOperation('not_found');
  if(input.wiki!==undefined){
   if(typeof input.wiki!=='string'||!validWikiTarget(input.wiki))rejectOperation('invalid_argument');
   const resolved=resolveWiki(source,input.wiki,paths);
   if(!resolved)rejectOperation('not_found');
   if(!reference){kind='note';id=resolved;}
  }
  if(id===undefined){if(typeof input.href!=='string')rejectOperation('invalid_argument');const target=resolveRelative(source,input.href);if(!target)rejectOperation('forbidden');const note=[...paths].find(([,path])=>titleKey(path)===titleKey(target));if(note){kind='note';id=note[0];}else{const match=/^(?:images|attachments)\/[0-9a-f]{2}\/([0-9a-f-]{36})\.[a-z0-9]{1,16}$/.exec(target);if(!match)rejectOperation('not_found');const asset=await assetRecord(match[1]);if(assetPath(asset)!==target)rejectOperation('not_found');kind='asset';id=asset.assetId;}}
  if(kind==='note'){
   const note=current.nodes.get(id);if(!note)rejectOperation('not_found');
   const wiki=wikiTarget(id,paths,current.titleCounts?.get(titleKey(note.title))!==1);
   if(!validWikiTarget(wiki))rejectOperation('invalid_argument');
   return {kind,id,title:note.title,revision:note.revision,href:relativeReference(source,paths.get(id)),wiki,markdown:wikiMarkdown(wiki)};
  }
  if(kind!=='asset')rejectOperation('invalid_argument');const asset=await currentAsset(await assetRecord(id)),href=relativeReference(source,assetPath(asset));return {kind,id,title:asset.name,...asset,href,markdown:referenceMarkdown(id,asset.name,href,asset.mime.startsWith('image/'))};
 });
}

export async function prepareReferenceLocation(fileId,revision,tree){
 await reconcileRepairs();
 const path='reference-locations/'+fileId+'/'+revision+'.json';
 if(await loadData(path,{scope:'device'})!==null)return;
 const prior=tree.nodes.get(fileId);
 if(!prior||prior.revision+1!==revision)rejectOperation('conflict');
 const job={fileId,oldVersion:prior.versionId,oldRevision:prior.revision,newRevision:revision,title:prior.title,parentId:prior.parentId};
 await saveData(path,{job},{scope:'device',requestId:await newId()});
}

export async function referenceLocation(input,tree){
 if(input.revision<2||!tree.nodes.has(input.fileId))return null;
 await reconcileRepairs();
 const path='reference-locations/'+input.fileId+'/'+input.revision+'.json',control=await loadData(path,{scope:'device'});
 if(control===null||control.job===null)return null;
 const job=control.job,current=tree.nodes.get(input.fileId);
 if(!job||job.fileId!==input.fileId||!isReeflatId(job.oldVersion)||job.oldRevision+1!==job.newRevision||
    job.newRevision!==input.revision||typeof job.title!=='string'||job.parentId!==null&&!isReeflatId(job.parentId))rejectOperation('invalid_argument');
 if(current.revision!==job.newRevision)rejectOperation('conflict');
 const paths=proposedPaths(tree.nodes,job);
 return {paths,version:current.versionId,finish:async()=>{
  const saved=await loadData(path,{scope:'device'});
  if(saved?.job?.oldVersion!==job.oldVersion)rejectOperation('conflict');
  await saveData(path,{job:null},{scope:'device',requestId:await newId()});
 }};
}

export async function referenceEdits(node,paths,links,before,targets,inspectOnly=false){
 const changes=[];
 for(const reference of links){
  let href;
  if(reference.kind==='note'){
   const id=before&&resolveWiki(before.get(node.fileId),reference.href,before)||resolveWiki(paths.get(node.fileId),reference.href,paths);
   if(id)targets.add(id);
   if(inspectOnly)continue;
   href=rewrittenWikiTarget(node.fileId,reference.href,paths,before);
  }else if(inspectOnly)continue;
  else{
   let asset;
   try{asset=await assetRecord(reference.id);}
   catch(error){if(error?.code==='not_found')continue;throw error;}
   href=relativeReference(paths.get(node.fileId),assetPath(asset));
  }
  if(href&&href!==reference.href)changes.push({start:reference.from,end:reference.to,text:href});
 }
 return changes;
}

export async function repairReferenceFile(node,paths,links,before,targets){
 await reconcileRepairs();const jobPath='reference-rewrites/'+node.fileId+'.json';let control=await loadData(jobPath,{scope:'device'}),job=control?.job,edits;
 if(control!==null&&(!control||!Object.hasOwn(control,'job')||job&&(!isReeflatId(job.fileId)||job.fileId!==node.fileId||!isReeflatId(job.fileRequest)||!Number.isSafeInteger(job.baseRevision))))rejectOperation('invalid_argument');
 if(!job){edits=await referenceEdits(node,paths,links,before,targets);if(!edits.length)return false;job={fileId:node.fileId,fileRequest:await newId(),baseRevision:node.revision};await saveData(jobPath,{job},{scope:'device',requestId:await newId()});}
 const finish=async()=>{await loadData(jobPath,{scope:'device'});await saveData(jobPath,{job:null},{scope:'device',requestId:await newId()});};
 let state;try{state=await fileWriteState(job.fileRequest);}catch(error){if(error?.code!=='not_found')throw error;}
 if(state?.status==='unknown'&&!state.fileId)state=undefined;
 if(!state){
  if(node.revision!==job.baseRevision){await finish();return true;}edits??=await referenceEdits(node,paths,links,before,targets);if(!edits.length){await finish();return true;}
  const selected=[];let bytes=0;for(const edit of edits){const size=utf8Length(JSON.stringify(edit));if(bytes+size>6000)break;selected.push(edit);bytes+=size;}if(!selected.length)rejectOperation('body_too_large');
  state=await prepareTextFileEdits({fileId:node.fileId,requestId:job.fileRequest,expectedRevision:job.baseRevision,edits:selected});
 }
 let outcome=state;if(state.status==='uploading'){if(!state.ready)rejectOperation('conflict');outcome=await commitFileWrite({requestId:job.fileRequest,revision:state.revision});}
 if(outcome.status!=='committed')rejectOperation('plugin_outcome_unknown');await materializeFile(node.fileId,{revision:Math.max(node.revision,outcome.revision),path:paths.get(node.fileId)});await finish();return true;
}
