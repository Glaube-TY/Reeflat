import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useRef,useState,type ReactNode} from 'react';
import {OperationError} from '@reeflat/contracts';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {confirm} from '../../../sdk/plugin/ui.js';
import {subscribeEntityChanges} from '../../../sdk/plugin/sync.js';
import {nativeInvoke} from './native';
import {syncFailure,syncRoutes,syncStates,type HubConnection as Connection,type HubDevice,type HubMember,type HubRebindPlan} from './sync-client';

export function HubConnection({context,locale,active,eligible,children}:{context:string;locale:'zh'|'en';active:boolean;eligible:boolean;children:ReactNode}){
 const [connection,setConnection]=useState<Connection>(),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const zh=locale==='zh',joining=useRef(false),hubDialog=useRef<DialogControl|null>(null);
 const onlineCheck=eligible&&(connection?.role==='client'&&!connection.paused&&connection.errorCode!=='unauthenticated'||connection?.role==='hub'&&connection.canToggle&&connection.hostEnabled);
 useEffect(()=>{
  if(!active||busy)return;
  let current=true,reading=false;
  const read=async()=>{
   if(reading)return;
   reading=true;
   try{const value=await nativeInvoke<Connection>('platform.sync.connection.read',{context});if(current)setConnection(value);}
   catch{if(current)setError('unknown');}
   finally{reading=false;}
  };
  void read();
  const off=subscribeEntityChanges([],()=>void read());
  const timer=onlineCheck?window.setInterval(()=>void read(),1500):undefined;
  return()=>{current=false;off();clearInterval(timer);};
 },[context,active,onlineCheck,busy]);
 const update=async(operation:string,input:Record<string,unknown>={})=>{
  if(busy)return;
  setBusy(true);setError('');
  try{setConnection(await nativeInvoke<Connection>('platform.sync.'+operation,{context,...input}));}
  catch(cause){setError(cause instanceof OperationError?cause.code:'unknown');}
  finally{setBusy(false);}
 };
 const confirmed=connection?.lastConfirmedAt;
 const status=connection?.state??'saved_local';
 const address=connection?.address||connection?.location?.address||'';
 const alternate=connection?.activeRoute==='remote'?connection.location?.address:connection?.location?.remoteAddress;
 return <>
  <div data-rf-part="setting-row" data-rf-layout="sync-status">
   <div data-rf-part="setting-copy">
    <strong>{translate(zh,'sync.syncStatus')}</strong>
    {confirmed&&<small>{translate(zh,'sync.lastHubConfirmation')} <time dateTime={confirmed}>{new Date(confirmed).toLocaleString(locale,{dateStyle:'medium',timeStyle:'short'})}</time></small>}
    {!!connection?.pendingCount&&<small>{translate(zh,'sync.pendingChanges',[connection.pendingCount])}</small>}
   </div>
   <span data-rf-ui="badge" data-rf-size="sm" data-rf-tone={status==='needs_attention'?'warning':status==='confirmed_hub'?'success':undefined} role="status">{translate(zh,connection?syncStates[status]:'sync.loading')}</span>
  </div>
  {connection&&connection.role!=='local'&&<div data-rf-part="setting-row" data-rf-layout="settings-link">
   <div data-rf-part="setting-copy">
    <strong>{translate(zh,syncRoutes[connection.activeRoute])}</strong>
    {address&&<small data-rf-part="setting-path">{address}</small>}
    {alternate&&alternate!==address&&<small data-rf-part="setting-path">{translate(zh,connection.activeRoute==='remote'?'sync.lanRoute':'sync.remoteRoute')} {alternate}</small>}
   </div>
   {connection.role==='hub'&&!!address&&eligible&&<DialogTrigger label={translate(zh,'sync.manageHubMembers')} variant="text" options={{width:560}} content={()=> <HubDevices context={context} locale={locale} kind="members"/>}>
    {translate(zh,'sync.manageHubMembers')}
   </DialogTrigger>}
  </div>}
  {children}
  {connection?.canToggle&&connection.canEnable&&connection.role!=='client'&&eligible&&<label data-rf-part="setting-toggle">
   <span data-rf-part="setting-copy"><strong>{translate(zh,'sync.hostOnThisDevice')}</strong><small>{translate(zh,'sync.hostWhileWindowOpen')}</small></span>
   <input type="checkbox" role="switch" aria-label={translate(zh,'sync.hostOnThisDevice')} checked={connection.hostEnabled} disabled={busy} onChange={event=>void update('authority.enable',{enabled:event.currentTarget.checked})}/>
  </label>}
  {connection?.role==='hub'&&address&&connection.serverKey&&<div data-rf-part="setting-row">
   <span data-rf-part="setting-copy"><strong>{translate(zh,'sync.hubFingerprint')}</strong><small data-rf-part="setting-path">{connection.serverKey}</small></span>
  </div>}
  {connection?.role==='client'&&<>
   <label data-rf-part="setting-toggle">
    <span>{translate(zh,'sync.pauseSync')}</span>
    <input type="checkbox" role="switch" checked={connection.paused} disabled={busy} onChange={event=>void update('connection.pause',{paused:event.currentTarget.checked})}/>
   </label>
   <div data-rf-part="setting-row" data-rf-layout="settings-link">
    <span>{translate(zh,'sync.checkConnection')}</span>
    <button type="button" data-rf-variant="text" disabled={busy||connection.paused||!eligible} onClick={()=>void update('connection.check')}>{translate(zh,'settings.syncNow')}</button>
   </div>
  </>}
  {connection&&!connection.spaceJoinPending&&connection.role!=='hub'&&eligible&&<div data-rf-part="setting-row" data-rf-layout="settings-link">
   <span>{translate(zh,connection.role==='client'?'sync.hubConnection':'sync.dataHubIsNotConfigured')}</span>
   <div data-rf-part="setting-controls">
    {connection.role==='local'&&connection.canEnable&&!connection.canToggle&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void update('authority.enable')}>{translate(zh,'sync.enableDataHub')}</button>}
    <DialogTrigger label={translate(zh,'sync.chooseHubDevice')} variant="text" control={hubDialog} options={{width:520,beforeClose:()=>!joining.current}} disabled={busy} content={()=> <HubDevices context={context} locale={locale} kind="hubs" flight={joining} onConnected={next=>{
     setConnection(next);setError('');hubDialog.current?.close();
    }}/>}>
     {translate(zh,connection.role==='client'?'sync.changeHubAddress':'sync.chooseHubDevice')}
    </DialogTrigger>
   </div>
  </div>}
  {connection?.role==='local'&&!eligible&&<div data-rf-part="setting-row"><span>{translate(zh,'sync.signInToUseSync')}</span></div>}
  {connection?.spaceJoinPending?<div data-rf-part="setting-row"><span role="status">{translate(zh,'sync.joinRestart')}</span></div>:
  (error||connection?.errorCode)&&<div data-rf-part="setting-row">
   <span role="status">{syncFailure(error||connection!.errorCode,zh,connection?.platform)}</span>
   {!error&&connection?.errorCode==='scope_denied'&&!connection.canJoinEmptySpace&&<small>{syncFailure('space_not_empty',zh,connection.platform)}</small>}
   {!error&&connection?.errorCode==='scope_denied'&&connection.canJoinEmptySpace&&eligible&&
    <button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void update('connection.join')}>{translate(zh,'sync.joinEmptySpace')}</button>}
   {!error&&connection?.errorCode==='epoch_mismatch'&&eligible&&
    <DialogTrigger label={translate(zh,'sync.rebindHub')} variant="text" options={{width:520,beforeClose:()=>!joining.current}}
     content={()=><HubRebindConfirmation context={context} zh={zh} flight={joining} onConnected={setConnection}/>}>{translate(zh,'sync.rebindHub')}</DialogTrigger>}
  </div>}
 </>;
}

