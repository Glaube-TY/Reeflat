import {sha256} from '@noble/hashes/sha2';
import {newReeflatId} from '@reeflat/contracts';
export interface Asset {assetId:string;metadataId:string;name:string;hash:string;mime:string;extension:string;size:number;width:number;height:number;revision:number;status?:'ready'|'pending'}
export interface ResolvedReference {kind:'note'|'asset';id:string;title:string;revision:number;href:string;markdown:string;mime?:string;wiki?:string;assetId?:string;size?:number;hash?:string}
export interface ImportIdentity {assetId:string;metadataId:string;requestId:string;metadataRequestId:string}
export class AssetImportError extends Error {constructor(readonly file:File,readonly identity:ImportIdentity,readonly cause:unknown){super('Import unconfirmed');}}
type Call=<T>(operation:string,input:unknown)=>Promise<T>;
const hash=async(bytes:Uint8Array)=>Array.from(globalThis.crypto?.subtle?new Uint8Array(await crypto.subtle.digest('SHA-256',bytes as Uint8Array<ArrayBuffer>)):sha256(bytes),value=>value.toString(16).padStart(2,'0')).join('');
const base64=(bytes:Uint8Array)=>btoa(String.fromCharCode(...bytes));
export function assetDataURL(bytes:Uint8Array,mime:string){const parts:string[]=[];for(let offset=0;offset<bytes.length;offset+=8192)parts.push(String.fromCharCode(...bytes.subarray(offset,offset+8192)));return 'data:'+mime+';base64,'+btoa(parts.join(''));}
export type AssetRuntime={allocateId:()=>Promise<string>;sha256?:(bytes:Uint8Array)=>Promise<string>};
export function createAssetClient(call:Call,runtime?:AssetRuntime){
 const allocateId=runtime?.allocateId??newReeflatId,digestBytes=runtime?.sha256??hash;
 async function resolveReference(fileId:string,input:{kind?:'note'|'asset';targetId?:string;href?:string;reference?:string;wiki?:string},signal?:AbortSignal){
  let continuation:string|undefined,completed=-1;
  for(let step=0;step<=4096;step++){
   signal?.throwIfAborted();
   const value=await call<ResolvedReference&{loading?:{cursor:string;completed:number}}>('resolve-reference',{fileId,...input,...(continuation?{continuation}:{})});
   signal?.throwIfAborted();
   if(!value.loading)return value;
   if(typeof value.loading.cursor!=='string'||value.loading.cursor.length>4096||!Number.isSafeInteger(value.loading.completed)||value.loading.completed<=completed||value.loading.completed>4096)throw Error('Invalid reference progress');
   continuation=value.loading.cursor;completed=value.loading.completed;
  }
  throw Error('Reference scan limit');
 }
 async function assetList(query='',cursor?:string){const page=await call<{items:Asset[];nextCursor:string|null}>('asset-list',{query,...(cursor?{cursor}:{})});if(!Array.isArray(page.items)||page.items.length>5||page.items.some(asset=>!asset.assetId||!Number.isInteger(asset.size)||asset.size<1||asset.size>1048576||!['ready','pending'].includes(asset.status??''))||page.nextCursor!==null&&typeof page.nextCursor!=='string')throw Error('Invalid asset page');return page;}
 async function readAsset(assetId:string,revision?:number){let bytes:Uint8Array|undefined,first:{size:number;revision:number;contentHash:string;mime:string}|undefined,offset=0;
  for(let step=0;step<129;step++){const part=await call<{fileId:string;size:number;revision:number;contentHash:string;mime:string;offset:number;contentBase64:string;nextOffset:number|null}>('asset-read',{assetId,offset,...(revision===undefined?{}:{revision})});first??=part;revision??=part.revision;
   if(part.fileId!==assetId||part.revision!==revision||part.contentHash!==first.contentHash||part.size!==first.size||part.offset!==offset||part.size<1||part.size>1048576||typeof part.contentBase64!=='string'||part.contentBase64.length>10924)throw Error('Invalid resource range');
   bytes??=new Uint8Array(part.size);const chunk=Uint8Array.from(atob(part.contentBase64),value=>value.charCodeAt(0));if(chunk.length>8192||offset+chunk.length>bytes.length)throw Error('Invalid resource range');bytes.set(chunk,offset);
   if(part.nextOffset===null){if(offset+chunk.length!==bytes.length||await digestBytes(bytes)!==first.contentHash)throw Error('Invalid resource hash');return {bytes,mime:first.mime,revision};}
   if(part.nextOffset!==offset+chunk.length||part.nextOffset<=offset)throw Error('Invalid resource progress');offset=part.nextOffset;
  }throw Error('Resource limit');
 }
 async function importAsset(file:File,original?:ImportIdentity):Promise<Asset>{
  const identity=original??{assetId:await allocateId(),metadataId:await allocateId(),requestId:await allocateId(),metadataRequestId:await allocateId()};
  try{if(file.size<1||file.size>1048576)throw Error('asset_size');const bytes=new Uint8Array(await file.arrayBuffer()),digest=await digestBytes(bytes),extension=file.name.split('.').length>1?file.name.split('.').at(-1)!.toLowerCase():'bin';
   const begin=await call<{status:'reused'|'uploading';asset:Asset;progress?:{status:string;fileId:string;requestId:string;revision:number;totalBytes:number;receivedBytes:number;ready:boolean}}>('asset-begin',{...identity,hash:digest,name:file.name.slice(0,512),extension,totalBytes:bytes.length});
   if(begin.status==='reused'){if(begin.asset.hash!==digest)throw Error('Resource hash mismatch');return begin.asset;}
   let progress=begin.progress;if(!progress||progress.fileId!==begin.asset.assetId||progress.totalBytes!==file.size||!Number.isSafeInteger(progress.receivedBytes)||progress.receivedBytes<0||progress.receivedBytes>file.size)throw Error('Invalid import progress');
   identity.assetId=progress.fileId;identity.metadataId=begin.asset.metadataId;identity.requestId=progress.requestId;
   if(progress.status!=='uploading'&&progress.status!=='committed')throw Error('Import unconfirmed');
   while(progress.status==='uploading'&&!progress.ready){const before:NonNullable<typeof begin.progress>=progress,piece=bytes.subarray(before.receivedBytes,before.receivedBytes+8192);progress=await call<NonNullable<typeof begin.progress>>('asset-append',{assetId:identity.assetId,hash:digest,requestId:identity.requestId,revision:before.revision,offset:before.receivedBytes,contentBase64:base64(piece)});if(progress.fileId!==identity.assetId||progress.requestId!==identity.requestId||progress.revision!==before.revision+1||progress.receivedBytes!==before.receivedBytes+piece.length||progress.totalBytes!==file.size)throw Error('Invalid import receipt');}
   const result=await call<{status:string;asset:Asset}>('asset-commit',{assetId:identity.assetId,hash:digest,requestId:identity.requestId,revision:progress.revision});if(result.status!=='ready'||result.asset.hash!==digest)throw Error('Import unconfirmed');return result.asset;
  }catch(error){throw new AssetImportError(file,identity,error);}
 }
 return {assetList,readAsset,importAsset,resolveReference,openAsset:(assetId:string,revision:number)=>call<null>('asset-open',{assetId,revision}),assetState:(assetId:string,hash:string)=>call<{status:string;requestId:string;revision:number;ready?:boolean}>('asset-state',{assetId,hash}),commitAsset:(assetId:string,hash:string,requestId:string,revision:number)=>call<{status:string;asset:Asset}>('asset-commit',{assetId,hash,requestId,revision})};
}
