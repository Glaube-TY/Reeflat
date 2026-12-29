import {View,Text,Scroll,signal,computed,effect,cleanup,lifecycle,untracked,type ViewRef} from "nsh";
import {coldIndicator} from "../../../../apps/ui/shared-controls";
import {Input} from "../../../../apps/ui/FormControls";
import {translate,type MessageKey} from "../../i18n/messages.mts";
import {assetRuntime} from "../../../../apps/ui/view-resources";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {controlColors} from "../../../../apps/ui/control-colors";
import {SidebarSeparator} from "../../../../apps/ui/SharedControls";
import {StreamList,streamWindow,type WindowRequest} from "../../../../apps/ui/StreamList";
import {Icon,contextMenu,ring,run,type Item} from "../../../../apps/ui/ShellControls";
import {invoke,type Sidebar} from "../../../../apps/ui/workbench";
import {editorProtection} from "../../../../apps/ui/view-host";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {createTasksClient,isTaskRow,type TaskWindow,type TaskBatchRow,type TaskRow,type TaskPreferences,type taskValues} from "../client";
import {localDay,collectionWindow,taskDueState,taskCollections,type TaskCollection,type TaskQuery} from "../collections";
import {taskTags} from "../validation";
import {TaskDetails,type TaskTitleRange,taskError} from "../Details";
import {TaskParent,TaskHistory} from "../Parent";
import {Action,TaskCheck,labels,muted,line,popup,type TaskContext} from "../Controls";
import {organizations,manage} from "../Organization";
import {Filters,sorts,sortLabels,type TaskFilters} from "../Filters";
import {BatchTools,resetSelection,selectRange} from "../Batch";

