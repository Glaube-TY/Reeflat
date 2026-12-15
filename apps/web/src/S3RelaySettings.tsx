import {useCallback,useEffect,useRef,useState,type FormEvent,type ReactNode} from 'react';
import {OperationError} from '@reeflat/contracts';
import {translate} from '../../../packages/i18n/messages.mts';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {nativeInvoke} from './native';

type Location = {endpoint:string;region:string;bucket:string;prefix:string;virtualHosted:boolean};
export type SyncMode = 'none'|'hub'|'s3';
export type RelayStatus = {
 location?:Location;
 state:keyof typeof statusLabels;
 phase?:'initialize'|'join'|'ready';
 paused:boolean;
 administrator:boolean;
 lastChecked?:string;
 code?:string;
 mode?:Exclude<SyncMode,'none'>;
 acceleration:boolean;
 switchStage?:'sealed'|'prepared';
};

const statusLabels = {
 saved_local:'sync.savedLocal',waiting:'sync.pendingSync',relayed:'sync.relayRelayed',needs_attention:'sync.needsAttention',
} as const;

const failureLabels = {
 '426':'sync.updateHubProtocol',
 protocol_version:'sync.updateHubProtocol',
 invalid_relay_configuration:'sync.relayInvalidConfiguration',
 relay_object_store_unavailable:'sync.relayUnreachable',
 relay_key_unlock_failed:'sync.relayUnlockFailed',
 relay_object_integrity:'sync.relayIntegrity',
 relay_prefix_occupied:'sync.relayPrefixOccupied',
 peer_root_not_empty:'sync.relayRootNotEmpty',
 peer_entitlement_refresh_required:'sync.relayRenew',
 peer_access_denied:'sync.relayApprovalRequired',
 peer_stream_fork:'sync.relayIntegrity',
 peer_waiting_dependency:'sync.pendingSync',
 service_port_unavailable:'settings.servicePortUnavailable',
 account_network_error:'sync.accountOrConnectionServiceIsUnavailableCheckState',
 forbidden:'settings.checkOperationAccess',
 sync_switch_pending:'sync.modeSwitchPending',
 sync_switch_unsettled:'sync.modeResolveFirst',
 conflict:'sync.relayModeInUse',
 authentication_required:'sync.signInToUseSync',
 entitlement_required:'sync.signInToUseSync',
} as const;

export function relayFailure(zh:boolean,code:string){
 return translate(zh,Object.hasOwn(failureLabels,code)?failureLabels[code as keyof typeof failureLabels]:'sync.relayFailed');
}

export function failureCode(error:unknown){return error instanceof OperationError?error.code:'unknown';}

