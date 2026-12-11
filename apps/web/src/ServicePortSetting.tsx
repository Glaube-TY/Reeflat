import {useEffect,useId,useRef,useState} from 'react';
import {translate,type MessageKey} from '../../../packages/i18n/messages.mts';

export function ServicePortSetting({port,locale,unavailable,onApplied}:{port:number;locale:'zh'|'en';unavailable:boolean;onApplied:()=>void}){
 const [draft,setDraft]=useState(String(port)),[busy,setBusy]=useState(false),[failure,setFailure]=useState<MessageKey|''>('');
 const previous=useRef(port),working=useRef(false),unconfirmed=useRef(false),id=useId(),zh=locale==='zh';
 useEffect(()=>{
  const last=previous.current;
  previous.current=port;
  setDraft(value=>value===String(last)?String(port):value);
 },[port]);
 const valid=/^\d+$/.test(draft)&&Number(draft)>=1024&&Number(draft)<=65535;
 const validation=failure||(!valid?'settings.portInputIsIncompleteTheCurrentApiIs':unavailable?'settings.servicePortUnavailable':undefined);
 async function apply(){
  if(!valid||Number(draft)===port||working.current||unconfirmed.current)return;
  const api=window.reeflat?.localApi;
  if(!api)return;
  working.current=true;setBusy(true);setFailure('');
  try{
   const reply=await api.configure({port:Number(draft)});
   if(!reply.ok||!reply.result)throw Error(reply.code);
   setDraft(String(reply.result.port));onApplied();
  }catch(cause){
   const code=cause instanceof Error?cause.message:'';
   unconfirmed.current=!['port_unavailable','invalid_argument','busy','conflict'].includes(code);
   setFailure(code==='port_unavailable'?'settings.servicePortUnavailable':'settings.theChangeIsUnconfirmedYourOriginalInputIs');
  }finally{working.current=false;setBusy(false);}
 }
 async function check(){
  try{
   const reply=await window.reeflat?.localApi?.state();
   if(!reply?.ok||!reply.result)return;
   unconfirmed.current=false;setFailure('');onApplied();
  }catch{setFailure('settings.cannotReadApiStateYourOriginalInputIs');}
 }
 return <form data-rf-part="setting-row" onSubmit={event=>{event.preventDefault();void apply();}}>
  <div data-rf-part="setting-copy">
   <label htmlFor={id}>{translate(zh,'settings.servicePort')}</label>
   {validation&&<small id={id+'-error'} role="alert">{translate(zh,validation)}</small>}
   {unconfirmed.current&&<button type="button" data-rf-variant="text" onClick={()=>void check()}>{translate(zh,'settings.checkApiState')}</button>}
  </div>
  <input id={id} data-rf-part="service-port" type="number" min="1024" max="65535" step="1" inputMode="numeric" value={draft} disabled={busy} aria-invalid={!valid||undefined} aria-describedby={validation?id+'-error':undefined} onChange={event=>{setDraft(event.target.value);if(!unconfirmed.current)setFailure('');}} onBlur={()=>void apply()}/>
 </form>;
}
