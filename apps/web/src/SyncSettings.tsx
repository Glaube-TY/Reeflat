import {translate} from '../../../packages/i18n/messages.mts';
import {useCallback,useEffect,useState} from 'react';
import {nativeInvoke,type PluginRow} from './native';
import {SyncOverview} from './SyncStatus';
import {SyncConflicts} from './SyncConflicts';
import {HubConnection} from './HubConnection';
import {failureCode,relayFailure,S3RelaySettings,type RelayStatus,type SyncMode} from './S3RelaySettings';
import {SyncModePanel,syncModeLabels} from './SyncModeSwitch';
import type {SyncAccountState} from './sync-client';
import {SettingsGroup} from './SettingsGroup';

const syncModes=['none','hub','s3'] as const;

export default function SyncSettings({context,locale,active,records,onOpenAccount}:{onOpenAccount:()=>void;records:readonly PluginRow[];context:string;locale:'zh'|'en';active:boolean}){
 const [account,setAccount]=useState<SyncAccountState>(),[failed,setFailed]=useState(false),[attempt,setAttempt]=useState(0);
 const [relay,setRelay]=useState<RelayStatus>(),[relayError,setRelayError]=useState(''),[changing,setChanging]=useState(false);
 const [selection,setSelection]=useState<SyncMode>();
 const readRelay=useCallback(()=>nativeInvoke<RelayStatus>('platform.sync.relay.read',{context}),[context]);
 useEffect(()=>{
  if(!active)return;
  let current=true;
  setFailed(false);
  void nativeInvoke<SyncAccountState>('platform.account.status',{context}).then(value=>{if(current)setAccount(value);}).catch(()=>{if(current)setFailed(true);});
  return()=>{current=false;};
 },[context,active,attempt]);
 const zh=locale==='zh';
 const supported=account?.supported===true,eligible=account?.signedIn===true&&account.entitlements.includes('selfHostedMultiDevice');
 useEffect(()=>{
  if(!active||!supported||changing)return;
  let current=true,reading=false;
  const refresh=async()=>{
   if(reading)return;
   reading=true;
   try{const status=await readRelay();if(current){setRelay(status);setRelayError('');}}
   catch(cause){if(current)setRelayError(failureCode(cause));}
   finally{reading=false;}
  };
  void refresh();
  const timer=setInterval(()=>void refresh(),2000);
  return()=>{current=false;clearInterval(timer);};
 },[active,supported,changing,readRelay]);
 const activeMode=relay?.mode||'none',selectedMode=selection??activeMode;
 const selecting=selectedMode!==activeMode,recovering=!!relay?.switchStage;
 const changeAcceleration=async(enabled:boolean)=>{
  setChanging(true);setRelayError('');
  try{await nativeInvoke<RelayStatus>('platform.sync.relay.acceleration',{context,enabled});setRelay(await readRelay());}
  catch(cause){setRelayError(failureCode(cause));}
  finally{setChanging(false);}
 };
 const activated=(mode:SyncMode,status?:RelayStatus)=>{
  setSelection(mode);
  if(status){
   setRelay({...status,mode:mode==='none'?undefined:mode});
  }else{
   void readRelay().then(setRelay).catch(cause=>setRelayError(failureCode(cause)));
  }
 };
 const acceleration=relay&&<label data-rf-part="setting-toggle">
  <span>{translate(zh,'sync.lanAcceleration')}</span>
  <input type="checkbox" role="switch" checked={relay.acceleration} disabled={changing||recovering} onChange={event=>void changeAcceleration(event.currentTarget.checked)}/>
 </label>;
 return <div data-rf-part="sync-settings" data-rf-sync-controls>
  <SyncOverview context={context} locale={locale} active={active}/>
  <SettingsGroup title={translate(zh,'sync.reeflatAccount')}>
   <div data-rf-part="setting-row"><span role="status">{translate(zh,account?(account.signedIn?'account.signedIn':'account.signedOut'):failed?'account.unknown':'settings.loading2')}</span>
    {failed&&<button type="button" data-rf-variant="text" onClick={()=>setAttempt(n=>n+1)}>{translate(zh,'sync.retry')}</button>}
    <button type="button" data-rf-variant="text" onClick={onOpenAccount}>{translate(zh,'account.accountLink')}</button></div>
  </SettingsGroup>
  {supported&&relay&&<SettingsGroup title={translate(zh,'sync.settingsTitle')}>
   <div data-rf-part="setting-row" data-rf-layout="sync-method">
    <div data-rf-part="setting-copy">
     <strong>{translate(zh,'sync.modeLabel')}</strong>
     {selecting&&<small role="status">{activeMode==='none'?translate(zh,'sync.modeActiveOff'):translate(zh,'sync.modeActive',[translate(zh,syncModeLabels[activeMode])])}</small>}
    </div>
    <div data-rf-ui="segmented" data-rf-part="settings-segmented" aria-label={translate(zh,'sync.modeLabel')} role="group">
     {syncModes.map(mode=><button key={mode} type="button" aria-pressed={selectedMode===mode} disabled={changing||recovering} onClick={()=>setSelection(mode)}>{translate(zh,syncModeLabels[mode])}</button>)}
    </div>
   </div>
   {recovering?<div data-rf-part="setting-row" role="status">{relayFailure(zh,relay.code||'sync_switch_pending')}</div>:
    !selecting&&(selectedMode==='hub'?<HubConnection key={account.account?.accountId} context={context} locale={locale} active={active} eligible={eligible}>{acceleration}</HubConnection>
    :selectedMode==='s3'?<S3RelaySettings context={context} locale={locale} status={relay} eligible={eligible} onChange={setRelay}>{acceleration}</S3RelaySettings>
    :<div data-rf-part="setting-row" data-rf-layout="sync-status"><strong>{translate(zh,'sync.syncStatus')}</strong><span data-rf-ui="badge" data-rf-size="sm" role="status">{translate(zh,'sync.modeLocalOnly')}</span></div>)}
   <SyncModePanel context={context} locale={locale} mode={activeMode} target={selectedMode} eligible={eligible} active={active} recovering={recovering}
    onBusy={setChanging} onActivated={activated} onSelectOff={()=>setSelection('none')}/>
   {relayError&&<div data-rf-part="setting-row" role="alert">{relayFailure(zh,relayError)}</div>}
  </SettingsGroup>}
  {supported&&!relay&&relayError&&<p role="alert">{relayFailure(zh,relayError)}</p>}
  <SyncConflicts records={records} context={context} locale={locale} active={active}/>
 </div>;
}
