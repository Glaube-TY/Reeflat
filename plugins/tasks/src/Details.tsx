import {Text,View,Scroll,signal,effect,untracked,cleanup,type ViewRef} from "nsh";
import {SettingSwitch} from "../../../apps/ui/SettingsControls";
import {Input} from "../../../apps/ui/FormControls";
import {mergeFields} from "../../../sdk/plugin/sync.js";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {translate} from "../i18n/messages.mts";
import {Action,Choice,Field,Caption,Heading,TaskCheck,priorityColor,muted,popup,type TaskContext} from "./Controls";
import type {TaskRow,Reminder,ReminderOwner,taskValues} from "./client";
import {fromLocalInput,toLocalInput,localDay} from "./collections";
import {TaskOrganization} from "./Organization";
import {TaskParent} from "./Parent";
import {TaskBody} from "./Body";

type Form={title:string;start:string;due:string;priority:string;planDay:string;defer:string;someday:string};
const form=(row:TaskRow):Form=>({title:row.title,start:toLocalInput(row.startAt),due:toLocalInput(row.dueAt),priority:row.priorityKey??'',planDay:row.planDay??'',defer:toLocalInput(row.deferUntil),someday:String(row.someday)});
const same=(a:Form,b:Form)=>Object.keys(a).every(key=>a[key as keyof Form]===b[key as keyof Form]);
export function taskError(error:unknown,zh:boolean){
 const code=(error as {code?:string})?.code;
 if(code==='task_order_conflict')return translate(zh, "tasks.theseManualPositionsMatchAssignDistinctPositionsFirst");
 if(code==='invalid_argument')return translate(zh, "tasks.checkTheValuesDateRangeAndTaskHierarchy");
 if(code==='conflict')return translate(zh, "tasks.theTaskHasChangedYourInputIsKept");
 return translate(zh, "tasks.saveUnconfirmedYourInputIsKept");
}

