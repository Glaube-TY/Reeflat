import {subscribeEntityChanges} from '../../../sdk/plugin/sync.js';
import {translate} from '../i18n/messages.mts';
import {Fragment,memo,useEffect,useLayoutEffect,useMemo,useRef,useState,type ChangeEvent} from 'react';
import {newReeflatId,OperationError} from '@reeflat/contracts';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import {SidebarResizeHandle} from '../../../sdk/plugin/sidebar-react';
import {confirm,copyText,notify} from '../../../sdk/plugin/ui.js';
import {useAssistantNavigation,type AssistantReference} from '../../../sdk/plugin/assistant-react';
import {previewHTML} from '../../../packages/markdown/src/preview';
import '../../../packages/markdown/src/editor.css';
import {ApprovalPicker} from './ApprovalPicker';
import {ModelPicker,selectAvailableModel} from './ModelPicker';
import type {AgentLocale,ApprovalMode,Confirmation,Message,Model,ModelSelection,RunEvents,Session,SessionSummary,Settings,Snapshot} from './types';
import {ConversationHistory,useConversationHistory} from './ConversationHistory';
import {useConversationDraft,type ConversationDraft} from './conversation-draft';
import {ExecutionTimeline} from './ExecutionTimeline';
import {compactCommand,contextTokenCount,ContextMeter,useContextUsage,type ContextMarker,type ContextUsage} from './ContextMeter';
import {ComposerTools,withoutComposerMarker,type ComposerControl,type ComposerMarker} from './ComposerTools';
import {attachmentByteLimit,attachmentBytes,attachmentCountLimit,describeAttachment,uploadChatAttachment} from './chat-attachments';
import './view.css';

const Markdown=memo(function Markdown({source,id,locale}:{source:string;id:string;locale:AgentLocale}){
 const html=useMemo(()=>{
  const fragment=document.createElement('template');
  fragment.innerHTML=previewHTML(source,'assistant-'+id,false,locale);
  for(const image of fragment.content.querySelectorAll('img'))image.replaceWith(document.createTextNode(image.alt));
  for(const anchor of fragment.content.querySelectorAll('a'))if(!anchor.getAttribute('href')?.startsWith('#'))anchor.replaceWith(...anchor.childNodes);
  return fragment.innerHTML;
 },[source,id,locale]);
 return <div className="rf-markdown-preview-content assistant-markdown" dangerouslySetInnerHTML={{__html:html}}/>;
});


const referenceIcons:Record<string,string>={notes:'reeflat-notes',tasks:'reeflat-tasks',journal:'reeflat-sticky-note',capsules:'reeflat-bookmark'};

const maskedReferenceTitle='••••';

function ReferenceButtons({references,knownReferences,open}:{references:AssistantReference[];knownReferences?:AssistantReference[];open:(reference:AssistantReference)=>void}){
 return <div className="assistant-references">{references.map(reference=>{
  const knownReference=reference.title===maskedReferenceTitle
   ? knownReferences?.find(item=>item.pluginKey===reference.pluginKey&&item.entityId===reference.entityId&&item.title&&item.title!==maskedReferenceTitle)
   : undefined;
  const displayReference=knownReference??reference;
  return <button key={reference.pluginKey+reference.entityId} type="button" data-rf-variant="ghost" data-rf-size="sm" onClick={()=>open(displayReference)}><Icon name={referenceIcons[reference.pluginKey]??'reeflat-component'} size={14}/><span>{displayReference.title}</span></button>;
 })}</div>;
}

function MessageBlock({message:latest,locale,open,branch,regenerate,readVersion,blocked}:{message:Message;locale:AgentLocale;open:(reference:AssistantReference)=>void;branch?:()=>void;regenerate?:()=>void;readVersion?:(version:number)=>Promise<Message>;blocked:boolean}){
 const zh=locale==='zh';
 const [copyState,setCopyState]=useState('');
 const [version,setVersion]=useState<{latest:number;number:number;reply:Message}>(),[loadingVersion,setLoadingVersion]=useState(false);
 const total=latest.version??1,shown=version?.latest===total?version:undefined;
 const message=shown?.reply??latest,number=shown?.number??total;
 async function selectVersion(next:number){
  if(!readVersion||loadingVersion||next<1||next>total)return;
  setCopyState('');
  if(next===total){setVersion(undefined);return;}
  setLoadingVersion(true);
  try{setVersion({latest:total,number:next,reply:await readVersion(next)});}
  catch{notify(translate(zh,'assistant.cannotReadReplyVersion'),{tone:'error',key:'assistant-reply-version'});}
  finally{setLoadingVersion(false);}
 }
 const editLabel=translate(zh,'assistant.editInBranch'),regenerateLabel=translate(zh,'assistant.regenerateReply');
 if(message.role==='user')return <article className="assistant-user-turn">
  <div className="assistant-user">
   {message.text}
   {!!message.context?.length&&<ReferenceButtons references={message.context} open={open}/>}
   {!!message.attachments?.length&&<ul className="assistant-sent-attachments" aria-label={translate(zh,'assistant.attachments')}>
    {message.attachments.map(attachment=><li key={attachment.id}>{attachment.name}</li>)}
   </ul>}
  </div>
  {branch&&<div className="assistant-message-actions"><button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={editLabel} title={editLabel} disabled={blocked} onClick={branch}><Icon name="reeflat-split" size={15}/></button></div>}
 </article>;
 return <article className="assistant-reply">
  <ExecutionTimeline key={message.runId??message.id} steps={message.steps} locale={locale} durationMs={message.durationMs} renderReferences={items=><ReferenceButtons references={items} knownReferences={message.references} open={open}/>}/>
  {message.text&&<Markdown source={message.text} id={message.id} locale={locale}/>}
  {!!message.references?.length&&<ReferenceButtons references={message.references} open={open}/>}
  <div className="assistant-message-actions">
   {message.text&&<button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "assistant.copyReply")} title={translate(zh, "assistant.copyReply")} onClick={()=>void copyText(message.text).then(()=>setCopyState(translate(zh, "assistant.copied"))).catch(()=>setCopyState(translate(zh, "assistant.couldNotCopy")))}><Icon name="reeflat-copy" size={15}/></button>}
   {regenerate&&<button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={regenerateLabel} title={regenerateLabel} disabled={blocked} onClick={regenerate}><Icon name="reeflat-refresh" size={15}/></button>}
   {copyState&&<span role="status">{copyState}</span>}
   {message.modelLabel&&<span className="assistant-message-model" title={message.modelLabel}>{message.modelLabel}</span>}
   {total>1&&readVersion&&<div className="assistant-reply-versions" aria-busy={loadingVersion}>
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh,'assistant.previousReplyVersion')} disabled={loadingVersion||number===1} onClick={()=>void selectVersion(number-1)}><Icon name="reeflat-chevron-left" size={14}/></button>
    <span aria-live="polite" aria-label={translate(zh,'assistant.replyVersionOf',[number,total])}>{number}/{total}</span>
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh,'assistant.nextReplyVersion')} disabled={loadingVersion||number===total} onClick={()=>void selectVersion(number+1)}><Icon name="reeflat-chevron-right" size={14}/></button>
   </div>}
  </div>
 </article>;
}

const awaitingApproval=(plan:Confirmation)=>plan.status==='pending'||plan.status==='working'||plan.status==='unknown';

