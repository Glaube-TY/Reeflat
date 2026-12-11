import {translate} from '../../../packages/i18n/messages.mts';
import { lazy, Suspense, useEffect, useId, useRef, useState } from 'react';
import { DialogError, DialogSession, type DialogCall, type Inputs, type Names } from './dialog-session';
import {ReminderPreview} from './Notifications';
import {isTopLayer} from '../../../sdk/plugin/ui.js';
import './dialog.css';
const Editor=lazy(()=>import('@reeflat/markdown').then(module=>({default:module.Editor})));
function localInput(value:string){
 if(!value)return '';
 const date=new Date(value);
 return Number.isFinite(date.valueOf())?new Date(date.valueOf()-date.getTimezoneOffset()*60000).toISOString().slice(0,-1):'';
}
function utcInput(value:string){
 if(!value)return '';
 const date=new Date(value);
 if(!Number.isFinite(date.valueOf()))return null;
 const iso=date.toISOString();
 return localInput(iso).startsWith(value)?iso:null;
}

export function Dialog({call,onDismiss,locale}: {call:DialogCall;locale:'zh'|'en';onDismiss:(handler:()=>Promise<void>)=>()=>void}) {
 const [session,setSession]=useState<DialogSession>(),[input,setInput]=useState<Inputs>({text:'',values:{}});
 const language=locale,titleId=useId();
 const [busy,setBusy]=useState(false),[error,setError]=useState(''),[completed,setCompleted]=useState(false),[saved,setSaved]=useState(true);
 const live=useRef(input),flight=useRef<Promise<void>|null>(null),fault=useRef(''),choosing=useRef(false),form=useRef<HTMLFormElement>(null);
 const zh=language==='zh',name=(names:Names)=>names[language];
 const message=(code:string)=>code==='body_too_large'?(translate(zh, "workbench.theInputIsTooLongShortenItAnd")):code==='invalid_argument'?(translate(zh, "workbench.checkTheInput")):
  code==='conflict'?(translate(zh, "workbench.theInputVersionChangedYourInputIsKept")):
  translate(zh, "workbench.theOutcomeIsUnconfirmedYourInputIsKept");
 const failed=(reason:unknown)=>{const code=reason instanceof DialogError?reason.code:'unknown';if(code!=='invalid_argument'&&code!=='body_too_large')fault.current=code;setError(code);};
 useEffect(()=>{
  let active=true;
  void DialogSession.open(call).then(opened=>{if(active){live.current=opened.saved;setInput(opened.saved);setSession(opened);setBusy(opened.metadata.phase!=='waiting');}}).catch(reason=>{if(active)failed(reason);});
  return()=>{active=false;};
 },[call]);
 const change=(next:Inputs)=>{live.current=next;setInput(next);setSaved(false);setError('');};
 const persist=():Promise<void>=>{
  if(flight.current)return flight.current;
  if(!session||fault.current)return Promise.reject(new DialogError(fault.current||'capability_unavailable'));
  const operation=(async()=>{let target:Inputs;do{target=live.current;await session.save(target);}while(live.current!==target);setSaved(true);})();
  flight.current=operation.finally(()=>{flight.current=null;});return flight.current;
 };
 const choose=async(confirmed:boolean)=>{
  if(choosing.current||busy&&!completed&&!fault.current)return;
  if(!session){if(fault.current)try{await DialogSession.invoke(call,'abandon');}catch(reason){failed(reason);}return;}
  choosing.current=true;setBusy(true);
  let accepted=false;
  try{if(completed){await session.ack();return;}if(fault.current){await DialogSession.invoke(call,'abandon');return;}await persist();await session.submit(confirmed);accepted=true;}
  catch(reason){failed(reason);}
  finally{choosing.current=false;if(!accepted)setBusy(false);}
 };
 const close=useRef(()=>choose(false));close.current=()=>choose(false);
 useEffect(()=>onDismiss(()=>close.current()),[onDismiss]);
 useEffect(()=>{
  if(!session||saved||busy||completed||fault.current)return;
  const timer=setTimeout(()=>void persist().catch(failed),250);return()=>clearTimeout(timer);
 },[session,input,saved,busy,completed]);
 useEffect(()=>{
  if(!session)return;
  let stopped=false,polling=false;
  const timer=setInterval(()=>{
   if(polling||stopped)return;polling=true;
   void session.status().then(async state=>{
    if(stopped)return;
    if(state.completed){setCompleted(true);if(state.code){fault.current=state.code;setError(state.code);}else{stopped=true;await session.ack();}}
    else if(state.phase!=='waiting')setBusy(true);
   }).catch(reason=>{if(!stopped)failed(reason);}).finally(()=>{polling=false;});
  },300);
  return()=>{stopped=true;clearInterval(timer);};
 },[session]);
 useEffect(()=>{if(session&&isTopLayer(form.current?.closest('dialog')??null))form.current?.querySelector<HTMLElement>('input,textarea,select,.cm-content,button')?.focus();},[session]);
 const prompt=session?.metadata.prompt;
 const readOnly=!!session?.metadata.readOnly||busy||completed||!!fault.current;
 const update=(key:string,value:string|boolean)=>change({...live.current,values:{...live.current.values,[key]:value}});
 const editor=(text:string,label:string,onChange:(value:string)=>void,profile=prompt?.editorProfile??'compact',options=prompt?.editorOptions)=><Suspense fallback={<p role="status">{translate(zh, "workbench.opening")}</p>}><Editor source={text} locale={zh?'zh':'en'} label={label} onChange={onChange} readOnly={readOnly||prompt?.kind==='markdown'} profile={profile} options={options} protectComposition/></Suspense>;
 return <form ref={form} aria-labelledby={titleId} data-rf-part="dialog" onSubmit={event=>{event.preventDefault();void choose(true);}}>
  <header><h1 id={titleId}>{prompt?name(prompt.title):translate(zh, "workbench.opening")}</h1></header>
  <div data-rf-part="dialog-content">
   {prompt?.message&&<p>{name(prompt.message)}</p>}
   {prompt?.kind==='editor'&&prompt.documentTitle!==undefined&&<label>{translate(zh, "workbench.title")}<input maxLength={512} readOnly={readOnly} value={String(input.values.title??'')} onChange={event=>update('title',event.target.value)}/></label>}
   {(prompt?.kind==='editor'||prompt?.kind==='markdown')&&<div data-rf-part="dialog-editor">{editor(input.text,translate(zh, "workbench.markdownContent"),text=>change({...live.current,text}))}</div>}
   {prompt?.fields?.map(field=><label key={field.key}>{name(field.label)}
    {field.kind==='markdown'?<div data-rf-part="dialog-field-editor">{editor(String(input.values[field.key]??''),name(field.label),value=>update(field.key,value),field.editorProfile,field.editorOptions)}</div>:
    field.kind==='toggle'?<input type="checkbox" role="switch" disabled={readOnly} checked={input.values[field.key]===true} onChange={event=>update(field.key,event.target.checked)}/>:
    field.kind==='choice'?<select aria-label={name(field.label)} disabled={readOnly} value={String(input.values[field.key]??'')} onChange={event=>update(field.key,event.target.value)}>{field.choices?.map(choice=><option key={choice.key} value={choice.key}>{name(choice.label)}</option>)}</select>:
    field.kind==='dateTime'?<input type="datetime-local" readOnly={readOnly} step="0.001" value={localInput(String(input.values[field.key]??''))} onChange={event=>{
     const input=event.currentTarget, utc=utcInput(input.value);
     input.setCustomValidity(utc===null?message('invalid_argument'):'');
     if(utc===null)input.reportValidity();
     else update(field.key,utc);
    }}/>:
    <input readOnly={readOnly} maxLength={field.kind==='number'?32:512} inputMode={field.kind==='number'?'decimal':undefined} value={String(input.values[field.key]??'')} onChange={event=>update(field.key,event.target.value)}/>}
    {field.reminder&&input.values[field.reminder.enabledBy]===true&&<ReminderPreview locale={locale} fireAt={String(input.values[field.key]??'')} provider={field.reminder.provider} id={field.reminder.notificationId} registered={field.reminder.registered&&field.initial===input.values[field.key]}/>}
   </label>)}
  </div>
  <footer><span role={error?'alert':'status'}>{(error?message(error):'')||(busy?(translate(zh, "workbench.confirmingTheOutcome")):saved?'':translate(zh, "workbench.protectingInput"))}</span>
   {error&&fault.current?<button type="button" onClick={()=>void choose(false)}>{translate(zh, "workbench.closeAndKeepInput")}</button>:<>
    {prompt?.kind!=='alert'&&<button type="button" disabled={!session||busy||!!fault.current} onClick={()=>void choose(false)}>{translate(zh, "workbench.cancel")}</button>}
    <button type="submit" disabled={!session||busy||!!fault.current}>{translate(zh, "workbench.ok")}</button>
   </>}
  </footer>
 </form>;
}
