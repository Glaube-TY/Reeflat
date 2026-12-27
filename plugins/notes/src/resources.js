import {openFile,newId,rejectOperation,beginFileWrite,appendFileWrite,fileWriteState,readFileWriteChunk,commitFileWrite,readFileChunk,readTextFile,writeTextFile,materializeFile,prepareTextFileEdits,listFiles,loadData,saveData,pendingScopedData,reconcileScopedData,cancelScopedData,forgetScopedData} from '@reeflat/plugin';
import {referenceTitle,referenceMarkdown,relativeReference,resolveRelative,markdownReferences} from '../../../packages/markdown/src/references.ts';
import {notePaths,titleKey} from './paths.ts';
import {isReeflatId} from '../../../packages/contracts/src/index.ts';
import {resolveWiki,wikiTarget,wikiMarkdown,validWikiTarget,rewrittenWikiTarget} from '../../../packages/markdown/src/wikilinks.ts';
import {parseNote,utf8Length} from './markdown.ts';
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
 if(tree.nodes.size>512)return;
 const paths=notePaths(tree.nodes),versions=[...tree.nodes].map(([id,note])=>[id,id===fileId?revision:note.revision]);
 await saveData(path,{job:{paths:[...paths],versions}},{scope:'device',requestId:await newId()});
}

export async function referenceLocation(input,tree){
 if(input.revision<2||!tree.nodes.has(input.fileId))return null;
 await reconcileRepairs();
 const path='reference-locations/'+input.fileId+'/'+input.revision+'.json',control=await loadData(path,{scope:'device'});
 if(control===null)return null;
 const job=control?.job;if(!control||!Object.hasOwn(control,'job')||job!==null&&(!job||!Array.isArray(job.paths)||!Array.isArray(job.versions)||job.paths.length>512||job.versions.length!==job.paths.length||job.paths.some(row=>!Array.isArray(row)||row.length!==2||!isReeflatId(row[0])||typeof row[1]!=='string'||!row[1].startsWith('docs/'))||job.versions.some(row=>!Array.isArray(row)||row.length!==2||!isReeflatId(row[0])||!Number.isSafeInteger(row[1])||row[1]<1)))rejectOperation('invalid_argument');
 if(job===null)return null;const paths=new Map(job.paths),versions=new Map(job.versions);if(paths.size!==job.paths.length||versions.size!==paths.size||[...paths.keys()].some(id=>!versions.has(id)))rejectOperation('invalid_argument');
 return {paths,versions,finish:async()=>{await loadData(path,{scope:'device'});await saveData(path,{job:null},{scope:'device',requestId:await newId()});}};
}

const referenceCache=new Map();let referenceCacheUnits=0;
async function referenceEdits(node,paths,readSource,before){
 let cached=referenceCache.get(node.fileId);if(cached?.revision!==node.revision){const source=await readSource(node.fileId,node.revision),note=parseNote(source,node.fileId);cached={revision:node.revision,bodyStart:note.bodyStart,refs:markdownReferences(note.body)};const size=cached.refs.reduce((sum,reference)=>sum+reference.href.length+64,0);if(referenceCache.has(node.fileId)){referenceCacheUnits-=referenceCache.get(node.fileId).units;referenceCache.delete(node.fileId);}if(size<=32768){while(referenceCache.size>=512||referenceCacheUnits+size>131072){const oldest=referenceCache.keys().next().value;referenceCacheUnits-=referenceCache.get(oldest).units;referenceCache.delete(oldest);}cached.units=size;referenceCache.set(node.fileId,cached);referenceCacheUnits+=size;}}
 const changes=[];
 for(const reference of cached.refs){
  let href;
  if(reference.kind==='note')href=rewrittenWikiTarget(node.fileId,reference.href,paths,before);
  else{
   let asset;
   try{asset=await assetRecord(reference.id);}
   catch(error){if(error?.code==='not_found')continue;throw error;}
   href=relativeReference(paths.get(node.fileId),assetPath(asset));
  }
  if(href&&href!==reference.href)changes.push({from:cached.bodyStart+reference.from,to:cached.bodyStart+reference.to,text:href});
 }
 if(!changes.length)return [];const source=await readSource(node.fileId,node.revision);return changes.map(edit=>({start:utf8Length(source.slice(0,edit.from)),end:utf8Length(source.slice(0,edit.to)),text:edit.text}));
}

export async function repairReferenceFile(node,paths,readSource,before){
 await reconcileRepairs();const jobPath='reference-rewrites/'+node.fileId+'.json';let control=await loadData(jobPath,{scope:'device'}),job=control?.job,edits;
 if(control!==null&&(!control||!Object.hasOwn(control,'job')||job&&(!isReeflatId(job.fileId)||job.fileId!==node.fileId||!isReeflatId(job.fileRequest)||!Number.isSafeInteger(job.baseRevision))))rejectOperation('invalid_argument');
 if(!job){edits=await referenceEdits(node,paths,readSource,before);if(!edits.length)return false;job={fileId:node.fileId,fileRequest:await newId(),baseRevision:node.revision};await saveData(jobPath,{job},{scope:'device',requestId:await newId()});}
 const finish=async()=>{await loadData(jobPath,{scope:'device'});await saveData(jobPath,{job:null},{scope:'device',requestId:await newId()});};
 let state;try{state=await fileWriteState(job.fileRequest);}catch(error){if(error?.code!=='not_found')throw error;}
 if(state?.status==='unknown'&&!state.fileId)state=undefined;
 if(!state){
  if(node.revision!==job.baseRevision){await finish();return true;}edits??=await referenceEdits(node,paths,readSource,before);if(!edits.length){await finish();return true;}
  const selected=[];let bytes=0;for(const edit of edits){const size=utf8Length(JSON.stringify(edit));if(bytes+size>6000)break;selected.push(edit);bytes+=size;}if(!selected.length)rejectOperation('body_too_large');
  state=await prepareTextFileEdits({fileId:node.fileId,requestId:job.fileRequest,expectedRevision:job.baseRevision,edits:selected});
 }
 let outcome=state;if(state.status==='uploading'){if(!state.ready)rejectOperation('conflict');outcome=await commitFileWrite({requestId:job.fileRequest,revision:state.revision});}
 if(outcome.status!=='committed')rejectOperation('plugin_outcome_unknown');await materializeFile(node.fileId,{revision:Math.max(node.revision,outcome.revision),path:paths.get(node.fileId)});await finish();return true;
}