function Review({plan,locale,open,updated}:{plan:Confirmation;locale:AgentLocale;open:(reference:AssistantReference)=>void;updated:(plan:Confirmation)=>void}){
 const bridge=useAssistantNavigation(),zh=locale==='zh';
 const [selected,setSelected]=useState(()=>new Set(plan.actions.map(action=>action.id))),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const pending=plan.status==='pending',tasksOnly=plan.actions.every(action=>!action.kind||action.kind==='task');
 const verify=plan.status==='unknown'||plan.status==='working';
 const status:Record<string,string>={completed:plan.automatic?translate(zh, "assistant.automaticallyExecuted"):tasksOnly?translate(zh, "assistant.tasksCreated"):translate(zh, "assistant.actionsCompleted"),partial:translate(zh, "assistant.partiallyCompleted"),rejected:translate(zh, "assistant.dismissed"),failed:translate(zh, "assistant.actionsFailed"),unknown:translate(zh, "assistant.actionsNeedVerification"),working:translate(zh, "assistant.applyingPlan")};
 const states:Record<string,string>={created:translate(zh, "assistant.created"),completed:translate(zh, "assistant.completed"),failed:translate(zh, "assistant.failed"),skipped:translate(zh, "assistant.skipped"),unknown:translate(zh, "assistant.unconfirmed"),ready:translate(zh, "assistant.pending")};
 async function choose(decision?:'approve'|'reject'){
  if(!bridge||busy)return;
  setBusy(true);setError('');
  try{
   const result=await bridge.request<Confirmation>(decision?'confirmations.decide':'confirmations.check',{confirmationId:plan.id,...(decision?{decision,selectedActionIds:[...selected]}:{})});
   updated(result);bridge.changed();
  }catch{
   setError(translate(zh, "assistant.actionUnconfirmedCheckTheCurrentState"));
   await bridge.request<Confirmation[]>('confirmations.list',{sessionId:plan.sessionId}).then(rows=>{const current=rows.find(item=>item.id===plan.id);if(current)updated(current);}).catch(()=>{});
  }finally{setBusy(false);}
 }
 const heading=pending?(tasksOnly?translate(zh, "assistant.tasksToConfirm"):translate(zh, "assistant.actionsToConfirm")):status[plan.status]??plan.status;
 const actions=plan.actions.map(action=>{
   const priority={low:translate(zh, "assistant.lowPriority"),medium:translate(zh, "assistant.mediumPriority"),high:translate(zh, "assistant.highPriority")}[action.priority??''];
   const pluginKey=action.pluginKey??'tasks',task=pluginKey==='tasks'&&(!action.kind||action.kind==='task');
   const mood={good:translate(zh, "assistant.happy"),calm:translate(zh, "assistant.calm"),neutral:translate(zh, "assistant.neutral"),low:translate(zh, "assistant.low"),tired:translate(zh, "assistant.tired")}[action.mood??''];
   const fields=[...(task?[action.planDay,action.dueAt&&new Date(action.dueAt).toLocaleString(locale),priority,action.projectName||(action.projectId?translate(zh, "assistant.selectedList"):translate(zh, "assistant.inbox"))]
    :action.kind==='journal'?[translate(zh, "assistant.journal"),action.planDay,mood]
    :action.kind==='journal-attachment'?[translate(zh, "assistant.attachToJournal"),action.planDay]
    :action.kind==='capsule'?[translate(zh, "assistant.inspirationCapsule"),action.source]
    :[action.pluginName?.[locale],action.operation]),action.code].filter(Boolean);
   return <div className="assistant-plan-action" key={action.id}>
    {pending?<label><input type="checkbox" checked={selected.has(action.id)} disabled={busy} onChange={event=>{const checked=event.target.checked;setSelected(previous=>{const next=new Set(previous);if(checked)next.add(action.id);else next.delete(action.id);return next;});}}/><span>{action.title}</span></label>:
     <div>{action.status==='created'&&action.entityId&&referenceIcons[pluginKey]?<button type="button" className="assistant-receipt-link" data-rf-variant="ghost" onClick={()=>open({pluginKey,entityId:action.entityId!,title:action.title})}>{action.title}</button>:<span className={action.status==='skipped'?'assistant-muted':undefined}>{action.title}</span>} <span className="assistant-muted">{states[action.status]??''}</span></div>}
    {!!fields.length&&<small>{fields.join(' · ')}</small>}
    {pending&&action.preview&&action.preview!==action.title&&<pre className="assistant-action-preview">{action.preview}</pre>}
   </div>;
  });
 if(!pending&&!verify)return <details className="assistant-plan"><summary>{heading}</summary>{actions}</details>;
 return <section className="assistant-plan" aria-label={tasksOnly?translate(zh, "assistant.taskPlan"):translate(zh, "assistant.actionPlan")}>
  <strong>{heading}</strong>
  {actions}
  {(pending||verify)&&<div className="assistant-plan-tools">
   {pending&&<><button type="button" data-rf-variant="ghost" disabled={busy} onClick={()=>void choose('reject')}>{translate(zh, "assistant.dismiss")}</button><button type="button" data-rf-variant="primary" disabled={busy||!selected.size} onClick={()=>void choose('approve')}>{tasksOnly?translate(zh, "assistant.confirmTasks"):translate(zh, "assistant.confirmActions")}</button></>}
   {verify&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void choose()}>{translate(zh, "assistant.checkStatus")}</button>}
  </div>}
  {error&&<p role="alert">{error}</p>}
 </section>;
}

const quickPrompts=[
 {icon:'reeflat-notes',label:'assistant.commandSummarize',prompt:'assistant.promptSummarize'},
 {icon:'reeflat-calendar',label:'assistant.commandToday',prompt:'assistant.promptToday'},
 {icon:'reeflat-sticky-note',label:'assistant.commandJournal',prompt:'assistant.promptJournal'},
 {icon:'reeflat-tasks',label:'assistant.quickPlan',prompt:'assistant.quickPlanPrompt'},
] as const;

type PendingSend={requestId:string;session:Session;draft?:ConversationDraft;resumeRunId?:string};
type PendingCompaction={id:string;selection:ModelSelection;requestId:string;expectedRevision:number;command?:{text:string;remaining:string}};

const runErrorLabels:Record<string,Parameters<typeof translate>[1]>={
 agent_context_limit:'assistant.contextLimitExceeded',
 agent_model_unavailable:'assistant.modelUnavailable',
 agent_loop_detected:'assistant.toolLoopDetected',
 model_first_response_timeout:'assistant.firstModelResponseTimedOut',
 model_stream_idle:'assistant.modelStreamWentIdle',
 model_request_timeout:'assistant.modelRequestTimedOut',
 model_stream_interrupted:'assistant.modelStreamDisconnected',
 model_invalid_response:'assistant.modelResponseInvalid',
 model_output_incomplete:'assistant.modelOutputIncomplete',
 model_rate_limited:'assistant.modelRateLimited',
 model_provider_failed:'assistant.modelProviderFailed',
 model_authorization_failed:'assistant.modelAuthorizationFailed',
 model_connection_failed:'assistant.modelConnectionFailed',
 storage_failed:'assistant.conversationStorageFailed',
};

function CompactionMarker({marker,locale,open}:{marker:ContextMarker;locale:AgentLocale;open:(reference:AssistantReference)=>void}){
 const zh=locale==='zh';
 return <details className="assistant-context-marker">
  <summary>
   <span>{translate(zh,'assistant.contextCompactionMarker',[marker.coveredTurns,contextTokenCount(marker.tokensBefore,locale,true),contextTokenCount(marker.tokensAfter,locale,true)])}</span>
   <Icon name="reeflat-chevron-down" size={14}/>
  </summary>
  <div className="assistant-context-marker-body">
   <Markdown source={marker.summary} id={marker.id} locale={locale}/>
   {!!marker.references?.length&&<ReferenceButtons references={marker.references} open={open}/>}
  </div>
 </details>;
}