export function S3RelaySettings({context,locale,status,eligible,onChange,children}:{context:string;locale:'zh'|'en';status:RelayStatus;eligible:boolean;onChange:(value:RelayStatus)=>void;children:ReactNode}){
 const [error,setError]=useState(''),[busy,setBusy]=useState(false);
 const edit=useRef<DialogControl>(null),protectedWrite=useRef(false);
 const zh=locale==='zh',configured=status.phase==='ready',state=status.state;
 const call=useCallback<RelayCall>((action,fields)=>nativeInvoke('platform.sync.relay.'+action,{context,...fields}),[context]);
 const update=async(action:string,fields:Record<string,unknown>={})=>{
  setBusy(true);setError('');
  try{onChange(await call<RelayStatus>(action,fields));}
  catch(cause){setError(failureCode(cause));}
  finally{setBusy(false);}
 };
 return <>
  <div data-rf-part="setting-row" data-rf-layout="sync-status">
   <div data-rf-part="setting-copy">
    <strong>{translate(zh,'sync.syncStatus')}</strong>
    {status.lastChecked&&<small>{translate(zh,'sync.relayLastChecked')} <time dateTime={status.lastChecked}>{new Date(status.lastChecked).toLocaleString(locale,{dateStyle:'medium',timeStyle:'short'})}</time></small>}
   </div>
   <span data-rf-ui="badge" data-rf-size="sm" data-rf-tone={state==='relayed'?'success':state==='needs_attention'?'warning':undefined} role="status">{translate(zh,statusLabels[state])}</span>
  </div>
  <div data-rf-part="setting-row" data-rf-layout="settings-link">
   <span data-rf-part="setting-path">{status.location?`${status.location.bucket}/${status.location.prefix}`:translate(zh,'sync.relayEncryption')}</span>
   <DialogTrigger label={translate(zh,'sync.relayConfigure')} control={edit} variant="text" disabled={!eligible||busy||!status}
    options={{width:520,beforeClose:()=>!protectedWrite.current}}
    content={()=> <RelayConfiguration status={status} zh={zh} call={call} submitPending={protectedWrite} onSaved={value=>{onChange(value);edit.current?.close();}}/>}>
    {translate(zh,'sync.relayConfigure')}
   </DialogTrigger>
  </div>
  {children}
  {!!status.phase&&<label data-rf-part="setting-toggle">
   <span>{translate(zh,'sync.pauseSync')}</span>
   <input type="checkbox" role="switch" checked={status.paused} disabled={busy} onChange={event=>void update('pause',{paused:event.currentTarget.checked})}/>
  </label>}
  {!!status.phase&&<div data-rf-part="setting-row" data-rf-layout="settings-link">
   <span>{translate(zh,'sync.checkConnection')}</span>
   <button type="button" data-rf-variant="text" disabled={busy||status.paused||!eligible} onClick={()=>void update('check')}>{translate(zh,'settings.syncNow')}</button>
  </div>}
  {configured&&<div data-rf-part="setting-row" data-rf-layout="settings-link">
   <span>{translate(zh,'sync.relayDevicesRecovery')}</span>
   <div data-rf-part="setting-controls">
    <DialogTrigger variant="text" label={translate(zh,'sync.lanManagePeers')} options={{width:500}}
     content={()=> <PeerMembers zh={zh} call={call} administrator={status.administrator} editable={eligible&&!status.paused}/>}>
     {translate(zh,'sync.lanManagePeers')}
    </DialogTrigger>
    <DialogTrigger variant="text" label={translate(zh,'sync.relayRecoveryKey')} options={{width:450}}
     content={()=> <RelayCode zh={zh} call={call} action="recovery"/>}>
     {translate(zh,'sync.relayRecoveryKey')}
    </DialogTrigger>
    {status.administrator&&<DialogTrigger variant="text" disabled={busy||status.paused||!eligible} label={translate(zh,'sync.approveMember')} options={{width:500}}
     content={()=> <RelayCode zh={zh} call={call} action="approve"/>}>
     {translate(zh,'sync.approveMember')}
    </DialogTrigger>}
   </div>
  </div>}
  {(error||status.code)&&<div data-rf-part="setting-row" role="status">{relayFailure(zh,error||status.code!)}</div>}
 </>;
}

export type RelayCall = <T>(operation:string,fields?:Record<string,unknown>)=>Promise<T>;

type PeerAddress={address:string;serverKey:string};
type PeerMembersState={address?:PeerAddress;items:{id:string;displayName:string;current:boolean;status:'approved'|'revoked';address?:PeerAddress}[]};

function PeerMembers({zh,call,administrator,editable}:{zh:boolean;call:RelayCall;administrator:boolean;editable:boolean}){
 const [value,setValue]=useState<PeerMembersState>(),[error,setError]=useState(''),[busy,setBusy]=useState(false);
 useEffect(()=>{
  let live=true;
  void call<PeerMembersState>('members').then(result=>{if(live)setValue(result);}).catch(cause=>{if(live)setError(failureCode(cause));});
  return()=>{live=false;};
 },[call]);
 const update=async(action:string,fields:Record<string,unknown>)=>{
  setBusy(true);setError('');
  try{await call(action,fields);setValue(await call<PeerMembersState>('members'));}
  catch(cause){setError(failureCode(cause));}
  finally{setBusy(false);}
 };
 return <section data-rf-part="settings-editor" data-rf-settings-editor data-rf-sync-controls>
  {value?.address&&<div data-rf-part="setting-copy">
   <strong>{translate(zh,'sync.thisDevice')}</strong>
   <span>{value.address.address}</span><small>{value.address.serverKey}</small>
  </div>}
  {value?.items.map(member=><div key={member.id}>
   <div data-rf-part="setting-row" data-rf-layout="settings-link">
    <div data-rf-part="setting-copy"><strong>{member.displayName}</strong><small>{translate(zh,member.current?'sync.thisDevice':member.status==='revoked'?'sync.memberRevoked':'sync.memberApproved')}</small></div>
    {administrator&&!member.current&&member.status==='approved'&&<button type="button" data-rf-variant="text" disabled={busy||!editable} onClick={()=>void update('revoke',{deviceId:member.id})}>{translate(zh,'sync.revokeMember')}</button>}
   </div>
   {!member.current&&member.status==='approved'&&editable&&<details data-rf-ui="disclosure">
    <summary>{translate(zh,'sync.manualHubAddress')}</summary>
    <form data-rf-part="settings-editor" onSubmit={event=>{
     event.preventDefault();
     const fields=new FormData(event.currentTarget);
     void update('address',{deviceId:member.id,peerAddress:{address:String(fields.get('address')??'').trim(),serverKey:String(fields.get('serverKey')??'').trim().toLowerCase()}});
    }}>
     <label data-rf-ui="field">{translate(zh,'sync.hubAddress')}<input name="address" defaultValue={member.address?.address??''} placeholder="192.0.2.10:42874" maxLength={32} required spellCheck={false}/></label>
     <label data-rf-ui="field">{translate(zh,'sync.hubFingerprint')}<input name="serverKey" defaultValue={member.address?.serverKey??''} pattern="[a-fA-F0-9]{64}" maxLength={64} required spellCheck={false}/></label>
     <button type="submit" data-rf-variant="text" disabled={busy}>{translate(zh,'sync.lanUseAddress')}</button>
    </form>
   </details>}
  </div>)}
  {!value&&!error&&<p role="status">{translate(zh,'settings.loading2')}</p>}
  {error&&<p role="alert">{relayFailure(zh,error)}</p>}
 </section>;
}

