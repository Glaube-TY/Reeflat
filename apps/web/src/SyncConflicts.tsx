import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useRef,useState} from 'react';
import {newReeflatId,OperationError} from '@reeflat/contracts';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {TextMergeReview} from '../../../packages/markdown/src/MergeReview';
import {SettingsGroup} from './SettingsGroup';
import {nativeInvoke,type PluginRow} from './native';
import type {ConflictResolution,ConflictResolverOptions} from '../../../sdk/plugin/index.js';

interface ConflictAdapter {title(source:string,complete:boolean,id:string):string|undefined;validate(source:string,id:string):void}
const adapters=new Map(Object.entries(import.meta.glob<ConflictAdapter>(
 '../../../plugins/*/src/conflicts.ts',{import:'default'},
)).map(([path,load])=>[path.split('/plugins/')[1].split('/')[0],load]));

interface Version {transactionId:string;versionId:string;deviceId:string;local:boolean;revision:number;size:number;deleted:boolean}
export interface SyncConflict {fingerprint:string;fileId:string;moduleKey:string;name:string;versions:Version[]}
export interface ViewConflictPrompt {context:string;surfaceId:string;moduleKey:string;language:'zh'|'en';target:ConflictResolverOptions;items:SyncConflict[]}
interface Request {context:string;surfaceId?:string;requestId:string;fileId:string;conflictFingerprint:string;transactionId:string}
interface Outcome {status:'confirmed'|'unknown'|'rejected'|'not-found';requestId:string;published:boolean}
interface Chunk {contentBase64:string;fileId:string;offset:number;nextOffset:number|null;size:number}
const maximumDocumentBytes=4*1024*1024;
export function SyncConflicts({context,locale,active,records,surfaceId,moduleKey,target,initialItems,onAction}:{records?:readonly PluginRow[];context:string;locale:'zh'|'en';active:boolean;surfaceId?:string;moduleKey?:string;target?:ConflictResolverOptions;initialItems?:SyncConflict[];onAction?:(result:ConflictResolution)=>void}){
 const [items,setItems]=useState<SyncConflict[]>(initialItems??[]),[error,setError]=useState(false),[revision,setRevision]=useState(0),zh=locale==='zh';
 useEffect(()=>{
  if(!active||initialItems&&revision===0)return;
  let current=true;
  const scope=surfaceId?{surfaceId,target}:undefined;
  void nativeInvoke<{items:SyncConflict[]}>('platform.sync.conflicts.list',{context,...scope})
   .then(value=>{if(current){setItems(value.items);setError(false);}}).catch(()=>{if(current)setError(true);});
  return()=>{current=false;};
 },[context,active,revision,surfaceId,target,initialItems]);
 const conflicts=moduleKey?items.filter(item=>item.moduleKey===moduleKey):items;

 if(onAction&&!conflicts.length&&!error)return <><p>{translate(zh,'sync.dataChangedDraftKept')}</p><button type="button" data-rf-variant="text" onClick={()=>onAction({resolved:false,action:'reload'})}>{translate(zh,'sync.reloadLatestData')}</button></>;
 const rows=<>
  {error&&<div data-rf-part="setting-row" data-rf-layout="settings-link"><p role="alert">{translate(zh,'sync.couldNotReadConflictVersions')}</p><button type="button" data-rf-variant="text" onClick={()=>setRevision(value=>value+1)}>{translate(zh,'sync.retry')}</button></div>}
  {!error&&!conflicts.length&&<div data-rf-part="setting-row"><span>{translate(zh,'sync.noConflicts')}</span></div>}
  {conflicts.map(item=><FileRecovery key={item.fingerprint}
   loadAdapter={surfaceId||records?.some(row=>row.key===item.moduleKey&&row.trustedBuiltin&&row.registered&&row.enabled)?adapters.get(item.moduleKey):undefined} active={active} context={context} surfaceId={surfaceId} locale={locale} item={item} onRecovered={()=>{setRevision(value=>value+1);onAction?.({resolved:true,action:'resolved'});}}/>)}
 </>;
 return onAction?<section data-rf-sync-controls aria-label={translate(zh,'sync.syncConflicts')}>{rows}</section>:<SettingsGroup title={translate(zh,'sync.syncConflicts')}>{rows}</SettingsGroup>;
}
function FileRecovery({active,context,surfaceId,locale,item,loadAdapter,onRecovered}:{loadAdapter?:()=>Promise<ConflictAdapter>;active:boolean;context:string;surfaceId?:string;locale:'zh'|'en';item:SyncConflict;onRecovered:()=>void}){
 const current=item.versions.find(version=>version.local);
 const alternatives=item.versions.filter(version=>!version.local);
 const zh=locale==='zh',control=useRef<DialogControl|null>(null),pending=useRef<Request|undefined>(undefined);
 const working=useRef(false),generation=useRef(0),draftChanged=useRef(false);
 const [selected,setSelected]=useState(alternatives[0]?.transactionId??''),[comparison,setComparison]=useState<{base:string;local:string;remote:string;adapter?:ConflictAdapter}>();
 const [busy,setBusy]=useState(false),[unconfirmed,setUnconfirmed]=useState(false),[error,setError]=useState('');
 useEffect(()=>()=>{generation.current++;},[]);

 const managedName=item.name===item.fileId||item.name.startsWith(item.fileId+'.');
 const [displayName,setDisplayName]=useState('');
 const row=useRef<HTMLDivElement>(null);
 const name=displayName||(managedName?translate(zh,'sync.untitledFile'):item.name);
 useEffect(()=>{
  if(!active||!managedName||!loadAdapter||displayName||!row.current)return;
  const version=item.versions.find(version=>!version.deleted);
  if(!version)return;
  let visible=true;
  const observer=new IntersectionObserver(([entry])=>{
   if(!entry.isIntersecting)return;
   observer.disconnect();
   void Promise.all([loadAdapter(),nativeInvoke<Chunk>('platform.sync.conflicts.version',{context,surfaceId,fingerprint:item.fingerprint,transactionId:version.transactionId,offset:0})])
    .then(([adapter,chunk])=>{
     if(!visible||chunk.fileId!==item.fileId)return;
     const source=new TextDecoder().decode(Uint8Array.from(atob(chunk.contentBase64),value=>value.charCodeAt(0)));
     const title=adapter.title(source,chunk.nextOffset===null,item.fileId);
     if(title)setDisplayName(title);
    }).catch(()=>{});
  });
  observer.observe(row.current);
  return()=>{visible=false;observer.disconnect();};
 },[active,managedName,item,context,surfaceId,displayName,loadAdapter]);
 const readVersion=async(transactionId:string,own:number)=>{
  let offset=0,source='';
  const decoder=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true});
  for(let index=0;index<513;index++){
   if(own!==generation.current)throw Error('cancelled');
   const chunk=await nativeInvoke<Chunk>('platform.sync.conflicts.version',{context,surfaceId,fingerprint:item.fingerprint,...(transactionId?{transactionId}:{}),offset});
   const bytes=Uint8Array.from(atob(chunk.contentBase64),value=>value.charCodeAt(0));
   if(chunk.fileId!==item.fileId||chunk.offset!==offset||chunk.size>maximumDocumentBytes||offset+bytes.length>chunk.size||bytes.length>8192)throw Error('invalid_version_chunk');
   source+=decoder.decode(bytes,{stream:chunk.nextOffset!==null});
   if(chunk.nextOffset===null){
    if(offset+bytes.length!==chunk.size)throw Error('invalid_version_size');
    return source;
   }
   if(chunk.nextOffset!==offset+bytes.length||chunk.nextOffset<=offset)throw Error('invalid_version_offset');
   offset=chunk.nextOffset;
  }
  throw Error('invalid_version_length');
 };
 const review=async(transactionId:string)=>{
  if(!current||!transactionId||working.current||pending.current||draftChanged.current)return;
  const own=++generation.current;
  setSelected(transactionId);setBusy(true);setError('');setComparison(undefined);
  try{
   const candidate=alternatives.find(version=>version.transactionId===transactionId);
   const [base,local,remote,adapter]=await Promise.all([
    readVersion('',own).catch(cause=>{if(cause instanceof OperationError&&cause.code==='not_found')return '';throw cause;}),
    current.deleted?Promise.resolve(''):readVersion(current.transactionId,own),
    candidate?.deleted?Promise.resolve(''):readVersion(transactionId,own),
    loadAdapter?.().catch(()=>undefined),
   ]);
   if(own===generation.current)setComparison({base,local,remote,adapter});
  }catch{if(own===generation.current)setError('read');}
  finally{if(own===generation.current)setBusy(false);}
 };
 const resolve=async(transactionId:string,source?:string)=>{
  if(working.current||!transactionId||(!comparison&&!pending.current))return;
  let sourceBase64:string|undefined;
  if(source!==undefined){
   const bytes=new TextEncoder().encode(source);
   if(bytes.length>maximumDocumentBytes)throw Error(translate(zh,'sync.mergedDraftTooLarge'));
   try{if(!comparison?.adapter||!loadAdapter)throw Error('missing_adapter');comparison.adapter.validate(source,item.fileId);}catch{throw Error(translate(zh,'sync.mergedDraftInvalid'));}
   let encoded='';
   for(let offset=0;offset<bytes.length;offset+=8192)encoded+=String.fromCharCode(...bytes.subarray(offset,offset+8192));
   sourceBase64=btoa(encoded);
  }
  working.current=true;setBusy(true);setError('');
  const original=pending.current;
  const request=original??{context,surfaceId,requestId:newReeflatId(),fileId:item.fileId,conflictFingerprint:item.fingerprint,transactionId};
  pending.current=request;setUnconfirmed(true);
  try{
   const operation=original?'outcome':'resolve';
   const outcome=await nativeInvoke<Outcome>('platform.sync.conflicts.'+operation,{...request,...(sourceBase64!==undefined?{sourceBase64}:{})});
   if(outcome.requestId!==request.requestId)throw Error('resolution_request_changed');
   if(outcome.status==='confirmed'&&outcome.published){
    pending.current=undefined;draftChanged.current=false;working.current=false;setUnconfirmed(false);
    control.current?.close();onRecovered();
   }else if(outcome.status==='rejected'){
    pending.current=undefined;setUnconfirmed(false);setError('conflict');
   }else setError('unknown');
  }catch(cause){
   const code=cause instanceof OperationError?cause.code:'unknown';
   if(!original&&['conflict','forbidden','invalid_argument','body_too_large'].includes(code)){
    pending.current=undefined;setUnconfirmed(false);setError(code);
   }else setError('unknown');
  }finally{working.current=false;setBusy(false);}
 };
 return <div ref={row} data-rf-part="setting-row" data-rf-layout="settings-link">
  <span data-rf-part="setting-path">{name}</span>
  <DialogTrigger control={control} label={translate(zh,'sync.recoverConflict',[name])} variant="text"
   options={{width:740,beforeClose:()=>!working.current&&!pending.current}}
   onActivate={()=>{if(!comparison)void review(selected);}}
   content={<section data-rf-part="settings-editor" data-rf-settings-editor data-rf-sync-controls>
    <h3>{name}</h3>
    {alternatives.length>1&&<label>{translate(zh,'sync.versionToRecover')}
     <select value={selected} disabled={busy||unconfirmed||draftChanged.current} onChange={event=>void review(event.target.value)}>
      {alternatives.map((version,index)=><option key={version.transactionId} value={version.transactionId}>{translate(zh,'sync.otherDevice')} {index+1} · {translate(zh,'sync.revision')} {version.revision}</option>)}
     </select>
    </label>}
    {comparison&&current&&<TextMergeReview key={selected} {...comparison} locale={locale} sides={{local:translate(zh,'sync.currentVersion'),remote:translate(zh,'sync.incomingVersion')}} canApply={!!loadAdapter&&!!comparison.adapter&&!busy&&!unconfirmed&&error!=='conflict'}
     onDraftChange={()=>{draftChanged.current=true;}} onApply={source=>resolve(selected,source)}>
     <div data-rf-part="merge-actions">
      <button type="button" data-rf-variant="text" disabled={busy||unconfirmed||error==='conflict'} onClick={()=>void resolve(current.transactionId)}>{translate(zh,'sync.keepCurrentVersion')}</button>
      <button type="button" data-rf-variant="text" disabled={busy||unconfirmed||alternatives.find(version=>version.transactionId===selected)?.deleted||error==='conflict'} onClick={()=>void resolve(selected)}>{translate(zh,'sync.keepOtherVersion')}</button>
     </div>
    </TextMergeReview>}
    {busy&&!comparison&&<p role="status">{translate(zh,'sync.loading')}</p>}
    {error&&<p role="status">{translate(zh,error==='read'?'sync.couldNotReadThisVersionSelectItAgain':error==='unknown'?'sync.recoveryIsUnconfirmedCheckTheOriginalRequest':error==='conflict'?'sync.theConflictChangedRefreshTheVersions':'sync.thisVersionCannotBeRecovered')}</p>}
    {unconfirmed&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void resolve(pending.current?.transactionId??selected)}>{translate(zh,'sync.checkRecoveryResult')}</button>}
    {error==='read'&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void review(selected)}>{translate(zh,'sync.retry')}</button>}
   </section>}>
   {translate(zh,'sync.reviewVersions')}
  </DialogTrigger>
 </div>;
}
