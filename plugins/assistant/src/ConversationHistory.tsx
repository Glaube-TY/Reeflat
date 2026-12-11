import {useEffect,useLayoutEffect,useRef,useState,type MouseEvent} from 'react';
import {newReeflatId,OperationError} from '@reeflat/contracts';
import {translate} from '../i18n/messages.mts';
import {executionStepDetails,toolLabels} from './ExecutionTimeline';
import type {ExecutionStep} from './types';
import {Icon} from '../../../sdk/plugin/icons-react';
import {useAssistantNavigation,type AssistantBridge} from '../../../sdk/plugin/assistant-react';
import {useContextMenu,type MenuAction} from '../../../sdk/plugin/menu-react';
import {confirm,notify,openDialog,type CloseReason} from '../../../sdk/plugin/ui.js';
import type {AgentLocale,ConversationGroup,Session,SessionSummary} from './types';

type HistoryCategory='recent'|'archived';

type NameEdit=(
 {kind:'conversation';target:SessionSummary}|
 {kind:'group';target:ConversationGroup}|
 {kind:'create';id:string;target?:SessionSummary}
)&{text:string;error?:boolean};

export type ConversationUpdate={title?:string;pinned?:boolean;archived?:boolean;groupId?:string};

async function verified<Result>(write:()=>Promise<Result>,read:()=>Promise<Result|undefined>){
 try{return await write();}
 catch(error){
  if(error instanceof OperationError&&error.code==='plugin_outcome_unknown'){
   const outcome=await read().catch(()=>undefined);
   if(outcome!==undefined)return outcome;
  }
  throw error;
 }
}

