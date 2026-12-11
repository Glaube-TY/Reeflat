import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useId,useRef,useState,type FormEvent,type ReactNode} from 'react';
import {OperationError} from '@reeflat/contracts';
import {Icon} from '../../../sdk/plugin/icons-react';
import {nativeInvoke} from './native';

type Profile={displayName:string};

export function AccountDisplayName({context,active,disabled,zh,access,onSessionExpired}:{context:string;active:boolean;disabled:boolean;zh:boolean;access:ReactNode;onSessionExpired:()=>void}){
 const id=useId();
 const [profile,setProfile]=useState<Profile>();
 const [draft,setDraft]=useState<{name:string;expected:string}|null>(null);
 const [state,setState]=useState<'idle'|'saving'|'invalid'|'failed'|'conflict'|'unknown'>('idle');
 const [loadFailed,setLoadFailed]=useState(false),[reload,setReload]=useState(0);
 const working=useRef(false),revision=useRef(0),composing=useRef(false);
 const title=translate(zh, "workbench.displayName");

 useEffect(()=>{
  if(!active)return;
  let current=true;
  const version=revision.current;
  setLoadFailed(false);
  void nativeInvoke<Profile>('platform.account.profile.read',{context}).then(value=>{
   if(current&&version===revision.current)setProfile(value);
  },cause=>{
   if(!current||version!==revision.current)return;
   if(cause instanceof OperationError&&cause.code==='authentication_required')onSessionExpired();
   else setLoadFailed(true);
  });
  return()=>{current=false;};
 },[active,context,reload,onSessionExpired]);

 const confirm=async(requested:string,uncertain:boolean)=>{
  try{
   const fresh=await nativeInvoke<Profile>('platform.account.profile.read',{context});
   setProfile(fresh);
   if(fresh.displayName===requested){setDraft(null);setState('idle');return;}
   setDraft({name:requested,expected:fresh.displayName});
   setState(uncertain?'failed':'conflict');
  }catch(cause){
   if(cause instanceof OperationError&&cause.code==='authentication_required')onSessionExpired();
   setState(uncertain?'unknown':'conflict');
  }
 };

 const save=async(checkOnly=false)=>{
  if(!draft||disabled||working.current||(!checkOnly&&state==='unknown'))return;
  const displayName=draft.name.trim().normalize('NFC');
  if(!checkOnly&&displayName===draft.expected){setDraft(null);setState('idle');return;}
  if(!checkOnly&&([...displayName].length>24||!(/^[\p{L}\p{N}][\p{L}\p{M}\p{N} _-]*$/u.test(displayName)))){
   setState('invalid');return;
  }
  working.current=true;
  revision.current++;
  setState('saving');
  try{
   if(checkOnly){await confirm(displayName,true);return;}
   const value=await nativeInvoke<Profile>('platform.account.profile.update',{context,displayName,expectedDisplayName:draft.expected});
   setProfile(value);setDraft(null);setState('idle');
  }catch(cause){
   const code=cause instanceof OperationError?cause.code:'unknown';
   if(code==='authentication_required')onSessionExpired();
   if(code==='unknown'||code==='account_profile_conflict')await confirm(displayName,code==='unknown');
   else setState(code==='account_display_name_invalid'?'invalid':'failed');
  }finally{working.current=false;}
 };
 const submit=(event:FormEvent)=>{event.preventDefault();if(!composing.current)void save();};
 const message=state==='invalid'?(translate(zh, "workbench.use124CharactersStartingWithALetter"))
  :state==='conflict'?(translate(zh, "workbench.theNameChangedOnAnotherDeviceYourInput"))
  :state==='unknown'?(translate(zh, "workbench.theSaveResultIsUnconfirmed"))
  :(translate(zh, "workbench.couldNotSaveYourInputIsKept"));

 return <>
  <div data-rf-part="account-identity">
   {draft?<form data-rf-part="account-profile-editor" onSubmit={submit}>
    <label htmlFor={id}>{title}</label>
    <input id={id} type="text" autoComplete="nickname" autoFocus value={draft.name} maxLength={48}
     disabled={disabled||state==='saving'||state==='unknown'} aria-invalid={state==='invalid'||undefined}
     aria-describedby={state==='idle'?undefined:id+'-status'}
     onCompositionStart={()=>{composing.current=true;}} onCompositionEnd={()=>{composing.current=false;}}
     onBlur={()=>{if(state==='idle'&&!composing.current)void save();}}
     onChange={event=>{setDraft({...draft,name:event.target.value});if(state!=='idle')setState('idle');}}/>
    {state==='saving'?<p id={id+'-status'} role="status">{translate(zh, "workbench.saving")}</p>
     :state!=='idle'&&<div data-rf-part="account-feedback"><p id={id+'-status'} role="alert">{message}</p>
       {state!=='invalid'&&<button type="button" disabled={disabled} onClick={()=>void save(state==='unknown')}>
        {state==='unknown'?(translate(zh, "workbench.checkSaveResult")):(translate(zh, "workbench.retrySave"))}
       </button>}
      </div>}
   </form>:profile?<strong data-rf-part="account-name">{profile.displayName||(translate(zh, "workbench.noDisplayName"))}</strong>:
    <span data-rf-part="account-name" role="status">{loadFailed?(translate(zh, "workbench.displayNameUnavailable")):(translate(zh, "workbench.loadingDisplayName"))}</span>}
   {access}
  </div>
  {!draft&&profile&&<button type="button" disabled={disabled}
    onClick={()=>{setDraft({name:profile.displayName,expected:profile.displayName});setState('idle');}}>
     <Icon name="reeflat-rename"/>
     {profile.displayName?(translate(zh, "workbench.editDisplayName")):(translate(zh, "workbench.setDisplayName"))}
   </button>}
  {!profile&&loadFailed&&<button type="button" onClick={()=>setReload(n=>n+1)}>{translate(zh, "workbench.retry")}</button>}
 </>;
}
