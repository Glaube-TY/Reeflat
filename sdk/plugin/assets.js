import {openFile,fileOpenOutcome,rejectOperation,beginFileWrite,appendFileWrite,fileWriteState,readFileWriteChunk,commitFileWrite,readFileChunk,readTextFile,writeTextFile,materializeFile,listFiles,loadData} from '@reeflat/plugin';
import {referenceTitle} from '../../packages/markdown/src/reference-title.ts';
export function createAssetService(metadataMime){
const maximum=1048576,imageMimes={png:'image/png',jpg:'image/jpeg',jpeg:'image/jpeg',gif:'image/gif',webp:'image/webp'};
const assetMetadataPath=hash=>'metadata/assets/'+hash.slice(0,2)+'/'+hash+'.json';
const assetPath=asset=>(asset.mime.startsWith('image/')?'images':'attachments')+'/'+asset.hash.slice(0,2)+'/'+asset.assetId+'.'+asset.extension;
const assetValues=asset=>({assetId:asset.assetId,metadataId:asset.metadataId,name:asset.name,hash:asset.hash,mime:asset.mime,extension:asset.extension,size:asset.size,width:asset.width,height:asset.height});
const assetCache=new Map();
function assetLength(value){return typeof value==='string'?/^[1-9][0-9]{0,18}$/.test(value)&&(value.length<19||value<='9223372036854775807'):Number.isSafeInteger(value)&&value>0&&value<=maximum;}
function validAsset(asset){return !!asset&&referenceTitle('rf-asset:'+asset.assetId)&&referenceTitle('rf-asset:'+asset.metadataId)&&referenceTitle('rf-asset:'+asset.importRequest)&&typeof asset.name==='string'&&asset.name.length>0&&asset.name.length<=512&&/^[0-9a-f]{64}$/.test(asset.hash)&&/^[a-z0-9]{1,16}$/.test(asset.extension)&&asset.mime===(imageMimes[asset.extension]??'application/octet-stream')&&assetLength(asset.size)&&Number.isInteger(asset.width)&&Number.isInteger(asset.height)&&asset.width>=0&&asset.height>=0&&asset.width<=32768&&asset.height<=32768;}
async function assetByHash(hash){if(!/^[0-9a-f]{64}$/.test(hash))rejectOperation('invalid_argument');const value=await loadData(assetMetadataPath(hash));if(value===null)return null;if(!validAsset(value)||value.hash!==hash)rejectOperation('invalid_argument');if(assetCache.size>=512)assetCache.delete(assetCache.keys().next().value);assetCache.set(value.assetId,value);return value;}
async function assetRecord(id,hash){let value=hash?await assetByHash(hash):assetCache.get(id);if(!value&&!hash){const file=await readFileChunk(id,{offset:0,attachment:'head'});value=await assetByHash(file.contentHash);}if(!value||value.assetId!==id)rejectOperation('not_found');return value;}
function checkAssetFile(asset,file){if(file.fileId!==asset.assetId||file.contentHash!==asset.hash||String(file.size)!==String(asset.size)||file.fileExtension!==asset.extension||file.mime!==asset.mime||file.deleted)rejectOperation('conflict');}
async function currentAsset(asset,reuseTicket){const file=await readFileChunk(asset.assetId,{offset:0,attachment:'head',...(reuseTicket?{reuseTicket}:{})});checkAssetFile(asset,file);return {...assetValues(asset),revision:file.revision,localOnly:file.localOnly===true};}
function signature(base64){const alphabet='ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/',bytes=[];let value=0,bits=0;for(const char of base64.slice(0,48)){if(char==='=')break;const digit=alphabet.indexOf(char);if(digit<0)rejectOperation('invalid_argument');value=(value<<6)|digit;bits+=6;if(bits>=8){bits-=8;bytes.push((value>>bits)&255);}}return bytes;}
function imageSignature(mime,bytes){return mime==='image/png'?bytes.slice(0,8).join(',')==='137,80,78,71,13,10,26,10':mime==='image/jpeg'?bytes[0]===255&&bytes[1]===216&&bytes[2]===255:mime==='image/gif'?String.fromCharCode(...bytes.slice(0,6)).match(/^GIF8[79]a$/):mime==='image/webp'?String.fromCharCode(...bytes.slice(0,4))==='RIFF'&&String.fromCharCode(...bytes.slice(8,12))==='WEBP':true;}
function registerAssets(register){
 register('asset-begin',async input=>{
  const {assetId,requestId,metadataId,metadataRequestId,hash,name,ticket}=input,totalBytes=ticket?input.length:input.totalBytes,extension=input.extension.toLowerCase();
  if(!/^[0-9a-f]{64}$/.test(hash)||typeof name!=='string'||!name.trim()||name.length>512||/[\\/\u0000-\u001f]/.test(name)||!/^[a-z0-9]{1,16}$/.test(extension)||!assetLength(totalBytes)||!!ticket!==(typeof totalBytes==='string'))rejectOperation('invalid_argument');
  let asset=await assetByHash(hash);
  if(asset){let ready;try{ready=await currentAsset(asset,ticket);}catch(error){if(error?.code!=='not_found')throw error;}if(ready){if(!ticket)await materializeFile(asset.assetId,{revision:ready.revision,path:assetPath(asset)});return {status:'reused',asset:ready};}}
  else {
   asset={assetId,metadataId,name,hash,mime:imageMimes[extension]??'application/octet-stream',extension,size:totalBytes,width:input.width??0,height:input.height??0,importRequest:requestId};if(!validAsset(asset))rejectOperation('invalid_argument');
   if(ticket){
    const result=await beginFileWrite({fileId:assetId,requestId,expectedRevision:0,totalBytes,path:assetPath(asset),fileExtension:extension,mime:asset.mime,attachment:{ticket,name,hash,metadataId,metadataRequestId}});
    if(result.status!=='committed')rejectOperation('plugin_outcome_unknown');
    checkAssetFile(asset,result);
    return {status:'reused',asset:{...assetValues(asset),revision:result.revision,localOnly:result.localOnly===true}};
   }
   const previous=await writeTextFile({fileId:metadataId,requestId:metadataRequestId,expectedRevision:0,path:assetMetadataPath(hash),fileExtension:'json',mime:metadataMime,text:JSON.stringify(asset)});if(previous.status!=='committed')rejectOperation('plugin_outcome_unknown');
   await materializeFile(metadataId,{revision:previous.revision,path:assetMetadataPath(hash)});asset=await assetByHash(hash);if(!asset)rejectOperation('plugin_outcome_unknown');
  }
  if(ticket)rejectOperation('conflict');
  const progress=await beginFileWrite({fileId:asset.assetId,requestId:asset.importRequest,expectedRevision:0,totalBytes:asset.size,path:assetPath(asset),fileExtension:asset.extension,mime:asset.mime});return {status:'uploading',asset:assetValues(asset),progress};
 });
 register('asset-append',async input=>{const asset=await assetRecord(input.assetId,input.hash);if(asset.importRequest!==input.requestId)rejectOperation('conflict');return appendFileWrite({requestId:input.requestId,revision:input.revision,offset:input.offset,contentBase64:input.contentBase64});});
 register('asset-state',async({assetId,hash,requestId})=>{const asset=await assetRecord(assetId,hash);if(requestId!==undefined&&asset.importRequest!==requestId)rejectOperation('conflict');return fileWriteState(asset.importRequest);});
 register('asset-commit',async({assetId,hash,requestId,revision})=>{
  const asset=await assetRecord(assetId,hash);if(asset.importRequest!==requestId)rejectOperation('conflict');const state=await fileWriteState(requestId);let outcome=state;
  if(state.status==='uploading'){if(!state.ready||state.revision!==revision||state.totalBytes!==asset.size)rejectOperation('conflict');const first=await readFileWriteChunk(requestId,{revision,offset:0});if(first.contentHash!==asset.hash||!imageSignature(asset.mime,signature(first.contentBase64)))rejectOperation('invalid_argument');outcome=await commitFileWrite({requestId,revision});}
  if(outcome.status!=='committed')rejectOperation('plugin_outcome_unknown');checkAssetFile(asset,outcome);await materializeFile(assetId,{revision:outcome.revision,path:assetPath(asset)});return {status:'ready',asset:{...assetValues(asset),revision:outcome.revision}};
 });
 register('asset-open',async({assetId,revision})=>{const asset=await assetRecord(assetId),file=await readFileChunk(assetId,{revision,offset:0,attachment:'head'});checkAssetFile(asset,file);return openFile(assetId,{revision:file.revision,name:asset.name});});
 register('asset-open-outcome',({requestId})=>fileOpenOutcome(requestId));
 register('asset-read',async({assetId,revision,offset=0,attachment})=>{const asset=await assetRecord(assetId),file=await readFileChunk(assetId,{revision,offset,...(attachment?{attachment}:{})});checkAssetFile(asset,file);return file;});
 register('asset-list',async({cursor,query=''})=>{
  if(typeof query!=='string'||query.length>256)rejectOperation('invalid_argument');let source;
  if(cursor){let value;try{value=JSON.parse(cursor);}catch{rejectOperation('invalid_argument');}if(value.query!==query||Object.keys(value).length!==2||typeof value.source!=='string')rejectOperation('conflict');source=value.source;}
  const items=[];let next=source;
  for(let step=0;step<4;step++){const page=await listFiles({limit:5,pathPrefix:'metadata/assets',...(next?{cursor:next}:{})});next=page.nextCursor;
   for(const file of page.items){if(file.mime!==metadataMime||!file.path.startsWith('metadata/assets/'))continue;const asset=JSON.parse((await readTextFile(file.fileId,{revision:file.revision})).text);if(!validAsset(asset)||file.path!==assetMetadataPath(asset.hash)||file.fileId!==asset.metadataId)rejectOperation('invalid_argument');if(!asset.name.toLowerCase().includes(query.toLowerCase()))continue;try{items.push({status:'ready',...await currentAsset(asset)});}catch(error){if(error?.code!=='not_found')throw error;items.push({status:'pending',...assetValues(asset)});}}
   if(items.length||!next)break;
  }
  return {items,nextCursor:next?JSON.stringify({query,source:next}):null};
 });
}
return {registerAssets,assetRecord,currentAsset,assetPath};
}
