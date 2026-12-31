import {signal,cleanup,effect,untracked} from "nsh";
import {allocate} from "../../../apps/ui/workbench";
import {editorProtection} from "../../../apps/ui/view-host";
import {assistant,assistantRead} from "../../../apps/ui/assistant";
import {selectAvailableModel} from "./ModelPicker";
import type {ApprovalMode,ChatAttachment,Confirmation,ContextMarker,ConversationGroup,Message,Model,ModelSelection,Reference,RunEvents,SendRange,Session,SessionSummary,Settings,Snapshot} from "./types";

export type HistoryItem=SessionSummary|(ConversationGroup&{count?:number});
export type HistoryPage={items:HistoryItem[];nextCursor?:string;previousCursor?:string;archivedCount?:number};
export type Draft={sessionId:string;revision:number;text:string;references:Reference[];selection?:ModelSelection;attachments?:ChatAttachment[]};
export const compactCommand="/compact";
type ContextUsage={sendRanges?:SendRange[];usedTokens:number;inputWindow:number;contextWindow:number;canCompact:boolean;percent:number;revision:number;systemTokens:number;toolTokens:number;historyTokens:number;recentTokens:number;summaryTokens:number;calibrated?:boolean;markers?:ContextMarker[]};
type CompactText={text:string;remaining:string};
type Compaction={id:string;selection:ModelSelection;requestId:string;expectedRevision:number;command?:CompactText&{draftRevision:number}};
const rejectedCompaction=(reason:unknown)=>["conflict","forbidden","not_found","invalid_argument","agent_context_limit","agent_model_unavailable"].includes(code(reason));
const sameSelection=(a?:ModelSelection,b?:ModelSelection)=>a?.providerId===b?.providerId&&a?.modelId===b?.modelId&&a?.reasoningEffort===b?.reasoningEffort;
type Pending={requestId:string;session:Session;resume?:string;draft?:Draft};
type PendingAttachment={initial:Draft;file:ChatAttachment};
const local=(row:{external?:boolean;transport?:string})=>!row.external&&!row.transport;
export const awaitingApproval=(plan:Confirmation)=>["pending","working","unknown"].includes(plan.status);
const approvalRows=(rows:Confirmation[],sessionId:string)=>rows.filter(row=>local(row)&&row.sessionId===sessionId);
const sameApproval=(candidate:Confirmation,plan:Confirmation)=>local(candidate)&&candidate.id===plan.id&&candidate.runId===plan.runId&&candidate.sessionId===plan.sessionId;
const active=(run?:Snapshot)=>!!run&&["running","awaiting-confirmation","awaiting_approval","approval","waiting","queued","starting"].includes(run.state);
const draftIdentity=(value:Draft)=>JSON.stringify([value.sessionId,value.text,value.references.map(row=>[row.pluginKey,row.entityId,row.title]),value.selection&&[value.selection.providerId,value.selection.modelId,value.selection.reasoningEffort],value.attachments?.map(row=>[row.id,row.name,row.mime,row.size])??[]]);
const sameDraft=(a:Draft,b:Draft)=>draftIdentity(a)===draftIdentity(b);
const empty=(sessionId=""):Draft=>({sessionId,revision:0,text:"",references:[]});
const code=(error:unknown)=>error instanceof Error?error.message:"unknown";
const request=assistant.request;
type DraftHeader=Draft&{inputBytes?:number};
async function restoreInput(value:DraftHeader,known?:string){
 const {inputBytes,...row}=value;
 if(!inputBytes)return row;
 if(known!==undefined&&new TextEncoder().encode(known).length===inputBytes)return {...row,text:known};
 const pieces:string[]=[];
 for(let offset=0;offset<inputBytes;){
  const part=await request<{text:string;next:number}>("draft.read",{id:row.sessionId,revision:row.revision,offset});
  if(part.next<=offset||part.next>inputBytes||new TextEncoder().encode(part.text).length!==part.next-offset)throw Error("conflict");
  pieces.push(part.text);
  offset=part.next;
 }
 return {...row,text:pieces.join("")};
}
const readDraft=(id:string)=>request<DraftHeader>("draft.read",{id}).then(value=>restoreInput(value));
async function saveDraft(value:Draft,current:()=>boolean){
 const {sessionId,revision,text}=value;
 if(text.length<=16384)return restoreInput(await request<DraftHeader>("draft.save",value),text);
 const upload=await allocate();
 let part=0;
 for(let offset=0;offset<text.length;){
  if(!current())throw Error("workspace_changed");
  let end=Math.min(offset+16384,text.length);
  if(end<text.length&&/[\uD800-\uDBFF]/.test(text[end-1]))end--;
  await request<boolean>("draft.save",{sessionId,revision,upload,part,text:text.slice(offset,end)});
  offset=end;part++;
 }
 if(!current())throw Error("workspace_changed");
 return restoreInput(await request<DraftHeader>("draft.save",{...value,text:"",inputUpload:{id:upload,parts:part}}),text);
}
const rejectedHistoryWrite=new Set(["conflict","invalid_argument","forbidden","not_found","plugin_busy"]);
export async function verifyHistoryMutation<Result>(write:()=>Promise<Result>,read:()=>Promise<Result|undefined>,checkOnly=false){
 if(!checkOnly)try{return await write();}catch(error){if(rejectedHistoryWrite.has(code(error)))throw error;}
 const outcome=await read().catch(()=>undefined);
 if(outcome!==undefined)return outcome;
 throw Error("plugin_outcome_unknown");
}
const extensions:Readonly<Record<string,string>>={
 png:"image/png",jpg:"image/jpeg",jpeg:"image/jpeg",gif:"image/gif",md:"text/markdown",markdown:"text/markdown",txt:"text/plain",csv:"text/plain",json:"text/plain",log:"text/plain",
};

