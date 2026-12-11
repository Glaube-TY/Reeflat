import {useEffect,useLayoutEffect,useRef,useState,type ReactNode} from 'react';
import {Icon} from '../../../sdk/plugin/icons-react';
import {translate} from '../i18n/messages.mts';
import type {AgentLocale,ExecutionStep,Reference} from './types';

export const toolLabels=(zh:boolean):Record<string,string>=>({
 notes_search:translate(zh,'assistant.searchNotes'),
 notes_read:translate(zh,'assistant.readNote'),
 calendar_list_range:translate(zh,'assistant.readCalendar'),
 tasks_query:translate(zh,'assistant.readTasks'),
 tasks_create_plan:translate(zh,'assistant.proposeTasks'),
 journal_list_range:translate(zh,'assistant.readJournal'),
 journal_read:translate(zh,'assistant.readEntry'),
 journal_search:translate(zh,'assistant.searchJournal'),
 journal_create:translate(zh,'assistant.proposeEntry'),
 journal_attach:translate(zh,'assistant.attachToJournal'),
 capsules_list:translate(zh,'assistant.readCapsules'),
 capsules_read:translate(zh,'assistant.readCapsule'),
 capsules_capture:translate(zh,'assistant.proposeCapsule'),
 plugin_catalog_list:translate(zh,'assistant.traceListTools'),
 plugin_catalog_describe:translate(zh,'assistant.traceInspectTool'),
 plugin_catalog_invoke:translate(zh,'assistant.usePlugin'),
});

const scopeLabels={
 item:'assistant.traceScopeItem',
 today:'assistant.traceScopeToday',
 upcoming:'assistant.traceScopeUpcoming',
 unfinished:'assistant.traceScopeUnfinished',
 inbox:'assistant.inbox',
 archived:'assistant.traceScopeArchived',
} as const;

export function executionStepDetails(step:ExecutionStep,zh:boolean){
 const details:string[]=[];
 if(step.operation)details.push(step.operation);
 if(step.inputScope)details.push(translate(zh,scopeLabels[step.inputScope]));
 else if(step.rangeDays===1)details.push(translate(zh,'assistant.traceRangeDay'));
 else if(step.rangeDays)details.push(translate(zh,'assistant.traceRangeDays',[step.rangeDays]));
 else if(step.argumentCount)details.push(translate(zh,'assistant.traceInputCount',[step.argumentCount]));
 if(step.hasCount)details.push(translate(zh,'assistant.traceResultCount',[step.count]));
 if(step.result==='approval-required')details.push(translate(zh,'assistant.actionsToConfirm'));
 if(step.result==='indexing')details.push(translate(zh,'assistant.searchIndexPreparing'));
 if(step.errorCode)details.push(step.errorCode==='tool_timeout'?translate(zh,'assistant.toolTimedOut'):step.errorCode);
 return details;
}

const stepStatusLabels={
 running:'assistant.traceRunning',
 completed:'assistant.completed',
 failed:'assistant.failed',
 partial:'assistant.partiallyCompleted',
 rejected:'assistant.dismissed',
 unknown:'assistant.unconfirmed',
} as const;

export function ExecutionTimeline({steps,locale,running=false,visible=true,startedAtMs,durationMs,renderReferences}:{steps:ExecutionStep[]|undefined;locale:AgentLocale;running?:boolean;visible?:boolean;startedAtMs?:number;durationMs?:number;renderReferences:(items:Reference[])=>ReactNode}){
 const zh=locale==='zh';
 const details=useRef<HTMLDetailsElement>(null);
 const [now,setNow]=useState(Date.now);
 const entries=(steps??[]).filter(step=>step.id&&step.startedAtMs>0);
 const hasEntries=entries.length>0;
 const timed=hasEntries||!!startedAtMs;
 useLayoutEffect(()=>{
  if(details.current)details.current.open=running;
 },[running,hasEntries]);
 useEffect(()=>{
  if(!running||!visible||!timed)return;
  setNow(Date.now());
  const timer=window.setInterval(()=>setNow(Date.now()),150);
  return()=>window.clearInterval(timer);
 },[running,visible,timed]);
 if(!running&&!hasEntries)return null;

 const labels=toolLabels(zh);
 const start=Math.min(...entries.map(step=>step.startedAtMs));
 const elapsed=(step:ExecutionStep)=>step.state==='running'?Math.max(0,now-step.startedAtMs):step.durationMs??0;
 const total=running&&startedAtMs?Math.max(durationMs??0,now-startedAtMs):durationMs??Math.max(0,...entries.map(step=>step.startedAtMs+elapsed(step)-start));
 const reasoning=entries.filter(step=>step.kind==='reasoning');
 const tools=entries.length-reasoning.length;
 const runningReasoning=reasoning.some(step=>step.state==='running');
 const activeTool=entries.some(step=>step.kind==='tool'&&step.state==='running');
 const status=runningReasoning?'assistant.thinking':activeTool?'assistant.usingATool':'assistant.generating';
 const seconds=(duration:number)=>new Intl.NumberFormat(locale,{minimumFractionDigits:1,maximumFractionDigits:1}).format(duration/1000);
 const duration=translate(zh,'assistant.traceDuration',[seconds(total)]);
 const toolCount=tools===1?translate(zh,'assistant.traceToolStep'):translate(zh,'assistant.traceToolSteps',[tools]);
 const summary=[
  reasoning.length?translate(zh,'assistant.thoughtFor',[seconds(reasoning.reduce((sum,step)=>sum+elapsed(step),0))]):'',
  tools?toolCount:'',
  duration,
 ].filter(Boolean).join(' · ');
 const activity=<><span className="assistant-trace-dot" data-running={running} aria-hidden="true"/>
  {running?<><span role="status">{translate(zh,status)}</span>{timed&&<span className="assistant-trace-time">{duration}</span>}</>:<span>{summary}</span>}
 </>;
 if(!hasEntries)return <div className="assistant-trace"><div className="assistant-trace-summary">{activity}</div></div>;

 function stepHeading(step:ExecutionStep){
  const result=step.result;
  const failed=result==='failed'||result==='partial'||result==='rejected'||result==='unknown';
  const statusLabel=stepStatusLabels[failed?result:step.state];
  return <>
   <span className="assistant-trace-step-dot" data-state={failed?'failed':step.state} aria-hidden="true"/>
   <span className="assistant-trace-step-name">{step.kind==='reasoning'?translate(zh,'assistant.reasoningSummary'):labels[step.tool??'']??translate(zh,'assistant.usePlugin')}</span>
   <span className="assistant-trace-step-status">{translate(zh,statusLabel)}</span>
   <span className="assistant-trace-time">{elapsed(step)} ms</span>
  </>;
 }

 return <details ref={details} className="assistant-trace">
  <summary className="assistant-trace-summary">{activity}<Icon name="reeflat-chevron-down" size={14}/></summary>
  <ol className="assistant-trace-steps">
   {entries.map(step=><li key={step.id}>
    <div className="assistant-trace-step">{stepHeading(step)}</div>
    {step.kind==='reasoning'&&step.text&&<p className="assistant-trace-reasoning">{step.text}</p>}
    {step.kind==='tool'&&<div className="assistant-trace-step-context">
     {executionStepDetails(step,zh).map(detail=><span key={detail}>{detail}</span>)}
     {!!step.references?.length&&renderReferences(step.references)}
    </div>}
   </li>)}
  </ol>
 </details>;
}