export function useConversationHistory(bridge:AssistantBridge|null,sessions:SessionSummary[],active:boolean,locale:AgentLocale,adopt:(items:SessionSummary[])=>void){
 const request=bridge?.request,zh=locale==='zh';
 const [category,setCategory]=useState<HistoryCategory>('recent');
 const [queries,setQueries]=useState<Record<HistoryCategory,string>>({recent:'',archived:''});
 const scrollPositions=useRef<Record<HistoryCategory,number>>({recent:0,archived:0});
 const [search,setSearch]=useState<{query:string;sessions:SessionSummary[];failed?:boolean}>();
 const [groups,setGroups]=useState<ConversationGroup[]>([]),[groupsFailed,setGroupsFailed]=useState(false);
 const [collapsed,setCollapsed]=useState<Set<string>>(()=>new Set());
 const [edit,setEditState]=useState<NameEdit>(),[saving,setSaving]=useState(false);
 const editRef=useRef<NameEdit|undefined>(undefined),writing=useRef(false);
 const query=queries[category],term=query.trim();
 const setQuery=(value:string)=>setQueries(previous=>({...previous,[category]:value}));
 const setEdit=(next:NameEdit|undefined)=>{editRef.current=next;setEditState(next);};
 useEffect(()=>{
  if(!active||!request)return;
  let stopped=false;
  void request<ConversationGroup[]>('groups.list').then(items=>{
   if(!stopped){setGroups(items);setGroupsFailed(false);}
  }).catch(()=>{if(!stopped)setGroupsFailed(true);});
  return()=>{stopped=true;};
 },[active,request,bridge?.configurationEpoch]);
 useEffect(()=>{
  if(!active||!request||!term)return;
  let current=true;
  const timer=window.setTimeout(()=>{
   void request<SessionSummary[]>('sessions.search',{query:term}).then(matches=>{
    if(current)setSearch({query:term,sessions:matches});
   }).catch(()=>{if(current)setSearch({query:term,sessions:[],failed:true});});
  },220);
  return()=>{current=false;clearTimeout(timer);};
 },[active,request,term,sessions]);
 const matching=search?.query===term?search:undefined;
 const byID=term?new Set(matching?.sessions.map(session=>session.id)):undefined;
 const localSessions=sessions.filter(session=>!session.external);
 const currentSessions=localSessions.filter(session=>!!session.archived===(category==='archived'));
 const rows=currentSessions.filter(session=>!byID||byID.has(session.id))
  .sort((left,right)=>Number(!!right.pinned)-Number(!!left.pinned)||right.updatedAt.localeCompare(left.updatedAt));
 const archivedCount=category==='archived'?currentSessions.length:localSessions.length-currentSessions.length;
 const groupCounts=new Map<string,number>();
 for(const session of currentSessions){
  if(session.groupId)groupCounts.set(session.groupId,(groupCounts.get(session.groupId)??0)+1);
 }

 const change=async(target:SessionSummary,values:ConversationUpdate)=>{
  if(!request)throw Error('not_found');
  const summary=await verified(
   ()=>request<SessionSummary>('sessions.change',{id:target.id,revision:target.revision,...values}),
   async()=>{
    const current=await request<Session>('sessions.read',{id:target.id});
    if(Object.entries(values).every(([key,value])=>(current[key as keyof ConversationUpdate]??(typeof value==='boolean'?false:''))===value))return current;
   });
  adopt([summary]);bridge?.configurationChanged();
  return summary;
 };
 const refreshSessions=async()=>{if(request)adopt(await request<SessionSummary[]>('sessions.list'));};
 const saveName=async(explicit=false)=>{
  const draft=editRef.current;
  if(!draft)return true;
  if(!request||writing.current||draft.error&&!explicit)return false;
  const value=draft.text.trim();
  const original=draft.kind==='conversation'?draft.target.title:draft.kind==='group'?draft.target.name:undefined;
  if(value===original){setEdit(undefined);return true;}
  if(!value||draft.kind!=='conversation'&&[...value].length>60){setEdit({...draft,error:true});return false;}
  writing.current=true;setSaving(true);
  try{
   if(draft.kind==='conversation')await change(draft.target,{title:value});
   else{
    const id=draft.kind==='create'?draft.id:draft.target.id;
    const revision=draft.kind==='group'?draft.target.revision:undefined;
    const assignment=draft.kind==='create'&&draft.target?{id:draft.target.id,revision:draft.target.revision}:undefined;
    const group=await verified(
     ()=>revision===undefined?request<ConversationGroup>('groups.create',{id,name:value,...(assignment?{session:assignment}:{})}):request<ConversationGroup>('groups.update',{id,revision,name:value}),
     async()=>{
      const group=(await request<ConversationGroup[]>('groups.list')).find(item=>item.id===id&&item.name===value);
      if(group&&(!assignment||(await request<Session>('sessions.read',{id:assignment.id})).groupId===id))return group;
     });
    setGroups(previous=>previous.some(item=>item.id===id)?previous.map(item=>item.id===id?group:item):[...previous,group]);
    setCollapsed(previous=>{const next=new Set(previous);next.delete(id);return next;});
    if(assignment)await request<SessionSummary>('sessions.read',{id:assignment.id}).then(summary=>adopt([summary])).catch(()=>{});
    bridge?.configurationChanged();
   }
   setEdit(undefined);
   return true;
  }catch{
   setEdit({...draft,error:true});
   bridge?.configurationChanged();
   return false;
  }finally{writing.current=false;setSaving(false);}
 };
 const beforeClose=(reason:CloseReason)=>{
  if(writing.current)return false;
  if(reason==='escape'&&editRef.current){
   const origin=document.activeElement?.closest('[data-history-id],.assistant-history-content');
   setEdit(undefined);
   requestAnimationFrame(()=>origin?.querySelector<HTMLElement>('.assistant-history-open,[data-history-create],[data-history-back]')?.focus({preventScroll:true}));
   return false;
  }
  return saveName();
 };
 const guard=useRef(saveName);guard.current=saveName;
 useEffect(()=>bridge?.registerDraftGuard?.(()=>guard.current()),[bridge?.registerDraftGuard]);
 const removeGroup=async(group:ConversationGroup)=>{
  if(!request||writing.current)return;
  if(!await confirm({label:translate(zh,'assistant.deleteGroupNamed',[group.name]),message:translate(zh,'assistant.deleteGroupMessage'),confirmLabel:translate(zh,'assistant.delete'),cancelLabel:translate(zh,'assistant.keep'),tone:'danger'}))return;
  try{
   await verified(()=>request<boolean>('groups.delete',{id:group.id,revision:group.revision}),
    async()=>!(await request<ConversationGroup[]>('groups.list')).some(item=>item.id===group.id)?true:undefined);
   setGroups(previous=>previous.filter(item=>item.id!==group.id));
   await refreshSessions();
  }catch{notify(translate(zh,'assistant.cannotUpdateConversation'),{tone:'error',key:'assistant-group'});}
  finally{bridge?.configurationChanged();}
 };
 const toggleGroup=(id:string)=>setCollapsed(previous=>{const next=new Set(previous);if(next.has(id))next.delete(id);else next.add(id);return next;});
 return {category,setCategory,query,setQuery,rows,archivedCount,groupCounts,scrollPositions,loading:!!term&&!matching,failed:!!matching?.failed,
  groups,groupsFailed,collapsed,toggleGroup,edit,setEdit,saving,saveName,beforeClose,change,removeGroup};
}

