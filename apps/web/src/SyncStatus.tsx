import {useContext,useEffect,useState} from 'react';
import {MobileRefresh} from './mobile-refresh';
import {translate} from '../../../packages/i18n/messages.mts';
import {nativeInvoke} from './native';
import {SettingsGroup} from './SettingsGroup';
import {SyncMaintenance} from './SyncMaintenance';

const metrics=['received','materialized','pendingMaterialization','conflicts','validationFailed','pendingSend','pendingReceive'] as const;
type Progress=Record<typeof metrics[number],number>;
type SyncStatus=Progress&{protocol:1|2;owners?:(Pick<Progress,'received'|'pendingMaterialization'|'conflicts'>&{key:string})[]};

export function useSyncStatus(context:string,active:boolean){
 const session=useContext(MobileRefresh);
 const [status,setStatus]=useState<SyncStatus>(),[failed,setFailed]=useState(false),[revision,setRevision]=useState(0);
 useEffect(()=>{
  if(!active)return;
  let current=true,reading:Promise<void>|undefined;
  const refresh=async(signal?:AbortSignal):Promise<void>=>{
   if(reading){
    if(!signal)return reading;
    await reading.catch(()=>{});
   }
   if(!current||document.hidden||signal?.aborted)return;
   const read=async()=>{
    try{
     const next=signal?(await nativeInvoke<{status:SyncStatus}>('platform.sync.relay.refresh',{context,offline:!navigator.onLine})).status:
      await nativeInvoke<SyncStatus>('platform.sync.status.read',{context});
     if(![1,2].includes(next.protocol)||metrics.some(key=>!Number.isSafeInteger(next[key])||next[key]<0))throw Error('invalid_sync_status');
     if(current&&!signal?.aborted){setStatus(next);setFailed(false);}
    }catch(error){
     if(current&&!signal?.aborted)setFailed(true);
     throw error;
    }
   };
   reading=read().finally(()=>{reading=undefined;});
   return reading;
  };
  if(session)session.sync=refresh;
  const poll=()=>{if(!session?.busy)void refresh().catch(()=>{});};
  poll();
  const timer=window.setInterval(poll,3000);
  return()=>{current=false;clearInterval(timer);if(session?.sync===refresh)session.sync=undefined;};
 },[active,context,revision,session]);
 const retry=()=>setRevision(value=>value+1);
 return {status,failed,retry};
}

export function SyncOverview({context,locale,active}:{context:string;locale:'zh'|'en';active:boolean}){
 const {status,failed,retry}=useSyncStatus(context,active);
 const owners=status?.owners?.filter(owner=>owner.pendingMaterialization||owner.conflicts);
 return <SettingsGroup title={translate(locale,'sync.overview')}>
  <div data-rf-part="setting-row" data-sync-protocol={status?.protocol}>
   {failed?<span role="alert">{translate(locale,'sync.statusUnavailable')}</span>:status?<strong>Sync v{status.protocol}</strong>:<span role="status">{translate(locale,'sync.loading')}</span>}
   {failed&&<button type="button" data-rf-variant="text" onClick={retry}>{translate(locale,'sync.retry')}</button>}
   <SyncMaintenance context={context} locale={locale} onChange={retry}/>
  </div>
  {status&&!failed&&<>
   <dl data-rf-part="sync-metrics">
    {metrics.map(key=><div key={key}><dt>{translate(locale,`sync.${key}`)}</dt><dd data-sync-stat={key} data-attention={status[key]>0&&['pendingMaterialization','conflicts','validationFailed'].includes(key)||undefined}>{status[key]}</dd></div>)}
   </dl>
   {status.pendingMaterialization>0&&<p data-rf-part="setting-detail">{translate(locale,'sync.heldOriginals')}</p>}
   {status.validationFailed>0&&<p data-rf-part="setting-detail">{translate(locale,'sync.validationFailedHint')}</p>}
   {status.conflicts>0&&<p data-rf-part="setting-detail">{translate(locale,'sync.retainedBranches')}</p>}
   {owners?.map(owner=><div data-rf-part="setting-row" data-sync-owner={owner.key} key={owner.key}>
    <span data-rf-part="setting-path">{owner.key}</span>
    <span>{translate(locale,'sync.received')} {owner.received} · {translate(locale,'sync.pendingMaterialization')} {owner.pendingMaterialization} · {translate(locale,'sync.conflicts')} {owner.conflicts}</span>
   </div>)}
  </>}
 </SettingsGroup>;
}