function mergeLatest(previous:Session|undefined,latest:Session,snapshot?:Snapshot):Session{
 if(previous?.id!==latest.id||!latest.messages.length)return latest;
 const received=new Set(latest.messages.map(message=>message.id));
 if(latest.before&&previous.messages.length&&!previous.messages.some(message=>received.has(message.id)))return latest;
 const earlier=previous.messages.filter(message=>!received.has(message.id));
 if(snapshot?.replyVersion&&snapshot.state==='completed'&&!snapshot.error){
  const position=earlier.findIndex(message=>message.id===snapshot.regenerateMessageId);
  if(position!==-1)earlier[position]={id:earlier[position].id,role:'assistant',text:snapshot.text,runId:snapshot.runId,references:snapshot.references,steps:snapshot.steps,durationMs:snapshot.durationMs,modelLabel:snapshot.modelLabel,version:snapshot.replyVersion};
 }
 if(snapshot?.state==='completed'){
  const position=earlier.findIndex(message=>message.role==='assistant'&&message.runId===snapshot.runId);
  if(position!==-1)earlier[position]={...earlier[position],text:snapshot.text,steps:snapshot.steps,durationMs:snapshot.durationMs};
 }
 return {...latest,before:Math.min(previous.before??0,latest.before??0),messages:[...earlier,...latest.messages]};
}