type Picked={name:string;size:number}&({ticket:string}|{bytes:(start:number,end:number)=>Promise<Uint8Array>});
export function attachmentCandidate(file:Picked){
 const name=file.name.trim(),extension=name.split(".").at(-1)?.toLowerCase()??"";
 const mime=Object.hasOwn(extensions,extension)?extensions[extension]:undefined;
 if(!mime||!name||name==="."||name===".."||/[\\/:]/.test(name)||/\p{Cc}/u.test(name)||new TextEncoder().encode(name).byteLength>120||!Number.isSafeInteger(file.size)||file.size<1)return;
 return {name,mime,size:file.size};
}
export function permitsAttachments(current:ChatAttachment[],candidate:readonly {size:number}[]){
 return [...current,...candidate].every(row=>Number.isSafeInteger(row.size)&&row.size>0);
}
const attachmentIn=(value:Draft,file:ChatAttachment)=>value.attachments?.some(row=>row.id===file.id&&row.size===file.size&&row.name===file.name&&row.mime===file.mime);
function attachmentConfirmed(value:Draft|undefined,expected:PendingAttachment){
 return value?.sessionId===expected.initial.sessionId&&value.revision===expected.initial.revision+1&&attachmentIn(value,expected.file)&&sameDraft(value,{...expected.initial,attachments:[...expected.initial.attachments??[],expected.file]});
}
const messageCapacity=84;
export function messageWindow(current:Session,page:Session,previous:boolean,pinned:readonly string[]=[]):Session{
 const [head,tail]=previous?[page,current]:[current,page];
 const first=head.before??0,last=(tail.before??0)+tail.messages.length;
 if(head.id!==tail.id||head.revision!==tail.revision||first+head.messages.length!==(tail.before??0))throw Error("conflict");
 const joined=[...head.messages,...tail.messages];
 if(new Set(joined.map(row=>row.id)).size!==joined.length)throw Error("conflict");
 const removed=Math.max(0,joined.length-messageCapacity);
 const messages=previous?joined.slice(0,messageCapacity):joined.slice(removed);
 if(pinned.some(id=>current.messages.some(row=>row.id===id)&&!messages.some(row=>row.id===id)))return current;
 const before=first+(previous?0:removed),end=before+messages.length;
 const markers=new Map([...head.contextMarkers??[],...tail.contextMarkers??[]].filter(row=>row.before>=before&&row.before<=end).map(row=>[row.id,row]));
 return {...current,messages,before:before||undefined,after:end<last?end:tail.after,contextMarkers:[...markers.values()]};
}
export function mergePage(previous:Session|undefined,fresh:Session,snapshot?:Snapshot){
 if(previous?.id!==fresh.id||!fresh.before)return fresh;
 if(previous.after&&previous.revision===fresh.revision)return {...previous,runId:fresh.runId};
 const first=fresh.messages[0]?.id,start=previous.messages.findIndex(row=>row.id===first);
 if(start<=0)return fresh;
 const earlier=previous.messages.slice(0,start);
 if(snapshot?.sessionId===fresh.id&&snapshot.runId===fresh.runId&&snapshot.state==="completed"&&!snapshot.error){
  const position=earlier.findIndex(row=>row.role==="assistant"&&(snapshot.regenerateMessageId?row.id===snapshot.regenerateMessageId:row.runId===snapshot.runId));
  if(position>=0&&(!snapshot.regenerateMessageId||snapshot.replyVersion)){
   const prior=earlier[position];
   earlier[position]={...prior,text:snapshot.text,textParts:snapshot.textParts,stopReason:snapshot.stopReason,runId:snapshot.runId,references:snapshot.references,steps:snapshot.steps,durationMs:snapshot.durationMs,modelLabel:snapshot.modelLabel,version:snapshot.replyVersion??prior.version};
  }
 }
 const joined=[...earlier,...fresh.messages],cut=Math.max(0,joined.length-messageCapacity);
 const before=(previous.before??0)+cut;
 const markers=new Map([...previous.contextMarkers??[],...fresh.contextMarkers??[]].filter(row=>row.before>=before).map(row=>[row.id,row]));
 return {...fresh,before:before||undefined,messages:joined.slice(cut),contextMarkers:[...markers.values()]};
}