function HistoryName({history,label,limit,focus}:{history:ReturnType<typeof useConversationHistory>;label:string;limit:number;focus:()=>void}){
 const draft=history.edit!,input=useRef<HTMLInputElement>(null),composing=useRef(false);
 useLayoutEffect(()=>{if(input.current?.getClientRects().length){input.current.focus();input.current.select();}},[]);
 return <input ref={input} className="assistant-history-name" type="text" aria-label={label} aria-invalid={draft.error||undefined} maxLength={limit} readOnly={history.saving}
  value={draft.text} onChange={event=>history.setEdit({...draft,text:event.target.value,error:false})}
  onCompositionStart={()=>{composing.current=true;}} onCompositionEnd={event=>{composing.current=false;if(document.activeElement!==event.currentTarget)void history.saveName();}}
  onBlur={()=>{if(!composing.current)void history.saveName();}} onKeyDown={event=>{
   if(event.key==='Enter'||event.key==='Escape')event.preventDefault();
   if(event.nativeEvent.isComposing||event.nativeEvent.keyCode===229||composing.current||history.saving)return;
   if(event.key==='Escape'){event.stopPropagation();history.setEdit(undefined);requestAnimationFrame(focus);}
   if(event.key==='Enter')void history.saveName(true).then(saved=>{if(saved)requestAnimationFrame(focus);});
  }}/>;
}