export function AssistantChat({locale,active=true,drawer=false,attachment}:{locale:AgentLocale;active?:boolean;drawer?:boolean;attachment?:{serial:number;reference:AssistantReference}}){
 const bridge=useAssistantNavigation(),zh=locale==='zh',request=bridge?.request;
 const [settings,setSettings]=useState<Settings>(),[models,setModels]=useState<Model[]>([]);
 const [compacting,setCompacting]=useState(false),[pendingCompactions,setPendingCompactions]=useState<Record<string,PendingCompaction>>({});
 const [compactionError,setCompactionError]=useState<{id?:string;message:string}>();
 const [sessions,setSessions]=useState<SessionSummary[]>([]),[session,setSession]=useState<Session>();
 const [plans,setPlans]=useState<Confirmation[]>([]),[run,setRun]=useState<Snapshot>();
 const [error,setError]=useState(''),[unconfirmed,setUnconfirmed]=useState<PendingSend>();
 const [deleting,setDeleting]=useState(''),[attaching,setAttaching]=useState(false),[attachmentError,setAttachmentError]=useState('');
 const [restoringConversation,setRestoringConversation]=useState(false);
 const [sidebar,setSidebar]=useState(true),[sending,setSending]=useState(false),[showLatest,setShowLatest]=useState(false),[approvalSaving,setApprovalSaving]=useState(false),[loadingOlder,setLoadingOlder]=useState(false);
 const [syncRevision,setSyncRevision]=useState(0),syncDirty=useRef(false);
 const IME=useRef(false),pending=useRef(false),initial=useRef(false),selectionSerial=useRef(0),runCursor=useRef(0);
 const viewport=useRef<HTMLDivElement>(null),atBottom=useRef(true),usedAttachment=useRef(0),chooser=useRef<DialogControl>(null);
 const historySidebar=useRef<HTMLElement>(null),expandHistoryButton=useRef<HTMLButtonElement>(null);
 const draftElement=useRef<HTMLTextAreaElement>(null),scrollAnchor=useRef<{top:number;height:number}|undefined>(undefined);
 const branchRequest=useRef<{source:string;message:string;branchId:string}|undefined>(undefined);
 const composerControl=useRef<ComposerControl>(null),contextDialog=useRef<DialogControl>(null);
 const draftStore=useConversationDraft(request,bridge?.registerDraftGuard);
 const draft=draftStore.value?.text??'',references=draftStore.value?.references??[],attachments=draftStore.value?.attachments??[];
 const navigation=useConversationHistory(bridge,sessions,active,locale,adoptSummaries);
 const sessionID=session?.id;
 useEffect(()=>setAttachmentError(''),[draftStore.value?.sessionId]);
 const approvalMode=session?.approvalMode??'request';
 const activeRun=run?.state==='running';
 const canResume=!!run?.resumable&&(run.state==='interrupted'||run.state==='failed')&&run.runId===session?.runId&&!session.archived;
 const chosen=useMemo(()=>selectAvailableModel(models,draftStore.value?.selection,session?.selection,settings?.selection,settings?.modelId?{providerId:settings.modelId,modelId:''}:undefined),[models,draftStore.value?.selection,session?.selection,settings?.selection,settings?.modelId]);
 const contextInput=useMemo(()=>chosen?{id:sessionID,selection:chosen,text:draft,references:draftStore.value?.references,attachments:draftStore.value?.attachments}:undefined,[sessionID,chosen,draft,draftStore.value?.references,draftStore.value?.attachments]);
 const context=useContextUsage(request,active&&!!settings?.enabled&&!!draftStore.value,contextInput,session?.revision);
 const contextMarkers=useMemo(()=>{
  const groups=new Map<number,ContextMarker[]>();
  const markers=new Map([...(context.markers??[]),...(session?.contextMarkers??[])].map(marker=>[marker.id,marker]));
  for(const marker of markers.values())groups.set(marker.before,[...(groups.get(marker.before)??[]),marker]);
  return groups;
 },[context.markers,session?.contextMarkers]);
 const currentCompaction=sessionID?pendingCompactions[sessionID]:undefined;

 async function configuration(){
  if(!request)return;
  const [config,profiles]=await Promise.all([request<Settings>('settings.read'),request<Model[]>('models.list')]);
  setSettings(config);setModels(profiles);
 }

 function selectSessions(items:SessionSummary[]){
  return [...items].filter(item=>!item.external&&!item.archived).sort((left,right)=>right.updatedAt.localeCompare(left.updatedAt));
 }

 function rememberSummary(summary:SessionSummary){
  setSessions(items=>items.some(item=>item.id===summary.id)?items.map(item=>item.id===summary.id?summary:item):[summary,...items]);
 }

 function adoptSummaries(summaries:SessionSummary[],replace=false){
  const updated=new Map(summaries.map(summary=>[summary.id,summary]));
  setSessions(items=>replace?summaries:items.map(item=>updated.get(item.id)??item));
  setSession(current=>{
   const summary=current&&updated.get(current.id);
   return summary&&current?{...current,...summary,groupId:summary.groupId,pinned:summary.pinned,archived:summary.archived}:current;
  });
 }

 function resetConversation(saved:ConversationDraft){
  setSession(undefined);setRun(undefined);setPlans([]);setUnconfirmed(undefined);setError('');
  draftStore.restore(saved);
 }

 function showRunResult(snapshot:Snapshot){
  if(snapshot.state==='interrupted')setError(translate(zh,'assistant.generationWasInterrupted'));
  else if(snapshot.state==='failed'||snapshot.error)setError(translate(zh,runErrorLabels[snapshot.error??'']??'assistant.generationIncomplete'));
 }

 function approvalUpdated(updated:Confirmation){
  setPlans(previous=>previous.map(plan=>plan.id===updated.id?updated:plan));
  if(!request||awaitingApproval(updated))return;
  const serial=selectionSerial.current;
  const refresh=async()=>{
   for(let attempt=0;attempt<3&&selectionSerial.current===serial;attempt++){
    try{
     const [{snapshot},latest]=await Promise.all([request<RunEvents>('run.events',{runId:updated.runId,afterSeq:0}),request<Session>('sessions.read',{id:updated.sessionId})]);
     if(selectionSerial.current!==serial)return;
     setSession(previous=>previous?.id===latest.id?mergeLatest(previous,latest,snapshot):previous);
     if(latest.runId===snapshot.runId){
      runCursor.current=snapshot.sequence;
      setRun(previous=>previous?.state==='running'&&previous.runId!==snapshot.runId?previous:snapshot);
      setError('');showRunResult(snapshot);
     }
     return;
    }catch{
     await new Promise(resolve=>window.setTimeout(resolve,250));
    }
   }
   if(selectionSerial.current===serial)setError(translate(zh,'assistant.conversationStorageFailed'));
  };
  void refresh();
 }

 async function load(id:string){
  if(!request)return false;
  const serial=++selectionSerial.current;
  const [selected,approvals,savedDraft]=await Promise.all([
   request<Session>('sessions.read',{id}),
   request<Confirmation[]>('confirmations.list',{sessionId:id}),
   request<ConversationDraft>('draft.read',{id}),
  ]);
  const state=selected.runId?await request<RunEvents>('run.events',{runId:selected.runId,afterSeq:0}):undefined;
  if(selectionSerial.current!==serial)return false;
  draftStore.restore(savedDraft);
  setSession(selected);setPlans(approvals);setRun(state?.snapshot);
  navigation.setCategory(selected.archived?'archived':'recent');
  runCursor.current=state?.snapshot.sequence??0;
  atBottom.current=true;setShowLatest(false);setError('');
  if(state)showRunResult(state.snapshot);
  return true;
 }


 useEffect(()=>subscribeEntityChanges(['assistant'],()=>{
  syncDirty.current=true;
  if(active&&!IME.current)setSyncRevision(value=>value+1);
 }),[active]);
 useEffect(()=>{
  if(!active||!initial.current||!request||!syncDirty.current||IME.current)return;
  let watching=true;
  syncDirty.current=false;
  const serial=selectionSerial.current;
  void request<SessionSummary[]>('sessions.list').then(async summaries=>{
   if(!watching||serial!==selectionSerial.current)return;
   adoptSummaries(summaries,true);
   if(!sessionID||!summaries.some(summary=>summary.id===sessionID))return;
   const updated=await request<Session>('sessions.read',{id:sessionID});
   if(watching&&serial===selectionSerial.current)setSession(previous=>previous?.id===updated.id?mergeLatest(previous,updated):previous);
  }).catch(()=>{if(watching)syncDirty.current=true;});
  return()=>{watching=false;};
 },[active,syncRevision,request,sessionID]);

 useEffect(()=>{
  if(!active||!initial.current||!request)return;
  let stopped=false;
  const serial=selectionSerial.current;
  void configuration().catch(()=>{});
  void request<SessionSummary[]>('sessions.list').then(async items=>{
   if(stopped)return;
   adoptSummaries(items,true);
   if(!sessionID||items.some(item=>item.id===sessionID)||selectionSerial.current!==serial)return;
   const saved=await request<ConversationDraft>('draft.read',{id:''});
   if(stopped||selectionSerial.current!==serial)return;
   ++selectionSerial.current;
   draftStore.forget(sessionID);
   resetConversation(saved);
  }).catch(()=>{});
  return()=>{stopped=true;};
 },[active,bridge?.configurationEpoch,request]);

 useEffect(()=>{
  if(!active||!request||initial.current)return;
  initial.current=true;
  void Promise.all([configuration(),request<SessionSummary[]>('sessions.list'),request<Confirmation[]>('confirmations.list'),request<ConversationDraft>('draft.read',{id:''})]).then(([,items,pendingPlans,blank])=>{
   setSessions(items);
   const next=(!attachment?pendingPlans.find(plan=>!plan.transport)?.sessionId:undefined)??((!blank.text&&!blank.references.length&&!blank.attachments?.length)?selectSessions(items)[0]?.id:undefined);
   if(next)return load(next);
   draftStore.restore(blank);
   return true;
  }).catch(()=>{initial.current=false;setError(translate(zh,'assistant.cannotOpenAssistant'));});
 },[active,request]);

 useEffect(()=>{
  if(!active||!attachment||usedAttachment.current===attachment.serial)return;
  if(session?.archived){if(!pending.current&&!unconfirmed)void newSession();return;}
  if(!draftStore.value||sending||attaching||deleting||unconfirmed||IME.current)return;
  usedAttachment.current=attachment.serial;
  addReference(attachment.reference);
  requestAnimationFrame(()=>draftElement.current?.focus({preventScroll:true}));
 },[active,attachment,draftStore.value?.sessionId,session?.archived,unconfirmed,sending,attaching,deleting]);

 useEffect(()=>{
  const runID=activeRun?run?.runId:undefined;
  if(!request||!runID||!active)return;
  let stopped=false;
  let timer=0;
  async function refresh(){
   try{
    const {snapshot}=await request!<RunEvents>('run.events',{runId:runID,afterSeq:runCursor.current});
    if(stopped)return;
    runCursor.current=snapshot.sequence;
    if(snapshot.state==='running'){
     setRun(previous=>previous?.sequence===snapshot.sequence?previous:snapshot);
     timer=window.setTimeout(refresh,180);
     return;
    }
    const [latest,approvals,items]=await Promise.all([request!<Session>('sessions.read',{id:snapshot.sessionId}),request!<Confirmation[]>('confirmations.list',{sessionId:snapshot.sessionId}),request!<SessionSummary[]>('sessions.list')]);
    if(stopped)return;
    setSession(previous=>mergeLatest(previous,latest,snapshot));setPlans(approvals);setSessions(items);setRun(snapshot);
    showRunResult(snapshot);bridge?.changed();
   }catch{
    if(!stopped)timer=window.setTimeout(refresh,700);
   }
  }
  void refresh();
  return()=>{stopped=true;clearTimeout(timer);};
 },[active,activeRun,run?.runId,request]);

 useLayoutEffect(()=>{
  const node=viewport.current;
  if(!node)return;
  if(scrollAnchor.current){
   node.scrollTop=scrollAnchor.current.top+node.scrollHeight-scrollAnchor.current.height;
   scrollAnchor.current=undefined;
  }else if(atBottom.current)node.scrollTop=node.scrollHeight;
 },[session,run,plans]);

 async function readOlder(){
  if(!request||!session?.before||loadingOlder)return;
  const serial=selectionSerial.current;
  setLoadingOlder(true);
  try{
   const page=await request<Session>('sessions.read',{id:session.id,before:session.before});
   if(serial!==selectionSerial.current)return;
   const node=viewport.current;
   if(node)scrollAnchor.current={top:node.scrollTop,height:node.scrollHeight};
   atBottom.current=false;
   setSession(current=>current?.id===page.id?{...current,before:page.before,messages:[...page.messages,...current.messages]}:current);
  }catch{setError(translate(zh,'assistant.cannotReadEarlierMessages'));}
  finally{setLoadingOlder(false);}
 }

 async function canChangeSession(){
  return !draftStore.value||!!await draftStore.flush();
 }

 async function choose(id:string){
  if(pending.current||unconfirmed||id===sessionID||!await canChangeSession()||pending.current)return;
  try{if(await load(id))chooser.current?.close();}
  catch{setError(translate(zh,'assistant.cannotReadConversation'));}
 }

 async function newSession(){
  if(!request||pending.current||unconfirmed||!await canChangeSession()||pending.current)return;
  const serial=++selectionSerial.current;
  try{
   const saved=await request<ConversationDraft>('draft.read',{id:''});
   if(serial!==selectionSerial.current)return;
   resetConversation(saved);
   navigation.setCategory('recent');chooser.current?.close();
   requestAnimationFrame(()=>draftElement.current?.focus());
  }catch{setError(translate(zh,'assistant.cannotReadConversation'));}
 }

 function toggleHistory(open:boolean){
  setSidebar(open);
  requestAnimationFrame(()=>{
   const target=open?historySidebar.current?.querySelector<HTMLButtonElement>('.assistant-history-heading button'):expandHistoryButton.current;
   target?.focus({preventScroll:true});
  });
 }

 async function removeSession(target:SessionSummary){
  if(!request||pending.current||unconfirmed)return;
  const selected=target.id===sessionID;
  if(selected&&activeRun){
   notify(translate(zh,'assistant.stopGenerationBeforeDeleting'),{tone:'error',key:'assistant-delete'});
   return;
  }
  pending.current=true;setDeleting(target.id);++selectionSerial.current;
  try{
   if(!await confirm({label:translate(zh,'assistant.deleteConversation'),message:target.title||translate(zh,'assistant.newConversation'),confirmLabel:translate(zh,'assistant.delete'),cancelLabel:translate(zh,'assistant.keep'),tone:'danger'}))return;
   if(selected&&!await canChangeSession())return;
   const blank=selected?await request<ConversationDraft>('draft.read',{id:''}):undefined;
   const deleted=await request<boolean>('sessions.delete',{id:target.id}).catch(async cause=>{
    if(cause instanceof OperationError&&cause.code==='plugin_busy')throw cause;
    return request<Session>('sessions.read',{id:target.id}).then(()=>false,check=>check instanceof OperationError&&check.code==='not_found');
   });
   if(!deleted)throw Error('delete_unconfirmed');
   setSessions(items=>items.filter(item=>item.id!==target.id));draftStore.forget(target.id);
   if(blank)resetConversation(blank);
   bridge?.configurationChanged();
   bridge?.changed();
  }catch(cause){
   notify(translate(zh,cause instanceof OperationError&&cause.code==='plugin_busy'?'assistant.theConversationStillHasUnconfirmedActions':'assistant.couldNotDeleteConversation'),{tone:'error',key:'assistant-delete'});
  }finally{pending.current=false;setDeleting('');}
 }

 async function changeApproval(mode:ApprovalMode){
  if(!request||pending.current||unconfirmed)return false;
  if(mode===approvalMode)return true;
  const serial=selectionSerial.current;
  pending.current=true;setApprovalSaving(true);setError('');
  let selected=session;
  try{
   selected??=await request<Session>('sessions.create');
   const summary=await request<SessionSummary>('sessions.approval',{sessionId:selected.id,expected:approvalMode,mode});
   const saved={...selected,...summary};
   rememberSummary(summary);
   if(selectionSerial.current===serial)setSession(current=>current?.id===summary.id?{...current,approvalMode:summary.approvalMode}:saved);
   return true;
  }catch{
   const refreshed=selected?await request<Session>('sessions.read',{id:selected.id}).catch(()=>undefined):undefined;
   if(selectionSerial.current===serial){
    if(refreshed)setSession(current=>mergeLatest(current,refreshed));
    setError(translate(zh,'assistant.approvalChangeUnconfirmed'));
   }
   return false;
  }finally{pending.current=false;setApprovalSaving(false);}
 }

 async function acceptSend(sent:PendingSend,snapshot:Snapshot){
  if(!request)return;
  if(sent.draft)draftStore.consumed(sent.draft);
  setUnconfirmed(undefined);setError('');
  const [updated,saved,approvals]=await Promise.all([
   request<Session>('sessions.read',{id:sent.session.id}).catch(()=>undefined),
   sent.draft&&sent.draft.sessionId!==sent.session.id?request<ConversationDraft>('draft.read',{id:sent.session.id}).catch(()=>undefined):undefined,
   request<Confirmation[]>('confirmations.list',{sessionId:sent.session.id}).catch(()=>undefined),
  ]);
  if(saved)draftStore.restore(saved);
  const current=updated??{...sent.session,runId:snapshot.runId};
  setSession(previous=>mergeLatest(previous,current,snapshot));rememberSummary(current);
  if(approvals)setPlans(approvals);
  if(sent.draft){atBottom.current=true;setShowLatest(false);}
  runCursor.current=snapshot.sequence;setRun(snapshot);
  showRunResult(snapshot);
 }

 async function checkSend(sent:PendingSend,contextExceeded=false){
  if(!request)return;
  try{
   const {snapshot}=await request<RunEvents>('run.events',{runId:sent.resumeRunId??sent.requestId,afterSeq:0});
   if(snapshot.sessionId!==sent.session.id||sent.resumeRunId&&snapshot.resumeRequestId!==sent.requestId)throw Error('conflict');
   await acceptSend(sent,snapshot);
  }catch(cause){
   if(cause instanceof OperationError&&cause.code==='not_found'){
    setUnconfirmed(undefined);
    setError(translate(zh,contextExceeded?'assistant.contextLimitExceeded':sent.draft?'assistant.conversationWasNotSent':sent.resumeRunId?'assistant.resumeNotStarted':'assistant.couldNotRegenerateReply'));
   }else{
    setUnconfirmed(sent);setError(translate(zh,sent.draft?'assistant.sendUnconfirmedYourInputIsKept':sent.resumeRunId?'assistant.resumeUnconfirmed':'assistant.regenerationUnconfirmed'));
   }
  }
 }

 async function dispatch(selected:Session,turn:{draft:ConversationDraft}|{regenerate:{messageId:string;position:number}}|{resumeRunId:string}){
  if(!request)return;
  const saved='draft' in turn?turn.draft:undefined;
  const resumeRunId='resumeRunId' in turn?turn.resumeRunId:undefined;
  if(!resumeRunId&&!chosen)return;
  const sent={requestId:newReeflatId(),session:selected,draft:saved,resumeRunId};
  const input='draft' in turn?{input:turn.draft.text,context:turn.draft.references,attachments:turn.draft.attachments,draftSessionId:turn.draft.sessionId,draftRevision:turn.draft.revision}:turn;
  const modelInput=resumeRunId?{}:{selection:chosen,offsetMinutes:-new Date().getTimezoneOffset()};
  try{
   const snapshot=await request<Snapshot>('run.start',{...input,...modelInput,sessionId:selected.id,expectedApproval:selected.approvalMode??'request',requestId:sent.requestId});
   await acceptSend(sent,snapshot);
  }catch(error){
   if(error instanceof OperationError&&error.code==='agent_reference_unavailable'){
    setError(translate(zh,'assistant.referenceUnavailable'));
    return;
   }
   if(!resumeRunId&&error instanceof OperationError&&error.code==='agent_approval_pending'){
    setError(translate(zh,'assistant.resumeApprovalPending'));
    return;
   }
   if(resumeRunId&&error instanceof OperationError&&['agent_approval_pending','conflict','forbidden','invalid_argument','not_found','plugin_busy','agent_model_unavailable'].includes(error.code)){
    const [latest,approvals]=await Promise.all([
     request<RunEvents>('run.events',{runId:resumeRunId,afterSeq:0}).catch(()=>undefined),
     request<Confirmation[]>('confirmations.list',{sessionId:selected.id}).catch(()=>undefined),
    ]);
    if(latest)setRun(latest.snapshot);
    if(approvals)setPlans(approvals);
    setError(translate(zh,error.code==='agent_approval_pending'?'assistant.resumeApprovalPending':'assistant.resumeNotStarted'));
    return;
   }
   await checkSend(sent,error instanceof OperationError&&error.code==='agent_context_limit');
  }
 }

 async function resume(){
  if(!session||!run||!canResume||pending.current||unconfirmed||!settings?.enabled)return;
  pending.current=true;setSending(true);setError('');
  atBottom.current=true;setShowLatest(false);
  try{await dispatch(session,{resumeRunId:run.runId});}
  finally{pending.current=false;setSending(false);}
 }

 async function send(){
  if(IME.current)return;
  if(draft.trim()===compactCommand){void compactFromComposer({text:draft,remaining:''});return;}
  if(!request||session?.archived||!settings?.enabled||!chosen||!hasDraftInput||pending.current||unconfirmed||activeRun)return;
  pending.current=true;setSending(true);setError('');
  try{
   const saved=await draftStore.flush();
   if(saved)await dispatch(session??await request<Session>('sessions.create'),{draft:saved});
  }catch{setError(translate(zh,'assistant.cannotOpenAssistant'));}
  finally{pending.current=false;setSending(false);}
 }

 async function regenerate(messageId:string,position:number){
  if(!session||session.archived||pending.current||unconfirmed||activeRun||!settings?.enabled||!chosen)return;
  pending.current=true;setSending(true);setError('');
  try{await dispatch(session,{regenerate:{messageId,position}});}
  finally{pending.current=false;setSending(false);}
 }

 async function branch(message:Message){
  if(!request||!session||pending.current||unconfirmed||activeRun)return;
  pending.current=true;setSending(true);setError('');
  try{
   if(!await canChangeSession())return;
   const previous=branchRequest.current;
   const branchId=previous?.source===session.id&&previous.message===message.id?previous.branchId:newReeflatId();
   branchRequest.current={source:session.id,message:message.id,branchId};
   const forked=await request<Session>('sessions.fork',{id:session.id,messageId:message.id,branchId});
   const saved=await request<ConversationDraft>('draft.read',{id:branchId});
   branchRequest.current=undefined;++selectionSerial.current;
   setSession(forked);setPlans([]);setRun(undefined);draftStore.restore(saved);rememberSummary(forked);
   navigation.setCategory('recent');atBottom.current=true;setShowLatest(false);
   requestAnimationFrame(()=>draftElement.current?.focus());
  }catch{setError(translate(zh,'assistant.cannotOpenBranch'));}
  finally{pending.current=false;setSending(false);}
 }
 function open(reference:AssistantReference){
  void bridge?.openReference(reference).catch(()=>setError(translate(zh, "assistant.cannotOpenTheSource")));
 }
 const blocked=sending||attaching||compacting||!!unconfirmed||!!deleting||restoringConversation;
 const empty=!session?.messages.length&&!session?.archived&&!activeRun&&!sending&&!unconfirmed&&!plans.length;
 const title=session?.title;
 const canRegenerate=!!chosen&&!!settings?.enabled&&!session?.archived;

 async function restoreCurrentSession(){
  if(!session?.archived||pending.current||blocked||navigation.saving||approvalSaving||activeRun)return;
  const serial=selectionSerial.current;
  pending.current=true;setRestoringConversation(true);
  try{
   await navigation.change(session,{archived:false});
   if(serial!==selectionSerial.current)return;
   navigation.setCategory('recent');
   requestAnimationFrame(()=>{if(serial===selectionSerial.current)draftElement.current?.focus({preventScroll:true});});
  }catch{
   notify(translate(zh,'assistant.cannotUpdateConversation'),{tone:'error',key:'assistant-conversation'});
   bridge?.configurationChanged();
  }finally{pending.current=false;setRestoringConversation(false);}
 }

 const hasDraftInput=!!draft.trim()||attachments.length>0;
 const lastMessage=session?.messages.at(-1);

 function updateDraftText(event:ChangeEvent<HTMLTextAreaElement>){
  const textarea=event.currentTarget,text=textarea.value;
  draftStore.change({text});
  const inputEvent=event.nativeEvent as InputEvent;
  if(IME.current||inputEvent.isComposing||textarea.selectionStart!==textarea.selectionEnd)return;
  const offset=textarea.selectionStart-1,symbol=text.charAt(offset);
  if((symbol==='@'||symbol==='/'&&!text.slice(0,offset).trim())&&
   (inputEvent.data===symbol||withoutComposerMarker(text,{text,offset,symbol})===draft)){
   composerControl.current?.openForMarker({text,offset,symbol});
  }
 }

 function addReference(reference:AssistantReference,marker?:ComposerMarker){
  if(!draftStore.value||blocked||IME.current)return;
  if(references.some(item=>item.entityId===reference.entityId&&item.pluginKey===reference.pluginKey))return;
  if(references.length>=5){notify(translate(zh,'assistant.referenceLimit'),{tone:'error',key:'assistant-references'});return;}
  draftStore.change({text:withoutComposerMarker(draft,marker),references:[...references,reference]});
 }

 function forgetCompaction(id:string){
  setPendingCompactions(previous=>{
   if(!previous[id])return previous;
   const remaining={...previous};delete remaining[id];return remaining;
  });
 }

 function finishCompaction(attempt:PendingCompaction,markers:ContextMarker[]|undefined,serial:number,usage?:ContextUsage){
  if(markers)setSession(current=>current?.id===attempt.id?{...current,contextMarkers:markers}:current);
  if(serial===selectionSerial.current&&attempt.command?.text===draft)draftStore.change({text:attempt.command.remaining});
  forgetCompaction(attempt.id);setCompactionError(undefined);
  if(usage)context.adoptUsage(attempt.id,attempt.selection,usage);
  else void context.refresh();
 }

 function retainCompaction(attempt:PendingCompaction){
  setPendingCompactions(previous=>({...previous,[attempt.id]:attempt}));
  setCompactionError({id:attempt.id,message:translate(zh,'assistant.contextCompactionUnconfirmed')});
 }

 async function compactionReceipt(attempt:PendingCompaction){
  try{
   const current=await request?.<Session>('sessions.read',{id:attempt.id});
   if(current?.contextMarkers?.some(marker=>marker.id===attempt.requestId))return current.contextMarkers;
  }catch{}
  return undefined;
 }

 async function checkCompaction(){
  if(!currentCompaction||blocked||pending.current||activeRun||IME.current)return;
  pending.current=true;setCompacting(true);
  const serial=selectionSerial.current;
  try{
   const markers=await compactionReceipt(currentCompaction);
   if(markers)finishCompaction(currentCompaction,markers,serial);
   else retainCompaction(currentCompaction);
  }finally{pending.current=false;setCompacting(false);}
 }

 async function dispatchCompaction(attempt:PendingCompaction){
  if(!request||blocked||pending.current||activeRun||IME.current)return;
  pending.current=true;setCompacting(true);setCompactionError(undefined);
  const serial=selectionSerial.current;
  try{
   if(draftStore.value&&!await draftStore.flush()){
    setCompactionError({id:attempt.id,message:translate(zh,'assistant.contextDraftUnconfirmed')});
    return;
   }
   try{
    const updated=await request<ContextUsage>('context.compact',{id:attempt.id,selection:attempt.selection,requestId:attempt.requestId,expectedRevision:attempt.expectedRevision});
    finishCompaction(attempt,updated.markers,serial,updated);
   }catch(error){
    const rejected=error instanceof OperationError&&['conflict','forbidden','not_found','invalid_argument','agent_context_limit','agent_model_unavailable'].includes(error.code);
    const markers=currentCompaction||!rejected?await compactionReceipt(attempt):undefined;
    if(markers)finishCompaction(attempt,markers,serial);
    else if(!rejected)retainCompaction(attempt);
    else{
     forgetCompaction(attempt.id);
     setCompactionError({id:attempt.id,message:translate(zh,'assistant.contextCompactionFailed')});
     context.refresh();
    }
   }
  }finally{pending.current=false;setCompacting(false);}
 }

 function compactContext(command?:PendingCompaction['command']){
  if(currentCompaction)return;
  if(!request||!session||session.archived||!chosen||!settings?.enabled||!context.usage?.canCompact){
   if(!chosen||!settings?.enabled)notify(translate(zh,'assistant.contextModelUnavailable'),{tone:'error',key:'assistant-context'});
   else if(!context.usage)context.refresh();
   return;
  }
  void dispatchCompaction({id:session.id,selection:chosen,requestId:newReeflatId(),expectedRevision:context.usage.revision??session.revision,command});
 }

 function compactFromComposer(command:NonNullable<PendingCompaction['command']>){
  requestAnimationFrame(()=>contextDialog.current?.open());
  void compactContext(command);
 }

 function renderContextMarkers(before:number){
  return contextMarkers.get(before)?.map(marker=><CompactionMarker key={marker.id} marker={marker} locale={locale} open={open}/>);
 }

 function insertCommand(prompt:string,marker?:ComposerMarker){
  const remaining=withoutComposerMarker(draft,marker);
  const next=remaining.trim()?remaining+'\n\n'+prompt:prompt;
  if(next.length>2500){notify(translate(zh,'assistant.promptTooLong'),{tone:'error',key:'assistant-prompt'});return;}
  prefillPrompt(next);
 }

 async function addFiles(files:File[]){
  if(!request||!draftStore.value||draftStore.failed||blocked||pending.current||IME.current||!files.length)return;
  const incoming=files.map(describeAttachment);
  if(!incoming.every(attachment=>attachment!==undefined)){notify(translate(zh,'assistant.invalidAttachment'),{tone:'error',key:'assistant-attachments'});return;}
  if(attachments.length+incoming.length>attachmentCountLimit||attachmentBytes([...attachments,...incoming])>attachmentByteLimit){
   notify(translate(zh,'assistant.attachmentLimit'),{tone:'error',key:'assistant-attachments'});return;
  }
  pending.current=true;setAttaching(true);setAttachmentError('');
  try{
   for(const [index,attachment] of incoming.entries()){
    const saved=await draftStore.attach(confirmed=>uploadChatAttachment(request,confirmed,attachment,files[index]));
    if(!saved)throw new OperationError('plugin_outcome_unknown');
   }
  }catch(error){
   const invalid=error instanceof OperationError&&['invalid_argument','body_too_large'].includes(error.code);
   setAttachmentError(translate(zh,invalid?'assistant.invalidAttachment':'assistant.cannotAttachFile'));
  }finally{pending.current=false;setAttaching(false);}
 }

 function prefillPrompt(next:string){
  if(!draftStore.value||blocked||IME.current)return;
  draftStore.change({text:next});
  requestAnimationFrame(()=>{
   draftElement.current?.focus({preventScroll:true});
   draftElement.current?.setSelectionRange(next.length,next.length);
  });
 }
 const showsRunProgress=activeRun||run?.state==='interrupted';
 const progress=showsRunProgress&&run&&<article className="assistant-reply">
  <ExecutionTimeline key={run.runId} steps={run.steps} locale={locale} running={activeRun} visible={active} startedAtMs={run.startedAtMs} durationMs={run.durationMs} renderReferences={items=><ReferenceButtons references={items} knownReferences={run.references} open={open}/>}/>
  {run.text&&<Markdown source={run.text} id={run.runId} locale={locale}/>}
 </article>;
 const approvalAnchors=new Map<string,string>();
 for(const message of session?.messages??[]){
  if(message.runId&&(message.role==='assistant'||!approvalAnchors.has(message.runId)))approvalAnchors.set(message.runId,message.id);
 }
 const approvalGroups=new Map<string,Confirmation[]>(),earlierApprovals:Confirmation[]=[];
 const unresolvedRuns=new Set<string>();
 for(const plan of plans){
  const anchor=approvalAnchors.get(plan.runId);
  if(awaitingApproval(plan)){
   unresolvedRuns.add(plan.runId);
   if(!anchor)earlierApprovals.push(plan);
  }
  if(anchor){
   const group=approvalGroups.get(anchor);
   if(group)group.push(plan);
   else approvalGroups.set(anchor,[plan]);
  }
 }
 const renderApproval=(plan:Confirmation)=><Review key={plan.id} plan={plan} locale={locale} open={open} updated={approvalUpdated}/>;
 const historyProps={history:navigation,locale,selected:sessionID,choose:(id:string)=>void choose(id),remove:(item:SessionSummary)=>void removeSession(item),disabled:blocked||approvalSaving,running:activeRun,newConversation:()=>void newSession()};
 const controls=<>
  <button type="button" className="assistant-toolbar-new" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "assistant.newConversation")} title={translate(zh, "assistant.newConversation")} onClick={historyProps.newConversation}><Icon name="reeflat-add"/></button>
  <div className="assistant-history-trigger"><DialogTrigger label={translate(zh, "assistant.switchConversation")} variant="ghost" size="icon" control={chooser} options={{width:340,position:'anchor',beforeClose:navigation.beforeClose}} content={()=><ConversationHistory {...historyProps}/>}><Icon name="reeflat-messages"/></DialogTrigger></div>
  {drawer&&bridge&&<button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "assistant.openInAPanel")} title={translate(zh, "assistant.openInAPanel")} onClick={()=>void bridge.openPanel().catch(()=>setError(translate(zh, "assistant.cannotOpenPanel")))}><Icon name="reeflat-component"/></button>}
  <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "assistant.assistantSettings")} title={translate(zh, "assistant.assistantSettings")} onClick={()=>bridge?.openSettings()}><Icon name="reeflat-settings"/></button>
 </>;
 return <section className="assistant" data-drawer={drawer} data-history={sidebar} aria-label={translate(zh, "assistant.aiAssistant")}>
  <aside ref={historySidebar} className="assistant-history"><ConversationHistory {...historyProps} collapse={()=>toggleHistory(false)}/><SidebarResizeHandle name="assistant-sidebar" label={translate(zh, "assistant.resizeConversations")} min={200} max={360}/></aside>
  <div className="assistant-main" data-empty={empty}>
   <header className="assistant-toolbar"><div className="assistant-title"><button ref={expandHistoryButton} type="button" className="assistant-expand" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "assistant.expandConversations")} onClick={()=>toggleHistory(true)}><Icon name="reeflat-sidebar-expand"/></button><strong className={title?undefined:'assistant-title-fallback'}>{title||translate(zh,'assistant.aiAssistant')}</strong></div><div className="assistant-actions">{controls}</div></header>
   <div className="assistant-body">
   <div className="assistant-feed" ref={viewport} onScroll={event=>{const node=event.currentTarget;atBottom.current=node.scrollHeight-node.clientHeight-node.scrollTop<100;setShowLatest(!atBottom.current);}}>
    <div className="assistant-column">
     {!!session?.before&&<button type="button" data-rf-variant="text" className="assistant-older" disabled={loadingOlder} onClick={()=>void readOlder()}>{translate(zh,'assistant.loadEarlierMessages')}</button>}
     {earlierApprovals.map(renderApproval)}
     {session&&renderContextMarkers(session.before??0)}
     {session?.messages.map((message,index)=>{
      const next=session.messages[index+1];
      const target=message.role==='user'&&next?.role==='assistant'?next:message;
      const position=(session.before??0)+index+Number(target!==message);
      const retry=canRegenerate&&(target.role==='assistant'||!next)&&(!target.runId||!unresolvedRuns.has(target.runId));
      const showsRunHere=showsRunProgress&&(run?.regenerateMessageId===message.id||(message.role==='assistant'&&run?.runId===message.runId));
      return <Fragment key={message.id}>
       {(!showsRunHere||message.role==='user'||!run?.text)&&<MessageBlock message={message} locale={locale} open={open} branch={message.role==='user'?()=>void branch(message):undefined} regenerate={retry?()=>void regenerate(target.id,position):undefined} blocked={blocked||activeRun} readVersion={request&&message.version?version=>request<Message>('sessions.reply-version',{sessionId:session.id,messageId:message.id,version}):undefined}/>}
       {showsRunHere&&progress}
       {approvalGroups.get(message.id)?.map(renderApproval)}
       {renderContextMarkers((session.before??0)+index+1)}
      </Fragment>;
     })}
     {!session?.messages.some(message=>message.id===run?.regenerateMessageId||(message.role==='assistant'&&message.runId===run?.runId))&&progress}
     {(error||canResume)&&<div className="assistant-run-status">
      {error&&<p role="alert" className="assistant-error">{error}</p>}
      {canResume&&!unconfirmed&&<button type="button" data-rf-variant="text" disabled={blocked||!settings?.enabled} onClick={()=>void resume()}>{translate(zh,'assistant.resumeRun')}</button>}
     </div>}
     {unconfirmed&&<button type="button" data-rf-variant="text" onClick={()=>void checkSend(unconfirmed)}>{translate(zh,unconfirmed.draft?'assistant.checkConversationSend':'assistant.checkStatus')}</button>}
    </div>
   </div>
   <div className="assistant-entry">
   {!empty&&showLatest&&<div className="assistant-jump"><button type="button" data-rf-variant="ghost" data-rf-size="sm" onClick={()=>{atBottom.current=true;setShowLatest(false);if(viewport.current)viewport.current.scrollTop=viewport.current.scrollHeight;}}><Icon name="reeflat-chevron-down" size={14}/>{translate(zh, "assistant.jumpToLatest")}</button></div>}
   {session?.archived&&<div className="assistant-archived" role="status" aria-busy={restoringConversation}>
    <span className="assistant-archived-label"><Icon name="reeflat-folder-open" size={16}/><span>{translate(zh,'assistant.conversationIsArchived')}</span></span>
    <button type="button" data-rf-variant="ghost" data-rf-size="sm" disabled={blocked||navigation.saving||approvalSaving||activeRun} onClick={()=>void restoreCurrentSession()}><Icon name="reeflat-undo" size={14}/><span>{translate(zh,'assistant.restoreConversation')}</span></button>
   </div>}
   {empty&&<h2 className="assistant-welcome">{translate(zh,settings?.enabled&&chosen?'assistant.whatWouldYouLikeToPlan':'assistant.configureAModelToStartChatting')}</h2>}
   {!session?.archived&&<form className="assistant-composer" onSubmit={event=>{event.preventDefault();void send();}}
    onPaste={event=>{
     const files=Array.from(event.clipboardData.files);
     if(files.length&&!IME.current){event.preventDefault();void addFiles(files);}
    }}
    onDragOver={event=>{if(event.dataTransfer.types.includes('Files'))event.preventDefault();}}
    onDrop={event=>{
     const files=Array.from(event.dataTransfer.files);
     if(files.length){event.preventDefault();void addFiles(files);}
    }}>
    {!!attachments.length&&<div className="assistant-references" role="group" aria-label={translate(zh,'assistant.attachments')}>
     {attachments.map(attachment=><button key={attachment.id} type="button" data-rf-variant="ghost" data-rf-size="sm" disabled={blocked} aria-label={translate(zh,'assistant.removeAttachment')+attachment.name} onClick={()=>draftStore.change({attachments:attachments.filter(item=>item.id!==attachment.id)})}>
      <span>{attachment.name}</span><Icon name="reeflat-close" size={14}/>
     </button>)}
    </div>}
    {attaching&&<p role="status" className="assistant-muted">{translate(zh,'assistant.attachingFiles')}</p>}
    {attachmentError&&<p role="alert" className="assistant-error">{attachmentError}</p>}
    {!!references.length&&<div className="assistant-references">{references.map(reference=><button type="button" data-rf-variant="ghost" data-rf-size="sm" key={reference.pluginKey+reference.entityId} aria-label={translate(zh, "assistant.removeReference")+reference.title} disabled={blocked} onClick={()=>draftStore.change({references:references.filter(item=>item!==reference)})}><span>{reference.title}</span><Icon name="reeflat-close" size={14}/></button>)}</div>}
    <textarea ref={draftElement} aria-label={translate(zh, "assistant.messageTheAssistant")} placeholder={translate(zh, "assistant.askAnything")} enterKeyHint="send" rows={2} maxLength={2500} value={draft} readOnly={!draftStore.value||blocked} onChange={updateDraftText} onCompositionStart={()=>{IME.current=true;}} onCompositionEnd={()=>{IME.current=false;if(syncDirty.current)setSyncRevision(value=>value+1);}} onKeyDown={event=>{if(event.key==='Enter'&&!event.shiftKey&&!IME.current&&!event.nativeEvent.isComposing&&event.keyCode!==229){event.preventDefault();void send();}}}/>
    {draftStore.failed&&<div className="assistant-draft-feedback"><span role="alert">{translate(zh,draftStore.conflict?'assistant.conversationDraftChanged':'assistant.conversationDraftUnconfirmed')}</span><button type="button" data-rf-variant="text" onClick={()=>draftStore.conflict?draftStore.saveThisDraft():void draftStore.check()}>{translate(zh,draftStore.conflict?'assistant.keepThisDraft':'assistant.checkConversationDraft')}</button></div>}
    <div className="assistant-composer-tools">
     <div className="assistant-composer-controls">
      <ComposerTools locale={locale} plugins={settings?.plugins??[]} request={request} references={references}
       disabled={!draftStore.value||blocked} attachmentDisabled={!draftStore.value||draftStore.failed||blocked}
       canBranch={!!lastMessage&&!activeRun} draftElement={draftElement} control={composerControl}
       onFiles={files=>void addFiles(files)} onReference={addReference} onPrompt={insertCommand}
       onCompact={marker=>compactFromComposer({text:draft,remaining:withoutComposerMarker(draft,marker)})}
       onBranch={marker=>{if(lastMessage){draftStore.change({text:withoutComposerMarker(draft,marker)});void branch(lastMessage);}}}/>
      <ApprovalPicker mode={approvalMode} locale={locale} onChange={changeApproval} disabled={!request||blocked||approvalSaving}/>
     </div>
     <div className="assistant-composer-actions">
      <ModelPicker providers={models} selection={chosen} locale={locale} onChange={selection=>draftStore.change({selection})} onManage={bridge?.openSettings} onOpen={()=>void configuration().catch(()=>{})} disabled={!draftStore.value||blocked||activeRun}/>
      {((chosen&&settings?.enabled)||currentCompaction)&&<ContextMeter locale={locale} usage={context.usage} failed={context.failed} compacting={compacting} compactionError={compactionError?.id===sessionID?compactionError?.message:undefined}
       unconfirmed={!!currentCompaction} disabled={!request} actionDisabled={blocked||activeRun||!session||(!currentCompaction&&(!settings?.enabled||!!session.archived))} control={contextDialog} refresh={context.refresh} compact={()=>void compactContext()} check={()=>void checkCompaction()} retryCompaction={()=>{if(currentCompaction)void dispatchCompaction(currentCompaction);}}/>}
      {activeRun?<button type="button" className="assistant-submit" data-rf-variant="ghost" aria-label={translate(zh, "assistant.stop")} title={translate(zh, "assistant.stop")} onClick={()=>void request?.('run.cancel',{runId:run?.runId}).catch(()=>setError(translate(zh, "assistant.cannotStopGeneration")))}>
       <svg aria-hidden="true" width="16" height="16" viewBox="0 0 16 16"><rect x="4" y="4" width="8" height="8" rx="1" fill="currentColor"/></svg>
      </button>:<button type="submit" className="assistant-submit" data-rf-variant="primary" aria-label={translate(zh, "assistant.send")} title={translate(zh, "assistant.send")} disabled={!hasDraftInput||blocked||approvalSaving||draftStore.failed||!settings?.enabled||!chosen}>
       <svg aria-hidden="true" width="18" height="18" viewBox="0 0 18 18"><path d="M9 14V4m-4 4 4-4 4 4" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round"/></svg>
      </button>}
     </div>
    </div>
   </form>}
   {empty&&<div className="assistant-quick-prompts">
    {quickPrompts.map(({icon,label,prompt})=>{
     const text=translate(zh,prompt);
     const next=draft?draft+'\n\n'+text:text;
     return <button key={label} type="button" data-rf-variant="ghost" disabled={!draftStore.value||blocked||next.length>2500} onClick={()=>prefillPrompt(next)}>
      <Icon name={icon} size={16}/><span>{translate(zh,label)}</span>
     </button>;
    })}
   </div>}
   </div>
   </div>
  </div>
 </section>;
}
