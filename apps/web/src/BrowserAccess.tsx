import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useState,type ReactNode} from 'react';
import {httpInvoke} from './native';
import {clearPluginAppIconCache} from './PluginAppIcon';
import {StartupScreen} from './StartupScreen';
import {Icon} from './appearance';
import {useLanguage} from './language';

export function BrowserAccess({children}:{children:ReactNode}){
 const [checked,setChecked]=useState(false),[ready,setReady]=useState(false),[token,setToken]=useState(''),[busy,setBusy]=useState(true),[error,setError]=useState('');
 const zh=useLanguage()==='zh';
 const check=async(value?:string)=>{
  setBusy(true);setError('');
  try{
   if(value!==undefined){
    const response=await fetch('/api/auth/login',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({password:value})});
    if(!response.ok)throw Error(response.status===401?'unauthorized':response.status===429?'rate_limited':'unavailable');
    const result=await response.json();if(typeof result.token!=='string'||result.token.length<32||result.token.length>256)throw Error('unavailable');
    clearPluginAppIconCache();
    sessionStorage.setItem('reeflat_session_token',result.token);
   }
   const reply=await httpInvoke('platform.workspaces.read',{});
   if(!reply.ok)throw Error(reply.code);
   setReady(true);setToken('');
  }catch(cause){if(value!==undefined)setError(cause instanceof Error&&cause.message==='unauthorized'?(translate(zh, "workbench.passwordIsIncorrect")):cause instanceof Error&&cause.message==='rate_limited'?(translate(zh, "workbench.tooManyAttemptsTryAgainLater")):(translate(zh, "workbench.connectionUnavailableTryAgain")));}
  finally{setBusy(false);setChecked(true);}
 };
 useEffect(()=>{
  const expire=()=>{
   sessionStorage.removeItem('reeflat_session_token');
   clearPluginAppIconCache();
   setReady(false);
  };
  const changed=(event:StorageEvent)=>{
   if(event.storageArea!==sessionStorage||event.key!==null&&event.key!=='reeflat_session_token')return;
   clearPluginAppIconCache();
   setReady(false);
   void check();
  };
  window.addEventListener('reeflat-session-expired',expire);
  window.addEventListener('storage',changed);
  void check();
  return ()=>{
   window.removeEventListener('reeflat-session-expired',expire);
   window.removeEventListener('storage',changed);
  };
 },[]);
 if(ready)return children;
 if(!checked)return <StartupScreen><p role="status">{translate(zh, "workbench.connectingToWorkspace")}</p></StartupScreen>;
 return <main data-rf-part="browser-access">
  <form data-rf-ui="card" aria-labelledby="browser-access-title" aria-busy={busy} onSubmit={event=>{event.preventDefault();void check(token);}}>
   <h1 id="browser-access-title" data-rf-part="brand"><Icon name="reeflat-logo" size={24} defaultOnly/>Reeflat</h1>
   <div data-rf-ui="field">
    <label htmlFor="browser-access-password">{translate(zh, "workbench.password")}</label>
    <input id="browser-access-password" type="password" autoComplete="current-password" required value={token} onChange={event=>setToken(event.target.value)} disabled={busy}/>
   </div>
   {error&&<p role="alert" data-rf-ui="error">{error}</p>}
   <button type="submit" disabled={busy} data-rf-variant="primary">{translate(zh, "workbench.openWorkspace")}</button>
  </form>
 </main>;
}
