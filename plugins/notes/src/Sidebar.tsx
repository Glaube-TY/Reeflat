import {translate} from '../i18n/messages.mts';
import {useCallback,useEffect,useId,useRef,useState,type MouseEvent as ReactMouseEvent,type ReactNode} from 'react';
import type {ViewLifecycle} from '@reeflat/contracts';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {NoteSettingsContent} from './Settings.tsx';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {DocumentIconPicker} from '../../../sdk/plugin/emoji-react.js';
import {SidebarResizeHandle} from '../../../sdk/plugin/sidebar-react.js';
import type {NoteRow,NoteTag,NotesClient,NotesSettingsSnapshot,OpenNote,SearchRow} from './client.ts';

type SidebarPage='documents'|'outline'|'tags';
const sidebarPages:SidebarPage[]=['documents','outline','tags'];
interface SidebarProps {
 api:NotesClient;lifecycle:ViewLifecycle;locale:'zh'|'en';available:boolean;readOnly:boolean;disabled:boolean;createDisabled:boolean;creating:boolean;
 onBack:()=>void;onMount:(element:HTMLElement|null)=>void;current:OpenNote|null;refresh:number;tagRequest:{tag:string;serial:number}|null;
 onOutlineMount:(element:HTMLDivElement|null)=>void;onOutlineQuery:(query:string)=>void;onOutlineFold:(folded:boolean)=>void;
 renderTree:()=>ReactNode;onIconChoose:(row:NoteRow,icon:string|null)=>Promise<boolean>;onCreate:()=>void;onCollapse:()=>void;onAddTag:()=>void;
 onLocate:(path:NoteRow[],signal:AbortSignal)=>Promise<void>;onReveal:(fileId:string,focus:boolean)=>void;onOpen:(row:NoteRow)=>void;
 onContextMenu:(event:ReactMouseEvent<HTMLElement>,row:NoteRow)=>void;
}
const toggle=(values:Set<string>,key:string)=>{const next=new Set(values);if(next.has(key))next.delete(key);else next.add(key);return next;};
async function collect<T>(read:(cursor?:string)=>Promise<{items:T[];nextCursor:string|null;totalCount:number}>,key:(item:T)=>string):Promise<T[]> {
 const items:T[]=[],seen=new Set<string>(),cursors=new Set<string>();let cursor:string|undefined,total:number|undefined;
 for(;;){
  const page=await read(cursor);total??=page.totalCount;if(page.totalCount!==total)throw Error('Changed sidebar snapshot');
  for(const item of page.items){const id=key(item);if(seen.has(id))throw Error('Duplicate sidebar row');seen.add(id);items.push(item);}
  if(!page.nextCursor){if(items.length!==total)throw Error('Incomplete sidebar snapshot');return items;}
  if(!page.items.length||items.length>=total||cursors.has(page.nextCursor))throw Error('Invalid sidebar cursor');
  cursors.add(page.nextCursor);cursor=page.nextCursor;
 }
}
export function NotesSidebar({onBack,onMount,api,lifecycle,locale,available,readOnly,disabled,createDisabled,creating,current,refresh,tagRequest,onOutlineMount,onOutlineQuery,onOutlineFold,renderTree,onCreate,onCollapse,onAddTag,onLocate,onReveal,onOpen,onContextMenu,onIconChoose}:SidebarProps){
 const zh=locale==='zh',id=useId(),root=useRef<HTMLElement>(null),search=useRef<HTMLInputElement>(null);
 const [mode,setMode]=useState<SidebarPage>('documents');
 const [drafts,setDrafts]=useState({documents:'',outline:'',tags:''}),[queries,setQueries]=useState({documents:'',outline:'',tags:''}),[composing,setComposing]=useState(false);
 const [rows,setRows]=useState<SearchRow[]>([]),[tags,setTags]=useState<NoteTag[]>([]),[expanded,setExpanded]=useState(new Set<string>()),[tagExpanded,setTagExpanded]=useState(new Set<string>());
 const [loading,setLoading]=useState(false),[error,setError]=useState(false),[shown,setShown]=useState(''),[retry,setRetry]=useState(0),[progress,setProgress]=useState(0);
 const [settings,setSettings]=useState<NotesSettingsSnapshot|null>(null),[locating,setLocating]=useState(false),[locateError,setLocateError]=useState(false);
 const locateRequest=useRef<AbortController|null>(null),query=queries[mode].trim(),key=JSON.stringify([mode,query]);
 const show_tag_counts=settings?.values.show_tag_counts??true;
 useEffect(()=>{if(composing)return;const timer=setTimeout(()=>setQueries(old=>({...old,[mode]:drafts[mode]})),200);return()=>clearTimeout(timer);},[drafts,mode,composing]);
 useEffect(()=>{
  if(!available)return;let active=true;
  const read=()=>{void api.readSettings().then(value=>{if(active)setSettings(old=>old?.revision===value.revision?old:value);}).catch(()=>{});};
  read();window.addEventListener('focus',read);return()=>{active=false;window.removeEventListener('focus',read);};
 },[api,available,refresh]);
 useEffect(()=>{
  if(!tagRequest)return;setMode('tags');setDrafts(old=>({...old,tags:tagRequest.tag}));setQueries(old=>({...old,tags:tagRequest.tag}));setTagExpanded(new Set([tagRequest.tag]));
 },[tagRequest]);
 useEffect(()=>{
  if(!available||mode==='outline'||mode==='documents'&&!query){setLoading(false);setError(false);return;}
  const request=new AbortController();setLoading(shown!==key);setError(false);setProgress(0);
  const progress=(count:number)=>{if(!request.signal.aborted)setProgress(count);};
  void (async()=>{
   try{
    if(mode==='documents'){
     const values=await collect(cursor=>api.collection({kind:'search',query},cursor,progress,request.signal),row=>row.fileId);
     const map=new Map(values.map(row=>[row.fileId,row]));
     for(const row of values){const path=new Set<string>();let node:SearchRow|undefined=row;while(node){if(path.has(node.fileId))throw Error('Cyclic search path');path.add(node.fileId);if(node.parentId===null)break;node=map.get(node.parentId);if(!node)throw Error('Missing search ancestor');}}
     if(!request.signal.aborted){setRows(values);setExpanded(old=>new Set(values.filter(row=>values.some(child=>child.parentId===row.fileId)&&(shown!==key||old.has(row.fileId)||!rows.some(child=>child.parentId===row.fileId))).map(row=>row.fileId)));}
    }else{
     const values=await collect(cursor=>api.tags(query,cursor,progress,request.signal),row=>row.name);
     if(!request.signal.aborted)setTags(values);
    }
    if(!request.signal.aborted)setShown(key);
   }catch{if(!request.signal.aborted)setError(true);}finally{if(!request.signal.aborted)setLoading(false);}
  })();
  return()=>request.abort();
 },[api,available,key,refresh,retry]);
 useEffect(()=>{if(mode==='outline')onOutlineQuery(query);},[mode,query,onOutlineQuery]);
 useEffect(()=>{locateRequest.current?.abort();setLocating(false);setLocateError(false);return()=>locateRequest.current?.abort();},[mode,current?.file.fileId,available]);
 const locate=useCallback(async(focus=true)=>{
  if(!current||!available||disabled)return;
  locateRequest.current?.abort();const request=new AbortController();locateRequest.current=request;setLocating(true);setLocateError(false);
  try{
   setDrafts(old=>({...old,documents:''}));setQueries(old=>({...old,documents:''}));
   const path=await collect(cursor=>api.collection({kind:'path',fileId:current.file.fileId},cursor,undefined,request.signal),row=>row.fileId);
   if(!path.length||path.at(-1)?.fileId!==current.file.fileId||path.some((row,index)=>row.parentId!==(index?path[index-1].fileId:null)))throw Error('Invalid note path');
   await onLocate(path,request.signal);
   if(!request.signal.aborted)requestAnimationFrame(()=>{if(!request.signal.aborted)onReveal(current.file.fileId,focus);});
  }catch{if(!request.signal.aborted)setLocateError(true);}finally{if(!request.signal.aborted)setLocating(false);}
 },[api,available,current?.file.fileId,mode,disabled,onLocate,onReveal]);
 const auto_reveal=!!settings?.values.auto_reveal,lastRevealed=useRef<string|null>(null);
 useEffect(()=>{
  if(!auto_reveal||mode!=='documents'){lastRevealed.current=null;return;}
  const selected=current?.file.fileId;
  if(!selected||queries.documents.trim()||disabled||!available||lastRevealed.current===selected)return;
  lastRevealed.current=selected;void locate(false);
 },[auto_reveal,current?.file.fileId,mode,available,disabled,queries.documents]);
 const filteredTree=(parentId:string|null,depth=0):ReactNode=><ul>{rows.filter(row=>row.parentId===parentId).map(row=>{
  const hasChildren=rows.some(child=>child.parentId===row.fileId),open=expanded.has(row.fileId);
  return <li key={row.fileId}><div className="notes-tree-row" data-note-id={row.fileId} data-match={row.matched} style={{paddingLeft:`calc(${Math.min(depth,12)} * var(--rf-note-tree-indent))`}} onContextMenu={event=>onContextMenu(event,row)}>
   {hasChildren?<button className="notes-disclosure" type="button" aria-label={(open?(translate(zh, "notes.collapse")):(translate(zh, "notes.expand")))+row.title} aria-expanded={open} onClick={()=>setExpanded(old=>toggle(old,row.fileId))}><Icon name={open?'reeflat-chevron-down':'reeflat-chevron-right'} size={14}/></button>:<span className="notes-tree-spacer"/>}
   <DocumentIconPicker value={row.icon} locale={locale} label={(translate(zh, "notes.changeIcon"))+row.title} disabled={readOnly||disabled||!available} onSelect={icon=>onIconChoose(row,icon)}/>
   <button className="notes-note-entry" type="button" aria-current={current?.file.fileId===row.fileId?'page':undefined} disabled={disabled||!available} title={row.title} onClick={()=>onOpen(row)}>{row.title||(translate(zh, "notes.untitled"))}</button>
  </div>{hasChildren&&open&&filteredTree(row.fileId,depth+1)}</li>;
 })}</ul>;
 const clear=()=>{setDrafts(old=>({...old,[mode]:''}));setQueries(old=>({...old,[mode]:''}));search.current?.focus();};
 const switchPage=(page:SidebarPage)=>{if(!composing)setMode(page);};
 const newLabel=mode==='outline'?(translate(zh, "notes.expandAll")):mode==='documents'?(translate(zh, "notes.newNote")):(translate(zh, "notes.tagTheCurrentNote"));
 const locateLabel=translate(zh, "notes.revealCurrentNote");
 const collapseLabel=mode==='outline'?(translate(zh, "notes.foldAll")):mode==='documents'?(translate(zh, "notes.collapseNoteTree")):(translate(zh, "notes.collapseTags"));
 const searchLabel=mode==='outline'?(translate(zh, "notes.searchOutlineHeadings")):mode==='documents'?(translate(zh, "notes.searchNoteTitlesOrContent")):(translate(zh, "notes.searchTags"));
 const pageLabel=(page:SidebarPage)=>page==='outline'?(translate(zh, "notes.documentOutline")):page==='documents'?(translate(zh, "notes.noteTree")):(translate(zh, "notes.tags"));
 return <aside className="notes-tree" tabIndex={-1} aria-label={translate(zh, "notes.noteNavigation")} ref={element=>{root.current=element;onMount(element);}}>
  <div className="notes-sidebar-toolbar" role="toolbar" aria-label={translate(zh, "notes.sidebarActions")}>
   <button type="button" className="notes-compact-back" disabled={!current} aria-label={translate(zh, "notes.backToNote")} title={translate(zh, "notes.backToNote")} onClick={onBack}><Icon name="reeflat-chevron-left"/></button>
   <button type="button" className={mode==='documents'?'notes-sidebar-create':undefined} title={newLabel} aria-label={newLabel} disabled={mode==='outline'?disabled||!current||!available:mode==='documents'?createDisabled:readOnly||disabled||!current||!available} onClick={mode==='outline'?()=>onOutlineFold(false):mode==='documents'?onCreate:onAddTag}>
    <Icon name={mode==='outline'?'reeflat-expand':'reeflat-add'} size={mode==='documents'?16:undefined}/>{mode==='documents'&&<span>{newLabel}</span>}
   </button>
   {mode!=='documents'&&<span/>}
   {mode==='documents'&&<button type="button" title={locateLabel} aria-label={locateLabel} disabled={!current||!available||disabled||locating} onClick={()=>void locate()}><Icon name="reeflat-locate"/></button>}
   <button type="button" title={collapseLabel} aria-label={collapseLabel} disabled={mode==='outline'&&(!current||!available||disabled)} onClick={()=>{if(mode==='outline')onOutlineFold(true);else if(mode==='tags')setTagExpanded(new Set());else if(query)setExpanded(new Set());else onCollapse();}}><Icon name="reeflat-fold-vertical"/></button>
  </div>
  <div className="notes-sidebar-settings">
   <DialogTrigger label={translate(zh, "notes.noteSettings")} disabled={!available||readOnly} content={<NoteSettingsContent api={api} lifecycle={lifecycle} locale={locale} available={available} readOnly={readOnly} snapshot={settings} onSaved={setSettings}/>}><Icon name="reeflat-settings"/></DialogTrigger>
  </div>
  <form className="notes-sidebar-search" role="search" onSubmit={event=>{event.preventDefault();if(!composing)setQueries(old=>({...old,[mode]:drafts[mode]}));}}>
   <Icon name="reeflat-search" size={15}/>
   <input ref={search} type="search" aria-label={searchLabel} placeholder={searchLabel} value={drafts[mode]} maxLength={256} disabled={!available} onChange={event=>{locateRequest.current?.abort();setLocating(false);setDrafts(old=>({...old,[mode]:event.target.value}));}} onCompositionStart={()=>setComposing(true)} onCompositionEnd={()=>setComposing(false)} onKeyDown={event=>{if(event.key==='Escape'&&!event.nativeEvent.isComposing&&!composing&&drafts[mode]){event.preventDefault();event.stopPropagation();clear();}}}/>
   {drafts[mode]&&<button type="button" title={translate(zh, "notes.clearSearch")} aria-label={translate(zh, "notes.clearSearch")} onClick={clear} disabled={composing}><Icon name="reeflat-close" size={13}/></button>}
  </form>
  <div className="notes-sidebar-tabs" role="tablist" aria-label={translate(zh, "notes.notesSidebar")} onKeyDown={event=>{if(['ArrowLeft','ArrowRight','Home','End'].includes(event.key)&&!composing){event.preventDefault();const page=event.key==='Home'?sidebarPages[0]:event.key==='End'?sidebarPages.at(-1)!:sidebarPages[(sidebarPages.indexOf(mode)+(event.key==='ArrowRight'?1:sidebarPages.length-1))%sidebarPages.length];switchPage(page);root.current?.querySelector<HTMLElement>('[id="'+id+'-'+page+'"]')?.focus();}}}>
   {sidebarPages.map(page=><button id={id+'-'+page} key={page} type="button" role="tab" aria-selected={mode===page} aria-controls={id+'-panel'} tabIndex={mode===page?0:-1} title={pageLabel(page)} aria-label={pageLabel(page)} onClick={()=>switchPage(page)}><Icon name={page==='documents'?'reeflat-note-tree':page==='outline'?'reeflat-outline':'reeflat-tag'}/><span className="notes-sidebar-tab-label">{page==='outline'?(translate(zh, "notes.outline")):pageLabel(page)}</span></button>)}
  </div>
  {creating&&<p className="notes-create-state" role="status" data-rf-part="note-create-state">{translate(zh, "notes.creatingNote")}</p>}
  <nav className="notes-sidebar-content" id={id+'-panel'} role="tabpanel" aria-labelledby={id+'-'+mode} aria-busy={loading||locating}>
   {locateError&&<p className="notes-list-error" role="alert">{translate(zh, "notes.cannotRevealTheCurrentNote")}<button type="button" disabled={!available||locating} onClick={()=>void locate()}>{translate(zh, "notes.retry")}</button></p>}
   {mode==='outline'?<>{current?<div className="notes-sidebar-outline" ref={onOutlineMount}/>:<p className="notes-sidebar-status">{translate(zh, "notes.selectANote")}</p>}</>:mode==='documents'&&!query?renderTree():<>
    {loading&&<p className="notes-sidebar-status" role="status">{translate(zh, "notes.searching")}{progress?' '+progress:''}</p>}
    {error&&<p className="notes-list-error" role="alert">{translate(zh, "notes.cannotReadResultsYourSearchIsKept")}<button type="button" disabled={!available||loading} onClick={()=>setRetry(value=>value+1)}>{translate(zh, "notes.readAgain")}</button></p>}
    {shown===key&&(mode==='documents'?<>{filteredTree(null)}{!rows.length&&!loading&&<p className="notes-sidebar-status">{translate(zh, "notes.noMatchingNotes")}</p>}</>:<>
     <ul className="notes-tag-groups">{tags.map(tag=><li key={tag.name}>
      <button className="notes-tag-group" type="button" aria-expanded={tagExpanded.has(tag.name)} title={tag.name} onClick={()=>setTagExpanded(old=>toggle(old,tag.name))}>
       <Icon name={tagExpanded.has(tag.name)?'reeflat-chevron-down':'reeflat-chevron-right'} size={14}/><Icon name="reeflat-tag" size={15}/><span>{tag.name}</span>{show_tag_counts&&<small>{tag.count}</small>}
      </button>
      {tagExpanded.has(tag.name)&&<TagDocuments api={api} tag={tag.name} locale={locale} available={available} disabled={disabled} currentId={current?.file.fileId} refresh={refresh} onOpen={onOpen} onContextMenu={onContextMenu} readOnly={readOnly} onIconChoose={onIconChoose}/>}
     </li>)}</ul>
     {!tags.length&&!loading&&<p className="notes-sidebar-status">{query?(translate(zh, "notes.noMatchingTags")):(translate(zh, "notes.noTagsYet"))}</p>}
    </>)}
   </>}
  </nav>
  <SidebarResizeHandle name="notes-sidebar" label={translate(zh, "notes.resizeNotesSidebar")} min={160} max={640}/>
 </aside>;
}
function TagDocuments({api,tag,locale,available,disabled,currentId,refresh,onOpen,onContextMenu,readOnly,onIconChoose}:Pick<SidebarProps,'api'|'locale'|'available'|'disabled'|'refresh'|'onOpen'|'onContextMenu'|'readOnly'|'onIconChoose'>&{tag:string;currentId?:string}){
 const [items,setItems]=useState<NoteRow[]>([]),[cursor,setCursor]=useState<string|null>(null),[busy,setBusy]=useState(false),[error,setError]=useState(false),[retry,setRetry]=useState(0);
 const request=useRef<AbortController|null>(null),loaded=useRef(false),requested=useRef(0),rows=useRef(items);rows.current=items;const zh=locale==='zh';
 const load=useCallback(async(append=false)=>{
  if(!available)return;const fresh=!append||!!request.current;if(append)requested.current=Math.max(rows.current.length,requested.current)+5;
  request.current?.abort();const next=new AbortController();request.current=next;setBusy(append||!loaded.current||requested.current>rows.current.length);setError(false);
  try{
   const values=fresh?[]:[...rows.current],target=Math.max(5,rows.current.length,requested.current);let after=fresh?undefined:cursor??undefined;
   for(let step=0;step<=103;step++){
    const page=await api.collection({kind:'tag',tag},after,undefined,next.signal);values.push(...page.items);
    if(new Set(values.map(row=>row.fileId)).size!==values.length)throw Error('Duplicate tag note');
    if(!page.nextCursor||values.length>=target){if(!next.signal.aborted){setItems(values);setCursor(page.nextCursor);loaded.current=true;requested.current=0;}return;}
    after=page.nextCursor;
   }
   throw Error('Tag page limit');
  }catch{if(!next.signal.aborted)setError(true);}finally{if(!next.signal.aborted)setBusy(false);if(request.current===next)request.current=null;}
 },[api,tag,available,cursor]);
 useEffect(()=>{void load();return()=>request.current?.abort();},[api,tag,available,refresh,retry]);
 return <ul className="notes-tag-documents">{items.map(row=><li key={row.fileId} data-note-id={row.fileId} onContextMenu={event=>onContextMenu(event,row)}><div className="notes-tree-row"><DocumentIconPicker value={row.icon} locale={locale} label={(translate(zh, "notes.changeIcon"))+row.title} disabled={readOnly||disabled||!available} onSelect={icon=>onIconChoose(row,icon)}/><button type="button" className="notes-note-entry" title={row.title} disabled={!available||disabled} aria-current={row.fileId===currentId?'page':undefined} onClick={()=>onOpen(row)}>{row.title||(translate(zh, "notes.untitled"))}</button></div></li>)}
  {busy&&<li role="status">{translate(zh, "notes.loading")}</li>}
  {error&&<li className="notes-list-error" role="alert">{translate(zh, "notes.cannotReadTaggedNotes")}<button type="button" disabled={!available||busy} onClick={()=>setRetry(value=>value+1)}>{translate(zh, "notes.readAgain")}</button></li>}
  {cursor&&!error&&<li><button data-rf-variant="text" aria-busy={busy} type="button" disabled={!available||busy} onClick={()=>void load(true)}>{translate(zh, "notes.moreNotes")}</button></li>}
 </ul>;
}
