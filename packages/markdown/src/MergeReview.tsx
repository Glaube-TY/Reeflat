import {translate} from '../../i18n/messages.mts';
import {useMemo,useState,type ReactNode} from 'react';
import {Editor} from './Editor';
import {planTextMerge,resolveTextMerge,type MergeChoice} from '../../../sdk/plugin/sync.js';

export function TextMergeReview({base,local,remote,locale,sides,children,canApply=true,onApply,onDraftChange}:{
 base:string;local:string;remote:string;locale:'zh'|'en';sides?:{local:string;remote:string};children?:ReactNode;canApply?:boolean;onApply:(body:string)=>Promise<void>;onDraftChange?:(body:string)=>void;
}){
 const zh=locale==='zh',parts=useMemo(()=>planTextMerge(base,local,remote),[base,local,remote]);
 const conflicts=parts.filter(part=>'local' in part);
 const [choices,setChoices]=useState<(MergeChoice|undefined)[]>([]),[index,setIndex]=useState(0);
 const [draft,setDraft]=useState<string|null>(()=>conflicts.length?null:resolveTextMerge(parts));
 const [working,setWorking]=useState(false),[composing,setComposing]=useState(false),[error,setError]=useState('');
 const resolved=resolveTextMerge(parts,choices),part=conflicts[index];
 async function apply(){if(draft===null||working||composing||!canApply)return;setWorking(true);setError('');try{await onApply(draft);}catch(cause){setError(cause instanceof Error?cause.message:String(cause));}finally{setWorking(false);}}
 return <section data-rf-ui="text-merge" aria-label={translate(zh, "markdown.mergeChanges")} aria-busy={working}>
  <h2>{translate(zh, "markdown.mergeChanges")}</h2>
  {draft===null?<><p>{translate(zh, "markdown.chooseTheOverlappingChangesToKeepOtherChanges")}</p>
   <div data-rf-part="merge-actions"><span role="status">{translate(zh, "markdown.overlap")} {index+1} / {conflicts.length}</span><button type="button" data-rf-variant="text" disabled={index===0} onClick={()=>setIndex(index-1)}>{translate(zh, "markdown.previous")}</button><button type="button" data-rf-variant="text" disabled={index+1===conflicts.length} onClick={()=>setIndex(index+1)}>{translate(zh, "markdown.next")}</button></div>
   {part&&<><div data-rf-part="merge-sides">{(['local','remote'] as const).map(side=><div key={side}><h3>{sides?.[side]??translate(zh,side==='local'?"markdown.thisDevice":"markdown.otherDevices")}</h3><pre tabIndex={0}>{part[side]||(translate(zh, "markdown.deletedHere"))}</pre></div>)}</div>
    <details><summary>{translate(zh, "markdown.beforeEditing")}</summary><pre tabIndex={0}>{part.base||(translate(zh, "markdown.emptyHere"))}</pre></details>
    <div data-rf-part="merge-actions">{(['local','remote','both'] as const).map((choice,i)=><button key={choice} type="button" aria-pressed={choices[index]===choice} onClick={()=>setChoices(old=>{const next=[...old];next[index]=choice;return next;})}>{choice!=='both'&&sides?sides[choice]:translate(zh, (["markdown.keepThisDevice", "markdown.keepOtherDevices", "markdown.keepBoth"] as const)[i])}</button>)}</div></>}
   {children}
   <button type="button" disabled={resolved===null||!canApply} onClick={()=>setDraft(resolved)}>{translate(zh, "markdown.reviewMergedResult")}</button>
  </>:<><p>{translate(zh, "markdown.reviewAndEditTheFinalTextThenSave")}</p>
   {children}
   <Editor profile="input" options={{mode:'source',toolbar:false}} locale={locale} source={draft} onChange={body=>{setDraft(body);onDraftChange?.(body);}} onCompositionChange={setComposing} label={translate(zh, "markdown.mergedContent")} readOnly={working}/>
   <button type="button" disabled={working||composing||!canApply} onClick={()=>void apply()}>{working?(translate(zh, "markdown.checking")):(translate(zh, "markdown.mergeAndSave"))}</button>
  </>}
  {error&&<p role="alert">{error}</p>}
 </section>;
}

