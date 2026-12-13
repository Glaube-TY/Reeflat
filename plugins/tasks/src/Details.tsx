import {mergeFields} from '../../../sdk/plugin/sync.js';
import {translate} from '../i18n/messages.mts';
import {useEffect,useId,useRef,useState,type MutableRefObject,type ReactNode} from 'react';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {useAssistantNavigation} from '../../../sdk/plugin/assistant-react';
import {notify} from '../../../sdk/plugin/ui.js';
import {mobilePressFeedback} from '../../../sdk/plugin/page-react';
import type {MenuAction} from '../../../sdk/plugin/menu-react';
import type {TasksClient,TaskRow,Reminder,ReminderOwner} from './client.ts';
import {isTaskRow,taskValues} from './client.ts';
import {TaskParent} from './Parent';
import {TaskBody} from './Body';
import {TaskOrganization,Subtasks,TaskHistory} from './Organization';
import {fromLocalInput,toLocalInput,localDay,taskDueState} from './collections.ts';

export interface TaskOperations {run<T>(id:string,work:()=>Promise<T>):Promise<T>}
type Form={title:string;start:string;due:string;priority:string;planDay:string;defer:string;someday:string};
const form=(row:TaskRow):Form=>({title:row.title,start:toLocalInput(row.startAt),due:toLocalInput(row.dueAt),priority:row.priorityKey??'',planDay:row.planDay??'',defer:toLocalInput(row.deferUntil),someday:String(row.someday)});
const same=(a:Form,b:Form)=>Object.keys(a).every(key=>a[key as keyof Form]===b[key as keyof Form]);
function dateLabel(value:string,zh:boolean){
 const date=new Date(value.length===10?value+'T00:00:00':value);if(!Number.isFinite(date.valueOf()))return value;
 return new Intl.DateTimeFormat(zh?'zh-CN':'en',{month:'short',day:'numeric',...(value.length===10?{}:{hour:'2-digit',minute:'2-digit',hour12:false})}).format(date);
}
export function TaskDetailsOptions({api,row,operations,zh,compact,disabled,version,beforeChange,onOpen,actions,feedback}:{api:TasksClient;row:TaskRow;operations:TaskOperations;zh:boolean;compact:boolean;disabled:boolean;version:number;beforeChange:()=>Promise<boolean>;onOpen:(row:TaskRow)=>void;actions:MenuAction[];feedback:ReactNode}){
 const assistant=useAssistantNavigation(),actionsDialog=useRef<DialogControl>(null);
 return <DialogTrigger control={actionsDialog} label={translate(zh, "tasks.currentTaskActions")} variant="ghost" size="icon" options={{position:compact?'bottom':'anchor',width:compact?undefined:360}} content={<section className="tasks-options" {...(compact?mobilePressFeedback:undefined)}>
  {feedback}
  <div className="tasks-option-actions">{assistant&&!row.deletedAt&&<button type="button" data-rf-variant="ghost" onClick={()=>{actionsDialog.current?.close();assistant.share({pluginKey:'tasks',entityId:row.taskId,title:row.title.slice(0,80)});}}><Icon name="reeflat-assistant"/><span>{translate(zh, "tasks.shareWithAssistant")}</span></button>}{actions.filter(item=>item.key!=='open').map(item=><button key={item.key} type="button" data-rf-variant="ghost" data-rf-tone={item.group==='danger'?'danger':undefined} disabled={item.disabled} onClick={()=>void item.run?.()}>{item.icon&&<Icon name={item.icon}/>}<span>{item.label}</span></button>)}</div>
  <TaskParent api={api} row={row} operations={operations} zh={zh} disabled={disabled||!!row.deletedAt||!!row.seriesId&&row.statusKey!=='open'} onOpen={onOpen} beforeChange={beforeChange}/>
  <TaskHistory api={api} row={row} operations={operations} zh={zh} disabled={disabled||!!row.deletedAt||!!row.seriesId&&row.statusKey!=='open'} version={version} beforeChange={beforeChange}/>
 </section>}><Icon name="reeflat-more"/></DialogTrigger>;
}
export function taskError(error:unknown,zh:boolean){
 const code=(error as {code?:string})?.code;
 if(code==='task_order_conflict')return translate(zh, "tasks.theseManualPositionsMatchAssignDistinctPositionsFirst");
 if(code==='invalid_argument')return translate(zh, "tasks.checkTheValuesDateRangeAndTaskHierarchy");
 if(code==='conflict')return translate(zh, "tasks.theTaskHasChangedYourInputIsKept");
 return translate(zh, "tasks.saveUnconfirmedYourInputIsKept");
}

