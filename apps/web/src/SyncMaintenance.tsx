import {useEffect,useRef,useState,type RefObject} from 'react';
import {OperationError} from '@reeflat/contracts';
import {translate} from '../../../packages/i18n/messages.mts';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {confirm} from '../../../sdk/plugin/ui.js';
import {nativeInvoke} from './native';
import {saveDifference,uploadDifference,type Difference} from './sync-differences';

const stageLabel={pending:'sync.maintenancePending',sealed:'sync.maintenanceSealed',active:'sync.maintenanceActive',retired:'sync.maintenanceRetired'} as const;
const actionLabel={seal:'sync.seal',activate:'sync.activate',retire:'sync.retire',import:'sync.importDifference'} as const;
const actionReview={seal:'sync.confirmSeal',activate:'sync.confirmActivate',retire:'sync.confirmRetire',import:'sync.confirmImport'} as const;
type Maintenance={
 role:'hub'|'client'|'none';stage:keyof typeof stageLabel;canManage:boolean;decisionId?:string;sealSeq:string;sealHash?:string;
 pending:number;unknown:number;conflicts:number;drafts:number;
 members?:{deviceId:string;platform:string;state:'waiting'|'confirmed'|'retired'}[];
 imports?:{id:string;deviceId:string;count:number}[];
};
type Options={context:string;locale:'zh'|'en';onChange:()=>void};

export function SyncMaintenance(options:Options){
 const working=useRef(false);
 const label=translate(options.locale,'sync.maintenance');
 return <DialogTrigger label={label} command="sync-maintenance" variant="text" options={{width:560,beforeClose:()=>!working.current}}
  content={()=><MaintenanceWindow {...options} working={working}/>}>{label}</DialogTrigger>;
}