export function taskMoment(local:string,zh:boolean){
 const month=local.slice(5,7),day=local.slice(8,10);
 return (zh?Number(month)+"月"+Number(day)+"日":month+"/"+day)+" "+local.slice(11,16);
}
function reminderTime(row:TaskRow,rule:Pick<Reminder,'anchorKind'|'offsetSecondsBefore'|'enabled'>){
 const anchor=rule.anchorKind==='start'?row.startAt:row.dueAt;
 return row.statusKey==='open'&&rule.enabled&&anchor?new Date(Date.parse(anchor)-rule.offsetSecondsBefore*1000).toISOString():'';
}
type Detail={ctx:TaskContext;row:TaskRow;disabled:boolean};
function Reminders(p:Detail&{series?:boolean}){
 const c=p.ctx,t=c.t,api=c.api,zh=c.locale==="zh",kind=p.series?"series":"task";
 const owner:ReminderOwner={ownerKind:kind,ownerId:p.series?p.row.seriesId!:p.row.taskId};
 const items=signal<Reminder[]>([]),cursor=signal<string|null>(null),busy=signal(false),error=signal(false);
 const label=t(p.series?"seriesReminders":p.row.seriesId?"thisOccurrence":"reminders");
 const offsetLabel=(seconds:number)=>seconds===0?(translate(zh, "tasks.atTime")):seconds>=3600&&seconds%3600===0?(translate(zh, "tasks.hoursBefore", [seconds/3600])):seconds%60===0?(translate(zh, "tasks.minutesBefore", [seconds/60])):(translate(zh, "tasks.secondsBefore", [seconds]));
 let sequence=0;
 async function load(next?:string){
  const turn=++sequence;busy.set(true);
  try{const page=await api.reminders(owner,next);if(turn===sequence){items.set(next?[...items(),...page.items]:page.items);cursor.set(page.nextCursor);error.set(false);}}
  catch{if(turn===sequence)error.set(true);}finally{if(turn===sequence)busy.set(false);}
 }
 effect(()=>{c.version;untracked(()=>void load());});cleanup(()=>sequence++);
 type Rule=Pick<Reminder,"anchorKind"|"offsetSecondsBefore"|"enabled">;
 async function save(item:Reminder|null,rule:Rule|null){
  if(busy()||p.disabled||!await c.before())return;
  busy.set(true);
  try{await c.run(()=>api.saveReminder(owner,item,rule));await load();}catch{error.set(true);}finally{busy.set(false);}
 }
 const suggested=():Rule=>({anchorKind:p.row.dueAt?"due":"start",enabled:true,offsetSecondsBefore:600});
 function collision(rule:Rule,id?:string){
  const warning=signal("");
  effect(()=>{
   const fireAt=reminderTime(p.row,rule);let active=true;
   warning.set("");
   if(fireAt)void api.reminderConflicts(fireAt,id).then(result=>{
    if(active&&result.count){const title=result.items[0]?.title[c.locale];warning.set(translate(zh,"tasks.reminderCollision",[result.count,title?"“"+title+"”":""]));}
   }).catch(()=>{});
   cleanup(()=>active=false);
  });
  return <>{warning()&&<Text style={{color:theme().danger}}>{warning()}</Text>}</>;
 }
 const disabled=()=>busy()||p.disabled;
 const retry=()=>error()&&<><Text role="alert" style={{color:theme().danger}}>{t("reminderSaveOrReadIsUnconfirmed")}</Text>
  <Action ctx={c} label={t(api.uncertain?"checkSave":"reload")} press={async()=>{if(api.uncertain)await api.reconcile();await load();}}/></>;
 function editor(){
  return <><Caption label={label}/>
   {items().map(item=><View style={{gap:4}}><View class="flex-row items-center" style={{gap:4}}>
    <SettingSwitch touch={c.touch} title={t("enableReminder")} checked={item.enabled} disabled={disabled()} change={enabled=>save(item,{...item,enabled})}/>
    <View style={{flex:1}}><Choice ctx={c} label={t("reminderAnchor")} value={item.anchorKind} items={[["start",t("plannedTime")],["due",t("deadline")]]} disabled={disabled()} change={value=>save(item,{...item,anchorKind:value==="start"?"start":"due"})}/></View>
    <View style={{flex:1}}><Choice ctx={c} label={t("reminderOffset")} value={String(item.offsetSecondsBefore)} disabled={disabled()}
     items={[...new Set([0,300,600,1800,3600,86400,item.offsetSecondsBefore])].sort((a,b)=>a-b).map(offset=>[String(offset),offsetLabel(offset)])} change={value=>save(item,{...item,offsetSecondsBefore:Number(value)})}/></View>
    <Action ctx={c} label={t("removeReminder")} only icon="reeflat-delete" disabled={disabled()} press={()=>save(item,null)}/>
   </View>{collision(item,item.reminderId)}</View>)}
   {cursor()&&<Action ctx={c} label={t("moreReminders")} press={()=>load(cursor()!)}/>}
   <Action ctx={c} text={muted()} label={t("addReminder")} icon="reeflat-add" disabled={disabled()||!p.row.startAt&&!p.row.dueAt} press={()=>save(null,suggested())}/>
   {!p.row.startAt&&!p.row.dueAt?<Caption label={t("setAPlannedTimeOrDeadlineToAdd")}/>:!items().length&&collision(suggested())}{retry()}
  </>;
 }
 const first=()=>items().map(item=>reminderTime(p.row,item)).filter(Boolean).sort()[0];
 return <View><Action ctx={c} icon="reeflat-bell" only={!items().length&&!p.row.seriesId} label={first()?translate(zh,"tasks.reminderRegistration",[taskMoment(toLocalInput(first()),zh)]):label+(items().length?" "+items().length+(cursor()?"+":""):"")} press={node=>popup(c,node,label,editor,360,()=>!busy()&&!api.uncertain)}/>{retry()}</View>;
}
function Subtasks(p:Detail){
 const c=p.ctx,t=c.t,items=signal<TaskRow[]>([]),cursor=signal<string|null>(null),count=signal([0,0]),failed=signal(false),adding=signal(false),name=signal(""),expanded=signal(true);
 let turn=0;
 async function load(next?:string){
  const token=++turn;
  try{const [page,done]=await Promise.all([c.api.subtasks(p.row.taskId,next),c.api.subtasks(p.row.taskId,undefined,true)]);
   if(token!==turn)return;
   items.set(next?[...items(),...page.items]:page.items);cursor.set(page.nextCursor);count.set([done.totalCount,page.totalCount]);failed.set(false);
  }catch{failed.set(true);}
 }
 effect(()=>{c.version;p.row.revision;untracked(()=>void load());});
 async function create(){
  if(!name().trim()||p.disabled||!await c.before())return;
  const {taskId,projectId,sectionId}=p.row;
  await c.run(()=>c.api.create(name(),null,{parentId:taskId,projectId,sectionId}));name.set("");adding.set(false);
 }
 return <View style={{borderTopWidth:1,borderColor:theme()["border-soft"],paddingVertical:8}}>
  {!!count()[1]&&<Action ctx={c} label={t("subtasks")+" "+count().join("/")} icon={expanded()?"reeflat-chevron-down":"reeflat-chevron-right"} press={()=>expanded.set(!expanded())}/>}
  {expanded()&&items().map(child=><View class="flex-row items-center"><TaskCheck ctx={c} label={t("completeSubtask")+child.title} checked={child.statusKey==="completed"} priority={child.priorityKey} disabled={p.disabled} press={async()=>{if(await c.before())await c.run(()=>c.api.complete(child));}}/><Action ctx={c} label={child.title} grow press={()=>c.inspect(child)}/></View>)}
  {cursor()&&expanded()&&<Action ctx={c} label={t("loadMore")} press={()=>load(cursor()!)}/>}
  {adding()?<Field ctx={c} label={t("addSubtask")} value={name()} placeholder={t("addSubtaskPressEnter")} bind={node=>requestAnimationFrame(()=>node?.focus())} change={name.set} submit={create}/>:<Action ctx={c} text={muted()} label={t("addSubtask")} icon="reeflat-add" disabled={p.disabled} press={()=>adding.set(true)}/>}
  {failed()&&<Action ctx={c} label={t("subtaskOperationIncomplete")+" "+t("reload")} press={()=>load()}/>}
 </View>;
}
export type TaskTitleRange={taskId:string;title:string;range:{start:number;end:number}};
export function TaskDetails(p:{titleRange:()=>TaskTitleRange|undefined;rememberTitleRange:(value:TaskTitleRange)=>void;ctx:TaskContext;row:TaskRow;bind:(flush:()=>Promise<boolean>)=>void;dirty:(dirty:boolean)=>void;complete:()=>Promise<void>;command:(name:string)=>void;authoritative:boolean}){
 const c=p.ctx,t=c.t,zh=c.locale==="zh",api=c.api,fields=signal(form(p.row)),saving=signal(false),fault=signal<unknown>(undefined);
 let base=p.row,live=true,composing=false,titleFocused=false,bodyDirty=false,bodyFlush=async()=>true,flight:Promise<boolean>|undefined,timer:ReturnType<typeof setTimeout>|undefined;
 const historical=()=>!!p.row.seriesId&&p.row.statusKey!=="open",locked=()=>c.locked||historical()||!!p.row.deletedAt;
 const protect=()=>p.dirty(bodyDirty||!same(fields(),form(base)));
 cleanup(()=>{live=false;clearTimeout(timer);});
 effect(()=>{
  const row=p.row;saving();
  untracked(()=>{
   if(flight||composing||api.uncertain||(!p.authoritative&&row.revision<=base.revision)||row.revision===base.revision&&same(form(row),form(base)))return;
   const merged=mergeFields(form(base),fields(),form(row));
   if(!merged||row.deletedAt&&!same(fields(),form(base))){fault.set({code:"conflict"});return;}
   base=row;fields.set(merged as Form);protect();
  });
 });
 function change(key:keyof Form,value:string){
  fields.set({...fields(),[key]:value});protect();clearTimeout(timer);
  if((fault() as {code?:string})?.code==="invalid_argument")fault.set(undefined);
  if(!composing&&!fault())timer=setTimeout(()=>void flush(),400);
 }
 async function flush():Promise<boolean>{
  clearTimeout(timer);
  if(flight)return await flight&&await flush();
  if(composing)return false;
  if(same(fields(),form(base)))return !api.uncertain;
  if(locked()||fault()||api.uncertain)return false;
  const submitted={...fields()},before=form(base),patch:Partial<ReturnType<typeof taskValues>>={};
  try{if(submitted.title!==before.title)patch.title=submitted.title;if(submitted.priority!==before.priority)patch.priorityKey=submitted.priority||null;if(submitted.start!==before.start)patch.startAt=fromLocalInput(submitted.start);if(submitted.due!==before.due)patch.dueAt=fromLocalInput(submitted.due);if(submitted.planDay!==before.planDay)patch.planDay=submitted.planDay||null;if(submitted.defer!==before.defer)patch.deferUntil=fromLocalInput(submitted.defer);if(submitted.someday!==before.someday)patch.someday=submitted.someday==='true';}catch(failure){fault.set(failure);return false;}
  saving.set(true);
  flight=c.run(()=>api.save(base,patch)).then(saved=>{
   if(live){
    const next=form(saved),current=fields();
    for(const key of Object.keys(current) as (keyof Form)[])if(current[key]!==submitted[key])next[key]=current[key];
    base=saved;fields.set(next);fault.set(undefined);protect();
   }
   return true;
  }).catch(error=>{fault.set(error);return false;});
  try{return await flight;}finally{flight=undefined;saving.set(false);}
 }
 p.bind(async()=>await flush()&&await bodyFlush());
 async function retry(){
  if(api.uncertain)await api.reconcile();
  if((fault() as {code?:string})?.code==="conflict"){base=await api.read(p.row.taskId);fields.set(form(base));protect();}
  fault.set(undefined);await flush();
 }
 const dateField=(key:keyof Form,label:string)=><><Caption label={t(label)}/><Field ctx={c} disabled={locked()} label={t(label)} value={fields()[key]} change={value=>change(key,value)} placeholder={key==="planDay"?"YYYY-MM-DD":"YYYY-MM-DDTHH:mm"}/></>;
 const repeat=()=>p.row.seriesId?"future-rule":"new-series";
 function schedule(close:()=>Promise<boolean>){
  const extra=signal(untracked(()=>!!fields().defer||fields().someday==="true"));
  return <><Heading label={t("datesAndPlanning")}/>{dateField("planDay","planDay")}{dateField("start","plannedTime")}{dateField("due","deadline")}
   <Action ctx={c} label={t("deferAndSomeday")} expanded={extra()} press={()=>extra.set(!extra())}/>
   {extra()&&<>{dateField("defer","deferUntil")}<View class="flex-row items-center justify-between"><Text style={{color:theme().text}}>{t("someday2")}</Text><SettingSwitch touch={c.touch} title={t("someday2")} checked={fields().someday==="true"} disabled={locked()} change={checked=>change("someday",String(checked))}/></View></>}
   <Action ctx={c} label={t(p.row.seriesId?"repeatRule":"setRepeat")} icon="reeflat-repeat" disabled={locked()} press={async()=>{if(await close())p.command(repeat());}}/>
  </>;
 }
 function priorities(){return <><Heading label={t("priority")}/>{["high","medium","low",""].map(value=><Action ctx={c} icon="reeflat-flag" label={t((value||"no")+"Priority")} disabled={locked()} iconColor={priorityColor(value)} radio={fields().priority===value} press={()=>change("priority",value)}/>)}</>;}
 const summary=()=>[fields().planDay===localDay()?t("todayPlan"):fields().planDay,fields().start.replace("T"," "),fields().due?t("due")+taskMoment(fields().due,zh):"",fields().defer,fields().someday==="true"?t("someday"):""].filter(Boolean).join(" · ")||t("schedule");
 const closeFields=()=>{void flush();return true;};
 return <Scroll smoothWheel style={{flex:1}}>
  <View style={{paddingHorizontal:c.compact?12:24,paddingBottom:20,gap:4}}>
   {historical()&&<Caption label={t("thisRecurringOccurrenceHasEndedItsHistoryIs")}/>}
   <View class="flex-row items-center" style={{gap:8}}>
    <TaskCheck ctx={c} label={t(p.row.statusKey==="completed"?"markIncomplete":"completeTask")} checked={p.row.statusKey==="completed"} priority={fields().priority} disabled={locked()} press={p.complete}/>
    <Input variant="borderless" accessibilityLabel={t("taskTitle")} value={fields().title} readonly={locked()} multiline ref={()=>titleFocused=false}
     selectedRange={(()=>{const saved=p.titleRange();return saved?.taskId===p.row.taskId&&saved.title===fields().title?saved.range:undefined;})()}
     onFocus={()=>titleFocused=true} onBlur={()=>{titleFocused=false;void flush();}} onSelectionChange={range=>{if(titleFocused&&!composing&&!locked())p.rememberTitleRange({taskId:p.row.taskId,title:fields().title,range});}}
     onChange={event=>change("title",event.value)} onCompositionChange={e=>{composing=e.composing;if(!composing)change("title",fields().title);}}
     style={{flex:1,minHeight:44,fontWeight:600,fontSize:c.compact?20:24,color:theme().text,backgroundColor:"transparent",borderWidth:0,padding:0}}/>
   </View>
   <TaskOrganization ctx={c} row={p.row} disabled={locked()}/>
   {p.row.parentId&&<TaskParent ctx={c} row={p.row} disabled close={async()=>true}/>}
   <View class="flex-row flex-wrap items-center">
    <Action ctx={c} text={fields().due&&localDay(new Date(p.row.dueAt??0))<=localDay()?theme()["due-color"]:undefined} label={summary()} icon="reeflat-calendar" press={node=>popup(c,node,t("datesAndPlanning"),schedule,380,closeFields)}/>
    <Action ctx={c} only={!fields().priority} label={t(fields().priority||"priority")} iconColor={priorityColor(fields().priority)} icon="reeflat-flag" press={node=>popup(c,node,t("priority"),priorities,260,closeFields)}/>
    {p.row.seriesId&&<Action ctx={c} label={t("repeats")} icon="reeflat-repeat" disabled={locked()} press={()=>p.command("future-rule")}/>}
    <Reminders ctx={c} row={p.row} disabled={locked()}/>{p.row.seriesId&&<Reminders ctx={c} row={p.row} disabled={locked()} series/>}
   </View>
   {!!fault()&&<><Text role="alert" style={{color:theme().danger}}>{taskError(fault(),c.locale==="zh")}</Text><Action ctx={c} label={t(api.uncertain?"checkSave":(fault() as {code?:string}).code==="conflict"?"loadSavedValues":"retrySave")} press={retry}/></>}
   {saving()&&<Caption label={t("saving")}/>}
   <TaskBody ctx={c} id={p.row.taskId} disabled={locked()} bind={value=>bodyFlush=value} dirty={dirty=>{bodyDirty=dirty;protect();}}/>
   <Subtasks ctx={c} row={p.row} disabled={locked()}/>
  </View>
 </Scroll>;
}
