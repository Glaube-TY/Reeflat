import type {EntityChange} from '../../../../sdk/plugin/sync.js';
import {translate, type MessageKey} from '../../i18n/messages.mts';
import {useCallback,useEffect,useLayoutEffect,useMemo,useRef,useState,type CSSProperties} from 'react';
import {OperationError,type Invoke,type ViewLifecycle} from '@reeflat/contracts';
import {Icon} from '../../../../sdk/plugin/icons-react.js';
import {notify} from '../../../../sdk/plugin/ui.js';
import {SidebarResizeHandle} from '../../../../sdk/plugin/sidebar-react.js';
import {useContextMenu,type MenuAction} from '../../../../sdk/plugin/menu-react';
import {createTasksClient,isTaskRow,type TaskRow,type TaskPage,type TaskPreferences} from '../client.ts';
import {useOrganizations,organizationId,OrganizationManager} from '../Organization';
import {TaskFiltersButton,type TaskFilters} from '../Filters';
import {BatchTools} from '../Batch';
import {taskTags} from '../validation';
import {localDay,collectionWindow,taskDueState,taskCollections,type TaskCollection,type TaskQuery} from '../collections.ts';
import {TaskDetails,TaskDetailsOptions,taskError,type TaskOperations} from '../Details.tsx';
import {DialogTrigger} from '../../../../sdk/plugin/dialog-react';
import {bindBackNavigation} from '../../../../sdk/plugin/gestures.js';
import {mobilePressFeedback} from '../../../../sdk/plugin/page-react';
import {ListWindow,type ListWindowNavigation} from '../../../../sdk/plugin/list-window';
import '../view.css';

