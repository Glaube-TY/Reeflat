import {useEffect,useId,useRef,useState} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {nativeInvoke} from './native';

function serviceOrigin(input:string){
 const address=input.trim();
 if(!address)return '';
 const candidate=address.includes('://')?address:'https://'+address;
 if(!/^https:\/\/[^/?#@%\\\s]+\/?$/i.test(candidate))return undefined;
 try{return new URL(candidate).origin;}catch{return undefined;}
}

export function ServiceRemoteAddressSetting({context,active,locale}:{context:string;active:boolean;locale:'zh'|'en'}){
 const [saved,setSaved]=useState<string>(),[draft,setDraft]=useState<string>();
 const [busy,setBusy]=useState(false),[failure,setFailure]=useState<'invalid'|'read'|'unknown'|''>('');
 const working=useRef(false),id=useId(),zh=locale==='zh';
 const readAddress=()=>nativeInvoke<string>('platform.local-api.remote-address.read',{context});
 useEffect(()=>{if(active)void check();},[active,context]);
 async function check(){
  if(working.current)return;
  working.current=true;setBusy(true);
  try{
   const address=await readAddress();
   setSaved(address);
   setDraft(input=>input!==undefined&&serviceOrigin(input)===address?undefined:input);
   setFailure('');
  }catch{setFailure(saved===undefined?'read':'unknown');}
  finally{working.current=false;setBusy(false);}
 }
 async function save(){
  if(saved===undefined||draft===undefined||working.current||failure==='unknown'||failure==='read')return;
  const address=serviceOrigin(draft);
  if(address===undefined){setFailure('invalid');return;}
  if(address===saved){setDraft(undefined);setFailure('');return;}
  working.current=true;setBusy(true);setFailure('');
  try{
   setSaved(await nativeInvoke<string>('platform.local-api.remote-address.write',{context,expected:saved,address}));
   setDraft(undefined);
  }catch(cause){
   if(cause instanceof Error&&cause.message==='invalid_argument'){setFailure('invalid');return;}
   try{
    const current=await readAddress();
    setSaved(current);
    if(current===address)setDraft(undefined);
    else setFailure('unknown');
   }catch{setFailure('unknown');}
  }finally{working.current=false;setBusy(false);}
 }
 return <form data-rf-part="setting-row" data-rf-layout="service-origin" onSubmit={event=>{event.preventDefault();void save();}}>
  <div data-rf-part="setting-copy">
   <label htmlFor={id}>{translate(zh,'settings.serviceRemoteAddress')}</label>
   {failure&&<small id={id+'-error'} role="alert">{translate(zh,failure==='invalid'?'settings.serviceRemoteAddressInvalid':failure==='read'?'settings.serviceRemoteAddressReadFailed':'settings.theChangeIsUnconfirmedYourOriginalInputIs')}</small>}
   {(failure==='unknown'||failure==='read')&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void check()}>{translate(zh,'settings.checkServiceRemoteAddress')}</button>}
  </div>
  <input id={id} data-rf-part="service-origin" inputMode="url" autoComplete="off" autoCapitalize="none" spellCheck={false} placeholder="https://example.com" maxLength={512} value={draft??saved??''} readOnly={busy||saved===undefined||failure==='unknown'||failure==='read'} aria-invalid={failure==='invalid'||undefined} aria-describedby={failure?id+'-error':undefined} onChange={event=>{setDraft(event.target.value);setFailure('');}} onBlur={()=>void save()}/>
 </form>;
}
