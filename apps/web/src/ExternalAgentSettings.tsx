import {useEffect,useRef,useState} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {copyText,notify} from '../../../sdk/plugin/ui.js';
import type {ApprovalMode} from '../../../plugins/assistant/src/types';
import {useAssistantNavigation} from '../../../sdk/plugin/assistant-react';
import {nativeInvoke} from './native';

type ExternalSession={id:string;title:string;external?:boolean;expiresAt?:number;approvalMode:ApprovalMode};
type IssuedCredential={session:ExternalSession;token:string};

function Credentials({locale,origin}:{locale:'zh'|'en';origin:string}){
 const zh=locale==='zh',assistant=useAssistantNavigation();
 const [sessions,setSessions]=useState<ExternalSession[]>([]),[title,setTitle]=useState(''),[mode,setMode]=useState<ApprovalMode>('request');
 const [issued,setIssued]=useState<IssuedCredential>(),[busy,setBusy]=useState(false),[message,setMessage]=useState('');
 const inFlight=useRef(false);
 const modes={request:translate(zh,"settings.agentRequestApproval"),assisted:translate(zh,"settings.agentAssistedApproval"),'full-access':translate(zh,"settings.agentFullAccess")};
 const refresh=async()=>{
  const rows=await nativeInvoke<ExternalSession[]>('platform.agent.sessions.list',{});
  setSessions(rows.filter(session=>session.external&&(session.expiresAt??0)>Date.now()/1000));
 };
 useEffect(()=>{void refresh().catch(()=>setMessage(translate(zh,"settings.cannotReadAgentCredentials")));},[]);
 async function update(operation:()=>Promise<void>){
  if(inFlight.current)return;
  inFlight.current=true;setBusy(true);setMessage('');
  try{await operation();assistant?.changed();assistant?.configurationChanged();}
  catch{setMessage(translate(zh,"settings.agentCredentialUnconfirmed"));}
  finally{
   await refresh().catch(()=>setMessage(translate(zh,"settings.cannotReadAgentCredentials")));
   inFlight.current=false;setBusy(false);
  }
 }
 async function copyToken(token:string){
  try{await copyText(token);notify(translate(zh,'settings.accessTokenCopied'),{tone:'success',key:'external-agent-token-copy'});}
  catch{notify(translate(zh,'settings.couldNotCopyTheAccessTokenTryAgain'),{tone:'error',key:'external-agent-token-copy'});}
 }
 return <section data-rf-part="settings-editor" data-rf-settings-editor>
  <h3>{translate(zh,"settings.externalAgent")}</h3>
  <dl data-rf-part="settings-addresses">
   <div><dt>MCP</dt><dd>{origin}/mcp</dd></div>
   <div><dt>HTTP</dt><dd>{origin}/api</dd></div>
  </dl>
  <form data-rf-layout="agent-credential" onSubmit={event=>{
   event.preventDefault();
   void update(async()=>{
    const credential=await nativeInvoke<IssuedCredential>('platform.agent.external.issue',{title:title.trim(),mode});
    setIssued(credential);setTitle('');
   });
  }}>
   <label>{translate(zh,"settings.agentCredentialName")}<input required maxLength={40} value={title} disabled={busy} onChange={event=>setTitle(event.target.value)}/></label>
   <label>{translate(zh,"settings.agentApprovalMode")}<select value={mode} disabled={busy} onChange={event=>setMode(event.target.value as ApprovalMode)}>
    {Object.entries(modes).map(([key,label])=><option key={key} value={key}>{label}</option>)}
   </select></label>
   <button type="submit" data-rf-variant="primary" disabled={busy||!title.trim()}>{translate(zh,"settings.issueAgentCredential")}</button>
  </form>
  {issued&&<div data-rf-layout="agent-issued-token">
   <label>{translate(zh,"settings.agentCredentialOnce")}<input readOnly value={issued.token} onFocus={event=>event.target.select()}/></label>
   <button type="button" onClick={()=>void copyToken(issued.token)}>{translate(zh,"settings.copyAccessToken")}</button>
  </div>}
  {sessions.map(session=><div key={session.id} data-rf-part="setting-row">
   <div data-rf-part="setting-copy"><strong>{session.title}</strong><small>{modes[session.approvalMode]} · {new Date(session.expiresAt!*1000).toLocaleString(locale)}</small></div>
   <button type="button" data-rf-variant="text" data-rf-tone="danger" disabled={busy} onClick={()=>void update(async()=>{
    await nativeInvoke('platform.agent.external.revoke',{id:session.id});
    if(issued?.session.id===session.id)setIssued(undefined);
   })}>{translate(zh,"workbench.revokeAccess")}</button>
  </div>)}
  {message&&<p role="alert">{message}</p>}
 </section>;
}

export function ExternalAgentSettings({locale,origin}:{locale:'zh'|'en';origin:string}){
 const label=translate(locale==='zh',"settings.externalAgent");
 const [opened,setOpened]=useState(false);
 return <div data-rf-part="setting-row">
  <strong>{label}</strong>
  <DialogTrigger label={label} options={{width:520}} onActivate={()=>setOpened(true)} content={opened?<Credentials locale={locale} origin={origin}/>:null}>
   {translate(locale==='zh',"settings.settings")}
  </DialogTrigger>
 </div>;
}