function reminderTime(row:TaskRow,rule:Pick<Reminder,'anchorKind'|'offsetSecondsBefore'|'enabled'>){
 const anchor=rule.anchorKind==='start'?row.startAt:row.dueAt;
 return row.statusKey==='open'&&rule.enabled&&anchor?new Date(Date.parse(anchor)-rule.offsetSecondsBefore*1000).toISOString():'';
}
function ReminderCollision({api,fireAt,id,zh}:{api:TasksClient;fireAt:string;id?:string;zh:boolean}){
 const [warning,setWarning]=useState('');
 useEffect(()=>{
  let active=true;
  setWarning('');
  if(fireAt)void api.reminderConflicts(fireAt,id).then(result=>{
   if(active&&result.count){
    const title=result.items[0]?.title[zh?'zh':'en'];
    setWarning(translate(zh,'tasks.reminderCollision',[result.count,title?'“'+title+'”':'']));
   }
  }).catch(()=>{});
  return()=>{active=false;};
 },[api,fireAt,id,zh]);
 return warning?<p data-rf-ui="help">{warning}</p>:null;
}

function Reminders({api,row,operations,zh,compact,disabled,version,kind='task'}:{api:TasksClient;row:TaskRow;operations:TaskOperations;zh:boolean;compact:boolean;disabled:boolean;version:number;kind?:'task'|'series'}){
 const [items,setItems]=useState<Reminder[]>([]),[cursor,setCursor]=useState<string|null>(null),[busy,setBusy]=useState(false),[error,setError]=useState(false);
 const owner:ReminderOwner={ownerKind:kind,ownerId:kind==='series'?row.seriesId!:row.taskId},live=useRef(true),sequence=useRef(0);
 useEffect(()=>{live.current=true;return()=>{live.current=false;sequence.current++;};},[]);
 async function read(append=false){const token=++sequence.current;setBusy(true);try{const page=await api.reminders(owner,append?cursor??undefined:undefined);if(live.current&&token===sequence.current){setItems(old=>append?[...old,...page.items]:page.items);setCursor(page.nextCursor);setError(false);}}catch{if(live.current&&token===sequence.current)setError(true);}finally{if(live.current&&token===sequence.current)setBusy(false);}}
 useEffect(()=>{void read();},[api,owner.ownerId,version]);
 async function save(item:Reminder|null,values:{anchorKind:'start'|'due';offsetSecondsBefore:number;enabled:boolean}|null){
  if(busy||disabled||api.uncertain)return;sequence.current++;setBusy(true);try{await operations.run(row.taskId,()=>api.saveReminder(owner,item,values));if(live.current)await read();}catch{if(live.current)setError(true);}finally{if(live.current)setBusy(false);}
 }
 async function retry(){setBusy(true);try{if(api.uncertain)await api.reconcile();await read();}catch{if(live.current)setError(true);}finally{if(live.current)setBusy(false);}}
 const offsets=[0,300,600,1800,3600,86400];
 const offsetLabel=(seconds:number)=>seconds===0?(translate(zh, "tasks.atTime")):seconds>=3600&&seconds%3600===0?(translate(zh, "tasks.hoursBefore", [seconds/3600])):seconds%60===0?(translate(zh, "tasks.minutesBefore", [seconds/60])):(translate(zh, "tasks.secondsBefore", [seconds]));
 const label=row.seriesId?(kind==='series'?(translate(zh, "tasks.seriesReminders")):(translate(zh, "tasks.thisOccurrence"))):(translate(zh, "tasks.reminders"));
 const first=items.map(item=>reminderTime(row,item)).filter(Boolean).sort()[0];
 const defaultFire=reminderTime(row,{anchorKind:row.dueAt?'due':'start',offsetSecondsBefore:600,enabled:true});
 return <div className="tasks-reminders"><DialogTrigger label={label} variant="ghost" size="sm" options={{position:compact?'bottom':'anchor',width:compact?undefined:360,beforeClose:()=>!busy&&!api.uncertain}} content={()=> <section className="tasks-reminder-editor">
  <h3>{label}</h3><div className="tasks-reminder-items">{items.map(item=><div key={item.reminderId} className="tasks-reminder-row">
   <input type="checkbox" role="switch" aria-label={translate(zh, "tasks.enableReminder")} checked={item.enabled} disabled={disabled||busy} onChange={event=>void save(item,{...item,enabled:event.target.checked})}/>
   <select aria-label={translate(zh, "tasks.reminderAnchor")} value={item.anchorKind} disabled={disabled||busy} onChange={event=>void save(item,{...item,anchorKind:event.target.value as 'start'|'due'})}><option value="start">{translate(zh, "tasks.plannedTime")}</option><option value="due">{translate(zh, "tasks.deadline")}</option></select>
   <select aria-label={translate(zh, "tasks.reminderOffset")} value={item.offsetSecondsBefore} disabled={disabled||busy} onChange={event=>void save(item,{...item,offsetSecondsBefore:Number(event.target.value)})}>{[...new Set([...offsets,item.offsetSecondsBefore])].sort((a,b)=>a-b).map(seconds=><option key={seconds} value={seconds}>{offsetLabel(seconds)}</option>)}</select>
   <button type="button" className="tasks-icon" aria-label={translate(zh, "tasks.removeReminder")} disabled={disabled||busy} onClick={()=>void save(item,null)}><Icon name="reeflat-delete"/></button>
   <ReminderCollision api={api} fireAt={reminderTime(row,item)} id={item.reminderId} zh={zh}/>
  </div>)}</div>
  {cursor&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void read(true)}>{translate(zh, "tasks.moreReminders")}</button>}
  <button type="button" data-rf-variant="text" disabled={disabled||busy||!row.startAt&&!row.dueAt} title={!row.startAt&&!row.dueAt?(translate(zh, "tasks.setAPlannedTimeOrDeadlineFirst")):undefined} onClick={()=>void save(null,{anchorKind:row.dueAt?'due':'start',offsetSecondsBefore:600,enabled:true})}><Icon name="reeflat-add"/>{translate(zh, "tasks.addReminder")}</button>
  {!items.length&&defaultFire&&<ReminderCollision api={api} fireAt={defaultFire} zh={zh}/>}
  {!row.startAt&&!row.dueAt&&<p data-rf-ui="help">{translate(zh, "tasks.setAPlannedTimeOrDeadlineToAdd")}</p>}
  {error&&<p role="alert">{translate(zh, "tasks.reminderSaveOrReadIsUnconfirmed")}<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void retry()}>{api.uncertain?(translate(zh, "tasks.checkSave")):(translate(zh, "tasks.reload"))}</button></p>}
 </section>}><Icon name="reeflat-bell"/>{first?<span>{translate(zh,'tasks.reminderRegistration',[dateLabel(first,zh)])}</span>:items.length>0?<span>{label} {items.length}{cursor?'+':''}</span>:row.seriesId?<span>{label}</span>:null}</DialogTrigger>
 {error&&<p role="alert">{translate(zh, "tasks.reminderSaveOrReadIsUnconfirmed")}<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void retry()}>{api.uncertain?(translate(zh, "tasks.checkSave")):(translate(zh, "tasks.reload"))}</button></p>}
 </div>;

}