function MaintenanceWindow({context,locale,onChange,working}:Options&{working:RefObject<boolean>}){
 const [status,setStatus]=useState<Maintenance>(),[error,setError]=useState(''),[busy,setBusy]=useState(false);
 const [archive,setArchive]=useState<Difference>(),[progress,setProgress]=useState<number>();
 const input=useRef<HTMLInputElement>(null);
 const run=async(mode:'read'|'change'|'save'|'upload',operation:()=>Promise<void>)=>{
  if(working.current)return;
  working.current=true;
  setBusy(true);setError('');
  try{await operation();}
  catch(cause){
   const code=cause instanceof OperationError?cause.code:'';
   const failure=mode==='save'?'sync.saveDifferenceFailed':mode==='read'?'sync.maintenanceUnavailable':
    code==='forbidden'?'sync.maintenanceApproval':code==='sync_switch_unsettled'?'sync.modeResolveFirst':
    code==='conflict'?'sync.maintenanceChanged':code==='invalid_argument'||mode==='upload'?'sync.invalidDifference':'sync.maintenanceUnknown';
   if(mode==='change'||mode==='read')setStatus(undefined);
   setError(translate(locale,failure));
  }finally{setBusy(false);setProgress(undefined);working.current=false;}
 };
 const refresh=()=>run('read',async()=>{
  setStatus(await nativeInvoke<Maintenance>('platform.sync.maintenance.read',{context}));
 });
 useEffect(()=>{void refresh();},[context]);
 const change=async(action:keyof typeof actionLabel,deviceId?:string,upload?:{id:string;file:File})=>{
  const label=translate(locale,actionLabel[action]);
  const review=translate(locale,actionReview[action],deviceId?[deviceId]:[]);
  const message=upload?[upload.file.name,upload.file.size+' B',upload.id,review].join('\n'):review;
  if(!await confirm({label,message,confirmLabel:label,cancelLabel:translate(locale,'settings.cancel'),tone:'danger'}))return;
  const decisionId=action==='seal'?undefined:status?.decisionId;
  setStatus(await nativeInvoke<Maintenance>('platform.sync.maintenance.change',{context,action,decisionId,deviceId,id:upload?.id}));
  onChange();
 };
 const selected=(file?:File)=>{
  if(!file)return;
  let id='';
  void run('upload',async()=>{id=await uploadDifference(context,file,setProgress);})
   .then(()=>{if(id)void run('change',()=>change('import',undefined,{id,file}));});
 };
 const administrator=status?.role==='hub'&&status.canManage;
 const blocked=!!(status?.members?.some(member=>member.state==='waiting')||status?.pending||status?.unknown||status?.conflicts);
 return <section data-rf-part="settings-editor" data-rf-settings-editor data-rf-sync-controls data-maintenance-stage={status?.stage}>
  <div data-rf-part="setting-row">
   <strong>{status?translate(locale,status.role==='none'?'sync.maintenanceLocal':stageLabel[status.stage]):busy?translate(locale,'sync.loading'):''}</strong>
   <button type="button" data-rf-variant="text" disabled={busy} onClick={refresh}>{translate(locale,'sync.refresh')}</button>
  </div>
  {status&&status.role!=='none'&&<>
   <dl data-rf-part="mode-review">
    {status.sealHash&&<div><dt>{translate(locale,'sync.sealPoint')}</dt><dd data-rf-part="setting-path">{status.sealSeq} · {status.sealHash}</dd></div>}
    <div><dt>{translate(locale,'sync.modePending')}</dt><dd>{status.pending}</dd></div>
    <div><dt>{translate(locale,'sync.modeUnknown')}</dt><dd>{status.unknown}</dd></div>
    <div><dt>{translate(locale,'sync.conflicts')}</dt><dd>{status.conflicts}</dd></div>
    <div><dt>{translate(locale,'sync.modeDrafts')}</dt><dd>{status.drafts}</dd></div>
   </dl>
   {status.members?.map(member=><div data-sync-member={member.state} key={member.deviceId}>
    <span data-rf-part="setting-path">{member.platform} · {translate(locale,`sync.${member.state}`)}<small>{member.deviceId}</small></span>
    {administrator&&status.stage==='sealed'&&member.state==='waiting'&&<button type="button" data-rf-variant="ghost" data-rf-tone="danger" data-sync-action="retire" disabled={busy} onClick={()=>void run('change',()=>change('retire',member.deviceId))}>{translate(locale,'sync.retire')}</button>}
   </div>)}
   {status.role==='hub'&&!administrator&&<p data-rf-part="setting-detail">{translate(locale,'sync.maintenanceApproval')} {translate(locale,'sync.maintenanceReview')}</p>}
   {administrator&&status.stage==='sealed'&&blocked&&<p data-rf-part="setting-detail">{translate(locale,'sync.maintenanceBlocked')}</p>}
   <div data-rf-part="settings-actions">
    {administrator&&status.stage==='pending'&&<button type="button" data-sync-action="seal" disabled={busy} onClick={()=>void run('change',()=>change('seal'))}>{translate(locale,'sync.seal')}</button>}
    {administrator&&status.stage==='sealed'&&<button type="button" data-sync-action="activate" disabled={busy||blocked} onClick={()=>void run('change',()=>change('activate'))}>{translate(locale,'sync.activate')}</button>}
    {administrator&&status.stage==='active'&&<>
     <input type="file" hidden ref={input} accept=".zip,application/zip" aria-label={translate(locale,'sync.selectDifference')} disabled={busy} onChange={event=>{selected(event.currentTarget.files?.[0]);event.currentTarget.value='';}}/>
     <button type="button" data-sync-action="import" disabled={busy} onClick={()=>input.current?.click()}>{translate(locale,'sync.importDifference')}</button>
    </>}
    {status.role==='client'&&<button type="button" data-sync-action="export" disabled={busy} onClick={()=>void run('change',async()=>{
     setArchive(await nativeInvoke<Difference>('platform.sync.maintenance.change',{context,action:'export'}));
    })}>{translate(locale,'sync.exportDifference')}</button>}
    {archive&&<button type="button" data-sync-action="save" disabled={busy} onClick={()=>void run('save',async()=>{await saveDifference(context,archive,setProgress);})}>{translate(locale,'sync.saveDifference')}</button>}
   </div>
   {archive&&<p data-rf-part="setting-path" role="status">{translate(locale,'sync.exportReady')} {archive.path}</p>}
   {status.imports?.map(item=><div data-sync-import={item.id} key={item.id}>
    <strong>{translate(locale,'sync.reviewImport',[item.count])}</strong>
    <div data-rf-part="setting-path">{item.deviceId} · {item.id}</div>
   </div>)}
  </>}
  {progress!==undefined&&<span role="status">{translate(locale,'sync.differenceProgress',[progress])}</span>}
  {error&&<p role="alert">{error}</p>}
 </section>;
}
