import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useState,type ReactNode} from 'react';
import {httpInvoke} from './native';
import {clearPluginAppIconCache} from './PluginAppIcon';
import {startupEvent,startupFailed,type LaunchState} from './startup-host';
import {StartupScreen} from './StartupScreen';
import {Icon} from './appearance';
import {useLanguage} from './language';

export function BrowserAccess({children}:{children:ReactNode}){
 const [checked,setChecked]=useState(false),[ready,setReady]=useState(false),[token,setToken]=useState(''),[busy,setBusy]=useState(true),[error,setError]=useState('');
 const [launch,setLaunch]=useState<LaunchState>();
 const stage=launch?.stage;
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
   const reply=await httpInvoke<LaunchState>('platform.safety.read',{},false,true,AbortSignal.timeout(12000));
   if(!reply.ok)throw Error(reply.code);
   if(!reply.result)throw Error('unavailable');
   await startupEvent('stage',reply.result);
   if(reply.result.stage==='failed')throw Error('unavailable');
   setLaunch(reply.result);
   setReady(reply.result.stage==='ready');setToken('');
  }catch(cause){
   setLaunch(undefined);
   if(value===undefined&&cause instanceof Error&&cause.message!=='unauthorized')startupFailed();
   if(value!==undefined)setError(cause instanceof Error&&cause.message==='unauthorized'?(translate(zh, "workbench.passwordIsIncorrect")):cause instanceof Error&&cause.message==='rate_limited'?(translate(zh, "workbench.tooManyAttemptsTryAgainLater")):(translate(zh, "workbench.connectionUnavailableTryAgain")));}
  finally{setBusy(false);setChecked(true);}
 };
 useEffect(()=>{
  if(!stage||ready||busy)return;
  const timer=setTimeout(()=>void check(),250);
  return()=>clearTimeout(timer);
 },[stage,ready,busy]);
 useEffect(()=>{
  const expire=()=>{
   sessionStorage.removeItem('reeflat_session_token');
   clearPluginAppIconCache();
   setLaunch(undefined);setReady(false);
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
 if(launch&&!ready){
  const actions=launch.actions??[];
  const labels:Record<string,[string,string]>={
   skip:['跳过同步直接进入','Skip sync and open'],wait:['继续等','Keep waiting'],retry:['重试同步','Retry sync'],local:['先进入软件','Open locally'],close:['直接关闭','Close']
  };
  const act=async(action:string)=>{
   if(busy)return;
   if(action==='close'){window.close();if(!window.closed)location.replace('about:blank');return;}
   setBusy(true);
   const {instance,spaceContext,attempt}=launch;
   try{
    const response=await httpInvoke<LaunchState>('platform.safety.startup',{instance,spaceContext,attempt,action});
    if(!response.ok)throw Error('startup_unavailable');
    await check();
   }catch{setBusy(false);startupFailed();}
  };
  const stages:Record<string,[string,string]>={
   probe:['正在检查同步','Checking sync'],sync:['正在同步','Syncing'],verify:['正在验证','Verifying'],publish:['正在完成本机保存','Finishing local save'],draining:['正在安全停止同步','Stopping sync safely'],
   syncFailed:['同步未完成，本机空间可用','Sync failed. Local space available'],joinFailed:['空间尚未加入','Space not yet joined'],resuming:['正在等待重试','Waiting to retry']
  };
  const index=zh?0:1;
  const title=stages[launch.stage]?.[index]??translate(zh,stage==='builtins'?'startup.builtins':stage==='extensions'?'startup.extensions':'workbench.openingDataSpace');
  const failed=stage==='syncFailed'||stage==='joinFailed';
  return <StartupScreen busy={!failed}>
   <p role={failed?'alert':'status'}>{title}{launch.slow&&(zh?' · 连接较慢':' · Slow connection')}</p>
   {!!launch.receivedBytes&&<p>{zh?'已接收':'Received'} {launch.receivedBytes.toLocaleString()} B · {zh?'已应用':'Applied'} {launch.appliedRecords??0}</p>}
   {actions.map(action=>labels[action]&&(action!=='close'||failed)&&<button type="button" key={action} data-rf-variant={action==='retry'?'primary':'text'} aria-disabled={busy} onClick={()=>void act(action)}>{labels[action][index]}</button>)}
  </StartupScreen>;
 }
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