interface Props {syncPolicy?:'local'|'hub-authoritative';invoke:Invoke;locale:'zh'|'en';available:boolean;active?:boolean;readOnly:boolean;contentRevision:number;entityChanges?:readonly EntityChange[];lifecycle:ViewLifecycle}
const taskRowKey=(row:TaskRow)=>row.taskId;
const names:Record<TaskCollection,MessageKey>={inbox:"tasks.inbox",today:"tasks.today",upcoming:"tasks.upcoming",all:"tasks.allTasks",completed:"tasks.completed",plan:"tasks.todayPlan",someday:"tasks.someday",deferred:"tasks.deferred",trash:"tasks.trash2"};
const organizationLabels={"project":"tasks.organization.project", "section":"tasks.organization.section", "tag":"tasks.organization.tag", "saved-view":"tasks.organization.saved-view"} as const;
const organizationManagementLabels={"project":"tasks.manageOrganization.project", "section":"tasks.manageOrganization.section", "tag":"tasks.manageOrganization.tag", "saved-view":"tasks.manageOrganization.saved-view"} as const;
const icons:Record<TaskCollection,string>={inbox:'reeflat-inbox',today:'reeflat-sun',upcoming:'reeflat-calendar',all:'reeflat-tasks',completed:'reeflat-check',plan:'reeflat-square-check',someday:'reeflat-moon',deferred:'reeflat-redo',trash:'reeflat-delete'};
const priorities:Record<string,MessageKey>={low:"tasks.low",medium:"tasks.medium",high:"tasks.high"};
function DateLabel({row,zh}:{row:TaskRow;zh:boolean}){
 const value=row.dueAt??row.startAt;if(!value)return null;
 const date=new Date(value),today=new Date(),tomorrow=new Date(today.getFullYear(),today.getMonth(),today.getDate()+1),language=zh?'zh-CN':'en';
 const day=date.toDateString()===today.toDateString()?(translate(zh, "tasks.today")):date.toDateString()===tomorrow.toDateString()?(translate(zh, "tasks.tomorrow")):new Intl.DateTimeFormat(language,{month:'numeric',day:'numeric'}).format(date);
 const due=taskDueState(row.dueAt,row.statusKey,today);
 const label=(due==='overdue'?(translate(zh, "tasks.overdue")):'')+(row.dueAt?(translate(zh, "tasks.deadline2")):(translate(zh, "tasks.plannedTime2")))+new Intl.DateTimeFormat(language,{dateStyle:'medium',timeStyle:'short'}).format(date);
 return <time className="tasks-date" dateTime={value} title={label} aria-label={label} data-rf-due={due} data-overdue={due==='overdue'||undefined}><span>{row.dueAt?(translate(zh, "tasks.due")):''}{day}</span><span className="tasks-time">{new Intl.DateTimeFormat(language,{hour:'2-digit',minute:'2-digit',hour12:false}).format(date)}</span></time>;
}
export default function TasksView({syncPolicy='local',invoke,locale,available,active=true,readOnly,contentRevision,entityChanges,lifecycle}:Props){
 const api=useMemo(()=>createTasksClient(invoke),[invoke]),zh=locale==='zh',menu=useContextMenu();
 const [collection,setCollection]=useState<TaskCollection>('all'),[search,setSearch]=useState(''),[query,setQuery]=useState(''),[composing,setComposing]=useState(false),[day,setDay]=useState(new Date().toDateString());
 const [page,setPage]=useState<TaskPage>(),[shown,setShown]=useState(''),[reading,setReading]=useState(false),[working,setWorking]=useState<string|null>(null),[error,setError]=useState<unknown>();
 const [selected,setSelected]=useState<TaskRow|null>(null),[title,setTitle]=useState(''),[recent,setRecent]=useState<TaskRow[]>([]),[checking,setChecking]=useState(false);
 const [readFailed,setReadFailed]=useState(false);
 const [minute,setMinute]=useState(()=>Math.floor(Date.now()/60000));
 const [compact,setCompact]=useState(false);
 const [navigation,setNavigation]=useState(false),[filters,setFilters]=useState<TaskFilters>({}),[refresh,setRefresh]=useState(0),[scopeName,setScopeName]=useState(''),[checked,setChecked]=useState(new Set<string>()),[selecting,setSelecting]=useState(false),[group,setGroup]=useState<'none'|'project'|'section'|'priority'|'date'>('none');
 const organizationsReady=active&&available&&!!page;
 const projects=useOrganizations(api,'project',contentRevision+refresh,undefined,organizationsReady),tags=useOrganizations(api,'tag',contentRevision+refresh,undefined,organizationsReady),views=useOrganizations(api,'saved-view',contentRevision+refresh,undefined,organizationsReady),sections=useOrganizations(api,'section',contentRevision+refresh,undefined,organizationsReady);
 const lastChanged=useRef<string|null>(null),rangeStart=useRef<string|null>(null);
 const root=useRef<HTMLElement>(null),scroll=useRef<HTMLDivElement>(null),sentinel=useRef<HTMLDivElement>(null),quick=useRef<HTMLInputElement>(null),titleRef=useRef(''),quickComposing=useRef(false),quickFlight=useRef<Promise<boolean>|null>(null);
 const listNavigation=useRef<ListWindowNavigation>(null);
 const live=useRef(true),busy=useRef(false),reader=useRef(false),deferred=useRef(false),sequence=useRef(0),current=useRef(page),selection=useRef(selected),preferences=useRef<TaskPreferences|null>(null),preferencesFlight=useRef<Promise<unknown>|null>(null),flush=useRef<()=>Promise<boolean>>(async()=>true);
 const window=useMemo(()=>collectionWindow(collection),[collection,day,minute]),request:TaskQuery={collection,query,...window,...filters,...(group!=='none'?{group}:{})},key=JSON.stringify(request);
 const revision=contentRevision+refresh;
 const scope=useRef({request,key,available,active,revision,shown}),lastRead=useRef<{key:string;revision:number}|null>(null);
 scope.current={request,key,available,active,revision,shown};current.current=page;selection.current=selected;titleRef.current=title;
 useLayoutEffect(()=>{
  const node=root.current;if(!node)return;
  const observer=new ResizeObserver(([entry])=>{if(entry.contentRect.width>0)setCompact(entry.contentRect.width<=600);});
  observer.observe(node);return()=>observer.disconnect();
 },[]);
 useEffect(()=>{live.current=true;return()=>{live.current=false;sequence.current++;};},[]);
 useEffect(()=>{
  if(!active||!['today','upcoming'].includes(collection))return;
  const update=()=>setMinute(Math.floor(Date.now()/60000));
  update();
  const timer=setInterval(update,60000);
  return()=>clearInterval(timer);
 },[active,collection]);
 useEffect(()=>{if(composing)return;const timer=setTimeout(()=>setQuery(search.trim()),180);return()=>clearTimeout(timer);},[search,composing]);
 useEffect(()=>{if(!active)return;const now=new Date(),next=new Date(now.getFullYear(),now.getMonth(),now.getDate()+1);const timer=setTimeout(()=>setDay(new Date().toDateString()),next.valueOf()-now.valueOf()+50);const focus=()=>setDay(new Date().toDateString());focus();globalThis.addEventListener('focus',focus);return()=>{clearTimeout(timer);globalThis.removeEventListener('focus',focus);};},[active,day]);
 const load=useCallback(async(append=false,refreshSelection=true,retried=false):Promise<void>=>{
  if(!scope.current.available||!scope.current.active)return;
  if(reader.current||busy.current||api.uncertain){
   if(!append)deferred.current=true;
   return;
  }
  const state=scope.current,before=current.current,cursor=append?before?.nextCursor:null;if(append&&!cursor)return;
  const token=++sequence.current;reader.current=true;setReading(true);
  let readingCursor=!!cursor,retry=false;
  try{
   const next=await api.page({...state.request,...(cursor?{cursor}:{} )});
   const rows=append?[...(before?.items??[]),...next.items]:next.items;
   readingCursor=false;
   if(new Set(rows.map(row=>row.taskId)).size!==rows.length)throw Error('Repeated task page');
   if(token!==sequence.current||!live.current)return;
   const value={...next,items:rows};current.current=value;lastRead.current={key:state.key,revision:state.revision};setPage(value);setShown(state.key);setReadFailed(false);
   const active=selection.current;if(active&&refreshSelection){try{const saved=await api.read(active.taskId,state.request.collection==='trash');if(token===sequence.current&&live.current&&(saved.revision>active.revision||syncPolicy==='hub-authoritative'&&JSON.stringify(saved)!==JSON.stringify(active)))setSelected(saved);}catch(failure){if(syncPolicy==='hub-authoritative'&&failure instanceof OperationError&&failure.code==='not_found'){if(token===sequence.current&&live.current)setSelected(null);}else throw failure;}}
  }catch(failure){if(token===sequence.current&&live.current){
   if(readingCursor&&failure instanceof OperationError&&failure.code==='conflict')retry=!retried;
   else{setReadFailed(true);notify(translate(zh, "tasks.unableToReadTasks"),{tone:'error',duration:4500,key:'tasks-load'});}
  }}
  finally{if(token===sequence.current){
   reader.current=false;
   if(live.current){
    setReading(false);
    const queued=deferred.current;
    if((queued||retry)&&!busy.current&&!api.uncertain){
     deferred.current=false;void load(false,queued||refreshSelection,!queued);
    }
   }
  }}
 },[api,syncPolicy,zh]);
 useEffect(()=>{sequence.current++;reader.current=false;setRecent([]);setChecked(new Set());if(scroll.current)scroll.current.scrollTop=0;},[key]);
 useEffect(()=>{if(available&&active&&(lastRead.current?.key!==key||lastRead.current.revision!==revision))void load();},[key,available,active,revision,load]);
 useEffect(()=>{
  if(!available||!active||!entityChanges?.length)return;
  const id=selection.current?.taskId;
  void load(false,entityChanges.some(change=>change.kind==='query.changed'||change.entityId===id));
 },[available,active,entityChanges,load]);
 useEffect(()=>{if(!available)return;let active=true;void api.preferences().then(value=>{if(active){preferences.current=value;if(taskCollections.includes(value.value.collection as TaskCollection))setCollection(value.value.collection as TaskCollection);}}).catch(failure=>{if(active)setError(failure);});return()=>{active=false;};},[api,available]);
 useEffect(()=>{
  const element=sentinel.current,container=scroll.current;if(!active||reading||!element||!container||!page?.nextCursor||shown!==key)return;
  const observer=new IntersectionObserver(entries=>{if(entries.some(entry=>entry.isIntersecting))void load(true);},{root:container,rootMargin:'80px'});observer.observe(element);return()=>observer.disconnect();
 },[active,page?.nextCursor,reading,selected,key,shown,load]);
 const execute=useCallback(async<T,>(id:string,work:()=>Promise<T>):Promise<T>=>{
  if(busy.current||readOnly||!scope.current.available)throw Error('Task write unavailable');
  busy.current=true;setWorking(id);setError(undefined);sequence.current++;reader.current=false;setReading(false);
  try{const result=await work();
   if(live.current&&isTaskRow(result)){const row=result;lastChanged.current=row.taskId;setPage(previous=>previous?{...previous,items:previous.items.map(old=>old.taskId===row.taskId?row:old)}:previous);setSelected(old=>old?.taskId===row.taskId?(row.deletedAt?null:row):old);if(row.deletedAt&&selection.current?.taskId===row.taskId){selection.current=null;flush.current=async()=>true;}setRecent(old=>row.statusKey==='completed'&&current.current?.items.some(item=>item.taskId===row.taskId)?[row,...old.filter(item=>item.taskId!==row.taskId)]:old.filter(item=>item.taskId!==row.taskId));}
   return result;
  }finally{busy.current=false;if(live.current)setWorking(null);if(deferred.current&&!api.uncertain){deferred.current=false;void load();}}
 },[api,readOnly,load]);
 const operations=useMemo<TaskOperations>(()=>({run:execute}),[execute]);
 const complete=async(row:TaskRow)=>{try{if(!await commitInputs())return;if(selection.current?.taskId===row.taskId)row=await api.read(row.taskId);await execute(row.taskId,()=>api.complete(row));deferred.current=true;void load();}catch(failure){setError(failure);}};
 async function createQuick():Promise<boolean>{
  if(quickFlight.current)return quickFlight.current;if(!titleRef.current.trim())return true;if(quickComposing.current||busy.current||api.uncertain||readOnly||!available)return false;
  const submitted=titleRef.current,mode=scope.current.request.collection,now=new Date(Math.floor(Date.now()/1000)*1000),start=mode==='upcoming'?new Date(now.getFullYear(),now.getMonth(),now.getDate()+1,9).toISOString():null;
  const work=(async()=>{try{await execute('new',()=>api.create(submitted,start,{...(scope.current.request.priority!==undefined?{priorityKey:scope.current.request.priority}:{}),...(scope.current.request.status?{statusKey:scope.current.request.status}:{}),...(scope.current.request.projectId?{projectId:scope.current.request.projectId}:{}),...(scope.current.request.sectionId?{sectionId:scope.current.request.sectionId}:{}),...(scope.current.request.tagId?{tagIds:JSON.stringify([scope.current.request.tagId])}:{}),...(mode==='today'||mode==='plan'?{planDay:localDay(now)}:{}),...(mode==='someday'?{someday:true}:{})}));if(live.current&&titleRef.current===submitted){titleRef.current='';setTitle('');}await load();return true;}catch(failure){if(live.current)setError(failure);return false;}})();quickFlight.current=work;try{return await work;}finally{quickFlight.current=null;}
 }
 async function commitInputs(){if(selection.current&&!await flush.current())return false;if(!await createQuick())return false;return api.settled();}
 useEffect(()=>lifecycle.beforeRetire(async()=>{await preferencesFlight.current?.catch(()=>{});return commitInputs();}),[lifecycle,api,available,readOnly]);
 async function navigate(next:TaskCollection){
  if(!await commitInputs())return;setNavigation(false);setSelected(null);selection.current=null;flush.current=async()=>true;setCollection(next);setFilters({});setScopeName('');setGroup('none');setError(undefined);if(navigation)requestAnimationFrame(()=>root.current?.querySelector<HTMLElement>('.tasks-list-heading')?.focus({preventScroll:true}));
  if(readOnly||!preferences.current)return;
  const work=api.setPreferences({collection:next},preferences.current.state).then(value=>{preferences.current=value;}).catch(failure=>setError(failure));preferencesFlight.current=work;await work;preferencesFlight.current=null;
 }
 async function inspect(row:TaskRow){if(!await commitInputs())return;setNavigation(false);setSelected(row);selection.current=row;requestAnimationFrame(()=>root.current?.querySelector<HTMLElement>('.tasks-detail-pane')?.focus({preventScroll:true}));}
 async function back(){if(!await flush.current())return;const id=selection.current?.taskId;setSelected(null);selection.current=null;flush.current=async()=>true;void load();requestAnimationFrame(()=>listNavigation.current?.reveal(rows.findIndex(row=>row.taskId===id),'.tasks-entry'));}
 useEffect(()=>{const node=root.current;if(node)return bindBackNavigation(node,async()=>{if(navigation)showList();else if(selecting){setSelecting(false);setChecked(new Set());}else await back();},()=>available&&(!!selected||navigation||selecting));},[available,selected,navigation,selecting]);
 async function showNavigation(){if(!await commitInputs())return;setNavigation(true);requestAnimationFrame(()=>root.current?.querySelector<HTMLElement>('.tasks-sidebar [aria-current=page]')?.focus());}
 function showList(){setNavigation(false);requestAnimationFrame(()=>root.current?.querySelector<HTMLElement>('.tasks-list-heading')?.focus({preventScroll:true}));}
 const showQuickCreate=collection!=='completed'&&collection!=='trash';
 async function focusQuick(){if(!await commitInputs())return;setNavigation(false);setSelected(null);selection.current=null;flush.current=async()=>true;if(!showQuickCreate)await navigate('all');requestAnimationFrame(()=>quick.current?.focus());}
 const createFromGuide=useRef<()=>Promise<void>>(async()=>{});
 createFromGuide.current=focusQuick;
 useEffect(()=>{
  if(!available||readOnly)return;
  return lifecycle.onCreate?.(()=>createFromGuide.current());
 },[available,readOnly,lifecycle]);
 async function command(operation:string,id?:string){
  if(!await commitInputs())return;try{
   if(operation==='new-series'){
    const zone=Intl.DateTimeFormat().resolvedOptions().timeZone,keys:Record<string,string>={'Asia/Shanghai':'china','Asia/Tokyo':'japan','Europe/London':'uk','Europe/Berlin':'central-europe','America/New_York':'us-eastern','America/Los_Angeles':'us-pacific','Australia/Sydney':'sydney'};
    const existing=id?await api.read(id):null,instant=existing?.startAt??existing?.dueAt,timezone=keys[zone]??'utc',date=instant?new Date(instant):new Date(),pad=(n:number)=>String(n).padStart(2,'0');
    const stamp=timezone==='utc'?date.toISOString().slice(0,16):date.getFullYear()+'-'+pad(date.getMonth()+1)+'-'+pad(date.getDate())+'T'+pad(date.getHours())+':'+pad(date.getMinutes());
    await invoke(operation,{...(id?{id}:{}),timezone,date:stamp.slice(0,10),time:instant?stamp.slice(11):'09:00'});
   }else await api.command(operation,id);
   void load();
  }catch(failure){setError(failure);}
 }
 async function applyFilters(next:TaskFilters){if(!await commitInputs())return;setFilters(next);setScopeName('');setSelected(null);selection.current=null;flush.current=async()=>true;}
 async function openScope(name:string,next:TaskFilters,mode:TaskCollection='all'){if(!await commitInputs())return;setCollection(mode);const {collection:_collection,query:savedQuery,from:_from,until:_until,asOf:_asOf,day:_day,group:savedGroup,...savedFilters}=next as TaskQuery;setSearch(savedQuery??'');setQuery(savedQuery??'');setGroup(savedGroup??'none');setFilters(savedFilters);setScopeName(name);setNavigation(false);setSelected(null);selection.current=null;flush.current=async()=>true;}
 async function undoLatest(){if(!await commitInputs())return;const id=lastChanged.current??selection.current?.taskId;if(!id)return;try{const page=await api.history(id),event=page.items[0];if(!event)return;await execute(id,()=>api.undo(event));setRefresh(v=>v+1);}catch(failure){setError(failure);}}
 async function batch(values:Partial<ReturnType<typeof import('../client').taskValues>>,action='update'){if(!await commitInputs())return;const items=(current.current?.items??[]).filter(row=>checked.has(row.taskId));if(!items.length)return;try{await execute('batch',()=>api.batch(items,values,action));lastChanged.current=items[items.length-1].taskId;if(action==='delete'&&selection.current&&checked.has(selection.current.taskId)){setSelected(null);selection.current=null;flush.current=async()=>true;}setChecked(new Set());setSelecting(false);setRefresh(v=>v+1);}catch(failure){setError(failure);}}
 function choose(row:TaskRow,range=false){setSelecting(true);setChecked(old=>{const next=new Set(old);if(range&&rangeStart.current){const items=current.current?.items??[],a=items.findIndex(r=>r.taskId===rangeStart.current),b=items.findIndex(r=>r.taskId===row.taskId);for(const item of items.slice(Math.min(a,b),Math.max(a,b)+1))if(!item.seriesId&&next.size<8)next.add(item.taskId);}else if(next.has(row.taskId))next.delete(row.taskId);else if(next.size<8&&!row.seriesId)next.add(row.taskId);return next;});rangeStart.current=row.taskId;}
 const commonActions=():MenuAction[]=>[
  {key:'sort',label:translate(zh, "tasks.sortBy"),icon:'reeflat-arrow-up-wide-narrow',children:([['created',translate(zh, "tasks.created")],['manual',translate(zh, "tasks.manual")],['title',translate(zh, "tasks.title")],['due',translate(zh, "tasks.deadline")],['priority',translate(zh, "tasks.priority")],['completed',translate(zh, "tasks.completed2")]] as const).map(([sort,label])=>({key:sort,label,checked:(filters.sort??'created')===sort,run:()=>void applyFilters({...filters,sort})}))},
  {key:'group',label:translate(zh, "tasks.groupBy"),icon:'reeflat-list',children:([['none',translate(zh, "tasks.noGrouping")],['project',translate(zh, "tasks.list")],['section',translate(zh, "tasks.section")],['priority',translate(zh, "tasks.priority")],['date',translate(zh, "tasks.dueDate")]] as const).map(([value,label])=>({key:value,label,checked:group===value,run:()=>{void commitInputs().then(ok=>{if(ok)setGroup(value);});}}))},
  {key:'select',label:selecting?(translate(zh, "tasks.exitSelection2")):(translate(zh, "tasks.selectTasks")),icon:'reeflat-tasks',run:()=>{setSelecting(!selecting);setChecked(new Set());}},
  {key:'undo',label:translate(zh, "tasks.undoLastChange"),icon:'reeflat-undo',disabled:!lastChanged.current||readOnly||!!working,run:()=>void undoLatest()},{key:'new',label:translate(zh, "tasks.addTask"),icon:'reeflat-add',disabled:readOnly||!!working,run:()=>void focusQuick()},{key:'repeat',label:translate(zh, "tasks.newRecurringTask2"),icon:'reeflat-repeat',disabled:readOnly||!!working,run:()=>void command('new-series')},{key:'refresh',label:translate(zh, "tasks.refresh"),icon:'reeflat-refresh',run:()=>void load()}];
 const rowActions=(row:TaskRow):MenuAction[]=>row.deletedAt?[{key:'restore',label:translate(zh, "tasks.restoreTask2"),icon:'reeflat-undo',disabled:readOnly||!!working,run:()=>void command('restore-task',row.taskId)}]:[
  {key:'open',label:translate(zh, "tasks.editTask"),icon:'reeflat-rename',run:()=>void inspect(row)},
  {key:'complete',label:row.statusKey==='completed'?(translate(zh, "tasks.markIncomplete")):(translate(zh, "tasks.completeTask")),icon:'reeflat-check',disabled:readOnly||!!working||!!row.seriesId&&row.statusKey!=='open'||!['open','completed'].includes(row.statusKey),run:()=>void complete(row)},
  {key:'plan',label:translate(zh, "tasks.addToTodayPlan"),icon:'reeflat-sun',disabled:readOnly||!!working,run:()=>{void (async()=>{if(!await commitInputs())return;const latest=await api.read(row.taskId);await execute(row.taskId,()=>api.save(latest,{planDay:localDay(),someday:false,deferUntil:null}));setRefresh(v=>v+1);})().catch(setError);}},
  {key:'select',label:translate(zh, "tasks.selectMultipleTasks"),icon:'reeflat-tasks',disabled:!!row.seriesId,run:()=>choose(row)},
  {key:'repeat',label:row.seriesId?(translate(zh, "tasks.repeatRule")):(translate(zh, "tasks.setRepeat")),icon:'reeflat-repeat',disabled:readOnly||!!working||row.statusKey!=='open',run:()=>void command(row.seriesId?'future-rule':'new-series',row.taskId)},
  ...(row.seriesId&&row.statusKey==='open'?[{key:'series',label:translate(zh, "tasks.recurringActions"),icon:'reeflat-repeat',disabled:readOnly||!!working,run:()=>void command('series-actions',row.taskId)}]:[]),
  {key:'sources',label:translate(zh, "tasks.sources"),icon:'reeflat-link',run:()=>void command('open-source-references',row.taskId)},
  {key:'delete',label:translate(zh, "tasks.moveToTrash"),icon:'reeflat-delete',group:'danger',disabled:readOnly||!!working||!!row.seriesId,run:()=>void command('delete-task',row.taskId)},
 ];
 const showMenu=(target:HTMLElement,x:number,y:number,row?:TaskRow,anchor?:HTMLElement)=>menu({x,y,anchor,returnFocus:target,label:translate(zh, "tasks.taskActions"),actions:row?rowActions(row):commonActions()});
 const rows=useMemo(()=>{
  const entries=shown===key?page?.items??[]:[];
  if(!recent.length)return entries;
  const ids=new Set(entries.map(taskRowKey));
  return [...entries,...recent.filter(row=>!ids.has(row.taskId))];
 },[key,shown,page,recent]);
 const activeFilters=[filters.projectId!==undefined&&(filters.projectId===null?(translate(zh, "tasks.inbox")):projects.rows.find(item=>item.projectId===filters.projectId)?.name??(translate(zh, "tasks.selectedList"))),filters.sectionId&&(sections.rows.find(item=>item.sectionId===filters.sectionId)?.name??(translate(zh, "tasks.selectedSection"))),filters.tagId&&(tags.rows.find(item=>item.tagId===filters.tagId)?.name??(translate(zh, "tasks.selectedTag"))),filters.priority!==undefined&&((translate(zh, "tasks.priority2"))+({high:translate(zh, "tasks.high"),medium:translate(zh, "tasks.medium"),low:translate(zh, "tasks.low")}[filters.priority??'']??(translate(zh, "tasks.none")))),filters.status&&({open:translate(zh, "tasks.open"),completed:translate(zh, "tasks.completed"),skipped:translate(zh, "tasks.skipped")}[filters.status]??(translate(zh, "tasks.selectedStatus"))),filters.dueFrom&&((translate(zh, "tasks.dueFrom2"))+new Intl.DateTimeFormat(zh?'zh-CN':'en',{dateStyle:'medium'}).format(new Date(filters.dueFrom))),filters.dueUntil&&((translate(zh, "tasks.dueBefore"))+new Intl.DateTimeFormat(zh?'zh-CN':'en',{dateStyle:'medium'}).format(new Date(filters.dueUntil)))].filter(Boolean);
 async function check(){if(checking||!available)return;setChecking(true);try{const result=await api.reconcile();if(isTaskRow(result)){const row=result;setSelected(old=>old?.taskId===row.taskId?row:old);if(row.title===titleRef.current){titleRef.current='';setTitle('');}}setError(undefined);void load();}catch(failure){setError(failure);}finally{setChecking(false);}}
 useEffect(()=>{if(error)notify(taskError(error,zh),{tone:'error',duration:4500,key:'tasks-operation'});},[error,zh]);
 const feedback=!!error&&api.uncertain&&<div className="tasks-save-state" role="status">{translate(zh, "tasks.saveUnconfirmed")}
  <button type="button" data-rf-variant="text" disabled={checking} onClick={()=>void check()}>{translate(zh, "tasks.checkSave")}</button>
 </div>;
 return <section {...(compact?mobilePressFeedback:undefined)} ref={root} className="tasks-view" data-navigation={navigation||undefined} aria-label={translate(zh, "tasks.tasks")} aria-busy={reading||!!working} onKeyDown={event=>{if(event.nativeEvent.isComposing)return;const editing=(event.target as HTMLElement).closest('input,textarea,select,[contenteditable=true],.cm-editor');if(editing)return;if((event.ctrlKey||event.metaKey)&&event.key.toLowerCase()==='n'){event.preventDefault();void focusQuick();}else if((event.ctrlKey||event.metaKey)&&event.key.toLowerCase()==='z'){event.preventDefault();void undoLatest();}else if((event.ctrlKey||event.metaKey)&&event.key.toLowerCase()==='a'){event.preventDefault();setSelecting(true);setChecked(new Set(rows.filter(row=>!row.seriesId).slice(0,8).map(row=>row.taskId)));}else if(event.key==='Escape'){setChecked(new Set());setSelecting(false);}else if(event.key==='Delete'){event.preventDefault();if(checked.size)void batch({},'delete');else if(selection.current)void command('delete-task',selection.current.taskId);}else if(['ArrowDown','ArrowUp'].includes(event.key)){const entry=(event.target as HTMLElement).closest('.tasks-entry');const index=Number(entry?.closest<HTMLElement>('[data-list-index]')?.dataset.listIndex??-1);const next=index+(event.key==='ArrowDown'?1:-1);if(rows[next]){event.preventDefault();listNavigation.current?.reveal(next,'.tasks-entry');}}}} onContextMenu={event=>{if((event.target as HTMLElement).closest('input,select,textarea'))return;event.preventDefault();event.stopPropagation();showMenu(event.currentTarget,event.clientX,event.clientY);}}>
  <aside className="tasks-sidebar" aria-label={translate(zh, "tasks.taskNavigation")}>
   <div className="tasks-sidebar-tools"><button type="button" className="tasks-icon tasks-compact-back" aria-label={translate(zh, "tasks.backToTasks")} onClick={showList}><Icon name="reeflat-chevron-left"/></button><button type="button" className="tasks-sidebar-new" data-rf-variant="ghost" title={translate(zh, "tasks.addTask")} disabled={readOnly||!available||!!working} onClick={()=>void focusQuick()}><Icon name="reeflat-add" size={16}/><span>{translate(zh, "tasks.addTask")}</span></button></div>
   <label className="tasks-search"><Icon name="reeflat-search"/><input type="search" aria-label={translate(zh, "tasks.searchTaskTitles")} placeholder={translate(zh, "tasks.searchTasks")} value={search} onChange={event=>setSearch(event.target.value)} onCompositionStart={()=>setComposing(true)} onCompositionEnd={()=>setComposing(false)}/></label>
   <nav>{(['inbox','plan','today','upcoming','all'] as TaskCollection[]).map(value=><button key={value} type="button" title={translate(locale,names[value])} aria-current={collection===value?'page':undefined} onClick={()=>void navigate(value)}><Icon name={icons[value]}/><span>{translate(locale,names[value])}</span></button>)}<details className="tasks-other-collections" open={['someday','deferred'].includes(collection)||undefined}><summary><Icon name="reeflat-chevron-right" size={14}/>{translate(zh, "tasks.otherCollections")}</summary>{(['someday','deferred'] as TaskCollection[]).map(value=><button key={value} type="button" aria-current={collection===value?'page':undefined} onClick={()=>void navigate(value)}><Icon name={icons[value]}/><span>{translate(locale,names[value])}</span></button>)}</details></nav>
   <div className="tasks-organizations">{(['project','tag','saved-view'] as const).map(kind=>{const source=kind==='project'?projects:kind==='tag'?tags:views;if(!source.rows.length&&!source.error)return null;return <div key={kind}><div className="tasks-nav-heading"><span>{translate(locale, organizationLabels[kind])}</span><DialogTrigger label={translate(locale, organizationManagementLabels[kind])} content={()=><OrganizationManager api={api} kind={kind} zh={zh} disabled={readOnly||!available} operations={operations} onChange={()=>setRefresh(v=>v+1)}/>}><Icon name="reeflat-settings"/></DialogTrigger>{kind==='project'&&<DialogTrigger label={translate(zh, "tasks.manageSections")} content={()=><OrganizationManager api={api} kind="section" zh={zh} disabled={readOnly||!available} operations={operations} onChange={()=>setRefresh(v=>v+1)}/>}><Icon name="reeflat-add"/></DialogTrigger>}</div>{source.rows.map(item=><button key={organizationId(item)} type="button" title={item.name} aria-current={kind==='project'&&filters.projectId===item.projectId||kind==='tag'&&filters.tagId===item.tagId||kind==='saved-view'&&scopeName===item.name?'page':undefined} onClick={()=>{if(kind==='saved-view'){const saved=JSON.parse(item.query!);void openScope(item.name,saved,saved.collection);}else void openScope(item.name,kind==='project'?{projectId:item.projectId}:{tagId:item.tagId});}}><span className="tasks-organization-icon" style={{color:item.color?'color-mix(in srgb, '+item.color+' 55%, var(--rf-text-secondary))':undefined}}><Icon name={kind==='project'?(item.favorite?'reeflat-flag':'reeflat-folder-open'):kind==='tag'?'reeflat-tag':'reeflat-settings'}/></span><span>{item.name}</span></button>)}{source.cursor&&<button type="button" data-rf-variant="text" onClick={()=>void source.load(source.cursor!)}>{translate(zh, "tasks.loadMore")}</button>}{source.error&&<button type="button" data-rf-variant="text" onClick={()=>void source.load()}>{translate(zh, "tasks.reload")}</button>}</div>;})}</div>
   <div className="tasks-sidebar-bottom"><button type="button" title={translate(locale,names.completed)} aria-current={collection==='completed'?'page':undefined} onClick={()=>void navigate('completed')}><Icon name="reeflat-check"/><span>{translate(locale,names.completed)}</span></button><button type="button" aria-current={collection==='trash'?'page':undefined} onClick={()=>void navigate('trash')}><Icon name="reeflat-delete"/><span>{translate(locale,names.trash)}</span></button><DialogTrigger label={translate(zh, "tasks.manageListsAndTags")} variant="ghost" content={<section className="tasks-organization-tools">{(['project','section','tag','saved-view'] as const).map(kind=><DialogTrigger key={kind} label={translate(locale, organizationManagementLabels[kind])} variant="ghost" content={()=><OrganizationManager api={api} kind={kind} zh={zh} disabled={readOnly||!available} operations={operations} onChange={()=>setRefresh(v=>v+1)}/>}><Icon name={kind==='tag'?'reeflat-tag':kind==='saved-view'?'reeflat-settings':'reeflat-folder-open'}/>{translate(locale, organizationLabels[kind])}</DialogTrigger>)}</section>}><Icon name="reeflat-settings"/><span>{translate(zh, "tasks.manage")}</span></DialogTrigger></div>
   <SidebarResizeHandle name="tasks-sidebar" label={translate(zh, "tasks.resizeTaskSidebar")}/>
  </aside>
  <div className="tasks-main">
   {readFailed&&(!page||shown!==key)&&<button type="button" data-rf-variant="text" onClick={()=>void load()}>{translate(zh, "tasks.reloadTasks")}</button>}
   <div className="tasks-panes" data-selected={!!selected||undefined}><div className="tasks-list-pane">
   <header className="tasks-header"><button type="button" className="tasks-icon tasks-compact-back" aria-label={translate(zh, "tasks.taskNavigation")} onClick={()=>void showNavigation()}><Icon name="reeflat-chevron-left"/></button><h2 className="tasks-list-heading" tabIndex={-1}>{scopeName||translate(locale,names[collection])}</h2><TaskFiltersButton api={api} zh={zh} compact={compact} filter={filters} apply={applyFilters} request={request} version={contentRevision+refresh} disabled={readOnly||!available} operations={operations} onChange={()=>setRefresh(v=>v+1)}
    listActions={compact?commonActions().filter(action=>action.key!=='sort'&&(action.key!=='new'||!showQuickCreate)):undefined}/>
    {!compact&&<button type="button" className="tasks-icon" aria-label={translate(zh, "tasks.taskOptions")} title={translate(zh, "tasks.taskOptions")} aria-haspopup="menu" onClick={event=>showMenu(event.currentTarget,0,0,undefined,event.currentTarget)}><Icon name="reeflat-more"/></button>}</header>
   {activeFilters.length>0&&<div className="tasks-active-filters"><span>{activeFilters.join(' · ')}</span><button type="button" data-rf-variant="text" onClick={()=>void applyFilters({})}>{translate(zh, "tasks.clearFilters")}</button></div>}
   {selecting&&<BatchTools api={api} rows={rows.filter(row=>checked.has(row.taskId))} zh={zh} disabled={readOnly||!!working||api.uncertain} version={refresh+contentRevision} trash={collection==='trash'} apply={batch} onCancel={()=>{setChecked(new Set());setSelecting(false);}}/>}
   <div ref={scroll} className="tasks-scroll">
    <ListWindow rows={rows} identify={taskRowKey} active={active} navigation={listNavigation} className="tasks-list" render={(row,index)=>{
     const priority=row.priorityKey?(translate(zh, "tasks.priority2"))+(priorities[row.priorityKey]?translate(locale, priorities[row.priorityKey]):row.priorityKey):undefined;
     return <li key={row.taskId} className="tasks-row" data-list-index={index} aria-posinset={index+1} aria-setsize={rows.length} data-task-id={row.taskId} data-completed={row.statusKey==='completed'||undefined} data-selected={selected?.taskId===row.taskId||checked.has(row.taskId)||undefined} draggable={filters.sort==='manual'&&group==='none'&&!readOnly&&!row.seriesId&&!selecting} onDragStart={event=>event.dataTransfer.setData('application/x-reeflat-task',row.taskId)} onDragOver={event=>{if(filters.sort==='manual')event.preventDefault();}} onDrop={event=>{event.preventDefault();const id=event.dataTransfer.getData('application/x-reeflat-task'),before=rows.find(r=>r.taskId===id);if(before&&before.taskId!==row.taskId){void (async()=>{if(!await commitInputs())return;await execute(before.taskId,()=>api.reorder(before,row));setRefresh(v=>v+1);})().catch(setError);}}} onContextMenu={event=>{event.preventDefault();event.stopPropagation();showMenu(event.currentTarget,event.clientX,event.clientY,row);}}>
     {group!=='none'&&(index===0||(group==='date'?(rows[index-1].dueAt??'').slice(0,10):group==='priority'?rows[index-1].priorityKey:group==='project'?rows[index-1].projectId:rows[index-1].sectionId)!==(group==='date'?(row.dueAt??'').slice(0,10):group==='priority'?row.priorityKey:group==='project'?row.projectId:row.sectionId))&&<div className="tasks-group-title">{group==='project'?(projects.rows.find(p=>p.projectId===row.projectId)?.name??(translate(zh, "tasks.noList"))):group==='section'?(sections.rows.find(s=>s.sectionId===row.sectionId)?.name??(translate(zh, "tasks.noSection"))):group==='priority'?({high:translate(zh, "tasks.high2"),medium:translate(zh, "tasks.medium2"),low:translate(zh, "tasks.low2")}[row.priorityKey??'']??(translate(zh, "tasks.noPriority"))):row.dueAt?new Intl.DateTimeFormat(zh?'zh-CN':'en',{dateStyle:'medium'}).format(new Date(row.dueAt)):(translate(zh, "tasks.noDeadline"))}</div>}
     {selecting&&<label className="tasks-check-target"><input type="checkbox" aria-label={(translate(zh, "tasks.select"))+row.title} checked={checked.has(row.taskId)} disabled={!!row.seriesId||!checked.has(row.taskId)&&checked.size>=8} onChange={()=>choose(row)}/></label>}
     <label className="tasks-check-target"><input type="checkbox" className="tasks-check" data-rf-size="sm" data-rf-priority={row.priorityKey??'none'} aria-label={(row.statusKey==='completed'?(translate(zh, "tasks.markIncomplete2")):(translate(zh, "tasks.completeTask2")))+row.title+(priority?' · '+priority:'')} title={row.seriesId&&row.statusKey!=='open'?(translate(zh, "tasks.recurringHistory")):priority} checked={row.statusKey==='completed'} disabled={!!row.deletedAt||readOnly||!available||!!working||!!row.seriesId&&row.statusKey!=='open'||!['open','completed'].includes(row.statusKey)} onChange={()=>void complete(row)}/></label>
     <button type="button" className="tasks-entry" title={priority?row.title+' · '+priority:row.title} aria-description={priority} onClick={event=>{if(selecting||event.ctrlKey||event.metaKey||event.shiftKey)choose(row,event.shiftKey);else void inspect(row);}}><span className="tasks-entry-title">{row.title}</span>
     {row.seriesId&&<span className="tasks-recurring" title={translate(zh, "tasks.recurringTask2")}><Icon name="reeflat-repeat"/></span>}
     {taskTags(row.tagIds).filter(id=>id!==filters.tagId).slice(0,1).map(id=>{const tag=tags.rows.find(t=>t.tagId===id);return tag?<span key={id} className="tasks-row-tag" data-rf-ui="tag" data-rf-size="sm" data-rf-color={tag.color?true:undefined} style={{'--rf-tag-color':tag.color} as CSSProperties} title={tag.name}>{tag.name}</span>:null;})}<DateLabel row={row} zh={zh}/></button>
     <button type="button" className="tasks-icon tasks-more" aria-label={(translate(zh, "tasks.actions"))+row.title} aria-haspopup="menu" onClick={event=>showMenu(event.currentTarget,0,0,row,event.currentTarget)}><Icon name="reeflat-more"/></button>
    </li>;}}/>
    {!rows.length&&!reading&&shown===key&&!error&&<p className="tasks-empty">{translate(zh, "tasks.noTasks")}</p>}
    {reading&&!page&&<p className="tasks-empty" role="status">{translate(zh, "tasks.loadingTasks")}</p>}
    <div ref={sentinel} className="tasks-sentinel">{page?.nextCursor&&<button type="button" data-rf-variant="text" disabled={reading||!!working} onClick={()=>void load(true)}>{translate(zh, "tasks.moreTasks")}</button>}</div>
   </div>
   {showQuickCreate&&<form className="tasks-quick-create" onSubmit={event=>{event.preventDefault();if(!quickComposing.current)void createQuick();}}>
    {feedback}
    {!!error&&!api.uncertain&&!!title.trim()&&<span className="tasks-save-state" role="status">{translate(zh, "tasks.unsaved")}</span>}
    <input ref={quick} aria-label={translate(zh, "tasks.addTask")} placeholder={translate(zh, "tasks.addTask")} enterKeyHint="done" value={title} disabled={readOnly||!available||working==='new'||api.uncertain}
     onChange={event=>{titleRef.current=event.target.value;setTitle(event.target.value);}}
     onKeyDown={event=>{if(event.key==='Enter'&&(event.nativeEvent.isComposing||event.keyCode===229||quickComposing.current))event.preventDefault();}}
     onCompositionStart={()=>{quickComposing.current=true;}} onCompositionEnd={()=>{quickComposing.current=false;}}/>
    <button type="submit" data-rf-variant="ghost" className="tasks-add-submit" aria-label={translate(zh, "tasks.createTask")} title={translate(zh, "tasks.createTask")} disabled={!title.trim()||readOnly||!available||!!working||api.uncertain}><Icon name="reeflat-add"/></button>
   </form>}
   </div>{selected&&<section className="tasks-detail-pane" aria-label={translate(zh, "tasks.taskDetails")} tabIndex={-1}><header className="tasks-header tasks-detail-header"><button type="button" className="tasks-icon tasks-detail-back" aria-label={translate(zh, "tasks.backToTasks")} title={translate(zh, "tasks.backToTasks")} onClick={()=>void back()}><Icon name="reeflat-chevron-left"/></button><span/><TaskDetailsOptions compact={compact} key={selected.taskId} api={api} row={selected} operations={operations} zh={zh} disabled={readOnly||!available} version={contentRevision} beforeChange={commitInputs} onOpen={row=>void inspect(row)} actions={rowActions(selected)} feedback={feedback}/><button type="button" className="tasks-icon tasks-detail-close" aria-label={translate(zh, "tasks.closeTaskDetails")} title={translate(zh, "tasks.closeTaskDetails")} onClick={()=>void back()}><Icon name="reeflat-close"/></button></header><TaskDetails compact={compact} syncPolicy={syncPolicy} key={selected!.taskId} api={api} row={selected!} operations={operations} zh={zh} disabled={readOnly||!available} version={contentRevision} flushRef={flush} onOpen={row=>void inspect(row)} onAction={(operation,id)=>void command(operation,id)} onComplete={()=>void complete(selected)}/></section>}</div>
  </div>
 </section>;
}