export function RelayConfiguration({status,zh,call,submitPending,onSaved,joinMode}:{status?:RelayStatus;zh:boolean;call:RelayCall;submitPending:{current:boolean};onSaved:(value:RelayStatus)=>void;joinMode?:'s3'}){
 const [method,setMethod]=useState('recovery'),[busy,setBusy]=useState(false);
 const [message,setMessage]=useState(''),[failed,setFailed]=useState(false),[deviceCode,setDeviceCode]=useState('');
 const location=status?.location,locked=!!status?.phase;
 const change=async(action:string,form?:HTMLFormElement)=>{
  if(submitPending.current)return;
  submitPending.current=true;setBusy(true);setMessage('');setFailed(false);
  try{
   if(action==='device-code'){setDeviceCode(await call<string>(action));return;}
   const fields=new FormData(form);
   const response=await call<RelayStatus>(action,{...relayLocationInput(fields,locked?location:undefined),mode:joinMode,
    code:fieldText(fields,'invitation'),password:fieldText(fields,'password'),recovery:fieldText(fields,'recovery')});
   if(action==='test'){setMessage(translate(zh,'sync.relayReachable'));return;}
   submitPending.current=false;
   onSaved(response);
  }catch(cause){setFailed(true);setMessage(relayFailure(zh,failureCode(cause)));}
  finally{submitPending.current=false;setBusy(false);}
 };
 const submit=(event:FormEvent<HTMLFormElement>)=>{
  event.preventDefault();
  void change(locked?'configure':'join',event.currentTarget);
 };
 return <form data-rf-part="settings-editor" data-rf-settings-editor data-rf-sync-controls onSubmit={submit}>
  <RelayLocationFields zh={zh} location={location} locked={locked}/>
  {joinMode&&<>
   <button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void change('device-code')}>{translate(zh,'sync.relayDeviceCode')}</button>
   {deviceCode&&<label data-rf-ui="field">{translate(zh,'sync.relaySendCode')}<textarea readOnly value={deviceCode} rows={2}/></label>}
   <label data-rf-ui="field">{translate(zh,'sync.relayInvitation')}<textarea name="invitation" maxLength={8192} rows={2} spellCheck={false} required/></label>
    <label data-rf-ui="field">{translate(zh,'sync.relayUnlock')}
     <select value={method} onChange={event=>setMethod(event.target.value)}>
      <option value="recovery">{translate(zh,'sync.relayRecoveryKey')}</option><option value="password">{translate(zh,'sync.relayPassword')}</option>
     </select>
    </label>
    <label data-rf-ui="field">{translate(zh,method==='recovery'?'sync.relayRecoveryKey':'sync.relayPassword')}
     <input key={method} name={method} type="password" maxLength={method==='recovery'?128:1024} autoComplete="new-password" required/>
    </label>
  </>}
  <div data-rf-part="settings-actions">
   {joinMode==='s3'&&<button type="button" data-rf-variant="text" disabled={busy} onClick={event=>{
    const form=event.currentTarget.form;
    if(form)void change('test',form);
   }}>{translate(zh,'sync.relayTest')}</button>}
   <button type="submit" data-rf-variant="primary" disabled={busy}>{translate(zh,locked?'sync.relaySaveCredentials':'sync.relayJoin')}</button>
  </div>
  {message&&<span role={failed?'alert':'status'}>{message}</span>}
 </form>;
}

