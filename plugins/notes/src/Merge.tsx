import {translate} from '../i18n/messages.mts';
import {useEffect,useRef,useState} from 'react';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {newReeflatId,OperationError} from '@reeflat/contracts';
import type {FileConflictSelection} from '../../../sdk/plugin/index.js';
import {editNote} from './markdown';
import {sameValue} from '../../../sdk/plugin/sync.js';
import {TextMergeReview} from '../../../packages/markdown/src/MergeReview';
import {mergeNote} from './merge';
import {createNotesClient,type OpenNote} from './client';

type Api=ReturnType<typeof createNotesClient>;
type Comparison=Awaited<ReturnType<Api['compareEdit']>>;
const fieldNames={title:"notes.title",tags:"notes.tags",icon:"notes.icon",parentId:"notes.location"} as const;

export function NoteMerge({api,value,locale,onApply,onDraft,disabled}:{
 api:Api;value:OpenNote;locale:'zh'|'en';onApply:(value:OpenNote)=>void;onDraft:(value:OpenNote)=>void;disabled:boolean;
}){
 const zh=locale==='zh',[comparison,setComparison]=useState<Comparison|null>(null),[error,setError]=useState('');
 const [choices,setChoices]=useState<Record<string,'local'|'remote'>>({}),[paths,setPaths]=useState<Record<string,string>>({});
 const [stale,setStale]=useState<OpenNote|null>(null),[loading,setLoading]=useState(false),[generation,setGeneration]=useState(0),[applying,setApplying]=useState(false);
 const alive=useRef(true),resolution=useRef<FileConflictSelection|null>(null),checking=useRef(false);
 useEffect(()=>{alive.current=true;return()=>{alive.current=false;};},[]);
 async function compare(local:OpenNote){
  setLoading(true);setError('');
  try{
   const next=await api.compareEdit(local),names:Record<string,string>={};
   const locationConflict=!sameValue(next.base.fields.parentId,next.local.note.fields.parentId)&&!sameValue(next.base.fields.parentId,next.remote.note.fields.parentId)&&!sameValue(next.local.note.fields.parentId,next.remote.note.fields.parentId);
   for(const note of locationConflict?[next.local.note,next.remote.note]:[]){const id=note.fields.parentId;if(typeof id==='string'&&!names[id]){const page=await api.collection({kind:'path',fileId:id});const row=page.items.find(row=>row.fileId===id);if(row)names[id]=row.path??row.title;}}
   if(!alive.current)return;
   setComparison(next);setPaths(names);setChoices({});setStale(null);setGeneration(n=>n+1);
  }catch{if(alive.current)setError(translate(zh, "notes.cannotReadBothVersionsYourInputIsKept"));}
  finally{if(alive.current)setLoading(false);}
 }
 const conflicts=comparison?Object.keys(fieldNames).filter(key=>!sameValue(comparison.base.fields[key],comparison.local.note.fields[key])&&!sameValue(comparison.base.fields[key],comparison.remote.note.fields[key])&&!sameValue(comparison.local.note.fields[key],comparison.remote.note.fields[key])):[];
 const display=(key:string,side:'local'|'remote')=>{
  const field=comparison?.[side].note.fields[key];
  if(key==='parentId')return typeof field==='string'?(paths[field]??(translate(zh, "notes.nestedLocation"))):(translate(zh, "notes.root"));
  return Array.isArray(field)?field.join('、'):field==null?(translate(zh, "notes.none")):String(field);
 };
 const content=<>{comparison?<TextMergeReview key={generation} base={comparison.base.body} local={comparison.local.note.body} remote={comparison.remote.note.body} locale={locale} onDraftChange={body=>onDraft({...comparison.local,note:editNote(comparison.local.note,{},body,new Date().toISOString())})} canApply={!disabled&&!loading&&!stale&&conflicts.every(key=>choices[key])} onApply={async body=>{
  setApplying(true);
  try{
  const note=mergeNote(comparison.base,comparison.local.note,comparison.remote.note,{body,fields:choices});
  if(!note)throw Error(translate(zh, "notes.documentPropertiesStillConflictYourOriginalInputIs"));
  const candidate={...comparison.remote,note};
  onDraft(candidate);
  if(comparison.recovery){
   if(comparison.recovery.at<comparison.recovery.versions.length){setComparison(api.nextComparison(comparison.recovery,candidate));setChoices({});setGeneration(n=>n+1);return;}
   resolution.current??={requestId:newReeflatId(),fileId:comparison.recovery.conflict.fileId,conflictFingerprint:comparison.recovery.conflict.fingerprint,transactionId:(comparison.recovery.versions.find(item=>item.value.file.versionId===comparison.local.file.versionId)??comparison.recovery.versions[0]).version.transactionId};
   checking.current=true;
   try{const recovered=await api.resolveRecovery(comparison,candidate,resolution.current);checking.current=false;onApply(recovered);return;}
   catch(cause){if(cause instanceof OperationError&&["conflict","forbidden","invalid_argument"].includes(cause.code)){checking.current=false;resolution.current=null;setStale(candidate);}throw Error(translate(zh, "notes.mergeIsNotConfirmedYourContentIsKept"));}
  }
  let latest:OpenNote;try{latest=await api.read(value.file.fileId);}catch{throw Error(translate(zh, "notes.cannotCheckTheLatestVersionYourMergedResult"));}
  if(latest.file.revision!==comparison.remote.file.revision||latest.file.versionId!==comparison.remote.file.versionId){setStale(candidate);throw Error(translate(zh, "notes.otherDevicesMadeMoreChangesYourMergedResult"));}
  if(!alive.current)return;onApply(candidate);
  }finally{if(alive.current)setApplying(false);}
 }}>
  {conflicts.map(key=><fieldset key={key} disabled={loading||disabled||!!stale}><legend>{translate(zh, fieldNames[key as keyof typeof fieldNames])}</legend>{(['local','remote'] as const).map(side=><button key={side} type="button" aria-pressed={choices[key]===side} onClick={()=>setChoices(old=>({...old,[key]:side}))}>{side==='local'?(translate(zh, "notes.thisDevice")):(translate(zh, "notes.otherDevices"))}{display(key,side)}</button>)}</fieldset>)}
  {stale&&<button type="button" disabled={loading} onClick={()=>void compare(stale)}>{translate(zh, "notes.compareAgain")}</button>}
 </TextMergeReview>:loading?<p role="status">{translate(zh, "notes.readingBothVersions")}</p>:null}
 {error&&<p role="alert">{error}<button type="button" disabled={loading} onClick={()=>void compare(stale??value)}>{translate(zh, "notes.compareAgain")}</button></p>}</>;
 return <DialogTrigger label={translate(zh, "notes.mergeChanges")} disabled={disabled} options={{width:800,beforeClose:reason=>reason==='programmatic'||!applying&&!checking.current}} onActivate={()=>{if(!comparison&&!loading)void compare(value);}} content={content}>{translate(zh, "notes.mergeChanges")}</DialogTrigger>;
}