export function ConversationHistory({history,locale,selected,choose,remove,disabled,running,newConversation,collapse}:{history:ReturnType<typeof useConversationHistory>;locale:AgentLocale;selected?:string;choose:(id:string)=>void;remove:(session:SessionSummary)=>void;disabled:boolean;running:boolean;newConversation:()=>void;collapse?:()=>void}){
 const zh=locale==='zh';
 const bridge=useAssistantNavigation(),openMenu=useContextMenu(),root=useRef<HTMLDivElement>(null);
 const list=useRef<HTMLDivElement>(null),search=useRef<HTMLInputElement>(null);
 const {category,scrollPositions}=history,archived=category==='archived';
 const searchLabel=translate(zh,'assistant.searchConversations'),archiveLabel=translate(zh,'assistant.archivedConversations');
 useLayoutEffect(()=>{
  const node=list.current;
  if(!node)return;
  const restore=()=>{if(node.clientHeight)node.scrollTop=scrollPositions.current[category];};
  restore();
  const observer=new ResizeObserver(restore);
  observer.observe(node);
  return()=>observer.disconnect();
 },[category,scrollPositions]);
 const changeCategory=(next:HistoryCategory)=>{
  history.setCategory(next);
  requestAnimationFrame(()=>root.current?.querySelector<HTMLElement>(next==='archived'?'[data-history-back]':'[data-history-archive]')?.focus({preventScroll:true}));
 };
 const locked=disabled||history.saving;
 const titleOf=(item:SessionSummary)=>item.title||translate(zh,'assistant.newConversation');
 const restoreFocus=(id?:string)=>root.current?.querySelector<HTMLElement>(id?'[data-history-id="'+id+'"] .assistant-history-open':'[data-history-create],[data-history-back]')?.focus({preventScroll:true});
 const createGroup=(target?:SessionSummary)=>history.setEdit({kind:'create',id:newReeflatId(),target,text:''});
 const update=(item:SessionSummary,values:ConversationUpdate)=>void history.change(item,values)
  .then(()=>{if(item.id===selected&&values.archived!==undefined)history.setCategory(values.archived?'archived':'recent');})
  .catch(()=>{bridge?.configurationChanged();notify(translate(zh,'assistant.cannotUpdateConversation'),{tone:'error',key:'assistant-conversation'});});
 const sessionActions=(item:SessionSummary):MenuAction[]=>{
  const unavailable=locked||!!history.edit||item.id===selected&&running;
  const move=(id:string)=>{if(id!==(item.groupId??'')){update(item,{groupId:id});if(id&&history.collapsed.has(id))history.toggleGroup(id);}};
  return [
   {label:translate(zh,'assistant.renameConversation'),icon:'reeflat-rename',disabled:unavailable,run:()=>history.setEdit({kind:'conversation',target:item,text:item.title})},
   {label:translate(zh,item.pinned?'assistant.unpinConversation':'assistant.pinConversation'),icon:'reeflat-bookmark',disabled:unavailable,run:()=>update(item,{pinned:!item.pinned})},
   {label:translate(zh,'assistant.moveToGroup'),icon:'reeflat-move',disabled:unavailable,children:[
    ...history.groups.map(group=>({key:group.id,label:group.name,checked:group.id===item.groupId,run:()=>move(group.id)})),
    {label:translate(zh,'assistant.ungrouped'),checked:!item.groupId,run:()=>move('')},
    {label:translate(zh,'assistant.createGroupAndMove'),icon:'reeflat-add',group:'create',run:()=>createGroup(item)}]},
   {label:translate(zh,item.archived?'assistant.restoreConversation':'assistant.archiveConversation'),icon:item.archived?'reeflat-undo':'reeflat-folder-open',disabled:unavailable,run:()=>update(item,{archived:!item.archived})},
   {label:translate(zh,'assistant.exportConversationMarkdown'),icon:'reeflat-download',disabled:locked||!bridge,run:()=>{if(bridge)void exportMarkdown(bridge,item,zh);}},
   {label:translate(zh,'assistant.deleteConversation'),icon:'reeflat-delete',group:'delete',disabled:unavailable,run:()=>remove(item)},
  ];
 };
 const groupActions=(group:ConversationGroup):MenuAction[]=>[
  {label:translate(zh,'assistant.renameGroup'),icon:'reeflat-rename',disabled:locked||!!history.edit,run:()=>history.setEdit({kind:'group',target:group,text:group.name})},
  {label:translate(zh,'assistant.deleteGroup'),icon:'reeflat-delete',group:'delete',disabled:locked||!!history.edit,run:()=>void history.removeGroup(group)},
 ];
 function menu(event:MouseEvent<HTMLElement>,label:string,actions:MenuAction[],anchored=false){
  event.stopPropagation();
  if(!anchored&&event.target instanceof HTMLInputElement)return;
  event.preventDefault();
  const target=event.currentTarget,focus=anchored?target:target.querySelector<HTMLElement>('.assistant-history-open');
  const rect=(focus??target).getBoundingClientRect();
  openMenu({x:event.clientX||rect.left,y:event.clientY||rect.bottom,label,actions,returnFocus:focus,anchor:anchored?target:undefined,workbenchActions:!anchored});
 }
 const more=(label:string,actions:()=>MenuAction[])=><button type="button" className="assistant-history-more" data-rf-variant="ghost" data-rf-size="icon" aria-label={label} aria-haspopup="menu" aria-expanded={false}
  disabled={locked} onClick={event=>menu(event,label,actions(),true)}><Icon name="reeflat-more" size={16}/></button>;
 const renderRow=(item:SessionSummary)=>{
  const title=titleOf(item),current=selected===item.id,label=translate(zh,'assistant.conversationActionsNamed',[title]);
  const editing=history.edit?.kind==='conversation'&&history.edit.target.id===item.id;
  return <div key={item.id} className="assistant-history-row" data-history-id={item.id} data-selected={current||undefined} onContextMenu={event=>menu(event,label,sessionActions(item))}>
   {editing?<HistoryName history={history} label={translate(zh,'assistant.conversationTitle')} limit={80} focus={()=>restoreFocus(item.id)}/>:<>
    <button type="button" className="assistant-history-open" data-rf-variant="ghost" aria-current={current?'page':undefined} title={title} onClick={()=>choose(item.id)}>
     {item.pinned&&<span className="assistant-history-pin" role="img" aria-label={translate(zh,'assistant.pinnedConversation')} title={translate(zh,'assistant.pinnedConversation')}><Icon name="reeflat-bookmark" size={14}/></span>}
     <span className="assistant-history-title">{title}</span></button>
    {more(label,()=>sessionActions(item))}
   </>}
  </div>;
 };
 const groupIDs=new Set(history.groups.map(group=>group.id)),byGroup=new Map<string,SessionSummary[]>();
 for(const item of history.rows){
  const id=item.groupId&&groupIDs.has(item.groupId)?item.groupId:'';
  const rows=byGroup.get(id);
  if(rows)rows.push(item);else byGroup.set(id,[item]);
 }
 const ungrouped=byGroup.get('')??[];
 const newGroupName=history.edit?.kind==='create'&&<HistoryName history={history} label={translate(zh,'assistant.groupName')} limit={120} focus={()=>restoreFocus()}/>;
 return <div ref={root} className="assistant-history-content">
  <div className="assistant-history-tools">
   <div className="assistant-history-heading">
    {archived?<>
     <button type="button" data-history-back="" data-rf-variant="ghost" onClick={()=>changeCategory('recent')}><Icon name="reeflat-chevron-left" size={15}/><span>{translate(zh,'assistant.backToConversations')}</span></button>
     <span className="assistant-history-view-name">{archiveLabel}</span>
    </>:<button type="button" className="assistant-history-new" data-rf-variant="ghost" onClick={newConversation}><Icon name="reeflat-add" size={16}/>{translate(zh,'assistant.newConversation')}</button>}
    {collapse&&<button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh,'assistant.collapseConversations')} title={translate(zh,'assistant.collapseConversations')} onClick={collapse}><Icon name="reeflat-sidebar-collapse"/></button>}
   </div>
   <div className="assistant-history-search">
    <Icon name="reeflat-search" size={15}/>
    <input ref={search} type="search" maxLength={80} aria-label={searchLabel} placeholder={searchLabel} value={history.query} onChange={event=>history.setQuery(event.target.value)}/>
    {history.query&&<button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh,'assistant.clearConversationSearch')} onClick={()=>{history.setQuery('');search.current?.focus();}}><Icon name="reeflat-close" size={14}/></button>}
   </div>
  </div>
  {history.edit?.error&&<p className="assistant-history-feedback" role="alert">{translate(zh,'assistant.cannotSaveHistoryName')} <button type="button" data-rf-variant="text" onClick={()=>history.setEdit(undefined)}>{translate(zh,'assistant.cancelNameEdit')}</button></p>}
  {history.groupsFailed&&<p className="assistant-history-feedback" role="alert">{translate(zh,'assistant.cannotReadGroups')}</p>}
  <div ref={list} className="assistant-history-list" aria-label={translate(zh,'assistant.conversations')} aria-busy={history.loading}
   onScroll={event=>{if(event.currentTarget.clientHeight)scrollPositions.current[category]=event.currentTarget.scrollTop;}}>
   {archived?<div className="assistant-history-rows">{newGroupName}{history.rows.map(renderRow)}</div>:<>
    <section className="assistant-history-block" aria-label={translate(zh,'assistant.conversationGroups')}>
     <div className="assistant-section-header">
      <span>{translate(zh,'assistant.conversationGroups')}</span>
      <button type="button" data-history-create="" data-rf-variant="text" aria-label={translate(zh,'assistant.createGroup')} title={translate(zh,'assistant.createGroup')} disabled={locked||!!history.edit} onClick={()=>createGroup()}><Icon name="reeflat-add" size={13}/>{translate(zh,'assistant.newGroupAction')}</button>
     </div>
     {newGroupName}
     <div className="assistant-history-groups">{history.groups.map(group=>{
      const rows=byGroup.get(group.id)??[],expanded=!history.collapsed.has(group.id);
      const editing=history.edit?.kind==='group'&&history.edit.target.id===group.id;
      if(history.query.trim()&&!rows.length&&!editing)return null;
      const label=translate(zh,'assistant.groupActionsNamed',[group.name]);
      return <section className="assistant-history-group" key={group.id} aria-label={group.name}>
       <div className="assistant-history-row assistant-history-group-heading" data-history-id={group.id} onContextMenu={event=>menu(event,label,groupActions(group))}>
        {editing?<HistoryName history={history} label={translate(zh,'assistant.groupName')} limit={120} focus={()=>restoreFocus(group.id)}/>:<>
         <button type="button" className="assistant-history-open" data-rf-variant="ghost" title={group.name} aria-expanded={expanded} onClick={()=>history.toggleGroup(group.id)}>
          <Icon name="reeflat-chevron-right" size={13}/><span className="assistant-history-title"><span>{group.name}</span><span className="assistant-history-count">{history.groupCounts.get(group.id)??0}</span></span></button>
         {more(label,()=>groupActions(group))}
        </>}
       </div>
       {expanded&&rows.map(renderRow)}
      </section>;
     })}</div>
    </section>
    {!!ungrouped.length&&<section className="assistant-history-block" aria-label={translate(zh,'assistant.recentConversations')}>
     {!!history.groups.length&&<div className="assistant-section-header">{translate(zh,'assistant.recentConversations')}</div>}
     <div className="assistant-history-rows">{ungrouped.map(renderRow)}</div>
    </section>}
   </>}
   {!history.rows.length&&!history.loading&&(archived||!history.groups.length||history.query)&&<p role={history.failed?'alert':undefined}>{translate(zh,history.failed?'assistant.searchConversationsFailed':history.query?'assistant.noMatchingConversations':archived?'assistant.noArchivedConversations':'assistant.noConversations')}</p>}
  </div>
  {!archived&&<div className="assistant-history-footer">
   <button type="button" data-history-archive="" data-rf-variant="ghost" onClick={()=>changeCategory('archived')}>
    <Icon name="reeflat-folder-open" size={16}/><span>{archiveLabel}</span>
    {history.archivedCount>0&&<span className="assistant-history-count">{history.archivedCount}</span>}
   </button>
  </div>}
 </div>;
}

