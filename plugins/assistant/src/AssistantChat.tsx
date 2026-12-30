import {Canvas,Overlay,Path2D,Scroll,Text,View,Picker,Clipboard,cleanup,computed,effect,keyboardFrame,keymap,platform,signal,untracked,windowSize,type InputRef,type ViewRef} from "nsh";
import {Tooltip} from "nsh/base";
import {Input} from "../../../apps/ui/FormControls";
import {StreamList as HistoryRows,streamWindow as historyWindow} from "../../../apps/ui/StreamList";
import type {HistoryItem,HistoryPage} from "./conversation";
import {readFile,stat} from "fs/promises";
import {translate} from "../i18n/messages.mts";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {Button,Icon,confirmAction,contextMenu,run,ring,shellTitlebar} from "../../../apps/ui/ShellControls";
import {layerOpen,layers,presentLayer} from "../../../apps/ui/LayerHost";
import {agentDialog,AgentInput} from "../../../apps/ui/AgentControls";
import type {Content} from "../../../apps/ui/SettingsControls";
import {allocate} from "../../../apps/ui/workbench";
import {exportAttachment,formatCapacity} from "../../../apps/ui/view-resources";
import {StreamList} from "../../../apps/ui/StreamList";
import type {Point} from "../../../apps/ui/layers";
import {SidebarSeparator} from "../../../apps/ui/SharedControls";
import {Preview} from "../../../apps/ui/markdown/preview";
import {assistant,type AssistantNavigation} from "../../../apps/ui/assistant";
import {ModelPicker} from "./ModelPicker";
import {awaitingApproval,compactCommand,conversation} from "./conversation";
import type {Action,ChatAttachment,Confirmation,ContextMarker,ConversationGroup,ExecutionStep,Message,Reference,SendRange,SessionSummary} from "./types";

