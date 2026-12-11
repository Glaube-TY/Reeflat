import {mergeText} from '../../../sdk/plugin/sync.js';
import {translate} from '../i18n/messages.mts';
import {useCallback,useEffect,useRef,useState,type MutableRefObject} from 'react';
import {Editor} from '../../../packages/markdown/src/Editor';
import {isWebLink} from '../../../packages/markdown/src/preview';
import {assetDataURL} from '../../../sdk/plugin/assets-client';
import type {TasksClient} from './client';
import type {TaskOperations} from './Details';
export function TaskBody({api,taskId,zh,disabled,operations,flushRef,version}:{api:TasksClient;taskId:string;zh:boolean;disabled:boolean;operations:TaskOperations;flushRef:MutableRefObject<()=>Promise<boolean>>;version:number}){
 const base=useRef<{fileId:string|null;revision:number;text:string}|undefined>(undefined),draft=useRef(''),live=useRef(true),flight=useRef<Promise<boolean>|null>(null),composing=useRef(false);
 const [reset,setReset]=useState(0),generation=useRef(0),[compositionVersion,setCompositionVersion]=useState(0);
 const [source,setSource]=useState(''),[ready,setReady]=useState(false),[error,setError]=useState(false),[saving,setSaving]=useState(false),[resourceError,setResourceError]=useState(false);
 const imageCache=useRef(new Map<string,Promise<string>>());
 useEffect(()=>{live.current=true;return()=>{live.current=false;};},[]);

 async function load():Promise<boolean>{
  if(composing.current)return false;
  try{
   const value=await api.body(taskId);
   if(!live.current||flight.current||composing.current)return false;
   const previous=base.current;
   const merged=previous?mergeText(previous.text,draft.current,value.text):value.text;
   if(merged===null){setError(true);return false;}
   base.current=value;draft.current=merged;setSource(merged);setReady(true);setError(false);
   return true;
  }catch{
   if(base.current&&draft.current!==base.current.text){if(live.current)setError(true);return false;}
   try{
    const recovered=await api.recoverBody(taskId);
    if(live.current&&!composing.current&&recovered){
     base.current={...recovered,text:''};draft.current=recovered.text;setSource(recovered.text);setReady(true);
    }
   }catch{}
   if(live.current)setError(true);
   return false;
  }
 }
 useEffect(()=>{if(!flight.current&&!api.uncertain)void load();},[api,taskId,version,saving,compositionVersion]);
 async function flush():Promise<boolean>{if(flight.current){if(!await flight.current)return false;return flush();}if(composing.current)return false;if(!base.current)return !draft.current&&!error;if(draft.current===base.current.text)return !api.uncertain;if(disabled||error||api.uncertain)return false;
 const submitted=draft.current;setSaving(true);const work=(async()=>{try{const saved=await operations.run(taskId,()=>api.saveBody(taskId,base.current!,submitted));if(live.current){base.current=saved;if('superseded'in saved&&saved.superseded){generation.current++;setReset(generation.current);composing.current=false;draft.current=saved.text;setSource(saved.text);}else if(draft.current===submitted){draft.current=saved.text;setSource(saved.text);}setError(false);}return true;}catch(error){if(live.current){setError(true);}return false;}finally{if(live.current)setSaving(false);}})();flight.current=work;try{return await work;}finally{flight.current=null;}}
 flushRef.current=flush;
 useEffect(()=>{if(!ready||error||disabled||source===base.current?.text)return;const timer=setTimeout(()=>void flush(),700);return()=>clearTimeout(timer);},[source,ready,error,disabled,saving]);
 const resolveImage=useCallback(async(href:string,reference?:string)=>{const asset=await api.assets.resolveReference(taskId,{href,...(reference?{reference}:{})});if(!/^image\/(png|jpeg|gif|webp)$/.test(asset.mime??''))throw Error('Unsupported image');const key=asset.id+':'+asset.revision;let image=imageCache.current.get(key);if(!image){if(imageCache.current.size>=8)imageCache.current.delete(imageCache.current.keys().next().value!);image=api.assets.readAsset(asset.id,asset.revision).then(file=>assetDataURL(file.bytes,file.mime));imageCache.current.set(key,image);void image.catch(()=>imageCache.current.delete(key));}return image;},[api,taskId]);
 async function check(){try{if(api.uncertain){const saved=await api.reconcile();if(saved&&typeof saved==='object'&&'text'in saved){base.current=saved as NonNullable<typeof base.current>;setError(false);return;}}await load();}catch{setError(true);}}
 return <section className="tasks-body" aria-busy={!ready||saving} aria-label={translate(zh, "tasks.taskBody")}>
 {ready&&<div className="tasks-body-editor"><Editor resetToken={reset} profile="compact" options={{mode:'live',toolbar:false,placeholder:translate(zh, "tasks.addADescription")}} locale={zh?'zh':'en'} source={source} onChange={value=>{draft.current=value;setSource(value);}} label={translate(zh, "tasks.taskMarkdownBody")} readOnly={disabled||error} protectComposition preserveExternalUndo onCompositionChange={value=>{composing.current=value;if(!value)setCompositionVersion(current=>current+1);}} onResolveImage={resolveImage} onOpenLink={async(href,reference)=>{if(isWebLink(href))return api.openLink(href);const asset=await api.assets.resolveReference(taskId,{href,...(reference?{reference}:{})});try{await api.assets.openAsset(asset.id,asset.revision);}catch{setResourceError(true);}}}/></div>}
 {saving&&<small role="status">{translate(zh, "tasks.savingDescription")}</small>}
 {error&&<p role="alert">{translate(zh, "tasks.descriptionSaveOrReadUnconfirmedInputKept")}<button type="button" data-rf-variant="text" onClick={()=>void check()}>{api.uncertain?(translate(zh, "tasks.checkSave")):(translate(zh, "tasks.reload"))}</button></p>}
 {resourceError&&<small role="alert">{translate(zh, "tasks.attachmentCouldNotBeOpenedCheckThatThe")}</small>}
 </section>;
}
