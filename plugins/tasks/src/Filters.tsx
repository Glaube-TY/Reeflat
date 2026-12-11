import {translate} from '../i18n/messages.mts';
import {useId,useRef,useState} from 'react';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import type {MenuAction} from '../../../sdk/plugin/menu-react';
import {mobilePressFeedback} from '../../../sdk/plugin/page-react';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import type {TasksClient} from './client';
import type {TaskQuery,TaskSort} from './collections';
import type {TaskOperations} from './Details';
import {useOrganizations,OrganizationManager} from './Organization';
export type TaskFilters=Pick<TaskQuery,'projectId'|'sectionId'|'tagId'|'priority'|'status'|'dueFrom'|'dueUntil'|'sort'|'descending'>;
export function TaskFiltersButton({api,zh,compact,filter,apply,request,version,disabled,operations,onChange,listActions}:{
 api:TasksClient;zh:boolean;compact:boolean;filter:TaskFilters;apply:(value:TaskFilters)=>Promise<void>;request:TaskQuery;version:number;disabled:boolean;operations:TaskOperations;onChange:()=>void;listActions?:MenuAction[];
}){
 const projects=useOrganizations(api,'project',version),tags=useOrganizations(api,'tag',version),sections=useOrganizations(api,'section',version,filter.projectId??undefined);
 const [name,setName]=useState(''),[error,setError]=useState(false),[saving,setSaving]=useState(false);
 const sheet=useRef<DialogControl>(null),sortId=useId();
 const title=compact?(translate(zh, "tasks.listSettings")):(translate(zh, "tasks.filterAndSort"));
 const all=translate(zh, "tasks.all"),anyDate=translate(zh, "tasks.anyDate");
 const grouping=listActions?.find(action=>action.key==='group');
 const descending=filter.descending??['created','completed'].includes(filter.sort??'created');
 const advancedCount=[filter.projectId,filter.sectionId,filter.tagId,filter.dueFrom,filter.dueUntil].filter(value=>value!==undefined).length;
 const from=filter.dueFrom?new Date(filter.dueFrom).toLocaleDateString('en-CA'):'';
 const through=filter.dueUntil?new Date(new Date(filter.dueUntil).valueOf()-1).toLocaleDateString('en-CA'):'';
 const set=(key:keyof TaskFilters,value:unknown)=>{
  const next={...filter,[key]:value};
  if(value===undefined)delete next[key];
  if(key==='projectId')delete next.sectionId;
  void apply(next);
 };
 async function save(){
  if(disabled||saving||api.uncertain||!name.trim())return;
  setSaving(true);
  try{
   const query={...request};delete query.cursor;delete query.viewId;
   await operations.run('filter',()=>api.writeOrganization('saved-view',null,{name:name.trim(),sortKey:Date.now(),query:JSON.stringify(query)}));
   setName('');setError(false);onChange();
  }catch{setError(true);}finally{setSaving(false);}
 }
 return <DialogTrigger label={title} variant="ghost" size="icon" control={sheet} options={{position:compact?'bottom':'center',initialFocus:compact?'h2':'select',beforeClose:()=>!saving}}
  content={<section className="tasks-filter-panel" {...(compact?mobilePressFeedback:undefined)}>
   <header>
    <h2 tabIndex={-1}>{title}</h2>
    {Object.keys(filter).length>0&&<button type="button" data-rf-variant="text" onClick={()=>void apply({})}>{translate(zh, "tasks.clearFilters")}</button>}
   </header>
   <label className="tasks-filter-field"><span className="tasks-menu-label"><Icon name="reeflat-square-check"/><span>{translate(zh, "tasks.status")}</span></span>
    <select value={filter.status??''} onChange={e=>set('status',e.target.value||undefined)}>
     {[['',all],['open',translate(zh, "tasks.open")],['completed',translate(zh, "tasks.completed")],['skipped',translate(zh, "tasks.skipped")]].map(([value,label])=><option key={value} value={value}>{label}</option>)}
    </select>
   </label>
   <label className="tasks-filter-field"><span className="tasks-menu-label"><Icon name="reeflat-flag"/><span>{translate(zh, "tasks.priority")}</span></span>
    <select value={filter.priority===null?'none':filter.priority??''} onChange={e=>set('priority',e.target.value==='none'?null:e.target.value||undefined)}>
     {[['',all],['none',translate(zh, "tasks.none")],['high',translate(zh, "tasks.high")],['medium',translate(zh, "tasks.medium")],['low',translate(zh, "tasks.low")]].map(([value,label])=><option key={value} value={value}>{label}</option>)}
    </select>
   </label>
   <div className="tasks-filter-field">
    <label className="tasks-menu-label" htmlFor={sortId}><Icon name="reeflat-list-ordered"/><span>{translate(zh, "tasks.sort")}</span></label>
    <div className="tasks-filter-sort">
     <select id={sortId} aria-label={translate(zh, "tasks.taskSort")} value={filter.sort??'created'} onChange={e=>set('sort',e.target.value as TaskSort)}>
      {[['created',translate(zh, "tasks.created")],['manual',translate(zh, "tasks.manual")],['title',translate(zh, "tasks.title")],['due',translate(zh, "tasks.deadline")],['priority',translate(zh, "tasks.priority")],['completed',translate(zh, "tasks.completed2")]].map(([value,label])=><option key={value} value={value}>{label}</option>)}
     </select>
     <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "tasks.descending")} aria-pressed={descending}
      title={descending?(translate(zh, "tasks.descendingSwitchToAscending")):(translate(zh, "tasks.ascendingSwitchToDescending"))}
      onClick={()=>set('descending',!descending)}><Icon name="reeflat-arrow-up-wide-narrow"/></button>
    </div>
   </div>
   <details className="tasks-filter-advanced">
    <summary><span className="tasks-menu-label"><Icon name="reeflat-list"/><span>{translate(zh, "tasks.listsTagsAndDeadlines")}{advancedCount>0&&<small> · {advancedCount}</small>}</span></span><Icon name="reeflat-chevron-down"/></summary>
    <label className="tasks-filter-field"><span className="tasks-menu-label"><Icon name="reeflat-folder-open"/><span>{translate(zh, "tasks.list")}</span></span>
     <select aria-label={translate(zh, "tasks.filterList")} value={filter.projectId===null?'inbox':filter.projectId??''} onChange={e=>set('projectId',e.target.value==='inbox'?null:e.target.value||undefined)}>
      <option value="">{all}</option><option value="inbox">{translate(zh, "tasks.inbox")}</option>{projects.rows.map(row=><option key={row.projectId} value={row.projectId}>{row.name}</option>)}
     </select>
    </label>
    {projects.cursor&&<button type="button" data-rf-variant="text" onClick={()=>void projects.load(projects.cursor!)}>{translate(zh, "tasks.moreLists")}</button>}
    {filter.projectId&&<label className="tasks-filter-field"><span className="tasks-menu-label"><Icon name="reeflat-layers"/><span>{translate(zh, "tasks.section")}</span></span>
     <select aria-label={translate(zh, "tasks.filterSection")} value={filter.sectionId??''} onChange={e=>set('sectionId',e.target.value||undefined)}>
      <option value="">{all}</option>{sections.rows.filter(row=>row.projectId===filter.projectId).map(row=><option key={row.sectionId} value={row.sectionId}>{row.name}</option>)}
     </select>
    </label>}
    <label className="tasks-filter-field"><span className="tasks-menu-label"><Icon name="reeflat-tag"/><span>{translate(zh, "tasks.tag")}</span></span>
     <select aria-label={translate(zh, "tasks.filterTag")} value={filter.tagId??''} onChange={e=>set('tagId',e.target.value||undefined)}>
      <option value="">{all}</option>{tags.rows.map(row=><option key={row.tagId} value={row.tagId}>{row.name}</option>)}
     </select>
    </label>
    {tags.cursor&&<button type="button" data-rf-variant="text" onClick={()=>void tags.load(tags.cursor!)}>{translate(zh, "tasks.moreTags")}</button>}
    <label className="tasks-filter-field"><span className="tasks-menu-label"><Icon name="reeflat-calendar"/><span>{translate(zh, "tasks.dueFrom")}</span></span>
     <span className="tasks-filter-date">
      <input type="date" value={from} max={through||undefined} onChange={e=>set('dueFrom',e.target.value?new Date(e.target.value+'T00:00:00').toISOString():undefined)}/>
      {!from&&<span aria-hidden="true">{anyDate}</span>}
     </span>
    </label>
    <label className="tasks-filter-field"><span className="tasks-menu-label"><Icon name="reeflat-calendar"/><span>{translate(zh, "tasks.dueThrough")}</span></span>
     <span className="tasks-filter-date">
      <input type="date" value={through} min={from||undefined} onChange={e=>{
       const date=e.target.value?new Date(e.target.value+'T00:00:00'):null;
       if(date)date.setDate(date.getDate()+1);
       set('dueUntil',date?.toISOString());
      }}/>
      {!through&&<span aria-hidden="true">{anyDate}</span>}
     </span>
    </label>
   </details>
   <details className="tasks-filter-save">
    <summary><span className="tasks-menu-label"><Icon name="reeflat-bookmark"/><span>{translate(zh, "tasks.saveCurrentFilter")}</span></span><Icon name="reeflat-chevron-down"/></summary>
    <form onSubmit={e=>{e.preventDefault();void save();}}>
     <input aria-label={translate(zh, "tasks.filterName")} placeholder={translate(zh, "tasks.filterName")} enterKeyHint="done" value={name} disabled={disabled||saving} onChange={e=>setName(e.target.value)}
      onKeyDown={e=>{if(e.key==='Enter'&&(e.nativeEvent.isComposing||e.keyCode===229))e.preventDefault();}}/>
     <button type="submit" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "tasks.saveFilter")} title={translate(zh, "tasks.saveFilter")}
      disabled={disabled||saving||api.uncertain||!name.trim()}><Icon name="reeflat-check"/></button>
    </form>
   </details>
   {error&&<p role="alert">{translate(zh, "tasks.filterSaveIncomplete")}</p>}
   <DialogTrigger label={translate(zh, "tasks.manageSavedFilters")} variant="text" options={{position:compact?'bottom':'center'}}
    content={()=><OrganizationManager api={api} kind="saved-view" zh={zh} disabled={disabled} operations={operations} onChange={onChange}/>}><Icon name="reeflat-settings"/>{translate(zh, "tasks.manageFilters")}</DialogTrigger>
   {listActions&&<details>
    <summary><span className="tasks-menu-label"><Icon name="reeflat-more"/><span>{translate(zh, "tasks.listActions")}</span></span><Icon name="reeflat-chevron-down"/></summary>
    {grouping&&<label className="tasks-filter-field"><span className="tasks-menu-label"><Icon name="reeflat-layers"/><span>{grouping.label}</span></span>
     <select aria-label={grouping.label} value={grouping.children?.find(option=>option.checked)?.key}
      onChange={e=>grouping.children?.find(option=>option.key===e.currentTarget.value)?.run?.()}>
      {grouping.children?.map(option=><option key={option.key} value={option.key}>{option.label}</option>)}
     </select>
    </label>}
    <div className="tasks-option-actions">
     {listActions.filter(action=>!action.children).map(action=><button key={action.key} type="button" data-rf-variant="ghost" disabled={saving||action.disabled} onClick={()=>{
      sheet.current?.close();
      requestAnimationFrame(()=>action.run?.());
     }}>{action.icon&&<Icon name={action.icon}/>}<span>{action.label}</span></button>)}
    </div>
   </details>}
  </section>}><Icon name="reeflat-settings"/></DialogTrigger>;
}
