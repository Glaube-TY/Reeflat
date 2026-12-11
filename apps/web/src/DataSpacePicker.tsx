import {translate, type LanguagePreference, type MessageKey} from '../../../packages/i18n/messages.mts';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {useEffect,useRef,useState} from 'react';
import type {DataSpaceState} from './native';
import {languageOptions, setLanguage, useLanguage, useLanguagePreference} from './language';
import './data-spaces.css';

const messages:Record<string,MessageKey>={
 unsupported_format:"workbench.thisFolderIsNotAWorkspaceForThis",
 directory_not_empty:"workbench.chooseAnEmptyFolderToCreateAWorkspace",
 protected_path:"workbench.chooseADataFolderOutsideTheApplicationAnd",
 unsafe_path:"workbench.thisLocationCannotBeOpenedSafelyChooseA",
 root_in_use:"workbench.anotherApplicationInstanceIsUsingThisWorkspaceClose",
 workspace_unavailable:"workbench.cannotOpenThisWorkspaceCheckTheFolderPermissions",
 index_unavailable:"workbench.cannotReadTheWorkspaceListCheckAccessTo",
};
function Folder(){return <Icon name="reeflat-files" size={24}/>;}
export default function DataSpacePicker({state,onOpened,onReload}:{state:DataSpaceState;onOpened:()=>Promise<void>;onReload:()=>Promise<void>}){
 const locale=useLanguage(),preference=useLanguagePreference(),[busy,setBusy]=useState(false),[error,setError]=useState(state.error??'');
 const heading=useRef<HTMLHeadingElement>(null),inFlight=useRef(false),zh=locale==='zh';
 useEffect(()=>{heading.current?.focus();},[]);
 const action=async(kind:'open'|'create'|'forget',path:string|null=null)=>{
  if(inFlight.current)return;inFlight.current=true;setBusy(true);setError('');
  try{
   const reply=await window.reeflat!.dataSpaces!.action(kind,path);
   if(!reply.ok){setError(reply.code??'workspace_unavailable');return;}
   if(kind==='forget')await onReload();else if(!reply.result?.cancelled)await onOpened();
  }catch{setError('workspace_unavailable');}finally{inFlight.current=false;setBusy(false);}
 };
 const message=translate(locale, messages[error]??"workbench.theActionCouldNotCompleteTryAgain");
 return <main data-rf-part="data-space-picker" aria-busy={busy}>
  <header><span data-rf-part="brand"><Icon name="reeflat-logo" size={24}/>Reeflat</span><select aria-label={translate(zh, "workbench.language")} value={preference} disabled={busy} onChange={event=>setLanguage(event.target.value as LanguagePreference)}>{languageOptions(locale).map(({value,label})=><option key={value} value={value}>{label}</option>)}</select></header>
  <div data-rf-part="data-space-layout">
   <section data-rf-part="data-space-actions">
    <Folder/><h1 ref={heading} tabIndex={-1}>{translate(zh, "workbench.openYourWorkspace")}</h1>
    <p>{translate(zh, "workbench.chooseALocalFolderForYourNotesPlugin")}</p>
    <button type="button" data-primary disabled={busy} onClick={()=>void action('create')}>{translate(zh, "workbench.createWorkspace")}</button>
    <button type="button" disabled={busy} onClick={()=>void action('open')}>{translate(zh, "workbench.openExistingWorkspace")}</button>
    {busy&&<p role="status">{translate(zh, "workbench.opening2")}</p>}
    {error&&<div role="alert"><p>{message}</p><button type="button" disabled={busy} onClick={()=>{setError('');void onReload();}}>{translate(zh, "workbench.checkAgain")}</button></div>}
   </section>
   <section data-rf-part="data-space-recents" aria-labelledby="recent-spaces">
    <h2 id="recent-spaces">{translate(zh, "workbench.recentWorkspaces")}</h2>
    {state.items.length?<ul>{state.items.map(item=><li key={item.path}>
     <button type="button" data-rf-variant="ghost" disabled={busy} onClick={()=>void action('open',item.path)}><span data-rf-part="data-space-name">{item.name}{item.recovery&&<small data-rf-ui="badge" data-rf-size="sm">{translate(zh,"workbench.recoveryWorkspace")}</small>}{item.running&&<small data-rf-ui="badge" data-rf-size="sm">{translate(zh, "workbench.open")}</small>}</span><span data-rf-part="data-space-path">{item.path}</span></button>
     <button type="button" data-rf-variant="ghost" disabled={busy||item.running} aria-label={(translate(zh, "workbench.removeFromList"))+item.name} title={item.running?(translate(zh, "workbench.closeTheWorkspaceBeforeRemovingItFromThe")):(translate(zh, "workbench.removeFromListOnly"))} onClick={()=>void action('forget',item.path)}><Icon name="reeflat-close"/></button>
    </li>)}</ul>:<p>{translate(zh, "workbench.yourOpenedWorkspacesWillAppearHere")}</p>}
   </section>
  </div>
 </main>;
}