const names:Record<TaskCollection,MessageKey>={inbox:"tasks.inbox",today:"tasks.today",upcoming:"tasks.upcoming",all:"tasks.allTasks",completed:"tasks.completed",plan:"tasks.todayPlan",someday:"tasks.someday",deferred:"tasks.deferred",trash:"tasks.trash2"};
const icons:Record<TaskCollection,string>={inbox:'reeflat-inbox',today:'reeflat-sun',upcoming:'reeflat-calendar',all:'reeflat-tasks',completed:'reeflat-check',plan:'reeflat-square-check',someday:'reeflat-moon',deferred:'reeflat-redo',trash:'reeflat-delete'};
export function recurrenceZone(zone?:string){
 const keys:Record<string,string>={"Asia/Shanghai":"china","Asia/Tokyo":"japan","Europe/London":"uk","Europe/Berlin":"central-europe","America/New_York":"us-eastern","America/Los_Angeles":"us-pacific","Australia/Sydney":"sydney"};
 try{return keys[zone??Intl.DateTimeFormat().resolvedOptions().timeZone]??"utc";}catch{return "utc";}
}
export function needsTaskRefresh(rendered:number|undefined,version:number,failed:boolean){
 return failed||rendered!==version;
}
export function TasksView(p:ViewProps){
 const api=createTasksClient(p.session.operation,assetRuntime);
 const zh=p.locale==="zh",t=labels(zh),touch=p.surface().mount!=="desktop",collection=signal<TaskCollection>("all"),navigation=signal(false),expanded=signal(false),scope=signal("");
 const sidebar=signal(244),width=signal(0),compact=()=>width()<=600,side=()=>compact()?width():Math.min(sidebar(),width()*.45),pane=()=>width()-(compact()?0:side());
 const search=signal(""),query=signal(""),filters=signal<TaskFilters>({}),group=signal<TaskQuery["group"]>(undefined),clock=signal(new Date()),revision=signal(0);
 const window=streamWindow<TaskRow,TaskWindow>(row=>row.taskId),{page,rows,busy:reading}=window;
 const busy=signal(false),failed=()=>!!window.error(),problem=signal<unknown>(undefined);
 const selectionRows=new Map<string,TaskBatchRow>();
 let selectionEpoch=0;
 const progress=signal<{done:number;total:number;values:Partial<ReturnType<typeof taskValues>>;action:string}|undefined>(undefined);
 const selected=signal<TaskRow|null>(null),detail=signal(""),title=signal(""),selecting=signal(false),selection=signal(resetSelection()),protect=editorProtection();
 const ctx:TaskContext={api,t,touch,get compact(){return compact();},get locale(){return p.locale;},get version(){return p.contentRevision+revision();},get locked(){return p.readOnly||!p.available||busy();},run:execute,before:commit,inspect};
 const projects=organizations(ctx,"project"),tags=organizations(ctx,"tag"),views=organizations(ctx,"saved-view"),sections=organizations(ctx,"section");
 const key="tasks-sidebar",showQuick=()=>!["completed","trash"].includes(collection());
 let saved:Sidebar|undefined,preferences:TaskPreferences|undefined,preferencesFlight:Promise<void>|undefined,quick:ViewRef,live=true,composing=false,dirty=false;
 let titleRange:TaskTitleRange|undefined;
 let flight:Promise<boolean>|undefined,flush=async()=>true,sequence=0,lastChanged="",prior="",searching=false,searchTimer:ReturnType<typeof setTimeout>|undefined;
 const origin=signal(false),started=signal(false);
 const updateProtection=()=>protect(!!title()||dirty);
 const quickTitle=(value:string)=>{title.set(value);updateProtection();};
 const selectedRows=()=>Array.from(selection().checked,key=>selectionRows.get(key)!).filter(Boolean);
 const request=():TaskQuery=>({collection:collection(),query:query(),...collectionWindow(collection(),clock()),...filters(),...group()?{group:group()}:{}});
 function clear(multi=false){selectionEpoch++;selectionRows.clear();selection.set(resetSelection());selecting.set(multi);progress.set(undefined);}
 function leaveDetail(){titleRange=undefined;detail.set("");selected.set(null);flush=async()=>true;dirty=false;updateProtection();}
 let renderedRevision:number|undefined;
 const cold=coldIndicator(()=>!page()&&reading());
 async function load(changed=false){
  if(!p.active||!p.available||api.uncertain||busy())return;
  const turn=++sequence,version=ctx.version,params=request();
  const mirror=p.session.projection<TaskWindow>("tasks",prior);
  let cached=changed?mirror.peek():undefined;
  const read=async({cursor,around,signal}:WindowRequest)=>{
   if(cached&&!cursor&&!around){const first=cached;cached=undefined;return first;}
   const result=await api.window({...params,...cursor?{cursor}:{},...around?{around}:{}},signal);
   if(!signal.aborted&&!cursor&&!around)mirror.save(result);
   return result;
  };
  if(changed||!page())await window.start(read);else await window.refresh(read);
  if(!live||turn!==sequence||failed())return;
  renderedRevision=version;
  const id=detail();
  if(id&&!dirty)try{
   const value=await api.read(id,true);
   if(turn===sequence&&live&&!dirty&&detail()===id)selected.set(value);
  }catch(error){if(turn===sequence&&live)problem.set(error);}
 }
 async function step(previous=false){
  if(!p.active||!p.available||busy()||reading()||api.uncertain)return;
  if(previous)await window.previous();else await window.next();
  if(live&&(window.error() as {code?:string}|undefined)?.code==="conflict")await load();
 }
 effect(()=>{
  if(!p.available){sequence++;prior="";renderedRevision=undefined;window.reset();selected.set(null);clear();return;}
  if(!p.active||touch&&lifecycle()!=="active"&&prior){sequence++;window.cancel();return;}
  const params=JSON.stringify([request(),p.locale]),version=ctx.version;
  untracked(()=>{
   const changed=params!==prior;
   if(changed){
    prior=params;sequence++;renderedRevision=undefined;clear();window.reset();
   }
   if(needsTaskRefresh(renderedRevision,version,failed()))void load(changed);
  });
 });
 effect(()=>{
  if(!p.active||lifecycle()!=="active")return;
  const timer=setInterval(()=>{if(!selecting()&&(["today","upcoming"].includes(collection())||localDay()!==localDay(clock())))clock.set(new Date());},60000);
  cleanup(()=>clearInterval(timer));
 });
 cleanup(()=>{live=false;sequence++;window.cancel();clearTimeout(searchTimer);protect(false);});
 void invoke<Sidebar>("platform.ui.sidebars.read").then(value=>{saved=value;sidebar.set(value.widths[key]??244);},()=>{});
 async function resize(next:number){
  if(!saved)return;
  try{saved=await invoke<Sidebar>("platform.ui.sidebars.write",{key,state:saved.state,width:Math.round(next)});}
  catch{saved=await invoke<Sidebar>("platform.ui.sidebars.read");sidebar.set(saved.widths[key]??244);}
 }
 const initial=api.preferences().then(value=>{if(live){preferences=value;if(value.value.collection&&taskCollections.includes(value.value.collection))collection.set(value.value.collection);}},problem.set);
 async function execute<T>(work:()=>Promise<T>):Promise<T>{
  if(ctx.locked)throw Error("conflict");
  busy.set(true);problem.set(undefined);
  try{
   const result=await work();
   if(live&&isTaskRow(result)){
    lastChanged=result.taskId;
    if(detail()===result.taskId)selected.set(result);
   }
   return result;
  }catch(error){problem.set(error);throw error;}
  finally{busy.set(false);if(live)revision.set(revision()+1);}
 }
 async function createQuick(){
  if(flight)return flight;
  const submitted=title();
  if(!submitted.trim())return !composing;
  if(composing||ctx.locked||api.uncertain)return false;
  const {collection:mode,priority,status,projectId,sectionId,tagId}=request(),now=new Date();
  const start=mode==="upcoming"?new Date(now.getFullYear(),now.getMonth(),now.getDate()+1,9).toISOString():null;
  flight=execute(()=>api.create(submitted,start,{...priority!==undefined?{priorityKey:priority}:{},...status?{statusKey:status}:{},...projectId?{projectId}:{},...sectionId?{sectionId}:{},...tagId?{tagIds:JSON.stringify([tagId])}:{},...mode==="today"||mode==="plan"?{planDay:localDay(now)}:{},...mode==="someday"?{someday:true}:{}}))
   .then(()=>{if(title()===submitted)quickTitle("");return true;},()=>false);
  try{return await flight;}finally{flight=undefined;}
 }
 async function commit():Promise<boolean>{
  await preferencesFlight;
  return (!detail()||await flush())&&await createQuick()&&await api.settled();
 }
 async function navigate(value:TaskCollection,caption="",options?:TaskQuery){
  if(!await commit())return;
  leaveDetail();navigation.set(false);clear();scope.set(caption);collection.set(value);problem.set(undefined);
  if(options){
   const {collection:mode,from,until,query:term,asOf,day,group:by,...rest}=options;
   search.set(term??"");query.set(term??"");group.set(by);filters.set(rest);
  }else{
   filters.set({});group.set(undefined);
   if(!p.readOnly&&preferences){
    preferencesFlight=api.setPreferences({collection:value},preferences.state).then(next=>{preferences=next;},error=>{problem.set(error);});
    const saving=preferencesFlight;
    await saving;
    if(preferencesFlight===saving)preferencesFlight=undefined;
   }
  }
 }
 async function inspect(row:TaskRow){
  if(!await commit())return;
  navigation.set(false);clear();
  if(detail()!==row.taskId)leaveDetail();
  selected.set(row);detail.set(row.taskId);
 }
 async function back(){
  if(navigation()){navigation.set(false);return true;}
  if(selecting()){clear();return true;}
  if(!detail())return false;
  if(await commit()){leaveDetail();void load();}
  return true;
 }
 async function focusQuick(){
  await initial;
  if(p.readOnly||!await commit())throw Error("cancelled");
  clear();navigation.set(false);leaveDetail();
  if(!showQuick())await navigate("all");
  requestAnimationFrame(()=>quick?.focus());
 }
 p.session.bind(async target=>{
  if(target.create)return focusQuick();
  if(!target.detail)return;
  if(target.detail.operationKey!=="open-task"||!target.detail.entityId||origin()||!await commit())throw Error("view_unavailable");
  await api.command("open-task",target.detail.entityId);
  if(touch&&p.returnFromDetail)origin.set(true);
 },commit,back,()=>!preferencesFlight&&!flight&&!detail()&&!title()&&!composing&&!searching&&!dirty&&!api.uncertain);
 effect(()=>{
  if(!origin())return;
  if(p.surface().dialogRequestId)started.set(true);
  else if(started()){origin.set(false);started.set(false);void Promise.resolve().then(()=>{if(live)void p.returnFromDetail?.();});}
 });
 async function command(operation:string,id?:string){
  if(!await commit())return;
  if(operation==="new-series"){
   const existing=id?await api.read(id):null,instant=existing?.startAt??existing?.dueAt,timezone=recurrenceZone(),date=instant?new Date(instant):new Date(),pad=(n:number)=>String(n).padStart(2,"0");
   const stamp=timezone==="utc"?date.toISOString().slice(0,16):localDay(date)+"T"+pad(date.getHours())+":"+pad(date.getMinutes());
   await p.session.operation(operation,{...id?{id}:{},timezone,date:stamp.slice(0,10),time:instant?stamp.slice(11):"09:00"});
  }else await api.command(operation,id);
 }
 async function complete(row:TaskRow){if(await commit())await execute(async()=>api.complete(row.taskId===detail()?await api.read(row.taskId):row));}
 async function apply(next:TaskFilters){if(await commit()){clear();scope.set("");leaveDetail();filters.set(next);}}
 async function batch(values:Partial<ReturnType<typeof taskValues>>,action="update"){
  const epoch=selectionEpoch;
  const ownsSelection=()=>live&&epoch===selectionEpoch;
  const current=()=>ownsSelection()&&!!p.available&&!!p.active&&!p.readOnly;
  if(!await commit()||!current())return false;
  const chosen=selectedRows();
  if(!chosen.length||chosen.some(row=>row.seriesId))return false;
  const resumed=progress();
  const total=resumed?.total??chosen.length;
  progress.set({done:total-chosen.length,total,values,action});
  try{
   const complete=await execute(()=>api.batch(chosen,values,action,ids=>{
    if(!ownsSelection())return;
    for(const id of ids)selectionRows.delete(id);
    const checked=new Set(selectionRows.keys());
    selection.set({checked,rangeStart:""});
    progress.set({done:total-checked.size,total,values,action});
    lastChanged=ids.at(-1)!;
    if(action==="delete"&&ids.includes(detail()))leaveDetail();
   },current));
   if(!complete||!ownsSelection())return false;
   clear();return true;
  }catch{return false;}
 }
 function choose(row:TaskRow,range=false){
  if(busy()||progress())return;
  const next=selectRange(selection(),rows(),row.taskId,range);
  for(const item of rows()){
   const {taskId,revision,seriesId,parentId}=item;
   if(next.checked.has(taskId))selectionRows.set(taskId,{taskId,revision,seriesId,parentId});
   else selectionRows.delete(taskId);
  }
  selecting.set(true);selection.set(next);
 }
 async function undo(){
  if(!await commit())return;
  const item=(await api.history(lastChanged)).items[0];if(item)await execute(()=>api.undo(item));
 }
 const common=():Item[]=>[
  {icon:"reeflat-arrow-up-wide-narrow",label:t("sortBy"),children:sorts.map((sort,i)=>({label:t(sortLabels[i]),checked:(filters().sort??"created")===sort,press:()=>apply({...filters(),sort})}))},
  {icon:"reeflat-list",label:t("groupBy"),children:([undefined,"project","section","priority","date"] as const).map((value,i)=>({label:t(["noGrouping","list","section","priority","dueDate"][i]),checked:group()===value,press:async()=>{if(await commit()){clear();group.set(value);}}}))},
  {icon:"reeflat-tasks",label:t(selecting()?"exitSelection2":"selectTasks"),press:()=>clear(!selecting())},
  {icon:"reeflat-undo",label:t("undoLastChange"),disabled:ctx.locked||!lastChanged,press:undo},
  {icon:"reeflat-add",label:t("addTask"),disabled:ctx.locked,press:focusQuick},
  {icon:"reeflat-repeat",label:t("newRecurringTask2"),disabled:ctx.locked,press:()=>command("new-series")},
  {icon:"reeflat-refresh",label:t("refresh"),press:()=>load()}
 ];
 function actions(row:TaskRow):Item[]{
  const id=row.taskId;
  if(row.deletedAt)return [{icon:"reeflat-undo",label:t("restoreTask2"),disabled:ctx.locked,press:()=>command("restore-task",id)}];
  const done=row.statusKey==="completed";
  return [
   {icon:"reeflat-rename",label:t("editTask"),press:()=>inspect(row)},
   {icon:"reeflat-check",label:t(done?"markIncomplete":"completeTask"),disabled:ctx.locked||!!row.seriesId&&done||!["open","completed"].includes(row.statusKey),press:()=>complete(row)},
   {icon:"reeflat-sun",label:t("addToTodayPlan"),disabled:ctx.locked,press:async()=>{if(await commit())await execute(async()=>api.save(await api.read(id),{planDay:localDay(),someday:false,deferUntil:null}));}},
   {icon:"reeflat-tasks",label:t("selectMultipleTasks"),disabled:!!row.seriesId,press:()=>choose(row)},
   {icon:"reeflat-repeat",label:t(row.seriesId?"repeatRule":"setRepeat"),disabled:ctx.locked||row.statusKey!=="open",press:()=>command(row.seriesId?"future-rule":"new-series",id)},
   ...row.seriesId&&row.statusKey==="open"?[{icon:"reeflat-repeat",label:t("recurringActions"),disabled:ctx.locked,press:()=>command("series-actions",id)}]:[],
   {icon:"reeflat-link",label:t("sources"),press:()=>command("open-source-references",id)},
   {icon:"reeflat-delete",label:t("moveToTrash"),danger:true,disabled:ctx.locked||!!row.seriesId,press:()=>command("delete-task",id)}
  ];
 }
 async function menu(node:ViewRef,items:Item[],workspace?:Item[]){
  const at=await node.measure();if(at)contextMenu(workspace?.length?"panel":"button",{x:at.pagePosition.x,y:at.pagePosition.y+at.bounds.size.height},items,workspace??[],p.locale,node);
 }
 const name=(value:TaskCollection)=>translate(p.locale,names[value]);
 const nav=(value:TaskCollection)=><Action ctx={ctx} icon={icons[value]} label={name(value)} active={!scope()&&collection()===value} press={()=>navigate(value)}/>;
 let searchRef:ViewRef;
 const searchFocused=signal(false);
 function input(value:string){
  search.set(value);clearTimeout(searchTimer);
  if(!searching)searchTimer=setTimeout(()=>{if(query()!==value.trim()){clear();query.set(value.trim());}},180);
 }
 const manager=(kind:"project"|"tag"|"section"|"saved-view",only=true,launcher?:ViewRef,close?:()=>Promise<boolean>)=><Action ctx={ctx} only={only} caption={t("organizationDetail."+kind)} label={t("manageOrganization."+kind)} icon={only?kind==="section"?"reeflat-add":"reeflat-settings":kind==="tag"?"reeflat-tag":kind==="saved-view"?"reeflat-settings":"reeflat-folder-open"} press={async node=>{if(!close||await close())await manage(ctx,launcher??node,kind);}}/>;
 function sidebarPanel(){
  return <View style={{width:side(),padding:12,borderRightWidth:compact()?0:1,borderColor:theme()["border-soft"]}}>
   <View class="flex-row items-center" style={{gap:4,marginBottom:8,minHeight:touch?48:36}}>
    {compact()&&<Action ctx={ctx} label={t("backToTasks")} only icon="reeflat-chevron-left" press={()=>navigation.set(false)}/>}
    <View style={{flex:1,borderRadius:6,backgroundColor:theme()["accent-soft"]}}><Action ctx={ctx} label={t("addTask")} icon="reeflat-add" accent grow disabled={ctx.locked} press={focusQuick}/></View>
   </View>
   <View class="flex-row items-center" style={{gap:6,borderWidth:1,borderRadius:6,paddingHorizontal:10,height:touch?46:36,marginBottom:12,borderColor:searchFocused()?theme().accent:"transparent",backgroundColor:theme()["surface-soft"]}}>
    <Icon name="reeflat-search" size={16} color={muted()}/><Input variant="joined" ref={node=>searchRef=node} accessibilityLabel={t("searchTaskTitles")} value={search()} placeholder={t("searchTasks")} onFocus={()=>searchFocused.set(true)} onBlur={()=>searchFocused.set(false)}
     onChange={e=>input(e.value)} onCompositionChange={e=>{searching=e.composing;input(search());}} onSubmit={()=>{if(!searching)navigation.set(false);}}
     style={{flex:1,height:touch?44:34}}/>
    {!!search()&&<Action ctx={ctx} only icon="reeflat-close" label={zh?"清除搜索":"Clear search"} press={()=>{input("");searchRef.focus();}}/>}
   </View>
   <Scroll style={{flex:1}}><View style={{gap:4}}>
    {(["inbox","plan","today","upcoming","all"] as const).map(nav)}
    <Action ctx={ctx} label={t("otherCollections")} icon={expanded()?"reeflat-chevron-down":"reeflat-chevron-right"} press={()=>expanded.set(!expanded())}/>
    {(expanded()||["someday","deferred"].includes(collection()))&&<>{nav("someday")}{nav("deferred")}</>}
    {(["project","tag","saved-view"] as const).map(kind=>{
     const source=kind==="project"?projects:kind==="tag"?tags:views;
     return <>{(!!source.rows().length||source.failed())&&<View style={{marginTop:12}}>
      <View class="flex-row items-center"><Text style={{flex:1,fontSize:13,color:muted()}}>{t("organization."+kind)}</Text>{manager(kind)}{kind==="project"&&manager("section")}</View>
      {source.rows().map(row=><View class="flex-row items-center" style={{gap:4,paddingLeft:8}}>
       <Icon name={kind==="project"?row.favorite?"reeflat-flag":"reeflat-folder-open":kind==="tag"?"reeflat-tag":"reeflat-settings"} size={15} color={row.color||muted()}/>
       <Action ctx={ctx} grow active={scope()===row.name} label={row.name} press={()=>{
        const options:TaskQuery=kind==="saved-view"?JSON.parse(row.query!):{collection:"all",...kind==="project"?{projectId:row.projectId}:{tagId:row.tagId}};
        return navigate(options.collection,row.name,options);
       }}/>
      </View>)}{source.more()}
     </View>}</>;
    })}
   </View></Scroll>
   <View style={{paddingTop:8,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
    {nav("completed")}{nav("trash")}
    <Action ctx={ctx} label={t("manage")} icon="reeflat-settings" press={node=>popup(ctx,node,t("manageListsAndTags"),close=><>{manager("project",false,node,close)}{manager("section",false,node,close)}{manager("tag",false,node,close)}{manager("saved-view",false,node,close)}</>,480,undefined,"center")}/>
   </View>
   {!compact()&&<View class="absolute" style={{right:-4,top:0,bottom:0}}><SidebarSeparator name={t("resizeTaskSidebar")} width={sidebar()} container={width()} min={160} max={640} onResize={sidebar.set} onCommit={resize}/></View>}
  </View>;
 }
 function groupKey(row:TaskRow){
  switch(group()){
   case "project":return row.projectId;
   case "section":return row.sectionId;
   case "priority":return row.priorityOrder;
   case "date":return row.dueAt&&localDay(new Date(row.dueAt));
  }
 }
 function groupLabel(row:TaskRow){
  switch(group()){
   case "project":return projects.rows().find(item=>item.projectId===row.projectId)?.name??t("noList");
   case "section":return sections.rows().find(item=>item.sectionId===row.sectionId)?.name??t("noSection");
   case "priority":return t(row.priorityKey?row.priorityKey+"2":"noPriority");
   case "date":return row.dueAt?localDay(new Date(row.dueAt)):t("noDeadline");
   default:return "";
  }
 }
 function date(row:TaskRow){
  const value=row.dueAt??row.startAt;if(!value)return null;
  const stamp=new Date(value),due=taskDueState(row.dueAt,row.statusKey);
  const day=localDay(stamp),time=String(stamp.getHours()).padStart(2,"0")+":"+String(stamp.getMinutes()).padStart(2,"0");
  return <Text style={{fontSize:12,color:due?theme()["due-color"]:muted()}}>{(row.dueAt?t("due"):"")+(day===localDay()?t("today"):day.slice(5).replace("-","/"))+" "+time}</Text>;
 }
 function entry(row:TaskRow,index:number){
  const done=row.statusKey==="completed",hover=signal(false),label=groupLabel(row),id=row.taskId;
  let origin:ViewRef;
  const check=(select:boolean,checked:boolean)=><TaskCheck ctx={ctx} label={t(select?"select":done?"markIncomplete2":"completeTask2")+row.title} checked={checked} priority={select?null:row.priorityKey}
   disabled={select?!!row.seriesId||busy()||!!progress():ctx.locked||!!row.deletedAt||!!row.seriesId&&row.statusKey!=="open"||!["open","completed"].includes(row.statusKey)}
   press={shift=>select?choose(row,shift):complete(row)}/>;
  return <View>
   {!!label&&(!index||!rows()[index-1]||groupKey(rows()[index-1])!==groupKey(row))&&<Text style={{padding:8,fontSize:13,fontWeight:600,color:muted()}}>{label}</Text>}
   <View class="flex-row items-center" onMouseEnter={()=>hover.set(true)} onMouseLeave={()=>hover.set(false)} onContextMenu={event=>contextMenu("panel",event.pagePosition,actions(row),p.workspaceMenu?.()??[],p.locale,origin)}
    style={{paddingHorizontal:8,minHeight:touch?48:36,gap:touch?4:8,borderRadius:6,backgroundColor:(selecting()?selection().checked.has(id):detail()===id)?theme()["row-selected-bg"]:hover()?theme()["row-hover-bg"]:"transparent"}}>
    {selecting()&&check(true,selection().checked.has(id))}{check(false,done)}
    <View role="button" ref={node=>origin=node} focusable focusVisibleStyle={ring()} accessibilityLabel={row.title} class="flex-row items-center" style={{flex:1,minHeight:touch?44:32,gap:8}}
     onPress={event=>{const mods=event.modifiers;if(selecting()||mods.shift||mods.control||mods.platform)choose(row,mods.shift);else run(()=>inspect(row));}}>
     <Text style={{...line(),flex:1,fontSize:14,color:done?muted():theme().text,textDecorationLine:done?"line-through":"none"}}>{row.title}</Text>
     {row.seriesId&&<Icon name="reeflat-repeat" size={14} color={muted()}/>}
     {!compact()&&taskTags(row.tagIds).filter(id=>id!==filters().tagId).slice(0,1).map(id=><Text style={{...line(),maxWidth:80,fontSize:12,color:muted()}}>{tags.rows().find(tag=>tag.tagId===id)?.name??""}</Text>)}
     {date(row)}
    </View>
    <View style={{position:touch||hover()?undefined:"absolute",right:touch||hover()?undefined:4,opacity:touch||hover()?1:0}}><Action ctx={ctx} label={t("actions")+row.title} icon="reeflat-more" only press={node=>menu(node,actions(row))}/></View>
   </View>
  </View>;
 }
 const chips=()=>Object.entries(filters()).filter(([key])=>!["sort","descending"].includes(key)).map(([key,value])=>{
  const source=key==="projectId"?projects:key==="sectionId"?sections:key==="tagId"?tags:undefined;
  if(source)return source.options().find(([id])=>id===value)?.[1]??t(key==="projectId"?"inbox":key==="tagId"?"selectedTag":"selectedSection");
  return key.startsWith("due")?String(value).slice(0,10):t(String(value??"none"));
 }).join(" · ");
 function list(){
  return <View class="flex-1">
   <View class="flex-row items-center" style={{gap:4,paddingHorizontal:16,paddingVertical:touch?4:12,minHeight:touch?48:undefined}}>
    {compact()&&<Action ctx={ctx} label={t("taskNavigation")} icon="reeflat-chevron-left" only press={async()=>{if(await commit())navigation.set(true);}}/>}
    <Text style={{...line(),flex:1,fontSize:20,fontWeight:600}}>{scope()||name(collection())}</Text>
    <Action ctx={ctx} only icon="reeflat-settings" label={t(compact()?"listSettings":"filterAndSort")} press={node=>popup(ctx,node,t("filterAndSort"),close=><Filters ctx={ctx} current={filters()} query={request()} actions={common().filter((_,i)=>i!==0&&(i!==4||!showQuick()))} apply={apply} close={close}/>,480,undefined,"filter")}/>
    {!compact()&&<Action ctx={ctx} only label={t("taskOptions")} icon="reeflat-more" press={node=>menu(node,common(),p.workspaceMenu?.())}/>}
   </View>
   {!!chips()&&<View class="flex-row items-center" style={{paddingHorizontal:16}}><Text style={{...line(),flex:1,color:muted()}}>{chips()}</Text><Action ctx={ctx} label={t("clearFilters")} press={()=>apply({})}/></View>}
   {selecting()&&!progress()&&<BatchTools ctx={ctx} rows={selectedRows()} trash={collection()==="trash"} apply={batch} exit={()=>clear()}/>}
   {!!progress()&&<View class="flex-row items-center flex-wrap" style={{paddingHorizontal:12,gap:8}}>
    <Text style={{color:muted()}}>{translate(zh,"tasks.batchProgress",[progress()!.done,progress()!.total])}</Text>
    {!busy()&&selection().checked.size>0&&<Action ctx={ctx} disabled={api.uncertain} label={t("continueBatch")} press={()=>batch(progress()!.values,progress()!.action)}/>}
    {!busy()&&<Action ctx={ctx} label={t("exitSelection")} press={()=>clear()}/>}
   </View>}
   {failed()&&<Action ctx={ctx} label={t("reloadTasks")} press={()=>window.retry()}/>}
   <View class="flex-1" style={{paddingHorizontal:8}}>
    {!rows().length?<Text style={{paddingHorizontal:8,paddingVertical:16,color:muted()}}>{page()?t("noTasks"):cold()?t("loadingTasks"):""}</Text>:
     <StreamList rows={rows()} identify={row=>row.taskId} render={entry} onVisible={window.mark} enabled={p.active&&p.available}
      estimatedItemSize={touch?48:36} onStart={()=>void step(true)} onEnd={()=>void step()}
      header={()=>window.back()?<Action ctx={ctx} label={t("previousTasks")} disabled={reading()} press={()=>step(true)}/>:null}
      footer={()=>window.more()?<Action ctx={ctx} label={t("moreTasks")} disabled={reading()} press={()=>step()}/>:null}/> }
   </View>
   {showQuick()&&<View class="flex-row items-center" style={{gap:8,paddingHorizontal:16,paddingVertical:10,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
    <Input accessibilityLabel={t("addTask")} ref={node=>quick=node} value={title()} readonly={ctx.locked} placeholder={t("addTask")} onChange={event=>quickTitle(event.value)}
     onSubmit={()=>void createQuick()} onCompositionChange={event=>composing=event.composing} focusStyle={{borderColor:theme().accent,backgroundColor:theme()["input-bg"]}}
     style={{flex:1,height:touch?44:36,borderRadius:6,borderWidth:1,borderColor:"transparent",color:theme().text,paddingHorizontal:12,placeholderColor:muted(),backgroundColor:theme()["surface-soft"]}}/>
    <View role="button" focusable accessibilityLabel={t("createTask")} disabled={ctx.locked||!title().trim()} onPress={()=>void createQuick()} class="items-center justify-center" focusVisibleStyle={ring()}
     style={{width:touch?48:36,height:touch?48:36,borderRadius:parseFloat(theme()["button-radius"]),borderCurve:"continuous",backgroundColor:title().trim()?controlColors(theme()).primary.background:theme()["surface-soft"]}}>
     <Icon name="reeflat-add" color={title().trim()?controlColors(theme()).primary.color:muted()}/>
    </View>
   </View>}
  </View>;
 }
 function options(close:()=>Promise<boolean>){
  const row=selected()!,disabled=ctx.locked||!!row.deletedAt||!!row.seriesId&&row.statusKey!=="open";
  return <>
   {!!p.assistant&&p.available&&!row.deletedAt&&<Action ctx={ctx} label={t("shareWithAssistant")} icon="reeflat-assistant" disabled={dirty||!row.title.trim()} press={async()=>{if(await close()&&selected()?.taskId===row.taskId&&!selected()?.deletedAt&&!dirty&&p.available)await p.assistant?.share({pluginKey:"tasks",entityId:row.taskId,title:row.title.slice(0,80)});}}/>}
   {actions(row).slice(row.deletedAt?0:1).map(action=><Action ctx={ctx} label={action.label} icon={action.icon} danger={action.danger} disabled={action.disabled} press={async()=>{if(await close())await action.press?.();}}/>)}
   <TaskParent ctx={ctx} row={row} disabled={disabled} close={close}/><TaskHistory ctx={ctx} row={row} disabled={disabled} close={close}/>
  </>;
 }
 function details(){
  return <View style={{width:pane()<=719?pane():Math.min(600,pane()*.5),borderLeftWidth:pane()<=719?0:1,borderColor:theme()["border-soft"]}}>
   <View class="flex-row items-center" style={{height:touch?48:52,paddingHorizontal:12}}>
    {pane()<=719&&<Action ctx={ctx} label={t("backToTasks")} only icon="reeflat-chevron-left" press={back}/>}
    <View style={{flex:1}}/><Action ctx={ctx} label={t("currentTaskActions")} only icon="reeflat-more" press={node=>popup(ctx,node,t("currentTaskActions"),options)}/>
    {pane()>719&&<Action ctx={ctx} label={t("closeTaskDetails")} only icon="reeflat-close" press={back}/>}
   </View>
   <TaskDetails titleRange={()=>titleRange} rememberTitleRange={value=>titleRange=value} ctx={ctx} row={selected()!} bind={save=>flush=save} dirty={value=>{dirty=value;updateProtection();}} authoritative={p.syncPolicy==="hub-authoritative"}
    complete={()=>complete(selected()!)} command={op=>run(()=>command(op,detail()))}/>
  </View>;
 }
 const showMain=computed(()=>!compact()||!navigation());
 return <View class="flex-1 flex-row" style={{overflow:"hidden",backgroundColor:theme().surface}} onLayout={event=>{const measured=event.bounds.size.width;if(measured>0)width.set(measured);}}>
  {(!compact()||navigation())&&sidebarPanel()}
  {showMain()&&<View class="flex-1">
   {!!problem()&&<View class="flex-row items-center" style={{paddingHorizontal:16,paddingVertical:8}}><Text role="alert" style={{flex:1,color:theme().danger}}>{taskError(problem(),zh)}</Text>
    {api.uncertain&&<Action ctx={ctx} label={t("checkSave")} press={async()=>{const saved=await api.reconcile();if(isTaskRow(saved)&&saved.title===title())quickTitle("");problem.set(undefined);revision.set(revision()+1);}}/>}
   </View>}
   <View class="flex-1 flex-row">{(!detail()||pane()>719)&&list()}{!!detail()&&details()}</View>
  </View>}
 </View>;
}