function exportExecutionSteps(steps:ExecutionStep[]|undefined,zh:boolean,labels:Record<string,string>){
 function escapeText(value:string){
  return value.replace(/[\\!\[\]<>]/g,character=>'\\'+character);
 }
 return (steps??[]).filter(step=>step.id).map(step=>{
  const name=step.kind==='reasoning'?translate(zh,'assistant.reasoningSummary'):labels[step.tool??'']??translate(zh,'assistant.usePlugin');
  const status=translate(zh,step.state==='completed'?'assistant.completed':step.state==='failed'?'assistant.failed':'assistant.traceRunning');
  const details=[name,status,(step.durationMs??0)+' ms',...executionStepDetails(step,zh)];
  const lines=['> '+details.join(' · ')];
  if(step.text)lines.push('>',...step.text.split('\n').map(line=>'> '+escapeText(line)));
  for(const reference of step.references??[])lines.push('> - '+escapeText(reference.title));
  return lines.join('\n');
 }).join('\n\n');
}

async function exportMarkdown(bridge:AssistantBridge,session:SessionSummary,zh:boolean){
 const title=session.title||translate(zh,'assistant.newConversation');
 const exportName=(title.replace(/[\/:*?"<>|\x00-\x1f]/g,' ').trim().slice(0,100)||translate(zh,'assistant.newConversation'))+'.md';
 const failed=()=>notify(translate(zh,'assistant.cannotExportConversation'),{tone:'error',key:'assistant-export'});
 try{
   let page=await bridge.request<Session>('sessions.read',{id:session.id});
   const pages=[page.messages];
   while(page.before){
    page=await bridge.request<Session>('sessions.read',{id:session.id,before:page.before});
    pages.push(page.messages);
   }
   const user=translate(zh,'assistant.userMessage');
   const assistant=translate(zh,'assistant.aiAssistant');
   const labels=toolLabels(zh);
   const markdown=['# '+title,...pages.reverse().flatMap(messages=>messages.map(message=>{
    const trace=exportExecutionSteps(message.steps,zh,labels);
    return ['## '+(message.role==='user'?user:assistant),trace,message.text].filter(Boolean).join('\n\n');
   }))].join('\n\n')+'\n';
   const saveAttachment=bridge.saveAttachment;
   if(saveAttachment){
    const bytes=new TextEncoder().encode(markdown);
    if(bytes.length>1024*1024){
     notify(translate(zh,'assistant.conversationExportTooLarge'),{tone:'error',key:'assistant-export'});
     return;
    }
    const content=document.createElement('div'),button=document.createElement('button');
    content.dataset.rfUi='dialog-body';
    button.type='button';button.dataset.rfVariant='primary';button.textContent=translate(zh,'assistant.saveConversationMarkdown');
    content.append(button);
    const dialog=openDialog(content,{label:exportName,initialFocus:button,beforeClose:()=>!button.disabled});
    button.onclick=async()=>{
     button.disabled=true;
     try{if(await saveAttachment(exportName,bytes)){button.disabled=false;dialog.close();}}
     catch{failed();}
     finally{button.disabled=false;}
    };
   }else{
    const url=URL.createObjectURL(new Blob([markdown],{type:'text/markdown;charset=utf-8'}));
    const link=globalThis.document.createElement('a');
    link.href=url;link.download=exportName;link.click();
    window.setTimeout(()=>URL.revokeObjectURL(url),60000);
   }
 }catch{failed();}
}
