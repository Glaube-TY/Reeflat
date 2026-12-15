import {useEffect,useRef,useState} from 'react';
import {translate,type Language} from '../../../packages/i18n/messages.mts';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {nativeInvoke} from './native';
import {SettingsGroup} from './SettingsGroup';

type Snapshot={id:string;kind:'cold'|'hot';createdAt:number};
type SnapshotList={items:Snapshot[];lastFailure:number;formatVersion:number;snapshotsSupported:boolean;offline:boolean};

function SnapshotRow({snapshot,context,locale}:{snapshot:Snapshot;context:string;locale:Language}){
 const control=useRef<DialogControl>(null),working=useRef(false);
 const [stage,setStage]=useState<'confirm'|'restoring'|'failed'|'done'>('confirm');
 const [target,setTarget]=useState('');
 const kind=translate(locale,snapshot.kind==='hot'?'settings.snapshotHot':'settings.snapshotCold');
 const date=new Date(snapshot.createdAt*1000);
 const stamp=date.toLocaleString(locale,{year:'numeric',month:'short',day:'numeric',hour:'2-digit',minute:'2-digit',second:'2-digit',timeZoneName:'short'});
 const restore=translate(locale,'settings.snapshotRestore');
 const recover=async()=>{
  if(working.current||stage!=='confirm')return;
  working.current=true;
  setStage('restoring');
  try{
   const result=await nativeInvoke<{targetDir:string}>('platform.backup.recover',{context,id:snapshot.id,createdAt:snapshot.createdAt});
   setTarget(result.targetDir);
   setStage('done');
  }catch{setStage('failed');}
  finally{working.current=false;}
 };
 return <div data-rf-part="setting-row" data-rf-snapshot={snapshot.kind}>
  <div data-rf-part="setting-copy">
   <strong>{kind}</strong>
   <p><time dateTime={date.toISOString()}>{stamp}</time></p>
  </div>
  <DialogTrigger control={control} label={restore+' · '+kind+' · '+stamp} variant="text"
   options={{width:480,beforeClose:()=>!working.current,initialFocus:'button'}}
   onActivate={()=>setStage('confirm')}
   content={<section data-rf-part="settings-editor" data-rf-settings-editor data-rf-recovery={stage}>
    <h3 role="status">{translate(locale,stage==='done'?'settings.snapshotDone':stage==='restoring'?'settings.snapshotRestoring':stage==='failed'?'settings.snapshotFailure':'settings.snapshotQuestion')}</h3>
    <strong>{kind} · <time dateTime={date.toISOString()}>{stamp}</time></strong>
    <div data-rf-ui="settings-diagnostic"><span>{translate(locale,'settings.snapshotGap')}</span></div>
    {stage==='done'?<p data-rf-part="setting-path">{target}</p>:<p>{translate(locale,'settings.snapshotSeparate')}</p>}
    <div data-rf-part="settings-actions">
     <button type="button" disabled={stage==='restoring'} onClick={()=>control.current?.close()}>{translate(locale,stage==='done'||stage==='failed'?'workbench.ok':'workbench.cancel')}</button>
     {stage==='confirm'&&<button type="button" data-rf-variant="primary" onClick={()=>void recover()}>{translate(locale,'settings.snapshotConfirm')}</button>}
    </div>
   </section>}>{restore}</DialogTrigger>
 </div>;
}

export function SnapshotSettings({context,locale}:{context:string;locale:Language}){
 const [snapshots,setSnapshots]=useState<SnapshotList>(),[failed,setFailed]=useState(false),[attempt,setAttempt]=useState(0);
 useEffect(()=>{
  let current=true;
  setSnapshots(undefined);
  setFailed(false);
  void nativeInvoke<SnapshotList>('platform.backup.snapshots',{context}).then(result=>{
   if(current)setSnapshots(result);
  }).catch(()=>{if(current)setFailed(true);});
  return()=>{current=false;};
 },[context,attempt]);
 return <SettingsGroup title={translate(locale,'settings.snapshotTitle')}>
  <div data-rf-part="setting-row">
   <div data-rf-part="setting-copy">
    {snapshots?<><strong>{translate(locale,snapshots.snapshotsSupported?'settings.snapshotSchedule':'settings.snapshotLegacy')}</strong>
     {snapshots.snapshotsSupported&&<p>{translate(locale,'settings.snapshotRetention')}</p>}
     {snapshots.offline&&<div data-rf-ui="settings-diagnostic">{translate(locale,'settings.snapshotOffline')}</div>}
     {snapshots.lastFailure>0&&<div role="alert" data-rf-ui="settings-diagnostic">{translate(locale,'settings.snapshotDelayed')}</div>}
    </>:<span role="status">{translate(locale,failed?'settings.snapshotReadFailed':'settings.snapshotLoading')}</span>}
   </div>
   <button type="button" disabled={!snapshots&&!failed} onClick={()=>setAttempt(previous=>previous+1)}>{translate(locale,'workbench.refresh')}</button>
  </div>
  {snapshots?.items.length===0&&<p data-rf-part="setting-detail">{translate(locale,'settings.snapshotEmpty')}</p>}
  {snapshots?.items.map(snapshot=><SnapshotRow key={snapshot.id} snapshot={snapshot} context={context} locale={locale}/>)}
 </SettingsGroup>;
}
