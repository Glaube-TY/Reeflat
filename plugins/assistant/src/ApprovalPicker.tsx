import {useRef} from 'react';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import {translate} from '../i18n/messages.mts';
import type {AgentLocale,ApprovalMode} from './types';

const approvalIconPaths={
 request:'M18 11V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2 M14 10V4a2 2 0 0 0-2-2a2 2 0 0 0-2 2v2 M10 10.5V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2v8 M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15',
 assisted:'M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z M14 2v5a1 1 0 0 0 1 1h5 M9 15l2 2 4-4',
 'full-access':'M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z M12 8v4 M12 16h.01'
} satisfies Record<ApprovalMode,string>;

function ApprovalModeIcon({mode}:{mode:ApprovalMode}){
 return <svg data-assistant-approval-icon={mode} aria-hidden="true" focusable="false" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" style={{strokeWidth:'var(--rf-icon-stroke-width,1.25)'}} strokeLinecap="round" strokeLinejoin="round">
  <path d={approvalIconPaths[mode]}/>
 </svg>;
}

export function ApprovalPicker({mode,locale,disabled,onChange}:{mode:ApprovalMode;locale:AgentLocale;disabled:boolean;onChange:(mode:ApprovalMode)=>Promise<boolean>}){
 const dialog=useRef<DialogControl>(null);
 const zh=locale==='zh';
 const choices=[
  {mode:'request',label:translate(zh, "assistant.requestApproval"),detail:translate(zh, "assistant.reviewChanges")},
  {mode:'assisted',label:translate(zh, "assistant.assistedApproval"),detail:translate(zh, "assistant.approveRoutineChanges")},
  {mode:'full-access',label:translate(zh, "assistant.fullAccess"),detail:translate(zh, "assistant.executeAllowedChanges")}
 ] as const;
 const selected=choices.find(choice=>choice.mode===mode)??choices[0];
 const label=translate(zh, "assistant.approvalMode");
 return <span className="assistant-approval-control" data-assistant-approval={selected.mode}>
  <DialogTrigger label={label+' · '+selected.label} variant="ghost" size="sm" control={dialog} disabled={disabled}
   options={{width:224,position:'anchor',initialFocus:'[aria-pressed=true]'}}
   content={()=> <section className="assistant-approval-options" aria-label={label}>
    {choices.map(choice=><button key={choice.mode} type="button" data-rf-variant="ghost" aria-pressed={choice.mode===mode} title={choice.detail} disabled={disabled} onClick={()=>void onChange(choice.mode).then(saved=>{if(saved)dialog.current?.close();})}>
     <Icon name="reeflat-check" size={14}/><ApprovalModeIcon mode={choice.mode}/><span>{choice.label}</span>
    </button>)}
   </section>}>
   <ApprovalModeIcon mode={selected.mode}/><span className="assistant-approval-label">{selected.label}</span>
  </DialogTrigger>
 </span>;
}
