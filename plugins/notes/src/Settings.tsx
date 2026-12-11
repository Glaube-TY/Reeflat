import {translate} from '../i18n/messages.mts';
import {useEffect,useRef,useState} from 'react';
import {newReeflatId,type ViewLifecycle} from '@reeflat/contracts';
import type {NotesClient,NotesSettings,NotesSettingsSnapshot} from './client.ts';

export function NoteSettingsContent({api,lifecycle,locale,available,readOnly,snapshot,onSaved}:{api:NotesClient;lifecycle:ViewLifecycle;locale:'zh'|'en';available:boolean;readOnly:boolean;snapshot:NotesSettingsSnapshot|null;onSaved:(value:NotesSettingsSnapshot)=>void}){
 const zh=locale==='zh',base=useRef<NotesSettingsSnapshot|null>(snapshot),pending=useRef<{requestId:string;revision:number;values:NotesSettings}|null>(null),flight=useRef<Promise<void>|null>(null);
 const [draft,setDraft]=useState<NotesSettings|null>(snapshot?.values??null),[busy,setBusy]=useState(false),[error,setError]=useState(false),[checked,setChecked]=useState<NotesSettingsSnapshot|null>(null);
 const active=useRef(true);
 const accept=(value:NotesSettingsSnapshot)=>{base.current=value;pending.current=null;setDraft({...value.values});setError(false);setChecked(null);onSaved(value);};
 useEffect(()=>{active.current=true;return()=>{active.current=false;};},[]);
 useEffect(()=>{if(snapshot&&!pending.current&&(!base.current||snapshot.revision>base.current.revision))accept(snapshot);},[snapshot]);
 useEffect(()=>lifecycle.beforeRetire(async()=>{await flight.current;return pending.current===null;}),[lifecycle]);
 function change(key:keyof NotesSettings,value:boolean){
  if(!base.current||!draft||flight.current||pending.current||readOnly||!available)return;
  const values={...draft,[key]:value},request={requestId:newReeflatId(),revision:base.current.revision,values};pending.current=request;setDraft(values);setBusy(true);setError(false);
  const operation=(async()=>{try{const saved=await api.writeSettings(request.requestId,request.revision,request.values);if(active.current)accept(saved);}catch{if(active.current)setError(true);}finally{if(active.current)setBusy(false);}})();
  flight.current=operation.finally(()=>{flight.current=null;});
 }
 async function check(){
  if(busy||!available)return;setBusy(true);
  try{const value=await api.readSettings(),request=pending.current;if(!active.current)return;
   if(!request||value.requestId===request.requestId&&value.revision===request.revision+1&&Object.keys(request.values).every(key=>value.values[key as keyof NotesSettings]===request.values[key as keyof NotesSettings]))accept(value);
   else setChecked(value);
  }catch{if(active.current)setError(true);}finally{if(active.current)setBusy(false);}
 }
 const fields:[keyof NotesSettings,string][]=[['auto_reveal',translate(zh, "notes.automaticallyRevealTheCurrentNote")],['show_tag_counts',translate(zh, "notes.showNoteCountsBesideTags")]];
 return <form className="notes-settings-content" data-rf-part="notes-settings-content" aria-label={translate(zh, "notes.noteSettings")} onSubmit={event=>event.preventDefault()}>
  {draft?fields.map(([key,label])=><label key={key}><span>{label}</span><input type="checkbox" role="switch" checked={draft[key]} disabled={readOnly||busy||error||!available} onChange={event=>change(key,event.target.checked)}/></label>):<p role="status">{translate(zh, "notes.loadingSettings")}</p>}
  {busy&&<p role="status">{translate(zh, "notes.saving")}</p>}
  {error&&<p role="alert">{translate(zh, "notes.saveUnconfirmedYourInputIsKept")}<button type="button" disabled={busy||!available} onClick={()=>void check()}>{translate(zh, "notes.checkState")}</button></p>}
  {checked&&<p role="status">{translate(zh, "notes.theOriginalRequestIsUnconfirmedYourInputIs")}{checked.revision>(pending.current?.revision??checked.revision)&&<button type="button" disabled={busy} onClick={()=>accept(checked)}>{translate(zh, "notes.useSavedSettings")}</button>}</p>}
 </form>;
}
