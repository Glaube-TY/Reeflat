import {useCallback,useEffect,useId,useRef,useState} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {HubDevices} from './HubConnection';
import {nativeInvoke} from './native';
import {failureCode,fieldText,relayFailure,RelayConfiguration,RelayLocationFields,relayLocationInput,type RelayCall,type RelayStatus,type SyncMode} from './S3RelaySettings';

export const syncModeLabels={none:'sync.modeDisabled',hub:'sync.dataHub',s3:'sync.relayTitle'} as const;
const reviewLabels={drafts:'sync.modeDrafts',pending:'sync.modePending',unknown:'sync.modeUnknown',conflicts:'sync.modeConflicts'} as const;
const reviewCounts=['drafts','pending','unknown','conflicts'] as const;
type ModeReview=Record<(typeof reviewCounts)[number],number>&{canHost:boolean;planId?:string;target?:SyncMode;occupied?:boolean};

export function SyncModePanel({context,locale,mode,target,eligible,active,recovering,onBusy,onActivated,onSelectOff}:{
 context:string;locale:'zh'|'en';mode:SyncMode;target:SyncMode;eligible:boolean;active:boolean;recovering:boolean;
 onBusy:(busy:boolean)=>void;onActivated:(mode:SyncMode,status?:RelayStatus)=>void;onSelectOff:()=>void;
}){
 const [review,setReview]=useState<ModeReview>(),[checked,setChecked]=useState<ModeReview>();
 const [busy,setBusy]=useState(false),[error,setError]=useState(''),[seal,setSeal]=useState(false);
 const pending=useRef(false),joinDialog=useRef<DialogControl>(null),form=useRef<HTMLFormElement>(null);
 const formId=useId(),feedback=useRef<HTMLDivElement>(null);
 const zh=locale==='zh',selecting=target!==mode,editingS3=target==='s3'&&eligible;
 const preview=checked?.target===target?checked:undefined;
 const blocked=!!(preview?.unknown||preview?.conflicts),requiresExistingHub=target==='hub'&&review?.canHost===false;
 const canCheck=selecting&&!requiresExistingHub&&(target==='none'||eligible);
 const joinLabel=translate(zh,target==='hub'?'sync.chooseHubDevice':'sync.relayJoin');
 const call=useCallback<RelayCall>((action,fields)=>nativeInvoke('platform.sync.relay.'+action,{context,...fields}),[context]);
 useEffect(()=>{
  setChecked(undefined);setSeal(false);setError('');
 },[mode,target]);
 useEffect(()=>{
  if(!active||!selecting||recovering||target!=='none'&&!eligible)return;
  let current=true;
  void call<ModeReview>('mode-review').then(value=>{if(current)setReview(value);}).catch(cause=>{if(current)setError(failureCode(cause));});
  return()=>{current=false;};
 },[call,active,mode,target,selecting,recovering,eligible]);
 useEffect(()=>{
  if(active&&selecting&&(preview||error))feedback.current?.scrollIntoView({block:'nearest'});
 },[active,selecting,preview,error]);
 const complete=(status?:RelayStatus)=>{
  form.current?.reset();
  setChecked(undefined);setSeal(false);setError('');
  joinDialog.current?.close();
  onActivated(target,status);
 };
 const check=async(fields?:FormData)=>{
  if(pending.current||recovering||!canCheck||!review||preview?.planId)return;
  pending.current=true;setBusy(true);onBusy(true);setError('');setSeal(false);
  try{
   setChecked(await call<ModeReview>('mode-preflight',{mode:target,
    ...(fields?{...relayLocationInput(fields),password:fieldText(fields,'password')}:{}),
   }));
  }catch(cause){setError(failureCode(cause));}
  finally{pending.current=false;setBusy(false);onBusy(false);}
 };
 const apply=async()=>{
  if(!preview?.planId||pending.current||recovering||blocked||preview.pending>0&&!seal)return;
  pending.current=true;setBusy(true);onBusy(true);setError('');
  try{
   const status=await call<RelayStatus>('mode-apply',{planId:preview.planId,sealPending:seal});
   if(status.code||status.switchStage){setError(status.code||'sync_switch_pending');setChecked(undefined);}
   else complete(status);
  }catch(cause){setError(failureCode(cause));setChecked(undefined);}
  finally{pending.current=false;setBusy(false);onBusy(false);}
 };
 const summary=preview??review;
 return <div data-rf-part="settings-editor" data-rf-layout="sync-switch" data-rf-settings-editor hidden={!selecting||recovering}>
  {target==='none'&&<p>{translate(zh,'sync.modeTurnOff')}</p>}
  {target!=='none'&&!eligible&&<p>{translate(zh,'sync.signInToUseSync')}</p>}
  {target==='hub'&&eligible&&review?.canHost&&<p>{translate(zh,mode==='s3'?'sync.modeSwitchToHostedHub':'sync.modeHostBaseline')}</p>}
  {requiresExistingHub&&mode!=='none'&&<p role="status">{translate(zh,'sync.modeUseExistingHub')}</p>}
  <form ref={form} id={formId} hidden={!editingS3} data-rf-part="settings-editor" inert={busy||recovering}
   onChange={()=>{setChecked(undefined);setSeal(false);setError('');}} onSubmit={event=>{
    event.preventDefault();void check(new FormData(event.currentTarget));
   }}>
   <RelayLocationFields zh={zh}/>
   <details data-rf-ui="disclosure">
    <summary>{translate(zh,'sync.relayUnlock')}</summary>
    <label data-rf-ui="field">{translate(zh,'sync.relayOptionalPassword')}<input name="password" type="password" minLength={8} maxLength={1024} autoComplete="new-password"/></label>
   </details>
  </form>
  {summary&&reviewCounts.some(key=>summary[key]>0)&&<dl data-rf-part="mode-review">
   {reviewCounts.map(key=><div key={key}><dt>{translate(zh,reviewLabels[key])}</dt><dd>{summary[key]}</dd></div>)}
  </dl>}
  <div ref={feedback} data-rf-part="settings-editor" aria-busy={busy}>
   {error&&<p role="alert">{relayFailure(zh,error)}</p>}
   {preview?.occupied&&<p role="status">{translate(zh,'sync.modeOccupied')}</p>}
   {preview?.planId&&<>
    <p role="status">{translate(zh,blocked?'sync.modeResolveFirst':target==='none'?'sync.modeOffChecked':'sync.modeChecked')}</p>
    {preview.pending>0&&!blocked&&<label data-rf-part="setting-toggle">
     <span>{translate(zh,'sync.modeSealPending')}</span>
     <input type="checkbox" checked={seal} disabled={busy} onChange={event=>setSeal(event.currentTarget.checked)}/>
    </label>}
   </>}
   <div data-rf-part="settings-actions">
    {requiresExistingHub&&mode!=='none'&&<button type="button" data-rf-variant="primary" disabled={busy} onClick={onSelectOff}>{translate(zh,'sync.modeSelectOff')}</button>}
    {mode==='none'&&target!=='none'&&eligible&&review&&<DialogTrigger control={joinDialog} label={joinLabel}
     disabled={busy} variant={requiresExistingHub?'primary':'ghost'} options={{width:520,beforeClose:()=>!pending.current}}
     content={()=>target==='hub'?<HubDevices kind="hubs" context={context} locale={locale} flight={pending} onConnected={()=>complete()}/>
      :<RelayConfiguration joinMode="s3" zh={zh} call={call} submitPending={pending} onSaved={complete}/>}>
     {joinLabel}
    </DialogTrigger>}
    {preview?.planId?<button type="button" data-rf-variant="primary" disabled={busy||blocked||preview.pending>0&&!seal} onClick={()=>void apply()}>{translate(zh,'sync.modeConfirm')}</button>
     :canCheck&&<button type={editingS3?'submit':'button'} form={editingS3?formId:undefined} data-rf-variant="primary" disabled={busy||!review}
      onClick={editingS3?undefined:()=>void check()}>{translate(zh,'sync.modePreflight')}</button>}
   </div>
  </div>
 </div>;
}
