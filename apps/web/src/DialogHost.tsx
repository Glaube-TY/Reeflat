import {translate} from '../../../packages/i18n/messages.mts';
import {lazy,Suspense,useCallback,useEffect,useRef,useState} from 'react';
import {createPortal} from 'react-dom';
import './dialog.css';
import {useLayer} from './overlays';
import type {NativeDialogState,NativeNotification} from './native';
import {notify,type NotificationHandle} from '../../../sdk/plugin/ui.js';
import type {ViewConflictPrompt} from './SyncConflicts';
import type {ConflictResolution} from '../../../sdk/plugin/index.js';

const Dialog=lazy(()=>import('./Dialog').then(({Dialog})=>({default:Dialog})));
const SyncConflicts=lazy(()=>import('./SyncConflicts').then(({SyncConflicts})=>({default:SyncConflicts})));

function ProtectedDialog({item}:{item:NativeDialogState['items'][number]}){
 const root=useRef<HTMLDialogElement>(null),dismiss=useRef<()=>Promise<void>>(()=>Promise.resolve());
 const call=useCallback((action:string,input?:unknown)=>window.reeflat!.dialogs!.call(item.surfaceId,item.requestId,action,input),[item.surfaceId,item.requestId]);
 const onDismiss=useCallback((handler:()=>Promise<void>)=>{dismiss.current=handler;return()=>{dismiss.current=()=>Promise.resolve();};},[]);
 useLayer(root,true,{modal:true,onDismiss:()=>dismiss.current(),initialFocus:'[data-rf-part=dialog]'});
 return createPortal(<dialog ref={root} data-rf-ui="dialog" data-rf-part="protected-dialog" aria-label={translate(item.language, "workbench.pluginDialog")} data-dialog-request={item.requestId}><Suspense fallback={<p role="status">{translate(item.language,"workbench.opening")}</p>}><Dialog call={call} onDismiss={onDismiss} locale={item.language}/></Suspense></dialog>,document.body);
}
function ConfirmationDialog({item}:{item:NativeDialogState['confirmations'][number]}){
 const root=useRef<HTMLDialogElement>(null),[busy,setBusy]=useState(false);
 const choose=async(confirmed:boolean)=>{if(busy)return;setBusy(true);try{const reply=await window.reeflat!.dialogs!.confirm(item.id,confirmed);if(!reply.ok)throw Error('unconfirmed');}catch{setBusy(false);notify(translate(document.documentElement.lang, "workbench.actionUnconfirmedTryAgain"),{tone:'error',key:'confirmation-error'});}};
 useLayer(root,true,{modal:true,onDismiss:()=>choose(false),initialFocus:'button'});
 return createPortal(<dialog ref={root} data-rf-ui="dialog" aria-label={item.title}><form data-rf-part="confirmation" onSubmit={event=>{event.preventDefault();void choose(true);}}><h2>{item.title}</h2><p>{item.message}</p><footer><button type="button" disabled={busy} onClick={()=>void choose(false)}>{item.cancelLabel}</button><button type="submit" disabled={busy}>{item.confirmLabel}</button></footer></form></dialog>,document.body);
}
function ViewConflictContent({item,finish}:{item:ViewConflictPrompt;finish:(result:ConflictResolution)=>void}){
 return <section data-rf-part="settings-editor" data-rf-settings-editor tabIndex={-1} aria-label={translate(item.language, "sync.syncConflicts")}>
  <h3>{translate(item.language, "sync.syncConflicts")}</h3>
  <Suspense fallback={<p role="status">{translate(item.language,"workbench.opening")}</p>}><SyncConflicts active context={item.context} surfaceId={item.surfaceId} locale={item.language} moduleKey={item.moduleKey} target={item.target} initialItems={item.items} onAction={finish}/></Suspense>
 </section>;
}
const dismissedConflict:ConflictResolution=Object.freeze({resolved:false,action:'dismissed'});
function ViewConflictDialog({item}:{item:ViewConflictPrompt&{id:string}}){
 const root=useRef<HTMLDialogElement>(null);
 const finish=(result:ConflictResolution)=>window.reeflat!.dialogs!.resolveConflict(item.id,result.action);
 useLayer(root,true,{modal:true,position:'center',onDismiss:async()=>{await finish(dismissedConflict);},initialFocus:'[data-rf-settings-editor]'});
 return createPortal(<dialog ref={root} data-rf-ui="dialog" data-rf-part="custom-dialog" aria-label={translate(item.language, "sync.syncConflicts")}><ViewConflictContent item={item} finish={finish}/></dialog>,document.body);
}
export function DialogHost(){
 const [state,setState]=useState<NativeDialogState>({revision:-1,items:[],confirmations:[],conflict:null});
 useEffect(()=>{
  const api=window.reeflat?.dialogs;if(!api)return;
  let active=true;const apply=(next:NativeDialogState)=>{if(active)setState(current=>next.revision>=current.revision?next:current);};
  const off=api.onState(apply);void api.state().then(reply=>{if(reply.ok&&reply.result)apply(reply.result);});
  return()=>{active=false;off();};
 },[]);
 return <>{state.items.map(item=><ProtectedDialog key={item.requestId} item={item}/>)}{state.confirmations.map(item=><ConfirmationDialog key={item.id} item={item}/>)}{state.conflict&&<ViewConflictDialog key={state.conflict.id} item={state.conflict}/>}</>;
}
export function NotificationHost(){
 useEffect(()=>{
  const entries=new Map<string,NotificationHandle>();
  const receive=(message:NativeNotification)=>{
   let ok=false;
   try{
    const key=message.surfaceId+'/'+message.key,existing=entries.get(key);
    if(message.action==='clear'){for(const [id,entry] of entries)if(id.startsWith(message.surfaceId+'/')){entry.close();entries.delete(id);}}
    else if(message.action==='close'){existing?.close();entries.delete(key);}
    else if(message.message){
     const options={key,tone:message.tone,duration:message.duration};
     if(existing?.element.isConnected)existing.update(message.message,options);
     else entries.set(key,notify(message.message,options));
    }else throw new Error('invalid_notification');
    ok=true;
   }catch{}
   for(const [id,entry] of entries)if(!entry.element.isConnected)entries.delete(id);
   if(message.requestId)void window.reeflat?.notifications?.result({surfaceId:message.surfaceId,requestId:message.requestId,ok});
  };
  const off=window.reeflat?.notifications?.onMessage(receive);
  return()=>{off?.();for(const entry of entries.values())entry.close();};
 },[]);
 return null;
}