export function HubDevices({kind,context,locale,onConnected,flight}:{kind:'members'|'hubs';context:string;locale:'zh'|'en';onConnected?:(connection:Connection)=>void;flight?:{current:boolean}}){
 const [devices,setDevices]=useState<(HubDevice|HubMember)[]>(),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const [failedPlatform,setPlatform]=useState<string>();
 const [rebind,setRebind]=useState<HubRebindPlan>(),approving=useRef(false);
 const zh=locale==='zh',members=kind==='members';
 const operation=members?'devices.members':'devices.list';
 useEffect(()=>{
  let current=true;
  void nativeInvoke<(HubDevice|HubMember)[]>('platform.sync.'+operation,{context}).then(value=>{if(current)setDevices(value);}).catch(()=>{if(current)setError('unknown');});
  return()=>{current=false;};
 },[context,operation]);
 const invoke=async(action:string,values:Record<string,string>={})=>{
  const connecting=action==='connection.write'?flight:undefined;
  if(busy||connecting?.current)return false;
  if(connecting)connecting.current=true;
  setBusy(true);setError('');
  try{
   const input={context,...values};
   if(action==='connection.write'){
    const result=await nativeInvoke<Connection>('platform.sync.'+action,input);
    if(result.rebindPlan){setRebind(result.rebindPlan);return false;}
    if(result.joinRejected){setError(result.errorCode);setPlatform(result.platform);return false;}
    if(connecting)connecting.current=false;
    onConnected?.(result);
   }else setDevices(await nativeInvoke<(HubDevice|HubMember)[]>('platform.sync.'+action,input));
   return true;
  }catch(cause){setError(cause instanceof OperationError?cause.code:'unknown');return false;}
  finally{if(connecting)connecting.current=false;setBusy(false);}
 };
 const reapprove=async(device:HubMember)=>{
  if(!device.generation||approving.current)return;
  approving.current=true;
  try{
   if(await confirm({label:translate(zh,'sync.reapproveMember'),message:translate(zh,'sync.reapproveReview',[device.displayName]),confirmLabel:translate(zh,'sync.reapproveMember'),cancelLabel:translate(zh,'sync.joinBack')})){
    await invoke('devices.approve',{deviceId:device.id,generation:device.generation});
   }
  }finally{approving.current=false;}
 };
 if(rebind&&flight)return <HubRebindConfirmation context={context} zh={zh} flight={flight} initial={rebind} onConnected={onConnected} back={()=>setRebind(undefined)}/>;
 const available=devices?.filter(device=>'status' in device||device.available);
 return <section data-rf-part="settings-editor" data-rf-settings-editor data-rf-sync-controls>
  <div data-rf-part="setting-row" data-rf-layout="settings-link">
   <h3>{translate(zh,members?'sync.manageHubMembers':'sync.chooseHubDevice')}</h3>
   <button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void invoke(operation)}>{translate(zh,'sync.refresh')}</button>
  </div>
  {!devices&&!error&&<p role="status">{translate(zh,'sync.loading')}</p>}
  {available?.length===0&&<p>{translate(zh,members?'sync.noHubMembers':'sync.noHubDevices')}</p>}
  {available?.map(device=><div key={device.id} data-rf-part="setting-row" data-rf-layout="settings-link">
   <div data-rf-part="setting-copy">
    {'status' in device&&device.status==='approved'
     ? <DialogTrigger label={translate(zh,'sync.renameHubMember')} variant="text" options={{width:440}} disabled={busy} content={()=><HubMemberName member={device} locale={locale} rename={name=>invoke('devices.rename',{deviceId:device.id,displayName:name})}/>}>{device.displayName}</DialogTrigger>
     : <strong>{device.displayName||translate(zh,'sync.unnamedDevice')}</strong>}
    {'status' in device&&<small>{translate(zh,device.current?'sync.thisDevice':device.status==='revoked'?'sync.memberRevoked':'sync.memberApproved')}</small>}
   </div>
   {'status' in device
    ? !device.current&&(device.status==='revoked'
      ? <button type="button" data-rf-variant="text" disabled={busy||!device.generation} onClick={()=>void reapprove(device)}>{translate(zh,'sync.reapproveMember')}</button>
      : <button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void invoke('devices.revoke',{deviceId:device.id})}>{translate(zh,'sync.revokeMember')}</button>)
    : <button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void invoke('connection.write',{deviceId:device.id})}>{translate(zh,'sync.bindDataHub')}</button>}
  </div>)}
  {!members&&<details data-rf-ui="disclosure">
   <summary>{translate(zh,'sync.manualHubAddress')}</summary>
   <form data-rf-part="settings-editor" onSubmit={event=>{
    event.preventDefault();
    const fields=new FormData(event.currentTarget);
    void invoke('connection.write',{address:String(fields.get('address')??''),serverKey:String(fields.get('serverKey')??'')});
   }}>
    <label data-rf-ui="field">{translate(zh,'sync.hubAddress')}<input name="address" type="url" inputMode="url" autoComplete="off" spellCheck={false} required maxLength={512} placeholder="https://hub.example.com:8787"/></label>
    <label data-rf-ui="field">{translate(zh,'sync.hubFingerprint')}<input name="serverKey" type="text" autoComplete="off" autoCapitalize="none" spellCheck={false} required maxLength={64} pattern="[a-fA-F0-9]{64}"/></label>
    <button type="submit" disabled={busy}>{translate(zh,'sync.bindDataHub')}</button>
   </form>
  </details>}
  {error&&<p role="alert">{syncFailure(error,zh,failedPlatform)}</p>}
 </section>;
}