export function conversation(view:{visible:()=>boolean;identity:()=>string;writable:()=>boolean;hasHandoff?:()=>boolean;updated?:()=>void}){
 const configuration=signal<Settings|undefined>(undefined),models=signal<Model[]>([]),sessions=signal<SessionSummary[]>([]),groups=signal<ConversationGroup[]>([]);
 const selected=signal<Session|undefined>(undefined),run=signal<Snapshot|undefined>(undefined),plans=signal<Confirmation[]>([]);
 const draft=signal<Draft>(empty()),problem=signal(""),conflict=signal<Draft|undefined>(undefined),unconfirmed=signal<Pending|undefined>(undefined);
 const loading=signal(true),busy=signal(false),failed=signal(false),reading=signal<{scope:string;value:ContextUsage}|undefined>(undefined);
 const approvalChecks=signal<ReadonlySet<string>>(new Set());
 const compactions=signal<Record<string,Compaction>>({}),contextIssue=signal(""),sending=signal(false),stopRequested=signal("");
 const stopping=()=>!!stopRequested()&&stopRequested()===run()?.runId;
 const pendingCompaction=()=>compactions()[selected()?.id??""];
 const protection=editorProtection(),needsRecovery=()=>failed()||!!conflict()||!!unconfirmed();
 let alive=true,epoch=0,scope="",currentScope="",initialized=false,flight:Promise<Draft|undefined>|undefined,persisted=draft(),timer:ReturnType<typeof setTimeout>,pollTimer:ReturnType<typeof setTimeout>,meterTimer:ReturnType<typeof setTimeout>;
 let polling=false,approvalSync=false,runCursor=0,pollEpoch=0,meterEpoch=0;
 let pendingAttachment:PendingAttachment|undefined;
 const disposed=()=>!alive||currentScope!==scope;
 const matches=(token:number)=>!disposed()&&token===epoch;
 const locked=()=>!view.writable()||loading()||busy()||failed()||!!conflict()||!!unconfirmed()||!!selected()?.archived;
 const canChangeApproval=()=>view.visible()&&!locked()&&!!configuration()?.enabled;
 const canRespond=()=>!locked()&&!!configuration()?.enabled&&!active(run());
 const canStop=()=>run()?.state==="running";
 const resumable=()=>{const snapshot=run(),session=selected();return !!snapshot?.resumable&&["interrupted","failed"].includes(snapshot.state)&&!!session&&snapshot.runId===session.runId&&!session.archived&&!hasUnresolved(snapshot.runId);};
 const canDecide=(plan:Confirmation)=>view.visible()&&view.writable()&&!busy()&&!loading()&&!disposed()&&!selected()?.archived&&local(plan)&&selected()?.id===plan.sessionId;
 const hasUnresolved=(runId?:string)=>!!runId&&plans().some(row=>row.sessionId===selected()?.id&&row.runId===runId&&awaitingApproval(row));
 const canFork=()=>view.visible()&&view.writable()&&!loading()&&!busy()&&!needsRecovery()&&!active(run())&&!!selected()&&local(selected()!);
 const pendingForks=new Map<string,string>();
 const choice=()=>selectAvailableModel(models(),draft().selection,selected()?.selection,configuration()?.selection);
 const meterScope=()=>{const session=selected(),model=choice();return JSON.stringify([session?.id,session?.revision,model?.providerId,model?.modelId,model?.reasoningEffort]);};
 const usage=()=>{const value=reading();return value?.scope===meterScope()?value.value:undefined;};
 function dirty(){return !sameDraft(draft(),persisted)||!!flight||needsRecovery();}
 function report(error:unknown){if(alive)problem.set(code(error));}
 function adopt(value:Draft){
  persisted=value;draft.set(value);failed.set(false);conflict.set(undefined);protection(false);
 }
 function replaceSummary(row:SessionSummary){
  if(!local(row))return;
  sessions.set([row,...sessions().filter(item=>item.id!==row.id).slice(0,23)]);
 }
 let configured=-1,attempt=0;
 const domain=()=>scope.split("/")[0]!;
 async function list(shared=false){
  const initialScope=scope;
  const [rows,folders]=await Promise.all([shared?assistantRead<SessionSummary[]>(domain(),"sessions.list"):request<SessionSummary[]>("sessions.list"),shared?assistantRead<ConversationGroup[]>(domain(),"groups.list"):request<ConversationGroup[]>("groups.list")]);
  if(alive&&scope===initialScope){sessions.set(rows.filter(local));groups.set(folders);}
 }
 async function historyPage(query:string,archived:boolean,folded:string[],cursor?:string,around?:string):Promise<HistoryPage>{
  const page=await request<HistoryPage|SessionSummary[]>(query?"sessions.search":"sessions.list",{window:true,grouped:true,archived,folded,cursor,around,...(query?{query}:{})});
  if(Array.isArray(page))return {items:page.filter(row=>local(row)&&!!row.archived===archived),archivedCount:page.filter(row=>row.archived).length};
  return page;
 }
 async function groupPage(cursor?:string){
  const page=await request<{items:ConversationGroup[];nextCursor?:string;previousCursor?:string}|ConversationGroup[]>("groups.list",{window:true,cursor});
  return Array.isArray(page)?{items:page}:page;
 }
 const pastApprovals=signal<Confirmation[]>([]);
 let lastWindow="",auditVersion=0;
 effect(()=>{
  const session=selected(),sessionId=session?.id;
  const runIds=[...new Set(session?.messages.flatMap(row=>row.runId?[row.runId]:[]))];
  const signature=view.visible()&&sessionId&&runIds.length?JSON.stringify([view.identity(),sessionId,runIds]):"";
  if(lastWindow===signature)return;
  lastWindow=signature;
  const version=++auditVersion;
  pastApprovals.set([]);
  if(!signature||!sessionId)return;
  void request<Confirmation[]>("confirmations.list",{sessionId,runIds}).then(rows=>{
   if(alive&&version===auditVersion)pastApprovals.set(approvalRows(rows,sessionId).filter(row=>!awaitingApproval(row)&&runIds.includes(row.runId)));
  },error=>{if(alive&&version===auditVersion){lastWindow="";report(error);}});
 });
 function visibleApprovals(){
  const recent=plans(),known=new Set(recent.map(row=>row.id));
  return [...recent,...pastApprovals().filter(row=>!known.has(row.id))];
 }
 function adoptApprovals(rows:Confirmation[],sessionId:string){
  const current=approvalRows(rows,sessionId);
  if(JSON.stringify(plans())!==JSON.stringify(current))plans.set(current);
  return current;
 }
 async function loadPlan(id:string,token=epoch){
  const rows=await request<Confirmation[]>("confirmations.list",id?{sessionId:id}:{});
  if(!matches(token)||!view.visible()||selected()?.id!==id)return;
  return adoptApprovals(rows,id);
 }
 function poll(){
  clearTimeout(pollTimer);
  const session=selected(),current=run();
  if(!alive||approvalSync||!view.visible()||!view.writable()||!configuration()?.enabled||!session||!current||!active(current))return;
  const token=epoch,round=pollEpoch,sessionId=session.id,runId=current.runId;
  const inScope=()=>matches(token)&&!approvalSync&&round===pollEpoch&&view.visible()&&view.writable()&&!!configuration()?.enabled&&selected()?.id===sessionId&&run()?.runId===runId;
  async function tick(){
   if(polling||!inScope())return;
   polling=true;
   let delay=180;
   try{
    const {snapshot}=await request<RunEvents>("run.events",{runId,afterSeq:runCursor});
    const valid=()=>inScope()&&snapshot.sessionId===sessionId&&snapshot.runId===runId&&snapshot.sequence>=runCursor;
    if(!valid())return;
    const settled=!active(snapshot);
    const fresh=settled||snapshot.state==="awaiting-confirmation"&&run()?.state!==snapshot.state?await request<Session>("sessions.read",{id:sessionId}):undefined;
    if(!valid()||fresh&&fresh.id!==sessionId)return;
    const confirmations=snapshot.confirmationId||settled?await request<Confirmation[]>("confirmations.list",{sessionId}):undefined;
    if(!valid())return;
    if(fresh){selected.set(mergePage(selected(),fresh,snapshot));replaceSummary(fresh);}
    if(confirmations){
      const current=adoptApprovals(confirmations,sessionId);
      if(current.some(row=>row.status!=="pending"&&approvalChecks().has(row.id)))approvalChecks.set(new Set([...approvalChecks()].filter(id=>!current.some(row=>row.id===id&&row.status!=="pending"))));
     }
    runCursor=snapshot.sequence;
    run.set(snapshot);
    if(settled&&stopping())stopRequested.set("");
    if(confirmations)view.updated?.();
   }catch{delay=700;}
   finally{
    polling=false;
    if(inScope()&&active(run()))pollTimer=setTimeout(()=>void tick(),delay);
    else if(alive&&round!==pollEpoch)poll();
   }
  }
  pollTimer=setTimeout(()=>void tick(),180);
 }
 async function configure(){
  const version=assistant.configuration();
  if(version===configured)return;
  const expected=scope;
  const [value,profiles]=await Promise.all([assistantRead<Settings>(domain(),"settings.read"),assistantRead<Model[]>(domain(),"models.list")]);
  if(!alive||expected!==scope||version!==assistant.configuration())return;
  configured=version;
  configuration.set(value);models.set(profiles);
  if(!value.enabled){pollEpoch++;clearTimeout(pollTimer);}
 }
 async function restore(id:string,verify?:(value:Draft,session:(Session&{forkSource?:string;forkMessage?:string})|undefined)=>boolean){
  clearTimeout(timer);
  const token=++epoch;
  pollEpoch++;clearTimeout(pollTimer);meterEpoch++;clearTimeout(meterTimer);runCursor=0;loading.set(true);problem.set("");reading.set(undefined);contextIssue.set("");
  try{
   const [value,session,confirmations]=await Promise.all([
    readDraft(id),
    id?request<Session>("sessions.read",{id}):Promise.resolve(undefined),
    request<Confirmation[]>("confirmations.list",id?{sessionId:id}:{}),
   ]);
   if(!matches(token))return false;
   if(session&&!local(session))throw Error("forbidden");
   const latest=session?.runId?await request<RunEvents>("run.events",{runId:session.runId,afterSeq:0}).then(row=>row.snapshot).catch(()=>undefined):undefined;
   if(!matches(token)||verify&&!verify(value,session))return false;
   selected.set(session);adopt(value);adoptApprovals(confirmations,id);unconfirmed.set(undefined);
   const valid=latest?.sessionId===id&&latest?.runId===session?.runId?latest:undefined;
   run.set(valid);runCursor=valid?.sequence??0;stopRequested.set("");
   if(session)replaceSummary(session);
   poll();return true;
  }catch(error){if(matches(token))report(error);return false;}
  finally{if(matches(token))loading.set(false);}
 }
 async function initialize(){
  if(!alive||!view.visible()||!view.identity())return;
  scope=view.identity();currentScope=scope;initialized=true;
  const ticket=++attempt,owner=scope;
  try{
   const [, ,blank,waiting]=await Promise.all([configure(),list(true),readDraft(""),assistantRead<Confirmation[]>(domain(),"confirmations.list")]);
   if(disposed()||ticket!==attempt||view.identity()!==owner)return;
   if(!view.visible()){initialized=false;return;}
   const pending=view.hasHandoff?.()?undefined:waiting.find(row=>row.status==="pending"&&local(row));
   const choosePending=pending&&(sessions().some(session=>session.id===pending.sessionId&&!session.archived)||(await request<SessionSummary[]>("sessions.list",{id:pending.sessionId})).some(item=>item.id===pending.sessionId&&!item.archived))?pending.sessionId:undefined;
   if(disposed()||ticket!==attempt||view.identity()!==owner)return;
   const latest=!blank.text&&!blank.references.length&&!blank.attachments?.length?sessions().filter(row=>!row.archived).sort((a,b)=>b.updatedAt.localeCompare(a.updatedAt))[0]?.id:undefined;
   const chosen=choosePending??latest;
   if(chosen)await restore(chosen);
   else{
    adopt(blank);adoptApprovals(waiting,"");selected.set(undefined);run.set(undefined);
    unconfirmed.set(undefined);problem.set("");loading.set(false);
   }
  }
  catch(error){if(!disposed()&&ticket===attempt){report(error);loading.set(false);}}
 }
 function update(next:Partial<Pick<Draft,"text"|"references"|"selection"|"attachments">>){
  if(!view.writable()||loading()||busy()||selected()?.archived||unconfirmed())return;
  draft.set({...draft(),...next});protection(dirty());
  clearTimeout(timer);timer=setTimeout(()=>void flush(),260);
 }
 async function flush(){
  clearTimeout(timer);
  if(disposed()||failed()||conflict())return undefined;
  if(flight)return flight;
  if(sameDraft(draft(),persisted))return persisted;
  if(!view.writable())return undefined;
  const token=epoch;
  flight=(async()=>{
   while(!sameDraft(draft(),persisted)&&matches(token)&&view.writable()){
    const sent=draft();
    try{
     const saved=await saveDraft({...sent,revision:persisted.revision},()=>matches(token)&&view.writable());
     if(!matches(token)||saved.sessionId!==sent.sessionId)return;
     const latest=draft();
     persisted=saved;draft.set(latest===sent?saved:{...latest,revision:saved.revision});
    }catch(error){if(matches(token)){report(error);failed.set(true);protection(true);}return;}
   }
   return matches(token)&&sameDraft(draft(),persisted)?persisted:undefined;
  })();
  try{return await flight;}
  finally{flight=undefined;if(alive)protection(dirty());}
 }
 async function begin(){return view.writable()&&!busy()&&await leave()?restore(""):false;}
 async function choose(id:string){return selected()?.id!==id&&!busy()&&await leave()?restore(id):false;}
 async function leave(){return !busy()&&!unconfirmed()&&!!await flush();}
 async function check(replace=false){
  if(disposed()||busy())return;
  const token=epoch,value=draft(),upload=pendingAttachment;
  if(!view.writable())return;
  try{
   const current=await readDraft(value.sessionId);
   if(!matches(token)||!view.writable()||current.sessionId!==value.sessionId)return;
   if(upload){
    pendingAttachment=undefined;
    if(attachmentIn(current,upload.file)){adopt(current);problem.set("");return;}
    if(current.revision===upload.initial.revision&&sameDraft(current,upload.initial)){adopt(current);problem.set("cannot_attach");return;}
    failed.set(false);conflict.set(current);problem.set("conflict");return;
   }
   if(!replace&&current.revision!==persisted.revision&&!sameDraft(value,current)){conflict.set(current);return;}
   persisted=current;failed.set(false);conflict.set(undefined);problem.set("");
   await flush();
  }catch(error){report(error);}
 }
 async function act(action:()=>Promise<void>){
  if(busy()||disposed())return;
  busy.set(true);problem.set("");
  try{await action();}catch(error){if(alive)report(error);}
  finally{if(alive){busy.set(false);protection(dirty());}}
 }
 async function drop(files:()=>Promise<Picked[]>){
  if(locked()||active(run())||!view.visible())return;
  await act(async()=>{
   const token=epoch,previous=draft(),first=await flush();
   if(!first||!matches(token)||!view.writable()||previous.sessionId!==first.sessionId)return;
   const items=await files(),labels=items.map(attachmentCandidate);
   if(!items.length||!matches(token)||!view.writable())return;
   if(labels.some(label=>!label))throw Error("invalid_attachment");
   const valid=labels as Omit<ChatAttachment,"id">[];
   if(!permitsAttachments(first.attachments??[],valid))throw Error("attachment_limit");
   for(let index=0;index<items.length;index++){
    if(!matches(token)||!view.visible()||!view.writable())return;
    const label=valid[index],attachment={...label,id:await allocate()};
    if(!matches(token)||!view.visible()||!view.writable())return;
    const initial=draft(),expected={initial,file:attachment};
    let result:Draft|undefined,finalSent=false;
    try{
     const item=items[index];
     for(let offset=0;offset<label.size;){
      if(!matches(token)||!view.visible()||!view.writable())return;
      const next="ticket" in item?label.size:Math.min(offset+49152,label.size);
      let payload:{ticket:string}|{contentBase64:string};
      if("ticket" in item)payload={ticket:item.ticket};
      else{
       const chunk=await item.bytes(offset,next);
       if(chunk.length!==next-offset)throw Error("invalid_attachment");
       let binary="";
       for(let at=0;at<chunk.length;at+=4096)binary+=String.fromCharCode(...chunk.subarray(at,at+4096));
       payload={contentBase64:btoa(binary)};
      }
      if(!matches(token)||!view.visible()||!view.writable())return;
      finalSent=next===label.size;
      if(finalSent)pendingAttachment=expected;
      const progress=await request<{nextOffset:number;draft?:DraftHeader}>("draft.attach",{sessionId:initial.sessionId,revision:initial.revision,attachment,offset,...payload});
      if(!matches(token))return;
      if(progress.nextOffset!==next||progress.draft&&!finalSent)throw Error("plugin_outcome_unknown");
      result=progress.draft?await restoreInput(progress.draft,initial.text):undefined;offset=next;
     }
     if(!attachmentConfirmed(result,expected))throw Error("plugin_outcome_unknown");
    }catch(error){
     if(!matches(token))return;
     result=view.visible()&&view.writable()?await readDraft(initial.sessionId).catch(()=>undefined):undefined;
     if(!matches(token))return;
     if(!attachmentConfirmed(result,expected)){
      if(!finalSent||result?.revision===initial.revision&&sameDraft(result,initial)){
       pendingAttachment=undefined;
       throw Error(["invalid_argument","body_too_large","invalid_attachment"].includes(code(error))?"invalid_attachment":"cannot_attach");
      }
      failed.set(true);protection(true);throw Error("attachment_unconfirmed");
     }
    }
    if(!matches(token)||!result)return;
    pendingAttachment=undefined;adopt(result);
    if(!view.visible()||!view.writable())return;
   }
  });
 }
 function reference(item:Reference){
  if(locked())return false;
  const current=draft().references;
  if(current.some(row=>row.pluginKey===item.pluginKey&&row.entityId===item.entityId))return true;
  if(current.length>=5)throw Error("reference_limit");
  update({references:[...current,item]});return true;
 }
 async function confirmSend(sent:Pending,snapshot:Snapshot,token:number){
  if(!matches(token)||snapshot.sessionId!==sent.session.id||snapshot.runId!==(sent.resume??sent.requestId)||sent.resume&&snapshot.resumeRequestId!==sent.requestId)return false;
  unconfirmed.set(undefined);problem.set("");selected.set({...sent.session,runId:snapshot.runId});
  if(sent.draft)adopt({...empty(sent.draft.sessionId),revision:sent.draft.revision+1});
  runCursor=snapshot.sequence;run.set(snapshot);
  const [fresh,freshDraft]=await Promise.all([request<Session>("sessions.read",{id:sent.session.id}).catch(()=>undefined),
   sent.draft?readDraft(sent.session.id).catch(()=>undefined):Promise.resolve(undefined)]);
  if(!matches(token))return false;
  if(fresh?.id===sent.session.id&&local(fresh)){selected.set(mergePage(selected(),fresh,snapshot));replaceSummary(fresh);}
  if(freshDraft?.sessionId===sent.session.id)adopt(freshDraft);
  await loadPlan(sent.session.id,token).catch(()=>{});
  view.updated?.();poll();return true;
 }
 async function readSend(sent:Pending,token:number){
  try{
   const {snapshot}=await request<RunEvents>("run.events",{runId:sent.resume??sent.requestId,afterSeq:0});
   if(!await confirmSend(sent,snapshot,token))throw Error("conflict");
  }catch(error){
   if(!matches(token))return;
   if(code(error)==="not_found"){unconfirmed.set(undefined);throw Error(sent.draft?"conversation_not_started":sent.resume?"resume_not_started":"regeneration_not_started");}
   unconfirmed.set(sent);throw Error(sent.draft?"send_unconfirmed":sent.resume?"resume_unconfirmed":"regeneration_unconfirmed");
  }
 }
 async function dispatch(session:Session,turn:{draft:Draft}|{regenerate:{messageId:string;position:number}}|{resumeRunId:string}){
  const token=epoch,selection=choice(),saved="draft" in turn?turn.draft:undefined,resumeRunId="resumeRunId" in turn?turn.resumeRunId:undefined;
  const sent={requestId:await allocate(),session,draft:saved,resume:resumeRunId};
  if(!matches(token)||!view.writable()||(!resumeRunId&&!selection))return;
  const input=saved?{...(saved.text.length>16384||(saved.attachments?.length??0)>96?{input:"",useDraft:true}:{input:saved.text,context:saved.references,attachments:saved.attachments??[]}),draftSessionId:saved.sessionId,draftRevision:saved.revision}:turn;
  try{
   const snapshot=await request<Snapshot>("run.start",{...input,...(resumeRunId?{}:{selection,offsetMinutes:-new Date().getTimezoneOffset()}),sessionId:session.id,expectedApproval:session.approvalMode,requestId:sent.requestId});
   if(!await confirmSend(sent,snapshot,token)&&matches(token))await readSend(sent,token);
  }catch(error){
   if(!matches(token))return;
   const reason=code(error);
   if(resumeRunId&&["agent_approval_pending","conflict","forbidden","invalid_argument","not_found","plugin_busy","agent_model_unavailable"].includes(reason)){
    const [latest]=await Promise.all([request<RunEvents>("run.events",{runId:resumeRunId,afterSeq:0}).catch(()=>undefined),loadPlan(session.id,token).catch(()=>undefined)]);
    if(!matches(token))return;
    const snapshot=latest?.snapshot;
    if(snapshot?.sessionId===session.id&&snapshot.runId===resumeRunId&&snapshot.sequence>=runCursor){
     runCursor=snapshot.sequence;run.set(snapshot);poll();
    }
    throw Error(reason==="agent_approval_pending"?reason:"resume_not_started");
   }
   if(["agent_reference_unavailable","agent_context_limit","agent_approval_pending","agent_model_unavailable","forbidden","invalid_argument"].includes(reason))throw error;
   await readSend(sent,token);
  }
 }
 function send(){
  if(!canRespond()||!choice()||draft().text.trim()===compactCommand||(!draft().text.trim()&&!draft().attachments?.length&&!draft().references.length))return;
  return act(async()=>{sending.set(true);try{const value=await flush();if(value)await dispatch(selected()??await request<Session>("sessions.create"),{draft:value});}finally{if(alive)sending.set(false);}});
 }
 async function changeApproval(mode:ApprovalMode){
  if(!canChangeApproval()||mode==="request"&&!selected())return;
  await act(async()=>{
   const token=epoch,session=selected()??await request<Session>("sessions.create");
   if(!matches(token)||!view.writable())return;
   approvalSync=true;pollEpoch++;clearTimeout(pollTimer);
   try{
    const current=await request<SessionSummary>("sessions.approval",{sessionId:session.id,expected:session.approvalMode,mode});
    if(!matches(token)||current.id!==session.id||!local(current))return;
    if(selected()?.id===current.id)adoptSessionSummary(current);
    else{selected.set({...session,...current});replaceSummary(current);}
   }catch{
    const current=await request<Session>("sessions.read",{id:session.id}).catch(()=>undefined);
    if(!matches(token))return;
    if(current?.id===session.id&&local(current)&&selected()?.id===current.id)adoptSessionSummary(current);
    throw Error("approval_change_unconfirmed");
   }finally{approvalSync=false;poll();}
  });
 }
 async function decision(plan:Confirmation,value?:"approve"|"reject",ids:string[]=[]){
  if(!canDecide(plan))return;
  const current=plans().find(row=>row.id===plan.id&&sameApproval(row,plan));
  if(!current||value&&(current.status!=="pending"||approvalChecks().has(plan.id)))return;
  if(value==="approve"&&(!ids.length||new Set(ids).size!==ids.length||!ids.every(id=>current.actions.some(row=>row.id===id))))return;
  if(!value&&!approvalChecks().has(plan.id)&&!["working","unknown"].includes(current.status))return;
  await act(async()=>{
   const token=epoch;
   const inScope=()=>matches(token)&&view.visible()&&view.writable()&&selected()?.id===plan.sessionId;
   approvalSync=true;pollEpoch++;clearTimeout(pollTimer);
   try{
    const checkOnly=!value&&["working","unknown"].includes(current.status);
    const result=value||checkOnly?await request<Confirmation>(value?"confirmations.decide":"confirmations.check",{
     confirmationId:plan.id,...(value?{decision:value,selectedActionIds:value==="approve"?ids:[]}:{}),
    }).catch(()=>undefined):undefined;
    if(!inScope())return;
    let verified=result&&sameApproval(result,plan)&&result.status!=="pending"?result:undefined;
    if(verified)plans.set(plans().map(row=>sameApproval(row,plan)?verified!:row));
    if(!verified){
     const rows=await loadPlan(plan.sessionId,token).catch(()=>undefined);
     if(!inScope())return;
     verified=rows?.find(row=>sameApproval(row,plan)&&row.status!=="pending");
    }
    const waiting=new Set(approvalChecks());
    if(verified)waiting.delete(plan.id);else waiting.add(plan.id);
    approvalChecks.set(waiting);
    if(verified&&run()?.runId===plan.runId){
     const reply=await request<RunEvents>("run.events",{runId:plan.runId,afterSeq:runCursor}).catch(()=>undefined);
     const snapshot=reply?.snapshot;
     const valid=()=>inScope()&&run()?.runId===plan.runId&&snapshot?.runId===plan.runId&&snapshot.sessionId===plan.sessionId&&snapshot.sequence>=runCursor;
     if(snapshot&&valid()){
      const fresh=active(snapshot)?undefined:await request<Session>("sessions.read",{id:plan.sessionId}).catch(()=>undefined);
      if(valid()&&(active(snapshot)||fresh?.id===plan.sessionId)){
       if(fresh){selected.set(mergePage(selected(),fresh,snapshot));replaceSummary(fresh);}
       runCursor=snapshot.sequence;run.set(snapshot);
      }
     }
    }
    if(inScope())view.updated?.();
   }finally{approvalSync=false;poll();}
  });
 }
 let paging=false;
 async function messages(direction:"previous"|"next"|"latest",pinned:()=>readonly string[]){
  const session=selected(),token=epoch;
  if(!session||paging||!view.visible())return;
  if(direction==="previous"&&!session.before||direction==="next"&&!session.after)return;
  paging=true;
  try{
   const cursor=direction==="previous"?{before:session.before}:direction==="next"?{after:session.after}:{};
   const page=await request<Session>("sessions.read",{id:session.id,...cursor});
   if(!matches(token)||!view.visible()||selected()!==session||page.id!==session.id||!local(page))return;
   selected.set(direction==="latest"?page:messageWindow(session,page,direction==="previous",pinned()));
  }catch{if(matches(token))problem.set("cannot_read_earlier");}
  finally{paging=false;}
 }
 async function fork(messageId:string){
  const session=selected(),token=epoch;
  if(!session||!canFork()||!session.messages.some(row=>row.id===messageId&&row.role==="user")||!await leave()||!matches(token)||!canFork())return false;
  const sourceDraft=draft(),key=session.id+"/"+messageId;
  const stillSource=()=>!disposed()&&view.visible()&&view.writable()&&selected()?.id===session.id&&draft()===sourceDraft&&!active(run());
  let opened=false;
  await act(async()=>{
   let branchId=pendingForks.get(key);
   if(!branchId){
    branchId=await allocate();
    if(!stillSource()||!matches(token))return;
    pendingForks.set(key,branchId);
    try{await request<Session>("sessions.fork",{id:session.id,messageId,branchId,revision:session.revision});}
    catch(error){
     if(rejectedHistoryWrite.has(code(error))){pendingForks.delete(key);if(stillSource())problem.set("cannot_open_branch");return;}
    }
   }
   if(!stillSource()||!matches(token))return;
   opened=await restore(branchId,(value,row)=>stillSource()&&value.sessionId===branchId&&row?.id===branchId&&row.forkSource===session.id&&row.forkMessage===messageId&&value.revision>0);
   if(!opened){if(stillSource())problem.set("cannot_open_branch");return;}
   pendingForks.delete(key);view.updated?.();
  });
  return opened;
 }
 type SessionChanges=Partial<Pick<SessionSummary,"title"|"pinned"|"archived"|"groupId">>;
 type GroupChange={id:string;revision?:number;name?:string;session?:{id:string;revision:number}};
 function adoptSessionSummary(next:SessionSummary){
  const {messages,before,contextMarkers,selection,...summary}=next as Session;
  if(selected()?.id===summary.id)selected.set({...selected()!,...summary,groupId:summary.groupId,pinned:summary.pinned,archived:summary.archived});
  replaceSummary(summary);
 }
 async function refreshHistoryAfterConflict(id:string|undefined,token:number,error:unknown):Promise<never>{
  if(id&&code(error)==="conflict"&&matches(token)&&view.visible()&&view.writable()){
   const latest=await request<Session>("sessions.read",{id}).catch(()=>undefined);
   if(latest?.id===id&&local(latest)){currentHistory(token);adoptSessionSummary(latest);}
  }
  throw error;
 }
 async function historyMutation<Result>(mutate:(token:number)=>Promise<Result>){
  const token=epoch;
  if(!view.writable()||!view.visible()||loading()||busy()||!matches(token)||!await leave()||!matches(token)||!view.writable()||!view.visible()||busy())throw Error("conflict");
  busy.set(true);
  try{return await mutate(token);}
  finally{if(alive){busy.set(false);protection(dirty());}}
 }
 function currentHistory(token:number){if(!matches(token)||!view.visible()||!view.writable())throw Error("workspace_changed");}
 async function changeSession(row:SessionSummary,fields:SessionChanges,checkOnly=false){
  if(!local(row)||selected()?.id===row.id&&active(run()))throw Error("conflict");
  return historyMutation(async token=>{
   const next=await verifyHistoryMutation(
    ()=>request<SessionSummary>("sessions.change",{id:row.id,revision:row.revision,...fields}),
    async()=>{
     const saved=await request<Session>("sessions.read",{id:row.id});
     if(saved.id===row.id&&saved.revision===row.revision+1&&Object.entries(fields).every(([key,value])=>(saved[key as keyof SessionChanges]??(typeof value==="boolean"?false:""))===value))return saved;
    },checkOnly).catch(error=>refreshHistoryAfterConflict(row.id,token,error));
   currentHistory(token);adoptSessionSummary(next);
  });
 }
 async function removeSession(row:SessionSummary){
  if(!local(row)||selected()?.id===row.id&&active(run()))throw Error("conflict");
  await historyMutation(async token=>{
   await verifyHistoryMutation(
    ()=>request<boolean>("sessions.delete",{id:row.id}),
    async()=>!(await request<SessionSummary[]>("sessions.list",{id:row.id,archived:!!row.archived})).some(item=>item.id===row.id)?true:undefined);
   currentHistory(token);
   sessions.set(sessions().filter(item=>item.id!==row.id));
  });
  if(selected()?.id===row.id&&view.visible())await restore("");
  view.updated?.();
 }
 async function folder(action:"create"|"update"|"delete",change:GroupChange,checkOnly=false){
  return historyMutation(async token=>{
   const {session,id,name,revision}=change;
   if(session?.id===selected()?.id&&session&&active(run()))throw Error("conflict");
   let assigned:Session|undefined;
   const group=await verifyHistoryMutation(
    ()=>request<ConversationGroup|true>(`groups.${action}`,change),
    async()=>{
     const saved=(await request<ConversationGroup[]>("groups.list",{id})).find(item=>item.id===id);
     if(action==="delete")return saved?undefined:true;
     if(!saved||saved.name!==name||saved.revision!==(action==="create"?0:(revision??0)+1))return;
     if(session){
      const current=await request<Session>("sessions.read",{id:session.id});
      if(current.id!==session.id||current.groupId!==id||current.revision!==session.revision+1)return;
      assigned=current;
     }
     return saved;
    },checkOnly).catch(error=>refreshHistoryAfterConflict(session?.id,token,error));
   currentHistory(token);
   groups.set(action==="delete"?groups().filter(item=>item.id!==id):group===true?groups():[...groups().filter(item=>item.id!==id),group].sort((a,b)=>a.createdAt.localeCompare(b.createdAt)||a.id.localeCompare(b.id)));
   if(session&&!assigned)assigned=await request<Session>("sessions.read",{id:session.id}).catch(()=>undefined);
   currentHistory(token);
   if(assigned&&assigned.id===session?.id)adoptSessionSummary(assigned);
   if(action==="delete")await list().catch(()=>{});
   currentHistory(token);
   if(action==="delete"&&selected()?.groupId===id){const current=await request<Session>("sessions.read",{id:selected()!.id});currentHistory(token);adoptSessionSummary(current);}
   view.updated?.();
  });
 }
 async function exportMessages(row:SessionSummary,zh:boolean){
  const token=epoch;
  if(!local(row)||loading()||busy()||!matches(token)||!view.visible())throw Error("forbidden");
  const grant=await request<{ticket:string}>("sessions.export",{id:row.id,zh});
  if(!matches(token)||!view.visible())throw Error("workspace_changed");
  return grant;
 }
 async function readPart(message:Message,part:number){
  const session=selected(),token=epoch;
  const offset=session?.messages.findIndex(row=>row.id===message.id)??-1;
  if(!session||offset<0||!matches(token)||!view.visible())throw Error("forbidden");
  const result=await request<{text:string}>("sessions.part",{id:session.id,messageId:message.id,position:(session.before??0)+offset,version:message.version??1,part});
  if(!matches(token)||!view.visible()||selected()?.id!==session.id)throw Error("workspace_changed");
  return result.text;
 }
 const canCompact=()=>!!selected()&&!!choice()&&canRespond()&&!pendingCompaction()&&contextIssue()!=="contextReadFailed"&&!!usage()?.canCompact&&usage()?.revision===selected()?.revision;
 function rememberCompaction(id:string,attempt?:Compaction){
  const pending={...compactions()};
  if(attempt)pending[id]=attempt;else delete pending[id];
  compactions.set(pending);
 }
 const matchingContext=(attempt:Compaction,token:number)=>matches(token)&&view.visible()&&view.writable()&&selected()?.id===attempt.id;
 async function compactionReceipt(attempt:Compaction){
  return request<Session>("sessions.read",{id:attempt.id}).catch(()=>undefined);
 }
 function hasCompaction(attempt:Compaction,current?:Session){
  return current?.id===attempt.id&&current.revision>=attempt.expectedRevision&&current.contextMarkers?.some(row=>row.id===attempt.requestId);
 }
 async function finishCompaction(attempt:Compaction,token:number,current?:Session,result?:ContextUsage){
  rememberCompaction(attempt.id);
  if(!matchingContext(attempt,token))return;
  contextIssue.set("");
  if(current){selected.set(mergePage(selected(),current));replaceSummary(current);}
  else if(result?.markers)selected.set({...selected()!,contextMarkers:result.markers});
  if(result&&sameSelection(choice(),attempt.selection)&&result.revision===selected()?.revision){meterEpoch++;reading.set({scope:meterScope(),value:result});}
  const command=attempt.command,value=draft();
  if(command&&value.sessionId===attempt.id&&value.revision===command.draftRevision&&value.text===command.text){
   draft.set({...value,text:command.remaining});protection(true);
   if(!await flush()&&matches(token))contextIssue.set("contextDraftUnconfirmed");
  }
  meter();
 }
 async function dispatchCompaction(attempt:Compaction,token:number){
  rememberCompaction(attempt.id,attempt);
  let result:ContextUsage|undefined,failure:unknown;
  try{
   const {id,selection,requestId,expectedRevision}=attempt;
   result=await request<ContextUsage>("context.compact",{id,selection,requestId,expectedRevision});
   if(result.revision===expectedRevision&&result.markers?.some(marker=>marker.id===requestId)){
    await finishCompaction(attempt,token,undefined,result);
    return;
   }
  }catch(reason){failure=reason;}
  if(!matchingContext(attempt,token))return;
  const current=await compactionReceipt(attempt);
  if(!matchingContext(attempt,token))return;
  if(hasCompaction(attempt,current)){await finishCompaction(attempt,token,current);return;}
  if((result&&current?.id===attempt.id)||rejectedCompaction(failure)){
   rememberCompaction(attempt.id);contextIssue.set("contextCompactionFailed");meter();
  }else contextIssue.set("contextCompactionUnconfirmed");
 }
 async function compact(command?:CompactText){
  const session=selected(),selection=choice(),current=usage();
  if(!canCompact()||!session||!selection||!current)return;
  await act(async()=>{
   const token=epoch;
   contextIssue.set("");
   const saved=await flush();
   if(!saved||!matches(token)||!view.visible()||!view.writable()){if(matches(token))contextIssue.set("contextDraftUnconfirmed");return;}
   if(command&&saved.text!==command.text)return;
   const attempt={id:session.id,selection,requestId:await allocate(),expectedRevision:current.revision,command:command&&{...command,draftRevision:saved.revision}};
   if(matchingContext(attempt,token))await dispatchCompaction(attempt,token);
  });
 }
 async function checkCompaction(retry=false){
  const attempt=pendingCompaction();
  if(!attempt||busy()||!view.writable()||!view.visible()||active(run()))return;
  await act(async()=>{
   const token=epoch;
   const current=await compactionReceipt(attempt);
   if(!matchingContext(attempt,token))return;
   if(hasCompaction(attempt,current)){await finishCompaction(attempt,token,current);return;}
   if(retry&&current?.id===attempt.id&&current.revision===attempt.expectedRevision&&canRespondAgain(attempt)){
    const saved=await flush();
    if(saved&&matchingContext(attempt,token))await dispatchCompaction(attempt,token);
    else if(matches(token))contextIssue.set("contextDraftUnconfirmed");
   }else contextIssue.set("contextCompactionUnconfirmed");
  });
 }
 function canRespondAgain(attempt:Compaction){
  return !!configuration()?.enabled&&!selected()?.archived&&sameSelection(choice(),attempt.selection);
 }
 function meter(immediate=false){
  clearTimeout(meterTimer);
  const token=++meterEpoch,value=draft(),selection=choice(),session=selected(),readingScope=meterScope();
  if(!view.visible()||!selection||!configuration()?.enabled){reading.set(undefined);return;}
  if(reading()?.scope!==readingScope&&contextIssue()==="contextReadFailed")contextIssue.set("");
  const current=()=>!disposed()&&token===meterEpoch&&view.visible()&&readingScope===meterScope();
  meterTimer=setTimeout(()=>void (async()=>{
   const large=value.text.length>16384||(value.attachments?.length??0)>96;
   if(large&&(!await flush()||!current()))throw Error("conflict");
   return request<ContextUsage>("context.read",{...(session?{id:session.id}:{}),selection,...(large?{}:{text:value.text,references:value.references,attachments:value.attachments??[]})});
  })().then(result=>{
   if(!current()||(session&&result.revision!==session.revision))return;
   reading.set({scope:readingScope,value:result});if(contextIssue()==="contextReadFailed")contextIssue.set("");
  },()=>{if(current()&&!pendingCompaction()&&!contextIssue())contextIssue.set("contextReadFailed");}),immediate?0:300);
 }
 effect(()=>{
  const identity=view.identity(),visible=view.visible();assistant.configuration();
  if(identity!==currentScope){currentScope=identity;if(initialized&&identity!==scope){epoch++;pollEpoch++;clearTimeout(timer);clearTimeout(pollTimer);problem.set("workspace_changed");return;}}
  if(visible&&!initialized)untracked(()=>void initialize());
  else if(visible&&identity===scope)untracked(()=>void configure().catch(report));
 });
 effect(()=>{view.visible();view.writable();configuration()?.enabled;untracked(()=>{pollEpoch++;poll();});});
 effect(()=>{draft();selected();configuration();models();view.visible();untracked(meter);});
 cleanup(()=>{alive=false;epoch++;pollEpoch++;clearTimeout(timer);clearTimeout(pollTimer);clearTimeout(meterTimer);protection(false);});
 return {configuration,models,sessions,groups,selected,run,plans:visibleApprovals,draft,usage,problem,conflict,unconfirmed,loading,busy,failed,locked,choice,canRespond,canChangeApproval,canDecide,approvalChecks,canFork,canStop,resumable,stopping,active:()=>active(run()),update,canLeave:()=>!disposed()&&!busy()&&!unconfirmed()&&!failed()&&!conflict()&&!dirty(),leave,choose,begin,configure,list,check,drop,reference,send,changeApproval,decision,messages,readPart,fork,changeSession,removeSession,folder,exportMessages,compact,sending,canCompact,pendingCompaction,contextIssue,checkCompaction,refreshContext:()=>meter(true),
  retry:()=>{initialized=false;return initialize();},checkSend:()=>{const sent=unconfirmed();return sent&&act(()=>readSend(sent,epoch));},regenerate:(messageId:string,position:number)=>{const session=selected();return session&&canRespond()&&!hasUnresolved(session.messages.find(row=>row.id===messageId)?.runId)&&act(()=>dispatch(session,{regenerate:{messageId,position}}));},
  resume:()=>{const session=selected(),snapshot=run();return session&&snapshot&&resumable()&&canRespond()&&act(()=>dispatch(session,{resumeRunId:snapshot.runId}));},
  cancel:()=>{
    const snapshot=run(),token=epoch;
    return snapshot&&canStop()&&view.visible()&&view.writable()&&!stopping()&&act(async()=>{
     stopRequested.set(snapshot.runId);
     try{
      const stopped=await request<boolean>("run.cancel",{runId:snapshot.runId});
      if(!stopped&&matches(token)&&stopping())stopRequested.set("");
     }catch(reason){
      if(!matches(token)||!stopping())return;
      if(["forbidden","invalid_argument","not_found"].includes(code(reason)))stopRequested.set("");
      throw Error("cannot_stop");
     }
    });
   },
  replyVersion:async(message:Message,version:number)=>{
   const id=selected()?.id,token=epoch;
   if(!id)return;
   const reply=await request<Message>("sessions.reply-version",{sessionId:id,messageId:message.id,version});
   if(matches(token)&&selected()?.id===id&&reply.role==="assistant"&&reply.id===message.id&&(reply.version??1)===version)return reply;
  },
  historyPage,groupPage,
 };
}