const modes=["request","assisted","full-access"] as const;
const approvalTitles=["requestApproval","assistedApproval","fullAccess"] as const;
const approvalDetails=["reviewChanges","approveRoutineChanges","executeAllowedChanges"] as const;
const approvalPaths={
 request:"M18 11V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2 M14 10V4a2 2 0 0 0-2-2a2 2 0 0 0-2 2v2 M10 10.5V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2v8 M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15",
 assisted:"M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z M14 2v5a1 1 0 0 0 1 1h5 M9 15l2 2 4-4",
 "full-access":"M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z M12 8v4 M12 16h.01",
} as const;
function ApprovalIcon(p:{mode:keyof typeof approvalPaths}){
 return <Canvas style={{width:16,height:16,pointerEvents:"none"}} draw={context=>{context.scale(2/3,2/3);context.strokeStyle=p.mode==="full-access"?theme().warning:theme()["text-secondary"];context.lineWidth=1.25;context.lineCap="round";context.lineJoin="round";context.stroke(new Path2D(approvalPaths[p.mode]));}}/>;
}
const promptCommands=[["commandSummarize","promptSummarize"],["commandToday","promptToday"],["commandJournal","promptJournal"]] as const;
const quickPrompts=[
 ["reeflat-notes",...promptCommands[0]],
 ["reeflat-calendar",...promptCommands[1]],
 ["reeflat-sticky-note",...promptCommands[2]],
 ["reeflat-tasks","quickPlan","quickPlanPrompt"],
] as const;
const sources=["notes","tasks","journal","capsules"] as const;
const referenceIcon={notes:"reeflat-notes",tasks:"reeflat-tasks",journal:"reeflat-calendar",capsules:"reeflat-component"} as const;
const errorLabels:Record<string,string>={invalid_attachment:"invalidAttachment",cannot_attach:"cannotAttachFile",attachment_unconfirmed:"conversationDraftUnconfirmed",attachment_limit:"attachmentLimit",agent_context_limit:"contextLimitExceeded",agent_reference_unavailable:"referenceUnavailable",agent_approval_pending:"resumeApprovalPending",approval_change_unconfirmed:"approvalChangeUnconfirmed",send_unconfirmed:"sendUnconfirmedYourInputIsKept",conflict:"conversationDraftChanged",agent_model_unavailable:"modelUnavailable",reference_limit:"referenceLimit",conversation_not_started:"conversationWasNotSent",resume_not_started:"resumeNotStarted",resume_unconfirmed:"resumeUnconfirmed",regeneration_not_started:"couldNotRegenerateReply",regeneration_unconfirmed:"regenerationUnconfirmed",workspace_changed:"cannotOpenAssistant",cannot_stop:"cannotStopGeneration",cannot_open_branch:"cannotOpenBranch",cannot_read_earlier:"cannotReadEarlierMessages"};
const runErrorLabels:Record<string,string>={agent_context_limit:"contextLimitExceeded",agent_model_unavailable:"modelUnavailable",agent_loop_detected:"toolLoopDetected",model_first_response_timeout:"firstModelResponseTimedOut",model_stream_idle:"modelStreamWentIdle",model_request_timeout:"modelRequestTimedOut",model_stream_interrupted:"modelStreamDisconnected",model_invalid_response:"modelResponseInvalid",model_output_incomplete:"modelOutputIncomplete",model_rate_limited:"modelRateLimited",model_provider_failed:"modelProviderFailed",model_authorization_failed:"modelAuthorizationFailed",model_connection_failed:"modelConnectionFailed",agent_storage_failed:"conversationStorageFailed"};
const labels=(zh:boolean,key:string,values?:readonly (string|number)[])=>translate(zh,"assistant."+key,values);
const regularFile=(file:File)=>({name:file.name,size:file.size,bytes:async(start:number,end:number):Promise<Uint8Array>=>new Uint8Array(await file.slice(start,end).arrayBuffer())});
export function sendDisclosure(row:SendRange,zh:boolean){
 const quantity=formatCapacity(row.sent)+" / "+formatCapacity(row.size);
 const reason=row.reason==="context"?(zh?"上下文不足":"context budget"):row.reason==="pixels"?(zh?"超过图片像素预算":"pixel budget"):row.reason==="privacy"?(zh?"仅发送授权预览":"preview only"):"";
 return row.name+" · "+(row.sent===row.size?(zh?"完整发送 ":"full "):row.sent?(zh?"发送开头 ":"prefix "):(zh?"不发送 ":"omitted "))+quantity+(reason?" · "+reason:"");
}
type InputRange={start:number;end:number};
type InputMarker={text:string;offset:number;symbol:"@"|"/"};
export function enteredMarker(previous:string,text:string,range?:InputRange):InputMarker|undefined{
 if(previous===text)return;
 let offset=range?.start??0;
 const end=range?.end??0;
 if(!range||text.length!==previous.length+1-(end-offset)||text.slice(0,offset)!==previous.slice(0,offset)||text.slice(offset+1)!==previous.slice(end)){
  if(text.length!==previous.length+1)return;
  offset=0;
  while(offset<previous.length&&previous[offset]===text[offset])offset++;
  if(text.slice(offset+1)!==previous.slice(offset))return;
 }
 const symbol=text[offset];
 if(symbol==="@"||(symbol==="/"&&!text.slice(0,offset).trim()))return {text,offset,symbol};
}
export function removeMarker(text:string,marker?:InputMarker){
 return marker?.text===text&&text[marker.offset]===marker.symbol?text.slice(0,marker.offset)+text.slice(marker.offset+1):text;
}
async function nativeFile(uri:string){
 try{
  const value=new URL(uri);
  if(value.protocol!=="file:"||value.hostname||value.search||value.hash||!/^\/[a-z]:\//i.test(value.pathname))throw Error();
  const path=decodeURIComponent(value.pathname.slice(1)).replaceAll("/","\\"),name=path.split("\\").at(-1)!;
  const status=await stat(path);
  if(!status.isFile())throw Error();
  let source:Promise<Uint8Array>|undefined;
  return {name,size:status.size,bytes:async(start:number,end:number)=>{try{
   const content=await (source??=readFile(path));
   return content.subarray(start,end);
  }catch{throw Error("invalid_attachment");}}};
 }catch{throw Error("invalid_attachment");}
}

type ChatProps={loading?:(value:boolean)=>void;locale:"zh"|"en";navigation:AssistantNavigation;visible:()=>boolean;writable:()=>boolean;guard?:(callback:()=>Promise<boolean>,ready:()=>boolean)=>void;drawer?:boolean;focus?:boolean};
type Controller=ReturnType<typeof conversation>;
type OpenReference=(item:Reference,returnFocus?:()=>void)=>void;

function ReferenceButtons(p:{rows:Reference[];open:OpenReference;height:number}){
 return <View class="flex-row" style={{flexWrap:"wrap",gap:4}}>
  {p.rows.map(item=>{
   let trigger:ViewRef;
   return <Button label={item.title} variant="ghost" fontSize={12} height={p.height} icon={referenceIcon[item.pluginKey as keyof typeof referenceIcon]??"reeflat-link"} bind={node=>trigger=node} press={()=>p.open(item,()=>trigger?.focus())}/>;
  })}
 </View>;
}
function contextTokenCount(value:number,zh:boolean,short=false){
 return new Intl.NumberFormat(zh?"zh-CN":"en-US",{maximumFractionDigits:1}).format(short&&value>=1000?value/1000:value)+(short&&value>=1000?"k":"");
}
function ContextMarkerRow(p:{marker:ContextMarker;zh:boolean;height:number;open:OpenReference}){
 const expanded=signal(false);
 const label=()=>labels(p.zh,"contextCompactionMarker",[p.marker.coveredTurns,contextTokenCount(p.marker.tokensBefore,p.zh,true),contextTokenCount(p.marker.tokensAfter,p.zh,true)]);
 return <View style={{marginVertical:12,minWidth:0,gap:8}}>
  <View role="button" focusable accessibilityLabel={label()} accessibilityState={{expanded:expanded()}} focusVisibleStyle={ring()} onPress={()=>expanded.set(!expanded())}
   class="flex-row items-center" style={{gap:4,minHeight:p.height===44?44:24,borderRadius:4}}>
   <View style={{flex:1,height:1,backgroundColor:theme()["border-soft"]}}/>
   <Text style={{flexShrink:1,textAlign:"center",fontSize:12,color:theme()["text-muted"]}}>{label()}</Text>
   <Icon name={expanded()?"reeflat-chevron-up":"reeflat-chevron-down"} size={14} color={theme()["text-muted"]}/>
   <View style={{flex:1,height:1,backgroundColor:theme()["border-soft"]}}/>
  </View>
  {expanded()&&<View style={{padding:12,borderWidth:1,borderColor:theme()["border-soft"],borderRadius:6}}>
   <Preview source={p.marker.summary}/>
   {!!p.marker.references?.length&&<ReferenceButtons rows={p.marker.references} open={p.open} height={p.height}/>}
  </View>}
 </View>;
}
export function atLatest(content:number,viewport:number,offset:number){return content-viewport-offset<100;}
function ComposerChip(p:{name:string;action:string;height:number;disabled:boolean;remove:()=>void}){
 return <View role="button" focusable disabled={p.disabled} accessibilityLabel={p.action+p.name} focusVisibleStyle={ring()} onPress={p.remove}
  tooltip={<Tooltip style={{padding:6,borderRadius:6,backgroundColor:theme()["menu-bg"]}}><Text style={{fontSize:12,color:theme().text}}>{p.name}</Text></Tooltip>}
  class="flex-row items-center" style={{minHeight:p.height,minWidth:p.height,maxWidth:"100%",flexShrink:1,gap:6,paddingHorizontal:8,borderRadius:6,backgroundColor:theme()["surface-soft"]}}>
  <Text style={{minWidth:0,flexShrink:1,numberOfLines:1,textOverflow:"ellipsis",fontSize:12,color:theme()["text-secondary"]}}>{p.name}</Text><Icon name="reeflat-close" size={14}/>
 </View>;
}
function SentAttachments(p:{files:ChatAttachment[];label:string}){
 return <View role="list" accessibilityLabel={p.label} class="flex-row" style={{minWidth:0,maxWidth:"100%",gap:4,flexWrap:"wrap"}}>
  {p.files.map(file=><View accessibilityLabel={file.name} style={{minWidth:0,maxWidth:"100%",flexShrink:1,borderWidth:1,borderColor:theme()["border-soft"],borderRadius:6,paddingHorizontal:6}}>
   <Text style={{minWidth:0,flexShrink:1,fontSize:12,color:theme()["text-muted"]}}>{file.name}</Text>
  </View>)}
 </View>;
}
function Execution(p:{rows?:ExecutionStep[];references?:Reference[];zh:boolean;open:OpenReference;height:number;running?:boolean;visible?:boolean;started?:number;duration?:number;expanded?:()=>boolean|undefined;toggle?:(open:boolean)=>void}){
 const localExpanded=signal(false),now=signal(Date.now());
 const expanded=()=>p.toggle?(p.expanded?.()??!!p.running):localExpanded();
 const entries=computed(()=>(p.rows??[]).filter(step=>step.id&&step.startedAtMs>0));
 const hasEntries=computed(()=>entries().length>0),timed=computed(()=>hasEntries()||!!p.started);
 const t=(key:string,values?:readonly (string|number)[])=>labels(p.zh,key,values);
 const seconds=(ms:number)=>new Intl.NumberFormat(p.zh?"zh":"en",{minimumFractionDigits:1,maximumFractionDigits:1}).format(ms/1000);
 const elapsed=(step:ExecutionStep)=>step.state==="running"?Math.max(0,now()-step.startedAtMs):step.durationMs??0;
 const reasoning=computed(()=>entries().filter(step=>step.kind==="reasoning"));
 const duration=()=>{
  const start=Math.min(...entries().map(step=>step.startedAtMs));
  const total=p.running&&p.started?Math.max(p.duration??0,now()-p.started):p.duration??Math.max(0,...entries().map(step=>step.startedAtMs+elapsed(step)-start));
  return t("traceDuration",[seconds(total)]);
 };
 const status=()=>reasoning().some(step=>step.state==="running")?"thinking":entries().some(step=>step.kind==="tool"&&step.state==="running")?"usingATool":"generating";
 const summary=()=>{
  const tools=entries().length-reasoning().length;
  return [reasoning().length?t("thoughtFor",[seconds(reasoning().reduce((sum,step)=>sum+elapsed(step),0))]):"",tools?t(tools===1?"traceToolStep":"traceToolSteps",[tools]):"",duration()].filter(Boolean).join(" · ");
 };
 effect(()=>{
  if(!p.running||!p.visible||!timed())return;
  now.set(Date.now());
  const timer=setInterval(()=>now.set(Date.now()),150);
  cleanup(()=>clearInterval(timer));
 });
 const publicReferences=(step:ExecutionStep)=>step.references?.map(item=>item.title==="••••"?p.references?.find(known=>known.pluginKey===item.pluginKey&&known.entityId===item.entityId&&known.title&&known.title!=="••••")??item:item);
 const activity=()=><>
  <View style={{width:6,height:6,borderRadius:3,flexShrink:0,backgroundColor:p.running?theme().accent:theme()["text-muted"]}}/>
  <Text role={p.running?"status":undefined} style={{fontSize:12,color:theme()["text-muted"],fontWeight:500,flexShrink:1}}>{p.running?t(status()):summary()}</Text>
  {p.running&&timed()&&<Text style={{fontSize:12,color:theme()["text-muted"]}}>{duration()}</Text>}
 </>;
 return <>{(p.running||hasEntries())&&<View testID="assistant-execution" style={{minWidth:0,marginBottom:8,borderWidth:1,borderColor:theme()["border-soft"],borderRadius:8}}>
  {hasEntries()?<View testID="assistant-execution-toggle" role="button" focusable accessibilityState={{expanded:expanded()}} focusVisibleStyle={ring()} onPress={()=>p.toggle?p.toggle(!expanded()):localExpanded.set(!expanded())} class="flex-row items-center" style={{minHeight:p.height,gap:8,paddingHorizontal:12,paddingVertical:4,borderRadius:8}}>
   {activity()}<View style={{flex:1}}/><Icon name={expanded()?"reeflat-chevron-up":"reeflat-chevron-down"} size={14} color={theme()["text-muted"]}/>
  </View>:<View class="flex-row items-center" style={{minHeight:p.height,gap:8,paddingHorizontal:12,paddingVertical:4}}>{activity()}</View>}
  {expanded()&&entries().map(step=>{
   const result=step.result,exception=result==="failed"||result==="partial"||result==="rejected"||result==="unknown";
   const mark=exception?"failed":step.state,statusKey=result==="partial"?"partiallyCompleted":result==="rejected"?"dismissed":result==="unknown"?"unconfirmed":mark==="running"?"traceRunning":mark;
   const references=()=>publicReferences(step);
   return <View testID={"assistant-execution-step-"+step.id} style={{marginHorizontal:12,minWidth:0,paddingVertical:4,borderTopWidth:1,borderColor:theme()["border-soft"],gap:3}}>
    <View class="flex-row items-center" style={{minHeight:24,gap:8}}>
     <View style={{width:6,height:6,borderRadius:3,flexShrink:0,backgroundColor:theme()[mark==="running"?"accent":mark==="failed"?"danger":"success"]}}/>
     <Text style={{fontSize:12,flex:1,minWidth:0,color:theme().text}}>{t(step.kind==="reasoning"?"reasoningSummary":traceTools[step.tool??""]??"usePlugin")}</Text>
     <Text style={{fontSize:12,color:theme()["text-muted"]}}>{t(statusKey)}</Text>
     <Text style={{fontSize:12,color:theme()["text-muted"],flexShrink:0}}>{elapsed(step)+" ms"}</Text>
    </View>
    {step.kind==="reasoning"&&!!step.text&&<Text style={{fontSize:12,paddingLeft:14,color:theme()["text-muted"]}}>{step.text}</Text>}
    {step.kind==="tool"&&(executionDetails(step,t).length>0||!!references()?.length)&&<View class="flex-row items-center" style={{paddingLeft:14,gap:8,flexWrap:"wrap"}}>
     {executionDetails(step,t).map(detail=><Text style={{fontSize:12,color:theme()["text-muted"]}}>{detail}</Text>)}
     {!!references()?.length&&<View style={{width:"100%"}}><ReferenceButtons rows={references()!} open={p.open} height={p.height}/></View>}
    </View>}
   </View>;
  })}
 </View>}</>;
}
type ReviewChoice={actions?:string[];expanded?:boolean};
export function approvalFields(action:Action,zh:boolean){
 const t=(key:string)=>labels(zh,key),locale=zh?"zh":"en";
 const priority=({low:"lowPriority",medium:"mediumPriority",high:"highPriority"} as Record<string,string>)[action.priority??""];
 const mood=({good:"happy",calm:"calm",neutral:"neutral",low:"low",tired:"tired"} as Record<string,string>)[action.mood??""];
 const task=(action.pluginKey??"tasks")==="tasks"&&(!action.kind||action.kind==="task");
 return [
  ...(task?[action.planDay,action.dueAt&&new Date(action.dueAt).toLocaleString(locale),priority&&t(priority),action.projectName||t(action.projectId?"selectedList":"inbox")]
   :action.kind==="journal"?[t("journal"),action.planDay,mood&&t(mood)]
   :action.kind==="journal-attachment"?[t("attachToJournal"),action.planDay]
   :action.kind==="capsule"?[t("inspirationCapsule"),action.source]
   :[action.pluginName?.[locale],action.operation]),
  action.code,
 ].filter(Boolean).join(" · ");
}
export function approvalPlacement(messages:readonly Message[],plans:readonly Confirmation[],sessionId?:string){
 const anchors=new Map<string,string>(),groups=new Map<string,Confirmation[]>(),earlier:Confirmation[]=[],unresolved=new Set<string>(),seen=new Set<string>();
 for(const {id,role,runId} of messages)if(runId&&(role==="assistant"||!anchors.has(runId)))anchors.set(runId,id);
 for(const plan of plans){
  if(!sessionId||plan.sessionId!==sessionId||plan.transport||seen.has(plan.id))continue;
  seen.add(plan.id);
  const anchor=anchors.get(plan.runId);
  if(awaitingApproval(plan)){unresolved.add(plan.runId);if(!anchor)earlier.push(plan);}
  if(anchor){const group=groups.get(anchor);if(group)group.push(plan);else groups.set(anchor,[plan]);}
 }
 return {anchors,groups,earlier,unresolved};
}
function Review(p:{plan:Confirmation;state:Controller;zh:boolean;narrow:boolean;height:number;open:OpenReference;choice:()=>ReviewChoice|undefined;change:(next:Partial<ReviewChoice>)=>void}){
 const t=(key:string)=>labels(p.zh,key);
 const checking=()=>p.state.approvalChecks().has(p.plan.id);
 const pending=()=>p.plan.status==="pending"&&!checking();
 const verify=()=>checking()||p.plan.status==="unknown"||p.plan.status==="working";
 const tasksOnly=()=>p.plan.actions.every(action=>!action.kind||action.kind==="task");
 const chosen=()=>{const included=p.choice()?.actions;return p.plan.actions.filter(row=>!included||included.includes(row.id)).map(row=>row.id);};
 const count=()=>chosen().length;
 const change=(id:string)=>p.change({actions:chosen().includes(id)?chosen().filter(value=>value!==id):[...chosen(),id]});
 const expanded=()=>pending()||verify()||p.choice()?.expanded===true;
 const blocked=()=>!p.state.canDecide(p.plan);
 const heading=()=>{
  if(pending())return t(tasksOnly()?"tasksToConfirm":"actionsToConfirm");
  if(p.plan.status==="completed")return t(p.plan.automatic?"automaticallyExecuted":tasksOnly()?"tasksCreated":"actionsCompleted");
  const keys:Record<string,string>={partial:"partiallyCompleted",rejected:"dismissed",failed:"actionsFailed",unknown:"actionsNeedVerification",working:"applyingPlan",pending:"actionsNeedVerification"};
  return keys[p.plan.status]?t(keys[p.plan.status]):p.plan.status;
 };
 const states:Record<string,string>={created:"created",completed:"completed",failed:"failed",skipped:"skipped",unknown:"unconfirmed",ready:"pending",pending:"pending",working:"applyingPlan"};
 return <View testID="assistant-plan" role="group" accessibilityLabel={t(tasksOnly()?"taskPlan":"actionPlan")} style={{gap:8,padding:12,minWidth:0,borderWidth:1,borderColor:theme().border,borderRadius:8}}>
  {pending()||verify()?<Text style={{fontSize:14,fontWeight:600,color:theme().text}}>{heading()}</Text>:
   <Button testID="assistant-receipt-toggle" alignStart variant="ghost" height={p.height} label={heading()} icon={expanded()?"reeflat-chevron-down":"reeflat-chevron-right"} press={()=>p.change({expanded:!expanded()})}/>}
  {expanded()&&p.plan.actions.map(action=>{
   const pluginKey=action.pluginKey??"tasks",fields=()=>approvalFields(action,p.zh),picked=()=>chosen().includes(action.id),status=()=>states[action.status]?t(states[action.status]):"";
   let trigger:ViewRef;
   return <View testID={"assistant-action-"+action.id} style={{gap:4,paddingTop:8,minWidth:0,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
    {pending()?<View class="flex-row items-center" role="checkbox" focusable accessibilityLabel={action.title} accessibilityHint={fields()||undefined} accessibilityState={{checked:picked()}} disabled={blocked()} focusVisibleStyle={ring()}
     onPress={()=>change(action.id)} style={{gap:8,minHeight:p.height,minWidth:0}}>
     <View class="items-center justify-center" style={{width:16,height:16,borderRadius:3,borderWidth:1,borderColor:picked()?theme().accent:theme()["text-muted"],backgroundColor:picked()?theme().accent:"transparent"}}>
      {picked()&&<Icon name="reeflat-check" size={13} color={theme()["button-primary-text"]}/>}
     </View>
     <Text style={{flex:1,minWidth:0,color:theme().text,fontSize:14}}>{action.title}</Text>
    </View>:<View class="flex-row items-center" style={{gap:6,flexWrap:"wrap",minWidth:0}}>
     {action.status==="created"&&action.entityId&&sources.includes(pluginKey as typeof sources[number])?
      <View role="button" focusable accessibilityLabel={action.title} focusVisibleStyle={ring()} ref={node=>trigger=node} onPress={()=>run(()=>p.open({pluginKey,entityId:action.entityId!,title:action.title},()=>trigger?.focus()))}
       style={{minHeight:p.height>=44?44:24,minWidth:p.height>=44?44:0,maxWidth:"100%",justifyContent:"center"}}><Text style={{fontSize:14,color:theme().accent}}>{action.title}</Text></View>:
      <Text style={{fontSize:14,color:action.status==="skipped"?theme()["text-muted"]:theme().text}}>{action.title}</Text>}
     {!!status()&&<Text style={{fontSize:12,color:theme()["text-muted"]}}>{status()}</Text>}
    </View>}
    {!!fields()&&<Text style={{fontSize:12,color:theme()["text-muted"]}}>{fields()}</Text>}
    {pending()&&action.preview&&action.preview!==action.title&&<Text testID="assistant-action-preview" style={{minWidth:0,fontSize:14,color:theme().text}}>{action.preview}</Text>}
   </View>;
  })}
  {(pending()||verify())&&<View class="flex-row justify-end" style={{gap:8,flexWrap:"wrap"}}>
   {pending()&&<>
    <Button variant="ghost" height={p.height} disabled={blocked()} label={t("dismiss")} press={()=>p.state.decision(p.plan,"reject")}/>
    <Button variant="primary" height={p.height} disabled={blocked()||!count()} label={t(tasksOnly()?"confirmTasks":"confirmActions")+(p.narrow&&count()!==p.plan.actions.length?" "+count()+"/"+p.plan.actions.length:"")} press={()=>p.state.decision(p.plan,"approve",chosen())}/>
   </>}
   {verify()&&<Button variant="text" height={p.height} disabled={blocked()} label={t("checkStatus")} press={()=>p.state.decision(p.plan)}/>}
  </View>}
  {checking()&&<Text role="alert" style={{fontSize:12,color:theme().danger}}>{t("actionUnconfirmedCheckTheCurrentState")}</Text>}
 </View>;
}
const sameReply=(a:Message|undefined,b:Message)=>a?.id===b.id&&a.runId===b.runId&&a.version===b.version;
function Reply(p:{message:Message;state:Controller;zh:boolean;height:number;overlayBranch:boolean;open:OpenReference;branch:()=>void;regenerate?:()=>void}){
 const alternative=signal<{from:Message;value:Message}|undefined>(undefined),copy=signal(""),versionProblem=signal(""),reading=signal(false);
 const hovered=signal(false),branchFocused=signal(false),branchVisible=()=>!p.overlayBranch||hovered()||branchFocused();
 const message=()=>{const selected=alternative();return selected&&sameReply(selected.from,p.message)?selected.value:p.message;};
 const number=()=>message().version??1,total=()=>p.message.version??1;
 const t=(key:string,values?:readonly (string|number)[])=>labels(p.zh,key,values);
 let alive=true;
 cleanup(()=>alive=false);
 async function version(next:number){
  if(reading()||next<1||next>total())return;
  copy.set("");versionProblem.set("");
  if(next===total()){alternative.set(undefined);return;}
  const before=p.message;
  reading.set(true);
  try{const value=await p.state.replyVersion(before,next);if(alive&&sameReply(before,p.message)&&value)alternative.set({from:before,value});}
  catch{if(alive&&sameReply(before,p.message))versionProblem.set(t("cannotReadReplyVersion"));}
  finally{if(alive)reading.set(false);}
 }
 async function copyReply(){
  try{
   const current=message(),pieces:string[]=[];
   for(let index=0;index<(current.textParts??0);index++){
    if(!alive||!sameReply(current,message()))return;
    pieces.push(await p.state.readPart(current,index));
   }
   if(!alive||!sameReply(current,message()))return;
   await Clipboard.writeText([...pieces,current.text].join(""));if(alive)copy.set(t("copied"));
  }
  catch{if(alive)copy.set(t("couldNotCopy"));}
 }
  const section=signal<{source:Message;part:number;text:string}>();
  const currentPart=()=>{const row=section();return row&&sameReply(row.source,message())?row:undefined;};
  const body=()=>currentPart()?.text??message().text;
  const part=()=>currentPart()?.part??message().textParts??0;
  async function showPart(index:number){
   const source=message();
   if(index===source.textParts){section.set(undefined);return;}
   reading.set(true);
   try{
    const text=await p.state.readPart(source,index);
    if(alive&&sameReply(source,message()))section.set({source,part:index,text});
   }catch{if(alive)versionProblem.set(t("cannotReadReplyVersion"));}
   finally{if(alive)reading.set(false);}
  }
  const navigation=()=>!!message().textParts&&<View class="flex-row items-center" style={{gap:8}}>
   <Button variant="icon" height={p.height} width={p.height} label={p.zh?"上一段":"Previous section"} icon="reeflat-chevron-left" disabled={reading()||part()===0} press={()=>showPart(part()-1)}/>
   <Text style={{fontSize:12,color:theme()["text-secondary"]}}>{(part()+1)+" / "+((message().textParts??0)+1)}</Text>
   <Button variant="icon" height={p.height} width={p.height} label={p.zh?"下一段":"Next section"} icon="reeflat-chevron-right" disabled={reading()||part()===message().textParts} press={()=>showPart(part()+1)}/>
  </View>;
 if(p.message.role==="user")return <View testID={"assistant-user-turn-"+p.message.id} class="flex-row items-center" onMouseEnter={()=>hovered.set(true)} onMouseLeave={()=>hovered.set(false)}
  style={{position:"relative",alignSelf:"flex-end",maxWidth:"96%",minWidth:0,gap:4}}>
  <View class="items-center justify-center" style={p.overlayBranch?{position:"absolute",right:"100%",top:0,bottom:0,width:p.height,opacity:branchVisible()?1:0,pointerEvents:branchVisible()?"auto":"none"}:{}}>
   <View role="button" focusable accessibilityLabel={t("editInBranch")} disabled={!p.state.canFork()} onFocus={()=>branchFocused.set(true)} onBlur={()=>branchFocused.set(false)}
    onPress={()=>run(p.branch)} focusVisibleStyle={ring()} class="items-center justify-center" style={{width:p.height,height:p.height,borderRadius:6}} hoverStyle={{backgroundColor:theme()["button-hover-bg"]}}>
    <Icon name="reeflat-split" size={15} color={p.state.canFork()?theme()["button-text"]:theme()["button-disabled-text"]}/>
   </View>
  </View>
  <View style={{flexShrink:1,minWidth:0,gap:4,paddingVertical:8,paddingHorizontal:12,borderRadius:10,backgroundColor:theme()["surface-soft"]}}>
   {navigation()}
   <Text style={{fontSize:14,lineHeight:20,color:theme().text}}>{body()}</Text>
   {!!message().context?.length&&<ReferenceButtons rows={message().context!} open={p.open} height={p.height}/>}
   {!!message().attachments?.length&&<SentAttachments files={message().attachments!} label={t("attachments")}/>}
  </View>
 </View>;
 return <View style={{minWidth:0,gap:4}}>
  <Execution rows={message().steps} duration={message().durationMs} references={message().references} zh={p.zh} open={p.open} height={p.height}/>
  {navigation()}
  {!!body()&&<Preview source={body()}/>}
  {!!message().stopReason&&message().stopReason!=="stop"&&<Text style={{fontSize:12,color:theme()["text-secondary"]}}>{stopLabel(message().stopReason!,p.zh)}</Text>}
  {!!message().context?.length&&<ReferenceButtons rows={message().context!} open={p.open} height={p.height}/>}
  {!!message().references?.length&&<ReferenceButtons rows={message().references!} open={p.open} height={p.height}/>}
  {!!message().attachments?.length&&<Text style={{fontSize:12,color:theme()["text-muted"]}}>{message().attachments!.map(file=>file.name).join(" · ")}</Text>}
  <View class="flex-row items-center" style={{gap:3,flexWrap:"wrap"}}>
   {!!message().text&&<Button variant="icon" width={p.height} height={p.height} icon="reeflat-copy" size={15} label={t("copyReply")} press={copyReply}/>}
   {!!p.regenerate&&<Button variant="icon" width={p.height} height={p.height} icon="reeflat-refresh" size={15} disabled={!p.state.canRespond()} label={t("regenerateReply")} press={p.regenerate}/>}
   {!!copy()&&<Text role="status" style={{fontSize:12,color:theme()["text-secondary"]}}>{copy()}</Text>}
   {!!message().modelLabel&&<Text testID="assistant-reply-model" accessibilityLabel={message().modelLabel} style={{maxWidth:"70%",fontSize:12,color:theme()["text-muted"],numberOfLines:1,textOverflow:"ellipsis"}}>{message().modelLabel}</Text>}
   {total()>1&&<>
    <Button variant="icon" width={p.height} height={p.height} icon="reeflat-chevron-left" size={14} disabled={reading()||number()<=1} label={t("previousReplyVersion")} press={()=>version(number()-1)}/>
    <Text role="status" accessibilityLabel={t("replyVersionOf",[number(),total()])} style={{color:theme()["text-muted"],fontSize:12}}>{number()+"/"+total()}</Text>
    <Button variant="icon" width={p.height} height={p.height} icon="reeflat-chevron-right" size={14} disabled={reading()||number()>=total()} label={t("nextReplyVersion")} press={()=>version(number()+1)}/>
   </>}
  </View>
  {!!versionProblem()&&<Text role="alert" style={{fontSize:12,color:theme().danger}}>{versionProblem()}</Text>}
 </View>;
}
type NameEdit=(
 {kind:"conversation";row:SessionSummary}|
 {kind:"group";row:ConversationGroup}|
 {kind:"create";id:string;row?:SessionSummary}
);
const escapeTrace=(value:string)=>value.replace(/[\\!\[\]<>]/g,character=>"\\"+character);
const traceTools:Record<string,string>={notes_search:"searchNotes",notes_read:"readNote",calendar_list_range:"readCalendar",tasks_query:"readTasks",tasks_create_plan:"proposeTasks",journal_list_range:"readJournal",journal_read:"readEntry",journal_search:"searchJournal",journal_create:"proposeEntry",journal_attach:"attachToJournal",capsules_list:"readCapsules",capsules_read:"readCapsule",capsules_capture:"proposeCapsule",plugin_catalog_list:"traceListTools",plugin_catalog_describe:"traceInspectTool"};
const traceScopes={item:"traceScopeItem",today:"traceScopeToday",upcoming:"traceScopeUpcoming",unfinished:"traceScopeUnfinished",inbox:"inbox",archived:"traceScopeArchived"} as const;
function executionDetails(step:ExecutionStep,t:(key:string,values?:readonly (string|number)[])=>string){
 const details:string[]=[];
 if(step.operation)details.push(step.operation);
 if(step.inputScope)details.push(t(traceScopes[step.inputScope]));
 else if(step.rangeDays)details.push(t(step.rangeDays===1?"traceRangeDay":"traceRangeDays",[step.rangeDays]));
 else if(step.argumentCount)details.push(t("traceInputCount",[step.argumentCount]));
 if(step.hasCount)details.push(t("traceResultCount",[step.count]));
 if(step.result==="approval-required")details.push(t("actionsToConfirm"));
 if(step.result==="indexing")details.push(t("searchIndexPreparing"));
 if(step.errorCode)details.push(step.errorCode==="tool_timeout"?t("toolTimedOut"):step.errorCode);
 return details;
}
export function conversationMarkdown(title:string,messages:Message[],zh:boolean){
 const t=(key:string,values?:readonly (string|number)[])=>labels(zh,key,values);
 return ["# "+title,...messages.map(message=>{
  const steps=(message.steps??[]).filter(step=>step.id).map(step=>{
   const parts=[t(step.kind==="reasoning"?"reasoningSummary":traceTools[step.tool??""]??"usePlugin"),t(step.state==="completed"?"completed":step.state==="failed"?"failed":"traceRunning"),(step.durationMs??0)+" ms"];
   parts.push(...executionDetails(step,t));
   const lines=["> "+parts.join(" · ")];
   if(step.text)lines.push(">",...step.text.split("\n").map(line=>"> "+escapeTrace(line)));
   for(const item of step.references??[])lines.push("> - "+escapeTrace(item.title));
   return lines.join("\n");
  }).join("\n\n");
  return ["## "+t(message.role==="user"?"userMessage":"aiAssistant"),steps,message.text].filter(Boolean).join("\n\n");
 })].join("\n\n")+"\n";
}
export function conversationExportName(title:string,fallback:string){
 return (title.replace(/[\\/:*?"<>|\x00-\x1f]/g," ").trim().slice(0,100).replace(/[\uD800-\uDBFF]$/,"")||fallback)+".md";
}
export function limitHistoryName(value:string,limit:80|120){
 return value.length>limit?value.slice(0,limit).replace(/[\uD800-\uDBFF]$/,""):value;
}
export function stopLabel(reason:string,zh:boolean){
 switch(reason){
  case "limit":return zh?"模型达到服务限额":"Model limit reached";
  case "disconnect":return zh?"连接中断，已保留收到的内容":"Connection lost. Received text was kept.";
  case "denied":return zh?"本机拒绝处理":"Rejected locally";
  case "cancelled":return zh?"已停止生成":"Generation cancelled";
  case "provider":return zh?"模型服务未完成请求":"The provider did not complete the request.";
  default:return zh?"模型已完成":"Model finished";
 }
}
function historyModel(state:Controller,visible:()=>boolean){
 const archive=signal(false),queries=signal(["",""]),folded=signal(new Set<string>()),waiting=signal(false);
 const pages=historyWindow<HistoryItem,HistoryPage>(item=>item.id),anchors=["",""];
 const query=()=>queries()[archive()?1:0]!,search=(text:string)=>queries.set(archive()?[queries()[0]!,text]:[text,queries()[1]!]);
 let previous="";
 effect(()=>{
  const archived=archive(),term=query().trim(),hidden=archived||term?[]:[...folded()];
  state.sessions();state.groups();
  if(!visible()){pages.cancel();return;}
  const key=JSON.stringify([archived,term]),same=previous===key;
  previous=key;
  const reader=({cursor,around}:{cursor?:string;around?:string})=>state.historyPage(term,archived,hidden,cursor,around);
  const load=()=>{waiting.set(false);void(same?pages.refresh(reader):pages.start(reader,term?undefined:anchors[archived?1:0]));};
  if(!same&&term){
   waiting.set(true);
   const delay=setTimeout(load,220);
   cleanup(()=>clearTimeout(delay));
  }else untracked(load);
  cleanup(pages.cancel);
 });
 return {archive,query,search,folded,pages,mark:(id:string)=>{pages.mark(id);if(!query().trim())anchors[archive()?1:0]=id;},failed:()=>!!pages.error(),loading:()=>waiting()||pages.busy()&&!pages.rows().length};
}
function History(p:{state:Controller;model:ReturnType<typeof historyModel>;zh:boolean;height:number;touch:boolean;active:()=>boolean;writable:()=>boolean;close:()=>void;scope:Parameters<typeof ModelPicker>[0]["scope"];start:()=>unknown;bind:(node:ViewRef)=>void;collapse?:()=>unknown;register:(guard:(escape?:boolean)=>Promise<boolean>,ready:()=>boolean)=>void;popup?:boolean}){
 const {state,model}=p,t=(key:string,parts?:readonly(string|number)[])=>labels(p.zh,key,parts);
 const edit=signal<NameEdit|undefined>(undefined),nameText=signal(""),failure=signal<"rejected"|"conflict"|"unknown"|undefined>(undefined),saving=signal(false),notice=signal(""),exporting=signal(false);
 function editName(next:NameEdit,text:string){nameText.set(text);failure.set(undefined);edit.set(next);}
 const anchors=new Map<string,ViewRef>();
 const archive=model.archive;
 const titleOf=(row:SessionSummary)=>row.title||t("newConversation");
 let alive=true,searchField:InputRef,categoryBack:ViewRef,categoryEntry:ViewRef,createEntry:ViewRef;
 let composing=false,blurred=false,releaseEscape:(()=>void)|undefined;
 cleanup(()=>{alive=false;releaseEscape?.();if(composing)layers.composition(false);});
 const locked=()=>state.loading()||state.busy()||saving();
 const mutateBlocked=()=>locked()||!p.writable()||!!edit();
 const withFocus=(target?:string)=>requestAnimationFrame(()=>{if(p.active())(target?anchors.get(target):createEntry??categoryBack)?.focus();});
 const setFold=(id:string,closed:boolean)=>{const next=new Set(model.folded());if(closed)next.add(id);else next.delete(id);model.folded.set(next);};
 const fail=(key:string)=>notice.set(t(key));
 function cancelName(){
  const current=edit();if(!current||saving()||composing)return;
  edit.set(undefined);withFocus(current.kind==="create"?current.row?.id:current.row.id);
 }
 async function saveName(explicit=false){
  const current=edit();if(!current)return true;
  if(composing||saving()||!p.active()||failure()==="conflict"||failure()&&!explicit)return false;
  const name=nameText().trim(),kind=current.kind,row=current.row,original=current.kind==="conversation"?current.row.title:current.kind==="group"?current.row.name:undefined;
  if(name===original){edit.set(undefined);return true;}
  if(!name||kind!=="conversation"&&[...name].length>60){failure.set("rejected");return false;}
  saving.set(true);notice.set("");
  let done=false;
  try{
   const checkOnly=failure()==="unknown";
   if(current.kind==="conversation")await state.changeSession(current.row,{title:name},checkOnly);
   else if(current.kind==="group")await state.folder("update",{id:current.row.id,revision:current.row.revision,name},checkOnly);
   else {
    const target=current.row;
    await state.folder("create",{id:current.id,name,...(target?{session:{id:target.id,revision:target.revision}}:{})},checkOnly);
    setFold(current.id,false);
   }
   if(alive){edit.set(undefined);if(explicit)withFocus(row?.id);}
   done=true;
  }catch(error){if(alive){const reason=error instanceof Error?error.message:"";failure.set(reason==="plugin_outcome_unknown"?"unknown":reason==="conflict"?"conflict":"rejected");}}
  finally{if(alive)saving.set(false);}
  return done;
 }
 p.register(async escape=>{
  if(!alive||!p.active())return true;
  if(state.busy()||saving()||composing)return false;
  if(escape&&edit()){cancelName();return false;}
  return saveName();
 },()=>!alive||!p.active()||!saving()&&!composing&&!edit());
 function InlineName(){
  const current=edit();
  if(!current)return <></>;
  const isConversation=current.kind==="conversation",label=t(isConversation?"conversationTitle":"groupName"),limit=isConversation?80:120;
  let editor:InputRef;
  function replace(text:string){
   if(edit()!==current||failure()==="unknown")return;
   const value=limitHistoryName(text,limit);
   if(!composing&&value!==text&&value===nameText()){editor?.setSelection(value.length,text.length);editor?.insertText("");}
   nameText.set(value);if(failure()!=="conflict")failure.set(undefined);
  }
  return <Input invalid={!!failure()} ref={node=>{editor=node;requestAnimationFrame(()=>{if(p.active()&&edit()===current&&!saving()){editor?.focus();editor?.setSelection(0,nameText().length);}});}}
   accessibilityLabel={label} accessibilityHint={failure()?t("cannotSaveHistoryName"):undefined} maxLength={limit} readonly={saving()||failure()==="unknown"} value={nameText()}
   onChange={event=>replace(event.value)}
   onFocus={()=>{blurred=false;releaseEscape?.();releaseEscape=keymap.bind({escape:()=>{if(!composing)cancelName();}},{when:"always",forFocus:true});}}
   onBlur={()=>{blurred=true;releaseEscape?.();releaseEscape=undefined;queueMicrotask(()=>{if(blurred&&!composing&&edit()===current)void saveName();});}}
   onCompositionChange={event=>{composing=event.composing;layers.composition(composing);if(!composing&&blurred&&edit()===current)void saveName();}}
   onKeyDown={event=>{if(event.key==="Escape"&&!event.isComposing&&!composing)cancelName();}}
   onSubmit={()=>void saveName(true)}
   style={{flex:1,minWidth:0,height:p.height,paddingHorizontal:8}}/>;
 }
 async function create(target?:SessionSummary){
  if(mutateBlocked())return;
  const id=await allocate();
  if(alive&&p.active()&&!mutateBlocked())editName({kind:"create",id,row:target},"");
 }
 async function change(row:SessionSummary,fields:Partial<Pick<SessionSummary,"archived"|"pinned"|"groupId">>){
  if(mutateBlocked())return;
  notice.set("");
  try{
   await state.changeSession(row,fields);
   if(fields.groupId)setFold(fields.groupId,false);
   if(row.id===state.selected()?.id&&fields.archived!==undefined)await category(fields.archived);
  }catch{fail("cannotUpdateConversation");}
 }
 async function category(next:boolean){
  if(!await saveName()||!p.active())return;
  model.archive.set(next);requestAnimationFrame(()=>{if(p.active())(next?categoryBack:categoryEntry)?.focus();});
 }
 async function exportRow(row:SessionSummary,origin?:ViewRef){
  if(exporting()||locked())return;
  exporting.set(true);notice.set("");
  try{
   const file=conversationExportName(titleOf(row),t("newConversation"));
   const save=()=>exportAttachment(file.slice(0,-3).slice(0,92)+".md",state.exportMessages(row,p.zh));
   if(!alive||!p.active())return;
   if(platform.os==="web")await save();
   else{
    const savingFile=signal(false),saveProblem=signal(false);let saveButton:ViewRef;
    const key="assistant-save-markdown";
    agentDialog(key,file,380,()=><>
     {saveProblem()&&<Text role="alert" style={{color:theme().danger}}>{t("cannotExportConversation")}</Text>}
     <Button label={t("saveConversationMarkdown")} variant="primary" disabled={savingFile()} bind={node=>saveButton=node} press={async()=>{
      savingFile.set(true);saveProblem.set(false);let saved=false;
      try{saved=!!await save();}catch{saveProblem.set(true);}
      finally{savingFile.set(false);}
      if(saved&&layers.top()?.key===key)await layers.dismiss("programmatic");
     }}/>
    </>,()=>!savingFile(),origin,()=>saveButton?.focus());
   }
  }catch{if(alive)fail("cannotExportConversation");}
  finally{if(alive)exporting.set(false);}
 }
 async function browseGroups(row:SessionSummary,origin:ViewRef,point:Point,cursor?:string){
  try{
   const page=await state.groupPage(cursor);
   if(!alive||!p.active()||mutateBlocked())return;
   const groupId=row.groupId??"";
   contextMenu("button",point,[
    ...(page.previousCursor?[{label:t("previousGroups"),icon:"reeflat-chevron-left",press:()=>browseGroups(row,origin,point,page.previousCursor)}]:[]),
    ...page.items.map(group=>({label:group.name,checked:group.id===groupId,press:()=>groupId!==group.id&&change(row,{groupId:group.id})})),
    ...(page.nextCursor?[{label:t("nextGroups"),icon:"reeflat-chevron-right",press:()=>browseGroups(row,origin,point,page.nextCursor)}]:[]),
   ],[],p.zh?"zh":"en",origin,undefined,p.touch);
  }catch{fail("cannotUpdateConversation");}
 }
 function rowMenu(row:SessionSummary,origin:ViewRef,point:Point){
  const disabled=mutateBlocked()||row.id===state.selected()?.id&&state.active();
  const groupId=row.groupId??"";
  contextMenu("button",point,[
   {label:t("renameConversation"),icon:"reeflat-rename",disabled,press:()=>editName({kind:"conversation",row},row.title)},
   {label:t(row.pinned?"unpinConversation":"pinConversation"),icon:"reeflat-bookmark",disabled,press:()=>change(row,{pinned:!row.pinned})},
   {label:t("moveToGroup"),icon:"reeflat-move",disabled,children:[
    ...state.groups().map(group=>({label:group.name,checked:group.id===groupId,press:()=>groupId!==group.id&&change(row,{groupId:group.id})})),
    ...(state.groups().length>=24?[{label:t("allGroups"),press:()=>browseGroups(row,origin,point)}]:[]),
    {label:t("ungrouped"),checked:!groupId,press:()=>!!groupId&&change(row,{groupId:""})},
    {label:t("createGroupAndMove"),icon:"reeflat-add",divider:true,press:()=>create(row)}]},
   {label:t(row.archived?"restoreConversation":"archiveConversation"),icon:row.archived?"reeflat-undo":"reeflat-folder-open",disabled,press:()=>change(row,{archived:!row.archived})},
   {label:t("exportConversationMarkdown"),icon:"reeflat-download",disabled:locked()||exporting()||!["web","windows","android"].includes(platform.os),press:()=>exportRow(row,origin)},
   {label:t("deleteConversation"),icon:"reeflat-delete",divider:true,danger:true,disabled,press:()=>confirmAction(p.zh?"zh":"en",titleOf(row),t("deleteConversation"),async()=>{try{await state.removeSession(row);}catch{fail("couldNotDeleteConversation");}},origin)},
  ],[],p.zh?"zh":"en",origin,undefined,p.touch);
 }
 function groupMenu(row:ConversationGroup,origin:ViewRef,point:Point){
  const disabled=mutateBlocked();
  contextMenu("button",point,[
   {label:t("renameGroup"),icon:"reeflat-rename",disabled,press:()=>editName({kind:"group",row},row.name)},
   {label:t("deleteGroup"),icon:"reeflat-delete",divider:true,danger:true,disabled,press:()=>confirmAction(p.zh?"zh":"en",t("deleteGroupNamed",[row.name])+"\n"+t("deleteGroupMessage"),t("delete"),async()=>{try{await state.folder("delete",{id:row.id,revision:row.revision});}catch{fail("cannotUpdateConversation");}},origin)},
  ],[],p.zh?"zh":"en",origin,undefined,p.touch);
 }
 function Entry(q:{id:string;name:string;actions:string;selected?:boolean;expanded?:boolean;indent?:boolean;editing:()=>boolean;press:()=>unknown;menu:(origin:ViewRef,point:Point)=>void;content:()=>Content}){
  const hover=signal(false),focused=signal(false),moreFocus=signal(false);
  const revealed=()=>p.touch||hover()||focused()||moreFocus();
  let row:ViewRef,more:ViewRef;
  const open=async()=>{const anchor=await more?.measure();if(anchor&&p.active())q.menu(more,anchor.pagePosition);};
  return <View class="flex-row items-center" style={{borderRadius:6,minWidth:0,backgroundColor:q.selected?theme()["row-selected-bg"]:"transparent"}}
   onMouseEnter={()=>hover.set(true)} onMouseLeave={()=>hover.set(false)} onContextMenu={event=>{if(!q.editing()&&!locked()&&row)q.menu(row,event.pagePosition);}}>
   {q.editing()?<InlineName/>:<>
    <View ref={node=>{row=node;anchors.set(q.id,node);}} role="button" testID={"history-row-"+q.id} focusable focusVisibleStyle={ring()}
     accessibilityLabel={q.name} accessibilityState={{selected:q.selected,expanded:q.expanded}}
     onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)} onPress={()=>run(q.press)}
     captureKeys={["shift+f10"]} onKeyDown={event=>{if(event.key==="F10"&&event.modifiers.shift&&!locked())void open();}}
     class="flex-row items-center" style={{height:p.touch?p.height:q.expanded===undefined?34:32,flex:1,minWidth:0,paddingLeft:q.indent?24:10,paddingRight:!p.touch&&revealed()?37:8,gap:6,borderRadius:6}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}>
     {q.content()}
    </View>
    <View role="button" focusable accessibilityLabel={q.actions} disabled={locked()} focusVisibleStyle={ring()} ref={node=>more=node}
     onFocus={()=>moreFocus.set(true)} onBlur={()=>moreFocus.set(false)} onPress={()=>run(open)} class="items-center justify-center"
     style={{...(!p.touch?{position:"absolute" as const,right:2,top:0}:{}),height:p.height,width:p.height,opacity:revealed()?1:0,pointerEvents:revealed()?"auto":"none",borderRadius:6}}
     hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}>
     <Icon name="reeflat-more" size={16} color={theme()["text-muted"]}/>
    </View>
   </>}
  </View>;
 }
 function row(item:SessionSummary){
  const selected=()=>state.selected()?.id===item.id;
  return <Entry id={item.id} name={titleOf(item)} actions={t("conversationActionsNamed",[titleOf(item)])} selected={selected()} indent={!!item.groupId&&!archive()}
   editing={()=>{const current=edit();return current?.kind==="conversation"&&current.row.id===item.id;}} press={async()=>{if(await saveName()&&await state.choose(item.id))p.close();}}
   menu={(origin,point)=>rowMenu(item,origin,point)} content={()=> <>{item.pinned&&<View role="image" accessibilityLabel={t("pinnedConversation")}><Icon name="reeflat-bookmark" size={14} color={theme().accent}/></View>}<Text style={{flex:1,numberOfLines:1,textOverflow:"ellipsis",fontSize:13,color:selected()?theme().accent:theme().text}}>{titleOf(item)}</Text></>}/>;
 }
 function group(item:ConversationGroup&{count?:number}){
  const expanded=()=>!model.folded().has(item.id);
  const editing=()=>{const current=edit();return current?.kind==="group"&&current.row.id===item.id;};
  return <View style={{gap:2}}>
   <Entry id={item.id} name={item.name} actions={t("groupActionsNamed",[item.name])} expanded={expanded()} editing={editing}
    press={async()=>{if(await saveName())setFold(item.id,expanded());}} menu={(origin,point)=>groupMenu(item,origin,point)}
    content={()=><><Icon name={expanded()?"reeflat-chevron-down":"reeflat-chevron-right"} size={14}/><Text style={{minWidth:0,flexShrink:1,numberOfLines:1,textOverflow:"ellipsis",fontSize:13,color:theme()["text-secondary"]}}>{item.name}</Text><Text style={{fontSize:12,color:theme()["text-muted"]}}>{item.count??0}</Text></>}/>
  </View>;
 }
 const pages=model.pages,archivedCount=()=>pages.page()?.archivedCount??0;
 function historyList(archived:boolean){
  return <View style={{flex:1,minHeight:0,gap:4}}>
   {!archived&&<View class="flex-row items-center justify-between" style={{paddingHorizontal:10,gap:4}}>
    <Text style={{fontSize:12,color:theme()["text-muted"]}}>{t("conversationGroups")}</Text>
    <Button variant="text" icon="reeflat-add" size={13} height={p.height} fontSize={12} label={t("newGroupAction")} disabled={mutateBlocked()} bind={node=>createEntry=node} press={()=>create()}/>
   </View>}
   {!archived&&edit()?.kind==="create"&&<InlineName/>}
   {model.loading()?<Text role="status" style={{paddingHorizontal:8,fontSize:12,color:theme()["text-muted"]}}>{t("searchingReferences")}</Text>:<>
    {!pages.rows().length&&!model.failed()&&<Text style={{paddingHorizontal:8,fontSize:12,color:theme()["text-muted"]}}>{t(model.query().trim()?"noMatchingConversations":archived?"noArchivedConversations":"noConversations")}</Text>}
    <HistoryRows rows={pages.rows()} enabled={p.active()&&!edit()} testID="assistant-history-list" identify={item=>item.id} estimatedItemSize={p.height+2}
     onVisible={model.mark} onStart={()=>void pages.previous()} onEnd={()=>void pages.next()}
     render={(item,index)=><View style={{paddingBottom:2}}>
      {!archived&&!model.query().trim()&&index>0&&"title" in item&&!item.groupId&&("name" in pages.rows()[index-1]!||(pages.rows()[index-1] as SessionSummary).groupId)&&<Text style={{paddingHorizontal:10,paddingVertical:6,fontSize:12,color:theme()["text-muted"]}}>{t("recentConversations")}</Text>}
      {"name" in item?group(item):row(item)}
     </View>}/>
    {model.failed()&&<Button variant="text" label={t("retryReferenceSearch")} press={()=>pages.refresh()}/>}
   </>}
  </View>;
 }
 return <View style={{flex:1,gap:16,padding:p.popup?10:12,minHeight:0}}>
  <View style={{gap:8}}>
   <View class="flex-row items-center" style={{gap:4}}>
    {archive()?<>
     <Button alignStart variant="ghost" icon="reeflat-chevron-left" height={p.height} label={t("backToConversations")} bind={node=>{categoryBack=node;p.bind(node);}} press={()=>category(false)}/>
     <Text style={{flex:1,textAlign:"right",fontSize:12,color:theme()["text-muted"]}}>{t("archivedConversations")}</Text>
    </>:<View class="flex-1"><Button alignStart variant="ghost" selected icon="reeflat-add" size={16} height={Math.max(36,p.height)} label={t("newConversation")} bind={p.bind} disabled={mutateBlocked()} press={p.start}/></View>}
    {p.collapse&&<Button variant="icon" height={p.height} width={p.height} label={t("collapseConversations")} icon="reeflat-sidebar-collapse" press={p.collapse}/>}
   </View>
   <AgentInput scope={p.scope} label={t("searchConversations")} inline search placeholder={t("searchConversations")} limit={80} bind={node=>searchField=node as InputRef}
    value={model.query()} set={model.search} clear={{label:t("clearConversationSearch"),press:()=>{model.search("");if(!p.touch||keyboardFrame().height>0)searchField?.focus();}}}/>
  </View>
  {!!edit()&&!!failure()&&<View class="flex-row items-center" style={{gap:8,flexWrap:"wrap"}}>
   <Text role="alert" style={{flex:1,minWidth:104,fontSize:12,color:theme().danger}}>{t("cannotSaveHistoryName")}</Text>
   {failure()==="unknown"&&<Button variant="ghost" height={p.height} label={t("checkStatus")} disabled={saving()} press={()=>saveName(true)}/>}
   <Button variant="ghost" height={p.height} label={t("cancelNameEdit")} disabled={saving()} press={cancelName}/>
  </View>}
  {!!notice()&&<Text role="alert" style={{fontSize:12,color:theme().danger}}>{notice()}</Text>}
  {archive()&&edit()?.kind==="create"&&<InlineName/>}
  {archive()?historyList(true):historyList(false)}
  {!archive()&&<View style={{paddingTop:8,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
   <View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={t("archivedConversations")+(archivedCount()?" "+archivedCount():"")} ref={node=>categoryEntry=node} onPress={()=>run(()=>category(true))} class="flex-row items-center" style={{height:Math.max(36,p.height),paddingHorizontal:10,gap:8,borderRadius:6}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}>
    <Icon name="reeflat-folder-open" size={16} color={theme()["text-secondary"]}/><Text style={{flex:1,fontSize:14,color:theme()["text-secondary"]}}>{t("archivedConversations")}</Text>
    {archivedCount()>0&&<Text style={{fontSize:12,color:theme()["text-muted"]}}>{archivedCount()}</Text>}
   </View>
  </View>}
 </View>;
}


export function AssistantChat(p:ChatProps){
 const zh=()=>p.locale==="zh",t=(key:string,values?:readonly (string|number)[])=>labels(zh(),key,values);
 const state=conversation({visible:p.visible,writable:p.writable,identity:p.navigation.identity,hasHandoff:()=>!!p.navigation.handoff(),updated:assistant.changed});
 effect(()=>p.loading?.(state.loading()));
 const pane=signal(0),sidebar=signal(true),sidebarWidth=signal(244);
 const paneWidth=()=>pane()||windowSize().width,narrow=()=>paneWidth()<=520,touch=()=>p.navigation.touch()||paneWidth()<=600,height=()=>touch()?44:32;
 const inlineHistory=()=>!p.drawer&&pane()>680,showSidebar=()=>inlineHistory()&&sidebar();
 let firstHistory:ViewRef,expandHistory:ViewRef,historyTrigger:ViewRef;
 const modelScope:Parameters<typeof ModelPicker>[0]["scope"]={locale:()=>p.locale,get seed(){return {mobile:touch()};},appearance:p.navigation.appearance};
 const initialComposerLayout=signal(false);
 const history=signal(false),composing=signal(false),focused=signal(false),refs=signal<Reference[]>([]),error=signal(""),marker=signal<{kind:"ref"|"cmd";scope:string;sessionId:string;token?:InputMarker}|undefined>(undefined);
 const historyData=historyModel(state,()=>p.visible()&&(showSidebar()||history()));
 let historyReady=()=>true;
 let inlineHistoryGuard:((escape?:boolean)=>Promise<boolean>)|undefined,popupHistoryGuard:((escape?:boolean)=>Promise<boolean>)|undefined;
 const allowHistoryLeave=async()=>await (history()?popupHistoryGuard?.():inlineHistoryGuard?.())!==false;
 const reviewChoices=signal<Record<string,ReviewChoice>>({});
 let reviewScope="";
 effect(()=>{
  const scope=p.navigation.identity()+"/"+(state.selected()?.id??"");
  if(scope!==reviewScope){reviewScope=scope;reviewChoices.set({});}
 });
 const query=signal("");
 const markerLayer="assistant-composer-menu";
 let range:InputRange|undefined,lastRange:InputRange|undefined,pastingText=false,ownsMarkerLayer=false;
 const source=signal<typeof sources[number]>("notes"),page=signal<{cursor?:string;indexCursor?:string}>({}),showLatest=signal(false);
 let searchEpoch=0,lastHandoff=0,nearEnd=true,input:InputRef,approval:ViewRef,meterButton:ViewRef,scrollFeed:((index:number)=>void)|undefined,searchTimer:ReturnType<typeof setTimeout>;
 let touchedMessage="",following=0,feedSession="";
 const selectionKeys=signal<string[]>([]);
 cleanup(()=>clearTimeout(searchTimer));
 p.guard?.(async()=>await allowHistoryLeave()&&await state.leave(),()=>!history()&&!composing()&&historyReady()&&state.canLeave());
 const focus=(offset?:number)=>requestAnimationFrame(()=>{input?.focus();if(offset!==undefined)input?.setSelection(offset,offset);});
 function clearMarker(){marker.set(undefined);searchEpoch++;refs.set([]);query.set("");page.set({});}
 function closeMarker(){clearMarker();if(ownsMarkerLayer&&layers.top()?.key===markerLayer)return layers.dismiss("programmatic");}
 function openMarker(kind:"ref"|"cmd",token?:InputMarker){
  const closed=closeMarker(),selected={kind,scope:p.navigation.identity(),sessionId:state.draft().sessionId,token};
  marker.set(selected);
  void Promise.resolve(closed).then(async()=>{
   const anchor=await input?.measure();
   if(!anchor||marker()!==selected||!p.visible()||layerOpen(markerLayer)){if(marker()===selected)clearMarker();return;}
   let searchField:ViewRef,firstCommand:ViewRef;
   const label=t(kind==="ref"?"searchReferences":"searchCommands");
   ownsMarkerLayer=true;
   presentLayer({key:markerLayer,kind:"popover",placement:"anchor",anchor:{...anchor.pagePosition,...anchor.bounds.size},titlebar:shellTitlebar(),keyboard:true,
    beforeClose:()=>{ownsMarkerLayer=false;if(marker()===selected)clearMarker();return true;},
    initialFocus:()=>((kind==="cmd"&&!touch()?firstCommand:undefined)??searchField)?.focus(),
    returnFocus:()=>{if(selected.scope===p.navigation.identity()&&selected.sessionId===state.draft().sessionId&&p.visible())input?.focus();},
    content:()=><View role="dialog" accessibilityLabel={label} style={{width:Math.min(330,windowSize().width-24),maxHeight:240,gap:4,padding:8,borderRadius:10,borderWidth:1,borderColor:theme()["popover-border"],backgroundColor:theme()["popover-bg"]}}>
     {kind==="ref"&&<View class="flex-row" style={{gap:3,flexWrap:"wrap"}}>{sources.map((key,index)=><Button height={height()} variant="ghost" selected={source()===key} label={zh()?["笔记","任务","日记","灵感胶囊"][index]:["Notes","Tasks","Journal","Capsules"][index]} fontSize={13} press={()=>{source.set(key);refs.set([]);search();}}/>)}</View>}
     <AgentInput scope={modelScope} inline search label={label} placeholder={label} bind={node=>searchField=node} value={query()} set={value=>{query.set(value);if(kind==="ref")search();}}/>
     <Scroll style={{flexShrink:1}}>
      {kind==="ref"?<>
       {refs().map(item=><Button alignStart variant="ghost" height={height()} label={item.title} press={()=>reference(item)}/>)}
       {(page().cursor||page().indexCursor)&&<Button variant="ghost" height={height()} label={t("moreReferences")} press={()=>search(true)}/>}
       {!refs().length&&!page().cursor&&!page().indexCursor&&<Text style={{fontSize:13,color:theme()["text-secondary"]}}>{t("noMatchingReferences")}</Text>}
      </>:<>
       {prompts().map(([title,prompt],index)=><Button alignStart variant="ghost" height={height()} label={t(title)} bind={node=>{if(!index)firstCommand=node;}} press={()=>applyMarker(t(prompt))}/>)}
       <Button alignStart variant="ghost" height={height()} label={t("contextCompactCommand",[compactCommand])} press={compactFromMenu}/>
       <Button alignStart variant="ghost" height={height()} disabled={!state.selected()?.messages.length} label={t("commandBranch")} press={()=>{const last=state.selected()?.messages.at(-1);if(last&&applyMarker(""))return state.fork(last.id);}}/>
      </>}
     </Scroll>
    </View>});
   if(kind==="ref")search();
  });
 }
 const composerScope=computed(()=>JSON.stringify([state.selected()?.id,state.loading(),p.navigation.identity(),p.visible()]));
 effect(()=>{composerScope();untracked(()=>{closeMarker();range=undefined;lastRange=undefined;});});
 const choice=state.choice;
 async function openReference(item:Reference,returnFocus?:()=>void){if(await state.leave())await p.navigation.openReference(item,returnFocus);}
 const historyLayer="assistant-conversation-history";
 async function toggleHistory(){
  await closeMarker();
  if(history()){await layers.dismiss("programmatic");return;}
  const anchor=await historyTrigger?.measure();if(!anchor||!p.visible()||layerOpen(historyLayer))return;
  history.set(true);
  let first:ViewRef;
  presentLayer({key:historyLayer,kind:"popover",placement:"anchor",anchor:{...anchor.pagePosition,...anchor.bounds.size},titlebar:shellTitlebar(),keyboard:true,
   initialFocus:()=>first?.focus(),returnFocus:()=>{if(p.visible())historyTrigger?.focus();},beforeClose:async reason=>{if(state.busy()||await popupHistoryGuard?.(reason==="escape")===false)return false;popupHistoryGuard=undefined;history.set(false);return true;},
   content:()=><View role="dialog" accessibilityLabel={t("conversations")} style={{width:Math.min(340,windowSize().width-24),height:Math.min(480+12+2,Math.max(0,windowSize().height-40-keyboardFrame().height)),borderRadius:10,borderWidth:1,borderColor:theme()["popover-border"],backgroundColor:theme()["popover-bg"]}}>
    <History state={state} model={historyData} zh={zh()} height={height()} touch={touch()} active={()=>p.visible()&&history()} writable={p.writable} scope={modelScope}
     close={()=>{nearEnd=true;void layers.dismiss("programmatic");}} start={startConversation} bind={node=>first=node} popup register={guard=>popupHistoryGuard=guard}/>
   </View>});
  void state.list().catch(()=>error.set(t("cannotReadConversation")));
 }
 function search(append=false){
  const selected=marker();if(selected?.kind!=="ref")return;
  const serial=++searchEpoch,key=source();
  clearTimeout(searchTimer);
  searchTimer=setTimeout(()=>void assistant.request<{items:Reference[];nextCursor?:string;nextIndexCursor?:string}>("references.search",{pluginKey:key,query:query(),...(append?page():{})}).then(result=>{
   if(serial!==searchEpoch)return;
   refs.set(append?[...new Map([...refs(),...result.items].map(row=>[row.entityId,row])).values()]:result.items);
   page.set({cursor:result.nextCursor,indexCursor:result.nextIndexCursor});
  },()=>{if(serial===searchEpoch)error.set(t("cannotSearchReferences"));}),140);
 }
 function change(text:string){
  const previous=state.draft().text,pasted=pastingText;
  pastingText=false;
  state.update({text});
  closeMarker();
  if(composing()||state.locked()||pasted)return;
  const token=enteredMarker(previous,text,range);
  if(token)openMarker(token.symbol==="@"?"ref":"cmd",token);
 }
 function currentMarker(){
  const selected=marker();
  if(!selected||composing()||state.locked()||selected.scope!==p.navigation.identity()||selected.sessionId!==state.draft().sessionId)return;
  if(selected.token&&selected.token.text!==state.draft().text)return;
  return selected;
 }
 function applyMarker(prompt:string){
  const selected=currentMarker();
  if(!selected){closeMarker();return false;}
  const current=state.draft().text,remaining=removeMarker(current,selected.token);
  const next=prompt?(remaining.trim()?remaining+"\n\n"+prompt:prompt):remaining;
  state.update({text:next});closeMarker();focus(prompt?next.length:selected.token?.offset);return true;
 }
 function reference(item:Reference){
  if(!currentMarker())return;
  const count=state.draft().references.length;
  if(state.reference(item)&&state.draft().references.length>count)applyMarker("");else closeMarker();
 }
 function submit(){
  if(composing())return;
  const text=state.draft().text;
  if(text.trim()===compactCommand){closeMarker();return openContext({text,remaining:""});}
  if(marker())return;
  return state.send();
 }
 function attachGesture(files:File[],uris:string[]){
  if(composing()||state.locked()||!p.visible())return;
  if(uris.length&&platform.os!=="windows"){error.set(t("addAttachments"));return;}
  if(!files.length&&!uris.length)return;
  error.set("");
  return state.drop(async()=>{
   const items=files.map(regularFile);
   for(const uri of uris)items.push(await nativeFile(uri));
   return items;
  });
 }
 function fileDrop(event:{uris:string[];files:{status:string;file:File|null}[];links?:string[]}){
  if(event.files.some(item=>item.status!=="read"||!item.file)){error.set(t("invalidAttachment"));return;}
  return attachGesture(event.files.map(item=>item.file!),event.files.length||event.links?.length?[]:event.uris);
 }
 function pasteFiles(event:{text:string;files:File[];uris:string[];tooLarge:unknown[]}){
  if(composing()||state.locked()||!p.visible())return;
  closeMarker();
  if(event.tooLarge.length){error.set(t("attachmentLimit"));return;}
  const nativeUris=platform.os==="windows"?event.uris:[];
  if(event.files.length||nativeUris.length)return attachGesture(event.files,nativeUris);
  if(event.text){pastingText=true;input?.insertText(event.text);}
 }
 function badge(){
  const plan=state.plans().filter(row=>row.status==="pending"&&!row.transport).length;
  return plan?String(Math.min(99,plan)):"";
 }
 effect(()=>{
  const request=p.navigation.handoff();
  if(!p.visible()||state.loading()||state.locked()||!request||lastHandoff===request.serial)return;
  untracked(()=>{try{if(state.reference(request.item)){lastHandoff=request.serial;p.navigation.consume(request.serial);focus();}}catch{error.set(t("referenceLimit"));}});
 });
 const pinned=()=>[...selectionKeys(),touchedMessage,shownRun()?.regenerateMessageId??""].filter(Boolean);
 const readPrevious=()=>state.messages("previous",pinned);
 const readNext=()=>state.messages("next",pinned);
 const followLatest=()=>{
  cancelAnimationFrame(following);
  following=requestAnimationFrame(()=>{
   if(nearEnd&&!touchedMessage&&!selectionKeys().length&&p.visible()&&!state.selected()?.after)scrollFeed?.(-1);
  });
 };
 cleanup(()=>cancelAnimationFrame(following));
 async function jumpToLatest(){
  if(state.selected()?.after)await state.messages("latest",pinned);
  if(state.selected()?.after)return;
  nearEnd=true;showLatest.set(false);scrollFeed?.(-1);followLatest();
 }
 effect(()=>{
  const selected=state.selected(),id=selected?.id??"";
  untracked(()=>{
   if(feedSession!==id){feedSession=id;nearEnd=true;showLatest.set(false);touchedMessage="";selectionKeys.set([]);followLatest();}
   else if(!nearEnd||selected?.after)showLatest.set(true);
  });
 });
 if(p.focus){
  let requested=false;
  effect(()=>{
   if(requested||!p.visible()||!initialComposerLayout()||state.locked())return;
   requestAnimationFrame(()=>{
    if(requested||!p.visible()||state.locked()||layers.top()?.key!=="assistant-drawer")return;
    requested=true;
    if(!focused())input?.focus();
   });
  });
 }
 const approvalMode=()=>state.selected()?.approvalMode??"request";
 async function approvalMenu(){
  const frame=await approval.measure();if(!frame||!state.canChangeApproval())return;
  const key="assistant-approval-options";let initial:ViewRef;
  presentLayer({key,kind:"popover",placement:"anchor",anchor:{...frame.pagePosition,...frame.bounds.size},titlebar:shellTitlebar(),keyboard:true,
   returnFocus:()=>approval?.focus(),initialFocus:()=>initial?.focus(),beforeClose:()=>!state.busy(),
   content:()=><View accessibilityLabel={t("approvalMode")} style={{gap:2,width:Math.min(224,windowSize().width-28),padding:6,borderRadius:8,borderWidth:1,borderColor:theme()["popover-border"],backgroundColor:theme()["popover-bg"]}}>
    {modes.map((mode,index)=><View role="button" focusable disabled={state.busy()||!p.writable()} accessibilityLabel={t(approvalTitles[index])} accessibilityHint={t(approvalDetails[index])} accessibilityState={{selected:mode===approvalMode()}} focusVisibleStyle={ring()} ref={node=>{if(mode===approvalMode())initial=node;}}
      onPress={()=>run(async()=>{if(mode!==approvalMode())await state.changeApproval(mode);if(mode===approvalMode()&&layers.top()?.key===key)await layers.dismiss("programmatic");})}
      tooltip={<Tooltip style={{padding:6,borderRadius:6,backgroundColor:theme()["menu-bg"]}}><Text style={{fontSize:12,color:theme().text}}>{t(approvalDetails[index])}</Text></Tooltip>}
      hoverStyle={{backgroundColor:theme()["row-hover-bg"]}} class="flex-row items-center" style={{padding:7,gap:6,minHeight:touch()?44:32,borderRadius:5,backgroundColor:mode===approvalMode()?theme()["row-selected-bg"]:"transparent"}}>
      <View style={{width:14}}>{mode===approvalMode()&&<Icon name="reeflat-check" size={14}/>}</View><ApprovalIcon mode={mode}/>
      <View style={{gap:2,flex:1}}><Text style={{fontSize:13,color:mode===approvalMode()?theme().accent:theme().text}}>{t(approvalTitles[index])}</Text>{p.navigation.touch()&&mode==="full-access"&&<Text style={{fontSize:12,color:theme()["text-muted"]}}>{t(approvalDetails[index])}</Text>}</View>
     </View>)}
   </View>});
 }
 const prompts=()=>promptCommands.filter(([key])=>t(key).toLowerCase().includes(query().toLowerCase()));
 const archived=()=>!!state.selected()?.archived;
 const restoringArchive=signal(false);
 let pendingArchive:{id:string;revision:number}|undefined;
 const empty=()=>!state.loading()&&!state.selected()?.messages.length&&!archived()&&!state.active()&&!state.sending()&&!state.unconfirmed()&&!state.plans().length;
 const configured=()=>!!state.configuration()?.enabled&&!!choice();
 const quick=()=>configured()?"whatWouldYouLikeToPlan":"configureAModelToStartChatting";
 const quickText=(prompt:string)=>{const previous=state.draft().text;return previous?previous+"\n\n"+t(prompt):t(prompt);};
 function prefill(next:string){
  if(composing()||state.locked())return;
  closeMarker();state.update({text:next});focus(next.length);
 }
 const tokenCount=(value:number,short=false)=>contextTokenCount(value,zh(),short);
 const meterLabel=()=>{const usage=state.usage();return usage?t("contextMeterValue",[tokenCount(usage.usedTokens,true),tokenCount(usage.inputWindow,true),Math.round(usage.percent)]):t("contextMeter");};
 const usageRows=()=>{const m=state.usage();if(!m)return [];
  const rows=[["contextSystem",m.systemTokens],["contextTools",m.toolTokens],["contextOlderHistory",m.historyTokens],["contextRecentHistory",m.recentTokens],["contextSummary",m.summaryTokens]] as [string,number][];
  const parts=rows.filter(row=>row[1]>0),adjustment=m.usedTokens-parts.reduce((sum,row)=>sum+row[1],0);
  if(m.calibrated&&adjustment)parts.push(["contextCalibrationAdjustment",adjustment]);return parts;
 };
 const hoverContext=signal(false);
 let hoverExit:ReturnType<typeof setTimeout>;
 const contextKey="assistant-context";
 function hideContextHover(){clearTimeout(hoverExit);hoverContext.set(false);}
 function delayContextHide(){clearTimeout(hoverExit);hoverExit=setTimeout(hideContextHover,170);}
 function enterContextHover(){
  if(!p.visible()||layers.top())return;
  clearTimeout(hoverExit);
  if(!hoverContext()){hoverContext.set(true);state.refreshContext();}
 }
 effect(()=>{composerScope();untracked(hideContextHover);});
 cleanup(()=>clearTimeout(hoverExit));
 function contextDetail(command?:{text:string;remaining:string},bind?:(node:ViewRef)=>void,hovering=false){
  return <View accessibilityLabel={t("contextMeter")} testID="assistant-context-detail" onMouseEnter={hovering?()=>clearTimeout(hoverExit):undefined} onMouseLeave={hovering?delayContextHide:undefined} style={{width:Math.min(292,windowSize().width-28),padding:12,gap:8,borderRadius:10,borderWidth:1,borderColor:theme()["popover-border"],backgroundColor:theme()["popover-bg"]}}>
    <Text style={{fontWeight:600,fontSize:14,color:theme().text}}>{t("contextMeter")}</Text>
    {!!state.usage()&&<>
     <Text style={{fontSize:15,color:state.usage()!.percent>=80?theme().warning:theme().text}}>{meterLabel()}</Text>
     <Text style={{fontSize:12,color:theme()["text-muted"]}}>{t(state.usage()!.calibrated?"contextCalibrated":"contextEstimated")}</Text>
     {usageRows().map(([label,tokens])=><View class="flex-row justify-between" style={{gap:5}}>
      <Text style={{fontSize:12,color:theme()["text-secondary"]}}>{t(label)}</Text>
      <Text style={{fontSize:12,color:theme().text}}>{t("contextUsageRowValue",[tokenCount(tokens),Math.round(tokens/Math.max(1,state.usage()!.usedTokens)*100)])}</Text>
     </View>)}
    </>}
    {!configured()&&!state.pendingCompaction()&&<Text role="status" style={{fontSize:12,color:theme()["text-secondary"]}}>{t("contextModelUnavailable")}</Text>}
    {configured()&&!state.usage()&&!state.contextIssue()&&<Text role="status" style={{fontSize:12,color:theme()["text-secondary"]}}>{t("contextMeasuring")}</Text>}
    {!!state.usage()&&!state.usage()?.canCompact&&!state.pendingCompaction()&&!state.busy()&&<Text style={{fontSize:12,color:theme()["text-secondary"]}}>{t("contextNothingToCompact")}</Text>}
    {(state.contextIssue()||state.pendingCompaction()&&!state.busy())&&<Text role="alert" style={{fontSize:12,color:theme().danger}}>{t(state.contextIssue()||"contextCompactionUnconfirmed")}</Text>}
    <View class="flex-row justify-end" style={{gap:4,flexWrap:"wrap"}}>
     {state.contextIssue()==="contextReadFailed"&&<Button height={height()} fontSize={12} variant="text" label={t("contextRetry")} press={state.refreshContext}/>}
     {state.pendingCompaction()?<>
      <Button bind={bind} variant="text" height={height()} fontSize={12} label={t("checkStatus")} disabled={state.busy()||state.active()||!p.writable()} press={()=>state.checkCompaction()}/>
      <Button variant="ghost" height={height()} fontSize={12} label={t("contextRetryCompaction")} disabled={state.busy()||state.active()||!p.writable()} press={()=>state.checkCompaction(true)}/>
     </>:<Button bind={bind} variant="ghost" height={height()} fontSize={12} label={t(state.busy()?"contextCompacting":"contextCompactNow")} disabled={!state.canCompact()} press={()=>state.compact(command)}/>}
    </View>
   </View>;
 }
 async function openContext(command?:{text:string;remaining:string}){
  hideContextHover();
  const scope=p.navigation.identity(),session=state.selected()?.id,text=state.draft().text,selection=range??lastRange;
  if(layerOpen(contextKey)||!p.visible())return;
  const opener=command?input:meterButton;
  const frame=await (meterButton??opener)?.measure();
  if(scope!==p.navigation.identity()||session!==state.selected()?.id||!p.visible())return;
  let action:ViewRef;
  presentLayer({key:contextKey,kind:"popover",placement:frame?"anchor":"center",anchor:frame?{...frame.pagePosition,...frame.bounds.size}:undefined,titlebar:shellTitlebar(),keyboard:true,
   beforeClose:()=>!state.busy(),initialFocus:()=>action?.focus(),returnFocus:()=>requestAnimationFrame(()=>{
    if(scope!==p.navigation.identity()||session!==state.selected()?.id||!p.visible())return;
    (command?input:meterButton)?.focus();
    if(command&&selection&&state.draft().text===text)input?.setSelection(selection.start,selection.end);
   }),content:()=>contextDetail(command,node=>action=node)});
  if(command&&state.canCompact())await state.compact(command);
  else state.refreshContext();
 }
 async function compactFromMenu(){
  const active=currentMarker();
  if(!active)return;
  const text=state.draft().text;await closeMarker();
  if(p.visible()&&state.draft().text===text&&state.draft().sessionId===active.sessionId)return openContext({text,remaining:removeMarker(text,active.token)});
 }
 function contextButton(){
  return <><View role="button" focusable accessibilityLabel={meterLabel()} testID="assistant-context-meter" ref={node=>meterButton=node} onMouseEnter={enterContextHover} onMouseLeave={delayContextHide} onPress={()=>run(()=>openContext())} focusVisibleStyle={ring()} class="items-center justify-center" style={{width:height(),height:height(),borderRadius:6}}>
   <Canvas style={{width:18,height:18,pointerEvents:"none"}} draw={context=>{
    const ratio=Math.max(0,Math.min(100,state.usage()?.percent??0))/100;
    context.clearRect(0,0,18,18);
    context.lineWidth=2;context.lineCap="round";context.strokeStyle=theme()["border-strong"];
    context.beginPath();context.arc(9,9,6.5,0,2*Math.PI);context.stroke();
    if(ratio){context.strokeStyle=ratio>=.8?theme().warning:theme().accent;context.beginPath();context.arc(9,9,6.5,-Math.PI/2,-Math.PI/2+ratio*2*Math.PI);context.stroke();}
   }}/>
  </View>{hoverContext()&&<Overlay anchor={meterButton} align="end" placement="bottom" offset={4} margin={8} onCancel={hideContextHover}>{contextDetail(undefined,undefined,true)}</Overlay>}</>;
 }
 function removeComposerChip(changes:{attachments?:ChatAttachment[];references?:Reference[]}){
  if(state.locked())return;
  const value=state.draft(),selection=range??lastRange;
  state.update(changes);
  if(selection)requestAnimationFrame(()=>{const current=state.draft();if(current.sessionId===value.sessionId&&current.text===value.text)input?.setSelection(selection.start,selection.end);});
 }
 function submitButton(){
  const stopping=state.canStop(),label=t(stopping?"stop":"send");
  const disabled=stopping?!p.writable()||state.busy()||state.stopping():!state.canRespond()||!choice()||(!state.draft().text.trim()&&!state.draft().attachments?.length&&!state.draft().references.length);
  const color=disabled?theme()["button-disabled-text"]:stopping?theme().text:theme()["button-primary-text"];
  return <View role="button" focusable disabled={disabled} accessibilityLabel={label} testID={label} onPress={()=>run(stopping?state.cancel:submit)} focusVisibleStyle={ring()} class="items-center justify-center" style={{width:height(),height:height(),borderRadius:height()/2}}>
   <View class="items-center justify-center" style={{width:32,height:32,borderRadius:16,backgroundColor:disabled?theme()["button-disabled-bg"]:stopping?theme()["row-selected-bg"]:theme()["button-primary-bg"]}}>
    {stopping?<View style={{width:8,height:8,borderRadius:1,backgroundColor:color}}/>:<Icon name="reeflat-parent-folder" size={16} color={color}/>}
   </View>
  </View>;
 }
 const shownRun=()=>{
  const snapshot=state.run();
  if(!snapshot||!state.active()&&snapshot.state!=="interrupted")return;
  if(snapshot.state==="awaiting-confirmation"&&!snapshot.regenerateMessageId&&state.selected()?.messages.some(row=>row.role==="assistant"&&row.runId===snapshot.runId))return;
  return snapshot;
 };
 const traceExpanded=signal<boolean|undefined>(undefined);
 let traceRun="",traceRunning=false;
 effect(()=>{
  const snapshot=shownRun(),id=snapshot?.runId??"",running=snapshot?.state==="running";
  if(traceRun===id&&traceRunning===running)return;
  traceRun=id;traceRunning=running;traceExpanded.set(undefined);
 });
 const approvalLayout=computed(()=>approvalPlacement(state.selected()?.messages??[],state.plans(),state.selected()?.id));
 const runAt=(message:Message)=>{
  const snapshot=shownRun();
  if(!snapshot)return false;
  if(snapshot.regenerateMessageId)return snapshot.regenerateMessageId===message.id;
  if(approvalLayout().unresolved.has(snapshot.runId))return approvalLayout().anchors.get(snapshot.runId)===message.id;
  return message.role==="assistant"&&snapshot.runId===message.runId;
 };
 const progress=()=><View testID="assistant-live-reply" style={{gap:4,minWidth:0}}>
  <Execution rows={shownRun()?.steps} references={shownRun()?.references} zh={zh()} open={openReference} height={height()} running={shownRun()?.state==="running"} visible={p.visible()} started={shownRun()?.startedAtMs} duration={shownRun()?.durationMs} expanded={traceExpanded} toggle={traceExpanded.set}/>
  {!!shownRun()?.text&&<Preview source={shownRun()!.text}/>}
  {shownRun()?.state==="awaiting-confirmation"&&!!shownRun()?.modelLabel&&<Text testID="assistant-reply-model" style={{fontSize:12,color:theme()["text-muted"]}}>{shownRun()!.modelLabel}</Text>}
 </View>;
 function review(plan:Confirmation){
  return <Review plan={plan} state={state} zh={zh()} narrow={narrow()} height={height()} open={openReference}
   choice={()=>reviewChoices()[plan.id]} change={next=>reviewChoices.set({...reviewChoices(),[plan.id]:{...reviewChoices()[plan.id],...next}})}/>;
 }
 async function openBranch(messageId:string){
  if(await state.fork(messageId)){historyData.archive.set(false);nearEnd=true;showLatest.set(false);focus();}
 }
 async function restoreArchive(){
  const session=state.selected();
  if(!session?.archived||restoringArchive()||state.busy()||state.loading()||state.active()||!p.writable())return;
  restoringArchive.set(true);error.set("");
  try{
   const pending=pendingArchive;
   await state.changeSession(session,{archived:false},pending?.id===session.id&&pending.revision===session.revision);
   pendingArchive=undefined;
   if(p.visible()&&state.selected()?.id===session.id){
    historyData.archive.set(false);focus();
   }
  }catch(reason){
   if(reason instanceof Error&&reason.message==="plugin_outcome_unknown")pendingArchive={id:session.id,revision:session.revision};
   if(p.visible()&&state.selected()?.id===session.id)error.set(t("cannotUpdateConversation"));
  }finally{restoringArchive.set(false);}
 }
 async function startConversation(){
  if(await allowHistoryLeave()&&await state.begin()){historyData.archive.set(false);if(history()&&layers.top()?.key===historyLayer)await layers.dismiss("programmatic");nearEnd=true;focus();}
 }
 async function toggleSidebar(open:boolean){
  if(!open&&!await allowHistoryLeave())return;
  closeMarker();sidebar.set(open);
  requestAnimationFrame(()=>(open?firstHistory:expandHistory)?.focus());
 }
 return <View class="flex-1 flex-row" testID="assistant-chat" onLayout={event=>pane.set(event.bounds.size.width)} style={{backgroundColor:theme().surface,minWidth:0}}>
  {inlineHistory()&&<View style={{display:showSidebar()?"flex":"none",width:sidebarWidth(),borderRightWidth:1,borderColor:theme()["border-soft"]}}>
   <History state={state} model={historyData} zh={zh()} height={height()} touch={touch()} active={()=>p.visible()&&showSidebar()} writable={p.writable} scope={modelScope}
    close={()=>{nearEnd=true;focus();}} start={startConversation} bind={node=>firstHistory=node} collapse={()=>toggleSidebar(false)} register={(guard,ready)=>{inlineHistoryGuard=guard;historyReady=ready;}}/>
   <View class="absolute" style={{right:-4,top:0,bottom:0}}><SidebarSeparator name={t("resizeConversations")} width={sidebarWidth()} container={paneWidth()} min={200} max={360} onResize={sidebarWidth.set} onCommit={sidebarWidth.set}/></View>
  </View>}
  <View class="flex-1" style={{minWidth:0}}>
  <View class="flex-row items-center" style={{gap:3,height:touch()?60:49,paddingHorizontal:12,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
   {inlineHistory()&&!sidebar()&&<Button variant="icon" height={height()} width={height()} label={t("expandConversations")} icon="reeflat-sidebar-expand" bind={node=>expandHistory=node} press={()=>toggleSidebar(true)}/>}
   <Text style={{flex:1,minWidth:30,fontWeight:600,fontSize:14,color:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{state.selected()?.title||(showSidebar()?"":zh()?"AI 助理":"AI assistant")}</Text>
   {!showSidebar()&&<>
   <Button variant="icon" height={height()} width={height()} label={t("newConversation")} icon="reeflat-add" disabled={state.loading()||state.busy()} press={startConversation}/>
   <View><Button variant="icon" height={height()} width={height()} label={t("switchConversation")} icon="reeflat-messages" selected={history()} bind={node=>historyTrigger=node} press={toggleHistory}/>
    {!!badge()&&<Text class="absolute" style={{right:0,top:0,fontSize:10,color:theme().danger,pointerEvents:"none"}}>{badge()}</Text>}
   </View></>}
   {!!p.navigation.openPanel&&<Button variant="icon" height={height()} width={height()} label={t("openInAPanel")} icon="reeflat-component" press={async()=>{if(await state.leave())await p.navigation.openPanel?.();}}/>}
   <Button variant="icon" height={height()} width={height()} label={zh()?"助理设置":"Assistant settings"} icon="reeflat-settings" press={async()=>{if(await state.leave())p.navigation.openSettings();}}/>
  </View>
  <View class="flex-1" selectable onSelectionChange={event=>selectionKeys.set(event.text||event.dragging?[event.anchor?.key??"",event.focus?.key??""]:[])} style={{minHeight:0}}>
   <StreamList testID="assistant-feed" rows={state.selected()?.messages??[]} identify={message=>message.id} bind={move=>scrollFeed=move}
    followThreshold={selectionKeys().length||state.selected()?.after?0:99}
    enabled={p.visible()} estimatedItemSize={108} onStart={readPrevious} onEnd={readNext}
    onPosition={(height,viewport,top)=>{nearEnd=!state.selected()?.after&&atLatest(height,viewport,top);showLatest.set(!nearEnd);}}
    header={()=><View style={{alignSelf:"center",width:"100%",maxWidth:720,paddingHorizontal:touch()?12:16,paddingTop:10,gap:12}}>
     {state.loading()&&<Text role="status" style={{color:theme()["text-secondary"]}}>{zh()?"正在打开助理":"Opening assistant"}</Text>}
      {!!state.selected()?.before&&<Button variant="text" height={height()} label={t("loadEarlierMessages")} disabled={state.busy()} press={readPrevious}/>}
     {approvalLayout().earlier.map(review)}
    </View>}
    render={(message,index)=><View onTouchStart={()=>touchedMessage=message.id} onTouchEnd={()=>touchedMessage=""} onTouchCancel={()=>touchedMessage=""}
      style={{alignSelf:"center",width:"100%",maxWidth:720,paddingHorizontal:touch()?12:16,paddingVertical:10,gap:3}}>
      {state.selected()?.contextMarkers?.filter(row=>row.before===(state.selected()?.before??0)+index).map(row=><ContextMarkerRow marker={row} zh={zh()} height={height()} open={openReference}/>)}
      {(!runAt(message)||message.role==="user"||!shownRun()?.text)&&<Reply message={message} state={state} zh={zh()} height={height()} overlayBranch={!touch()&&paneWidth()>600} open={openReference} branch={()=>void openBranch(message.id)} regenerate={message.role==="assistant"&&configured()&&!archived()&&(!message.runId||!approvalLayout().unresolved.has(message.runId))?()=>void state.regenerate(message.id,(state.selected()?.before??0)+index):undefined}/>}
      {runAt(message)&&progress()}
      {approvalLayout().groups.get(message.id)?.map(review)}
     </View>}
    footer={()=><View style={{alignSelf:"center",width:"100%",maxWidth:720,paddingHorizontal:touch()?12:16,paddingBottom:12,gap:10}}>
     {!!state.selected()?.after&&<Button variant="text" height={height()} label={zh()?"更新的消息":"Newer messages"} press={readNext}/>}
     {!!shownRun()&&!state.selected()?.messages.some(runAt)&&progress()}
     {(state.run()?.state==="interrupted"||state.run()?.state==="failed"||!!state.run()?.error||state.resumable())&&<View style={{gap:5}}>
      {(state.run()?.state==="interrupted"||state.run()?.state==="failed"||!!state.run()?.error)&&<Text role="alert" style={{fontSize:12,color:theme().danger}}>{t(state.run()?.state==="interrupted"?"generationWasInterrupted":runErrorLabels[state.run()?.error??""]??"generationIncomplete")}</Text>}
      {state.resumable()&&!state.unconfirmed()&&<Button variant="text" height={height()} label={t("resumeRun")} disabled={!state.canRespond()} press={state.resume}/>}
     </View>}
     {!!state.run()?.sendRanges?.length&&<View style={{gap:3}}>{state.run()?.sendRanges?.map(row=><Text style={{fontSize:12,color:theme()["text-secondary"]}}>{sendDisclosure(row,zh())}</Text>)}</View>}
    </View>}/>
   {!empty()&&showLatest()&&<View testID="assistant-jump-slot" style={{alignSelf:"center",flexShrink:0}}>
    <Button variant="ghost" height={height()} icon="reeflat-chevron-down" size={14} label={t("jumpToLatest")} press={jumpToLatest}/>
   </View>}
  </View>
   {empty()&&<Text testID="assistant-welcome" style={{fontSize:parseFloat(theme()[paneWidth()<=600?"type-size-title":"type-size-display"]),fontWeight:600,color:theme().text,textAlign:"center",paddingHorizontal:16,marginBottom:12}}>{t(quick())}</Text>}
   {archived()?<View role="status" testID="assistant-archive-status" accessibilityState={{busy:restoringArchive()}} class="flex-row items-center justify-between"
    style={{alignSelf:"center",width:Math.min(720,Math.max(0,paneWidth()-(showSidebar()?sidebarWidth():0)-24)),marginTop:4,marginBottom:12,paddingHorizontal:14,paddingVertical:8,gap:12,flexWrap:"wrap",borderWidth:1,borderColor:theme()["border-soft"],borderRadius:10,backgroundColor:theme()["surface-soft"]}}>
    <View class="flex-row items-center" style={{gap:8}}><Icon name="reeflat-folder-open" size={16} color={theme()["text-secondary"]}/><Text style={{fontSize:14,color:theme()["text-secondary"]}}>{t("conversationIsArchived")}</Text></View>
    <Button variant="ghost" height={height()} label={t("restoreConversation")} icon="reeflat-undo" size={14}
     disabled={restoringArchive()||state.busy()||state.loading()||state.active()||!p.writable()} press={restoreArchive}/>
   </View>:
   <View testID="assistant-composer" onLayout={event=>initialComposerLayout.set(event.bounds.size.width>0&&event.bounds.size.height>0)} onFileDrop={event=>run(()=>fileDrop(event))} style={{margin:12,padding:8,alignSelf:"center",width:Math.min(720,Math.max(0,paneWidth()-(showSidebar()?sidebarWidth():0)-24)),gap:0,borderWidth:1,borderRadius:18,borderColor:focused()?theme()["input-focus-border"]:theme()["border-soft"],boxShadow:theme()["card-shadow"]}}>
    {!!state.draft().attachments?.length&&<View role="group" accessibilityLabel={t("attachments")} class="flex-row" style={{flexWrap:"wrap",gap:4,marginVertical:4,minWidth:0}}>
     {state.draft().attachments!.map(file=><ComposerChip name={file.name} action={t("removeAttachment")} disabled={state.locked()} height={height()} remove={()=>removeComposerChip({attachments:state.draft().attachments!.filter(row=>row.id!==file.id)})}/>)}
    </View>}
    {!!state.draft().attachments?.length&&<Scroll style={{maxHeight:76}}>
     {state.usage()?.sendRanges?.length?state.usage()?.sendRanges?.map(row=><Text style={{fontSize:12,color:theme()["text-secondary"]}}>{sendDisclosure(row,zh())}</Text>):<Text style={{fontSize:12,color:theme()["text-secondary"]}}>{zh()?"原件仅存本机，模型按预算读取预览":"Originals stay local. Model previews follow its budget."}</Text>}
    </Scroll>}
    {!!state.draft().references.length&&<View class="flex-row" style={{flexWrap:"wrap",gap:4,marginVertical:4,minWidth:0}}>
     {state.draft().references.map(item=><ComposerChip name={item.title} action={t("removeReference")} disabled={state.locked()} height={height()} remove={()=>removeComposerChip({references:state.draft().references.filter(row=>row.entityId!==item.entityId||row.pluginKey!==item.pluginKey)})}/>)}
    </View>}
    <Input variant="joined" multiline submitBehavior="submit" pasteBehavior="report" pasteMaxSize={Number.MAX_SAFE_INTEGER} ref={node=>input=node} testID="assistant-input" accessibilityLabel={zh()?"消息":"Message"}
     readonly={state.locked()} value={state.draft().text} placeholder={zh()?"尽管问，@ 引用条目，/ 使用指令":"Ask anything, @ for entries, / for commands"} onChange={event=>change(event.value)}
     onFocus={()=>focused.set(true)} onBlur={()=>{focused.set(false);lastRange=range??lastRange;range=undefined;pastingText=false;}}
     onSelectionChange={event=>{range={start:event.start,end:event.end};lastRange=range;}}
     onCompositionChange={event=>{composing.set(event.composing);if(event.composing)closeMarker();layers.composition(event.composing);}}
     onSubmit={()=>run(submit)} onKeyDown={event=>{pastingText=false;if(event.key==="Escape"&&!event.isComposing&&!composing()&&marker())closeMarker();}}
     onPaste={event=>run(()=>pasteFiles(event))}
     style={{minHeight:52,maxHeight:144,fontSize:14,paddingHorizontal:8,paddingVertical:6,color:theme().text,placeholderColor:theme()["text-secondary"],borderWidth:0}}/>
    <View class="flex-row items-center" style={{gap:3,flexWrap:narrow()?"wrap":"nowrap"}}>
     <Button variant="icon" width={height()} height={height()} icon="reeflat-add" label={t("addAttachments")} disabled={state.locked()} press={()=>state.drop(async()=>{
      const files=await Picker.pickFiles({multiple:true});
      if(files.some(item=>!item.file))throw Error("invalid_attachment");
      return files.map(item=>regularFile(item.file!));
     })}/>
     <View ref={node=>approval=node} role="button" focusable accessibilityLabel={t("approvalMode")+" · "+t(approvalTitles[modes.indexOf(approvalMode())])} disabled={!state.canChangeApproval()} focusVisibleStyle={ring()} onPress={()=>run(approvalMenu)} class="flex-row items-center justify-center" style={{minWidth:height(),height:height(),paddingHorizontal:8,gap:4,borderRadius:6}}>
      <ApprovalIcon mode={approvalMode()}/>{!narrow()&&<Text style={{fontSize:12,color:approvalMode()==="full-access"?theme().warning:theme()["text-secondary"]}}>{t(approvalTitles[modes.indexOf(approvalMode())])}</Text>}
     </View><View class="flex-1"/>
     <ModelPicker scope={modelScope} providers={state.models()} selection={choice()} disabled={state.locked()||state.active()&&state.run()?.state!=="awaiting-confirmation"} onChange={selection=>state.update({selection})} onManage={p.navigation.openSettings} onOpen={()=>void state.configure().catch(()=>{})}/>
     {(configured()||!!state.pendingCompaction())&&contextButton()}
     {submitButton()}
    </View>
   </View>}
   {empty()&&<>
    <View class="flex-row justify-center" testID="assistant-quick-prompts" style={{alignSelf:"center",width:"95%",maxWidth:720,gap:8,flexWrap:"wrap",paddingBottom:8}}>
     {quickPrompts.map(([icon,label,prompt])=><View role="button" focusable accessibilityLabel={t(label)} focusVisibleStyle={ring()} disabled={state.locked()||composing()} onPress={()=>prefill(quickText(prompt))} class="flex-row items-center" style={{height:height(),paddingHorizontal:11,gap:7,borderWidth:1,borderColor:theme()["border-soft"],borderRadius:8,backgroundColor:theme()["surface-soft"]}}><Icon name={icon} size={15} color={theme()["text-secondary"]}/><Text style={{fontSize:14,color:theme()["text-secondary"]}}>{t(label)}</Text></View>)}
    </View>
    {keyboardFrame().height===0&&<View class="flex-1"/>}
   </>}
  {!!(state.problem()||error())&&<View style={{paddingHorizontal:9,paddingBottom:6,flexDirection:"row",alignItems:"center",flexWrap:"wrap",gap:5}}>
   <Text role="alert" style={{fontSize:12,color:theme().danger,flex:1}}>{error()||t(errorLabels[state.problem()]??"cannotOpenAssistant")}</Text>
   {!!state.unconfirmed()&&<Button variant="ghost" height={height()} label={t(state.unconfirmed()?.draft?"checkConversationSend":"checkStatus")} press={state.checkSend}/>}
   {state.failed()&&<Button variant="ghost" height={height()} label={t("checkConversationDraft")} press={()=>state.check()}/>}
   {!!state.conflict()&&<Button variant="ghost" height={height()} label={t("keepThisDraft")} press={()=>state.check(true)}/>}
   {!state.configuration()&&<Button variant="ghost" height={height()} label={zh()?"重试":"Retry"} press={state.retry}/>}
  </View>}
  </View>
 </View>;
}