const rebindCounts=[['pending','sync.modePending'],['drafts','sync.modeDrafts'],['unknown','sync.modeUnknown'],['conflicts','sync.modeConflicts']] as const;

function HubRebindConfirmation({context,zh,flight,initial,onConnected,back}:{context:string;zh:boolean;flight:{current:boolean};initial?:HubRebindPlan;onConnected?:(connection:Connection)=>void;back?:()=>void}){
 const [plan,setPlan]=useState(initial),[error,setError]=useState(''),[busy,setBusy]=useState(false),[seal,setSeal]=useState(false),[done,setDone]=useState(false);
 useEffect(()=>{
  if(initial)return;
  let active=true;
  void nativeInvoke<Connection>('platform.sync.connection.rebind.preflight',{context}).then(result=>{
   if(!active)return;
   if(result.rebindPlan)setPlan(result.rebindPlan);
   else setError(result.errorCode||'unknown');
  }).catch(cause=>{if(active)setError(cause instanceof OperationError?cause.code:'unknown');});
  return()=>{active=false;};
 },[context,initial]);
 const submit=async()=>{
  if(!plan||flight.current)return;
  flight.current=true;setBusy(true);setError('');
  try{
   const result=await nativeInvoke<Connection>('platform.sync.connection.rebind',{context,planId:plan.planId,sealPending:seal});
   if(result.joinRejected)setError(result.errorCode);
   else{setDone(true);onConnected?.(result);}
  }catch(cause){setError(cause instanceof OperationError?cause.code:'unknown');}
  finally{flight.current=false;setBusy(false);}
 };
 const blocked=!!plan&&(plan.unknown>0||plan.conflicts>0);
 return <section data-rf-part="settings-editor" data-rf-settings-editor data-rf-sync-controls aria-busy={busy||!plan&&!error}>
  {done?<p role="status">{translate(zh,'sync.rebindStarted')}</p>:<>
   {!plan&&!error&&<p role="status">{translate(zh,'sync.loading')}</p>}
   {plan&&<>
    <div data-rf-part="setting-copy"><strong>{translate(zh,'sync.rebindHub')}</strong><small data-rf-part="setting-path">{plan.address}</small><small data-rf-part="setting-path">{plan.serverKey}</small></div>
    <dl data-rf-part="mode-review">{rebindCounts.map(([key,label])=><div key={key}><dt>{translate(zh,label)}</dt><dd>{plan[key]}</dd></div>)}</dl>
    {blocked&&<p role="status">{translate(zh,'sync.modeResolveFirst')}</p>}
    {plan.pending>0&&!blocked&&<label data-rf-part="setting-toggle"><span>{translate(zh,'sync.modeSealPending')}</span><input type="checkbox" checked={seal} disabled={busy} onChange={event=>setSeal(event.currentTarget.checked)}/></label>}
   </>}
   {error&&<p role="alert">{syncFailure(error,zh)}</p>}
   <div data-rf-part="settings-actions">
    {back&&<button type="button" data-rf-variant="text" disabled={busy} onClick={back}>{translate(zh,'sync.joinBack')}</button>}
    {plan&&<button type="button" data-rf-variant="primary" disabled={blocked||busy||plan.pending>0&&!seal||!!error} onClick={()=>void submit()}>{translate(zh,'sync.rebindHub')}</button>}
   </div>
  </>}
 </section>;
}

function HubMemberName({member,locale,rename}:{member:HubMember;locale:'zh'|'en';rename:(name:string)=>Promise<boolean>}){
 const [saved,setSaved]=useState(member.name??''),[edited,setEdited]=useState<string>(),[failed,setFailed]=useState(false);
 const saving=useRef(false),zh=locale==='zh';
 const save=async(value:string)=>{
  const name=value.trim();
  if(name===saved||saving.current)return;
  saving.current=true;
  const changed=await rename(name);
  saving.current=false;
  if(changed)setSaved(name);
  setFailed(!changed);
 };
 return <form data-rf-part="settings-editor" data-rf-sync-controls onSubmit={event=>{event.preventDefault();void save(edited??saved);}}>
  <label data-rf-ui="field">{translate(zh,'sync.renameHubMember')}
   <input value={edited??saved} maxLength={64} placeholder={member.displayName} onChange={event=>{setEdited(event.currentTarget.value);setFailed(false);}} onBlur={event=>void save(event.currentTarget.value)}/>
  </label>
  {failed&&<p role="alert">{syncFailure('unknown',zh)}</p>}
 </form>;
}
