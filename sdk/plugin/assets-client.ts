import {newReeflatId} from '@reeflat/contracts';
export interface Asset {localOnly?:boolean;assetId:string;metadataId:string;name:string;hash:string;mime:string;extension:string;size:string|number;width:number;height:number;revision:number;status?:'ready'|'pending'}
export interface ResolvedReference {localOnly?:boolean;kind:'note'|'asset';id:string;title:string;revision:number;href:string;markdown:string;mime?:string;wiki?:string;assetId?:string;size?:number|string;hash?:string}
export interface ImportIdentity {assetId:string;metadataId:string;requestId:string;metadataRequestId:string}
export class AssetImportError extends Error {constructor(readonly file:ImportFile,readonly identity:ImportIdentity,readonly cause:unknown){super('Import unconfirmed');}}
type Call=<T>(operation:string,input:unknown)=>Promise<T>;
export function assetDataURL(bytes:Uint8Array,mime:string){const parts:string[]=[];for(let offset=0;offset<bytes.length;offset+=8192)parts.push(String.fromCharCode(...bytes.subarray(offset,offset+8192)));return 'data:'+mime+';base64,'+btoa(parts.join(''));}
export interface AttachmentSelection {ticket:string;hash:string;size:string;name:string}
export type ImportFile=File|AttachmentSelection;
export type AssetRuntime={preview?:(ticket:string,image:boolean)=>Promise<Uint8Array>;allocateId:()=>Promise<string>;paste?:(bytes:Uint8Array)=>Promise<Omit<AttachmentSelection,"name">>};
export function createAssetClient(call:Call,runtime?:AssetRuntime){
 const allocateId=runtime?.allocateId??newReeflatId;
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
 function validSize(size:number|string){
  return typeof size==="number"?Number.isSafeInteger(size)&&size>0:typeof size==="string"&&/^[1-9][0-9]{0,18}$/.test(size)&&(size.length<19||size<="9223372036854775807");
 }
 async function assetList(query='',cursor?:string){const page=await call<{items:Asset[];nextCursor:string|null}>('asset-list',{query,...(cursor?{cursor}:{})});if(!Array.isArray(page.items)||page.items.length>5||page.items.some(asset=>!asset.assetId||!validSize(asset.size)||!['ready','pending'].includes(asset.status??''))||page.nextCursor!==null&&typeof page.nextCursor!=='string')throw Error('Invalid asset page');return page;}
 async function exportAsset(assetId:string,revision?:number){
  const file=await call<{ticket:string;mime:string;revision:number;fileId:string}>('asset-read',{assetId,attachment:'export',...(revision===undefined?{}:{revision})});
  if(file.fileId!==assetId||!file.ticket||revision!==undefined&&revision!==file.revision)throw Error('Invalid attachment');
  return file;
 }
 async function readAsset(assetId:string,revision?:number){
  if(!runtime?.preview)throw Error("Preview unavailable");
  const file=await exportAsset(assetId,revision),image=file.mime.startsWith("image/");
  return {bytes:await runtime.preview(file.ticket,image),mime:image?"image/png":file.mime,revision:file.revision};
 }
 async function importAsset(file:ImportFile,original?:ImportIdentity):Promise<Asset>{
  const identity=original??{assetId:await allocateId(),metadataId:await allocateId(),requestId:await allocateId(),metadataRequestId:await allocateId()};
  try{
   if(!("ticket" in file)){
    if(!runtime?.paste||!Number.isSafeInteger(file.size)||file.size<=0||file.size>1048576)throw Error('Invalid clipboard resource');
    const bytes=new Uint8Array(await file.arrayBuffer());
    if(bytes.length!==file.size)throw Error("Invalid clipboard resource");
    const receipt=await runtime.paste(bytes);
    if(receipt.size!==String(file.size))throw Error("Invalid clipboard receipt");
    file={...receipt,name:file.name};
   }
   if(!file.ticket||!validSize(file.size))throw Error('Invalid attachment');
   const extension=file.name.match(/\.([a-z0-9]{1,16})$/i)?.[1].toLowerCase()??"bin";
   const result=await call<{status:string;asset:Asset}>('asset-begin',{...identity,ticket:file.ticket,hash:file.hash,name:file.name,extension,length:file.size});
   if(result.status!=='reused'||result.asset.hash!==file.hash||String(result.asset.size)!==file.size)throw Error('Import unconfirmed');
   return result.asset;
  }catch(error){throw new AssetImportError(file,identity,error);}
 }
 return {assetList,exportAsset,readAsset,importAsset,resolveReference,openAsset:(assetId:string,revision:number)=>call<null>('asset-open',{assetId,revision}),assetState:(assetId:string,hash:string)=>call<{status:string;requestId:string;revision:number;ready?:boolean}>('asset-state',{assetId,hash}),commitAsset:(assetId:string,hash:string,requestId:string,revision:number)=>call<{status:string;asset:Asset}>('asset-commit',{assetId,hash,requestId,revision})};
}