export function fieldText(fields:FormData,key:string){return String(fields.get(key)??'');}

export function relayLocationInput(fields:FormData,location?:Location){
 const value=(key:string)=>fieldText(fields,key);
 return {location:location??{
  endpoint:value('endpoint').trim(),region:value('region').trim(),bucket:value('bucket').trim(),prefix:value('prefix').trim(),virtualHosted:fields.has('virtualHosted'),
 },credentials:value('accessKeyId')||value('secretAccessKey')||value('sessionToken')?{
  accessKeyId:value('accessKeyId'),secretAccessKey:value('secretAccessKey'),sessionToken:value('sessionToken'),
 }:undefined};
}

export function RelayLocationFields({zh,location,locked=false}:{zh:boolean;location?:Location;locked?:boolean}){
 return <>
  <label data-rf-ui="field">{translate(zh,'sync.relayEndpoint')}
   <input name="endpoint" type="url" maxLength={512} placeholder="https://s3.example.com" defaultValue={location?.endpoint} disabled={locked} autoComplete="off" required/>
  </label>
  <div data-rf-layout="relay-fields">
   <label data-rf-ui="field">{translate(zh,'sync.relayRegion')}<input name="region" defaultValue={location?.region??'us-east-1'} maxLength={64} disabled={locked} autoComplete="off" required/></label>
   <label data-rf-ui="field">{translate(zh,'sync.relayBucket')}<input name="bucket" defaultValue={location?.bucket} maxLength={63} disabled={locked} autoComplete="off" required/></label>
  </div>
  <label data-rf-ui="field">{translate(zh,'sync.relayPrefix')}<input name="prefix" defaultValue={location?.prefix} maxLength={768} disabled={locked} autoComplete="off" required/></label>
  <div data-rf-layout="relay-fields">
   <label data-rf-ui="field">Access Key ID<input name="accessKeyId" maxLength={128} autoComplete="off" spellCheck={false} required={!location}/></label>
   <label data-rf-ui="field">Secret Access Key<input name="secretAccessKey" type="password" maxLength={256} autoComplete="new-password" required={!location}/></label>
  </div>
  <details data-rf-ui="disclosure">
   <summary>{translate(zh,'sync.relayAdvanced')}</summary>
   <label data-rf-ui="field">{translate(zh,'sync.relaySessionToken')}<input name="sessionToken" type="password" maxLength={8192} autoComplete="new-password"/></label>
   <label data-rf-part="setting-toggle"><span>{translate(zh,'sync.relayVirtualHosted')}</span><input type="checkbox" disabled={locked} name="virtualHosted" defaultChecked={location?.virtualHosted}/></label>
  </details>
 </>;
}

function RelayCode({zh,call,action}:{zh:boolean;call:RelayCall;action:'approve'|'recovery'}){
 const [answer,setAnswer]=useState(''),[error,setError]=useState(''),[busy,setBusy]=useState(false);
 return <form data-rf-part="settings-editor" data-rf-settings-editor data-rf-sync-controls onSubmit={event=>{
  event.preventDefault();
  if(busy)return;
  const code=String(new FormData(event.currentTarget).get('code')??'');
  setBusy(true);setError('');
  void call<string>(action,{code}).then(setAnswer).catch(cause=>setError(failureCode(cause))).finally(()=>setBusy(false));
 }}>
  {action==='approve'&&<label data-rf-ui="field">{translate(zh,'sync.relayDeviceCode')}<textarea name="code" rows={2} maxLength={8192} required spellCheck={false}/></label>}
  {!answer&&<button type="submit" disabled={busy} data-rf-variant="primary">{translate(zh,action==='approve'?'sync.approveMember':'sync.relayShowRecovery')}</button>}
  {answer&&<label data-rf-ui="field">{translate(zh,action==='approve'?'sync.relayInvitation':'sync.relayKeepRecovery')}
   <textarea readOnly value={answer} rows={action==='approve'?4:2} spellCheck={false}/>
  </label>}
  {error&&<span role="alert">{relayFailure(zh,error)}</span>}
 </form>;
}