export function TaskDetails({syncPolicy='local',compact,api,row,operations,zh,disabled,version,flushRef,onAction,onOpen,onComplete}:{syncPolicy?:'local'|'hub-authoritative';compact:boolean;api:TasksClient;row:TaskRow;operations:TaskOperations;zh:boolean;disabled:boolean;version:number;flushRef:MutableRefObject<()=>Promise<boolean>>;onAction:(operation:string,id:string)=>void;onOpen:(row:TaskRow)=>void;onComplete:()=>void}){
 const priorityGroup=useId();
 const bodyFlush=useRef<()=>Promise<boolean>>(async()=>true),base=useRef(row),draft=useRef(form(row)),flight=useRef<Promise<boolean>|null>(null),composing=useRef(false),live=useRef(true);
 const [fields,setFields]=useState(draft.current),[saving,setSaving]=useState(false),[error,setError]=useState<unknown>(),[revision,setRevision]=useState(0);
 const historical=!!row.seriesId&&row.statusKey!=='open',locked=disabled||historical||!!row.deletedAt;
 const accept=(saved:TaskRow,submitted:Form)=>{const next=form(saved),current=draft.current;for(const key of Object.keys(current) as (keyof Form)[])if(current[key]!==submitted[key])next[key]=current[key];base.current=saved;draft.current=next;setFields(next);setError(undefined);};
 useEffect(()=>{live.current=true;return()=>{live.current=false;};},[]);
 useEffect(()=>{if(syncPolicy==='hub-authoritative'?row.revision===base.current.revision&&same(form(row),form(base.current)):row.revision<=base.current.revision)return;if(flight.current||composing.current||api.uncertain)return;
 const merged=mergeFields(form(base.current),draft.current,form(row));
 if(!merged||row.deletedAt&&!same(draft.current,form(base.current))){setError({code:'conflict'});return;}
 base.current=row;draft.current=merged;setFields(merged);setError(undefined);
 },[row,saving,revision,syncPolicy,api]);
 async function flush():Promise<boolean>{
  if(flight.current){if(!await flight.current)return false;return flush();}
  if(composing.current)return false;if(same(draft.current,form(base.current))){if((error as {code?:string})?.code==='invalid_argument'&&!api.uncertain)setError(undefined);return !api.uncertain;}
  if(locked||api.uncertain||(error as {code?:string})?.code==='conflict')return false;
  const submitted={...draft.current},before=form(base.current),patch:Partial<ReturnType<typeof taskValues>>={};
  try{if(submitted.title!==before.title)patch.title=submitted.title;if(submitted.priority!==before.priority)patch.priorityKey=submitted.priority||null;if(submitted.start!==before.start)patch.startAt=fromLocalInput(submitted.start);if(submitted.due!==before.due)patch.dueAt=fromLocalInput(submitted.due);if(submitted.planDay!==before.planDay)patch.planDay=submitted.planDay||null;if(submitted.defer!==before.defer)patch.deferUntil=fromLocalInput(submitted.defer);if(submitted.someday!==before.someday)patch.someday=submitted.someday==='true';}catch(failure){setError(failure);return false;}
  setSaving(true);const work=(async()=>{try{const saved=await operations.run(row.taskId,()=>api.save(base.current,patch));if(live.current)accept(saved,submitted);return true;}catch(failure){if(live.current)setError(failure);return false;}finally{if(live.current)setSaving(false);}})();
  flight.current=work;try{return await work;}finally{flight.current=null;}
 }
 const flushAll=async()=>await flush()&&await bodyFlush.current();
 // The draft stays in task details when its popup is dismissed.
 const closeFields=()=>{if(!flight.current&&!error&&!api.uncertain)void flush();return true;};
 flushRef.current=flushAll;
 useEffect(()=>{if(same(fields,form(base.current))){if((error as {code?:string})?.code==='invalid_argument'&&!api.uncertain)setError(undefined);return;}if(locked||api.uncertain||error)return;const timer=setTimeout(()=>void flush(),400);return()=>clearTimeout(timer);},[fields,revision,locked,error]);
 const change=(key:keyof Form,value:string)=>{draft.current={...draft.current,[key]:value};setFields(draft.current);if((error as {code?:string})?.code!=='conflict'&&!api.uncertain)setError(undefined);};
 async function check(){setSaving(true);try{if(api.uncertain){const saved=await operations.run(row.taskId,()=>api.reconcile());if(isTaskRow(saved)&&saved.taskId===row.taskId)accept(saved,form(saved));else setError(undefined);}else{const saved=await api.read(row.taskId);base.current=saved;draft.current=form(saved);setFields(draft.current);setError(undefined);}setRevision(value=>value+1);}catch(failure){setError(failure);}finally{setSaving(false);}}
 const action=async(operation:string)=>{if(await flushAll())onAction(operation,base.current.taskId);};
 useEffect(()=>{if(error)notify(taskError(error,zh),{tone:'error',duration:4500,key:'task-save-'+row.taskId});},[error,row.taskId,zh]);
 const conflict=(error as {code?:string})?.code==='conflict';
 const saveFeedback=!!error&&<div className="tasks-save-state" role="status">
  {api.uncertain?(translate(zh, "tasks.saveUnconfirmed")):(translate(zh, "tasks.unsaved"))}
  <button type="button" data-rf-variant="text" disabled={saving||disabled} onClick={()=>void(api.uncertain||conflict?check():flush())}>
   {api.uncertain?(translate(zh, "tasks.checkSave")):conflict?(translate(zh, "tasks.loadSavedValues")):(translate(zh, "tasks.retrySave"))}
  </button>
 </div>;
 const priorityLabel=({low:translate(zh, "tasks.low"),medium:translate(zh, "tasks.medium"),high:translate(zh, "tasks.high")} as Record<string,string>)[fields.priority]??fields.priority;
 const scheduled=fields.planDay||fields.start||fields.due||fields.defer||fields.someday==='true';
 return <article className="tasks-details" aria-label={translate(zh, "tasks.taskDetails")}>
  {historical&&<p className="tasks-muted">{translate(zh, "tasks.thisRecurringOccurrenceHasEndedItsHistoryIs")}</p>}
  <div className="tasks-detail-title-row"><label className="tasks-check-target"><input type="checkbox" className="tasks-check" data-rf-priority={fields.priority||'none'} aria-label={row.statusKey==='completed'?(translate(zh, "tasks.markIncomplete")):(translate(zh, "tasks.completeTask"))} checked={row.statusKey==='completed'} disabled={locked||saving||!['open','completed'].includes(row.statusKey)} onChange={onComplete}/></label><div className="tasks-detail-title-field" data-title={fields.title}><textarea className="tasks-detail-title" rows={1} enterKeyHint="done" aria-label={translate(zh, "tasks.taskTitle")} value={fields.title} disabled={locked}
   onChange={event=>change('title',event.target.value.replace(/\r\n?|\n/g,' '))}
   onCompositionStart={()=>{composing.current=true;}}
   onCompositionEnd={()=>{composing.current=false;setRevision(value=>value+1);}}
   onKeyDown={event=>{
    if(event.key!=='Enter'||composing.current||event.nativeEvent.isComposing)return;
    event.preventDefault();
    event.currentTarget.blur();
   }}
   onBlur={()=>void flush()}/></div></div>
  <TaskOrganization compact={compact} api={api} row={row} operations={operations} zh={zh} disabled={locked} version={version} beforeChange={flushAll}/>
  {row.parentId&&<TaskParent api={api} row={row} operations={operations} zh={zh} disabled onOpen={onOpen} beforeChange={flushAll}/>}
  <div className="tasks-detail-summary">
   <DialogTrigger label={translate(zh, "tasks.datesAndPlanning")} variant="ghost" size="sm" options={{position:compact?'bottom':'anchor',width:compact?undefined:380,beforeClose:closeFields}} content={<section className="tasks-schedule-editor">
    <h3>{translate(zh, "tasks.datesAndPlanning")}</h3>
    <label>{translate(zh, "tasks.planDay")}<input type="date" aria-label={translate(zh, "tasks.planDay")} value={fields.planDay} disabled={locked} onChange={e=>change('planDay',e.target.value)} onBlur={()=>void flush()}/></label>
    <label>{translate(zh, "tasks.plannedTime")}<input type="datetime-local" aria-label={translate(zh, "tasks.plannedTime")} value={fields.start} disabled={locked} onChange={event=>change('start',event.target.value)} onBlur={()=>void flush()}/></label>
    <label>{translate(zh, "tasks.deadline")}<input type="datetime-local" aria-label={translate(zh, "tasks.deadline")} value={fields.due} disabled={locked} onChange={event=>change('due',event.target.value)} onBlur={()=>void flush()}/></label>
    <details><summary><Icon name="reeflat-chevron-right" size={14}/>{translate(zh, "tasks.deferAndSomeday")}</summary><label>{translate(zh, "tasks.deferUntil")}<input type="datetime-local" aria-label={translate(zh, "tasks.deferUntil")} value={fields.defer} disabled={locked} onChange={e=>change('defer',e.target.value)} onBlur={()=>void flush()}/></label><label><input type="checkbox" checked={fields.someday==='true'} disabled={locked} onChange={e=>change('someday',String(e.target.checked))}/>{translate(zh, "tasks.someday2")}</label></details>
    <button type="button" data-rf-variant="text" disabled={locked||saving} onClick={()=>void action(row.seriesId?'future-rule':'new-series')}><Icon name="reeflat-repeat"/>{row.seriesId?(translate(zh, "tasks.repeatRule")):(translate(zh, "tasks.setRepeat"))}</button>
    {!!error&&<p role="alert">{taskError(error,zh)}<button type="button" data-rf-variant="text" disabled={saving||disabled} onClick={()=>void check()}>{api.uncertain?(translate(zh, "tasks.checkSave")):(translate(zh, "tasks.reloadSavedValues"))}</button></p>}
   </section>}><Icon name="reeflat-calendar"/>{!scheduled?<span>{translate(zh, "tasks.schedule")}</span>:<span className="tasks-schedule-values">{fields.planDay&&<span>{fields.planDay===localDay()?(translate(zh, "tasks.todayPlan")):(translate(zh, "tasks.plan"))+dateLabel(fields.planDay,zh)}</span>}{fields.start&&<span>{translate(zh, "tasks.planned")}{dateLabel(fields.start,zh)}</span>}{fields.due&&<span data-rf-due={taskDueState(fields.due,row.statusKey)}>{translate(zh, "tasks.due")}{dateLabel(fields.due,zh)}</span>}{fields.defer&&<span>{translate(zh, "tasks.deferredUntil")}{dateLabel(fields.defer,zh)}</span>}{fields.someday==='true'&&<span>{translate(zh, "tasks.someday")}</span>}</span>}</DialogTrigger>
   <DialogTrigger label={translate(zh, "tasks.priority")} variant="ghost" size="sm" options={{position:compact?'bottom':'anchor',width:compact?undefined:260,beforeClose:closeFields}} content={<section className="tasks-priority-editor"><div role="radiogroup" aria-label={translate(zh, "tasks.priority")}>{[['high',translate(zh, "tasks.highPriority")],['medium',translate(zh, "tasks.mediumPriority")],['low',translate(zh, "tasks.lowPriority")],['',translate(zh, "tasks.noPriority")],...(!['','low','medium','high'].includes(fields.priority)?[[fields.priority,fields.priority]]:[])].map(([value,label])=><label key={value} data-rf-ui="check-label"><span data-rf-priority={value||'none'}><Icon name="reeflat-flag"/></span><span>{label}</span><input type="radio" name={priorityGroup} value={value} checked={fields.priority===value} disabled={locked} data-rf-priority={value||'none'} onChange={()=>change('priority',value)}/></label>)}</div>{!!error&&<p role="alert">{taskError(error,zh)}<button type="button" data-rf-variant="text" disabled={saving||disabled} onClick={()=>void check()}>{api.uncertain?(translate(zh, "tasks.checkSave")):(translate(zh, "tasks.reloadSavedValues"))}</button></p>}</section>}><span className="tasks-priority" data-rf-priority={fields.priority||'none'} data-priority={fields.priority}><Icon name="reeflat-flag"/>{priorityLabel&&<span data-rf-part="priority-label">{priorityLabel}</span>}</span></DialogTrigger>
   {row.seriesId&&<button type="button" data-rf-variant="ghost" data-rf-size="sm" disabled={locked||saving} onClick={()=>void action('future-rule')}><Icon name="reeflat-repeat"/>{translate(zh, "tasks.repeats")}</button>}
   <Reminders compact={compact} api={api} row={row} operations={operations} zh={zh} disabled={locked||saving} version={version+revision}/>
   {row.seriesId&&<Reminders compact={compact} api={api} row={row} kind="series" operations={operations} zh={zh} disabled={locked||saving} version={version+revision}/>}
  </div>
  {saveFeedback}
  {saving&&<p className="tasks-save-state" role="status">{translate(zh, "tasks.saving")}</p>}
  <TaskBody api={api} taskId={row.taskId} zh={zh} disabled={locked} operations={operations} flushRef={bodyFlush} version={version}/>
  <Subtasks api={api} row={row} operations={operations} zh={zh} disabled={locked} version={version} beforeChange={flushAll} onOpen={onOpen}/>
 </article>;
}
