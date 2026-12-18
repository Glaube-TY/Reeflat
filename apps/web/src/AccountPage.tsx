import {useEffect,useState} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {nativeInvoke} from './native';
import {SyncAccount} from './SyncAccount';
import type {SyncAccountState} from './sync-client';

export default function AccountPage({context,locale,onLocal}:{context:string;locale:'zh'|'en';onLocal:()=>void}){
 const [state,setState]=useState<SyncAccountState>(),[failed,setFailed]=useState(false),[attempt,retry]=useState(0);
 useEffect(()=>{let current=true;setFailed(false);
  void nativeInvoke<SyncAccountState>('platform.account.status',{context}).then(next=>{if(current)setState(next);},()=>{if(current)setFailed(true);});
  return()=>{current=false;};
 },[context,attempt]);
 return <div data-rf-sync-controls data-rf-account-page>
  {state?<SyncAccount context={context} locale={locale} value={state} onAccountChange={setState} busy={false} blocked={false}/>:
   <p role="status">{translate(locale,failed?'account.unknown':'settings.loading2')} {failed&&<button type="button" onClick={()=>retry(v=>v+1)}>{translate(locale,'sync.retry')}</button>}</p>}
  <button type="button" data-rf-variant="text" onClick={onLocal}>{translate(locale,state?.signedIn?'account.returnLocal':'account.local')}</button>
 </div>;
}
