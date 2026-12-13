import {translate} from '../../i18n/messages.mts';
import {Icon} from '../../../../sdk/plugin/icons-react.js';
import {useAssistantNavigation} from '../../../../sdk/plugin/assistant-react';
import {useCallback,useEffect,useLayoutEffect,useMemo,useRef,useState,type FocusEvent as ReactFocusEvent,type MouseEvent as ReactMouseEvent} from 'react';
import {useContextMenu} from '../../../../sdk/plugin/menu-react';
import {notify} from '../../../../sdk/plugin/ui.js';
import {Editor,type MarkdownHandle} from '@reeflat/markdown';
import {isWebLink} from '../../../../packages/markdown/src/preview';
import {ResourceTools,NoteReferences,useNoteResources,AttachmentFallback} from '../Resources.tsx';
import {OperationError,isReeflatId,newReeflatId,type Invoke,type ViewLifecycle} from '@reeflat/contracts';
import {useHoverPreview,type PreviewProtection} from '../../../../sdk/plugin/hover-react';
import {createNote,editNote,parseNote} from '../markdown.ts';
import type {EntityChange} from '../../../../sdk/plugin/sync.js';
import {mergeNote} from '../merge.ts';
import {WriteAttemptError,createRefreshQueue,sameValue} from '../../../../sdk/plugin/sync.js';
import {createNotesClient,NoteTitleError,NoteMergeError,NoteSyncConflictError,isKnownRejection,titleErrorText,type NoteRow,type OpenNote} from '../client.ts';
import {NotesSidebar} from '../Sidebar.tsx';
import {NoteAction} from '../Actions.tsx';
import {NoteMerge} from '../Merge.tsx';
import {DocumentIcon,DocumentIconPicker} from '../../../../sdk/plugin/emoji-react.js';
import {bindBackNavigation} from '../../../../sdk/plugin/gestures.js';
import {ListWindow,type ListWindowNavigation} from '../../../../sdk/plugin/list-window';
import '../view.css';

const noteAutosaveDelayMs=1500;
const noteConflictRetryDelayMs=350;

interface Branch {items:NoteRow[];busy:boolean;loaded:boolean;error:string;nextCursor?:string|null}
type TreeEntry={key:string;depth:number;row:NoteRow}|{key:string;parentId:string|null;busy:boolean;error:string;more?:boolean};
const treeEntryKey=(entry:TreeEntry)=>entry.key;
const emptyBranch=():Branch=>({items:[],busy:false,loaded:false,error:''});
const isConflict=(cause:unknown)=>cause instanceof OperationError&&cause.code==='conflict';
const isNotFound=(cause:unknown)=>cause instanceof OperationError&&cause.code==='not_found';
const branchKey=(parentId:string|null)=>parentId??'root';
function rowFromNote(value:OpenNote):NoteRow {return {fileId:value.file.fileId,revision:value.file.revision,title:String(value.note.fields.title).slice(0,160),parentId:value.note.fields.parentId as string|null??null,icon:value.note.fields.icon as string|null??null,tags:(value.note.fields.tags as string[]).slice(0,8),updated:String(value.note.fields.updated),conflicted:!!value.conflict};}

function MoreBranch({index,busy,enabled,zh,load}:{index:number;busy:boolean;enabled:boolean;zh:boolean;load:()=>void}){
 const row=useRef<HTMLLIElement>(null);
 useEffect(()=>{
  const node=row.current,scroller=node?.closest('.notes-sidebar-content');
  if(!enabled||busy||!node||!scroller)return;
  const observer=new IntersectionObserver(entries=>{if(entries.some(entry=>entry.isIntersecting))load();},{root:scroller,rootMargin:'80px'});
  observer.observe(node);
  return()=>observer.disconnect();
 },[busy,enabled,load]);
 return <li ref={row} data-list-index={index}><button type="button" data-rf-variant="text" disabled={!enabled||busy} onClick={load}>{translate(zh,"notes.moreNotes")}</button></li>;
}

export interface NotesProps {
 returnFromDetail?:()=>Promise<void>;
 syncPolicy?:'local'|'hub-authoritative';invoke:Invoke;locale:'zh'|'en';available:boolean;visible?:boolean;active?:boolean;readOnly?:boolean;lifecycle:ViewLifecycle;contentRevision?:number;entityChanges?:readonly EntityChange[];
 compact?:{id:string;protect:PreviewProtection;open:(id:string)=>Promise<void>};
}
type NotePreviewTarget={id:string;title:string}&({fileId:string}|{sourceId:string;wiki:string});

function LinkedNotePreview({target,api,view,sourceId,protect,open}:{
 target:NotePreviewTarget;api:ReturnType<typeof createNotesClient>;view:Omit<NotesProps,'compact'>;sourceId:string|undefined;
 protect:PreviewProtection;open:(id:string)=>Promise<void>;
}){
 const [fileId,setFileId]=useState('fileId' in target?target.fileId:undefined),[failed,setFailed]=useState(false);
 const zh=view.locale==='zh';
 useEffect(()=>{
  if(!('wiki' in target))return;
  const controller=new AbortController(),signal=controller.signal;
  void api.resolveReference(target.sourceId,{wiki:target.wiki},signal).then(value=>{
   if(signal.aborted)return;
   if(value.kind==='note'&&isReeflatId(value.id))setFileId(value.id);
   else setFailed(true);
  },()=>{if(!signal.aborted)setFailed(true);});
  return()=>controller.abort();
 },[api,target]);
 if(fileId)return <NotesView {...view} readOnly={view.readOnly||sourceId===fileId} compact={{id:fileId,protect,open}}/>;
 return failed?<p role="status">{translate(zh, "notes.unableToPreviewTheNoteCheckTheLink")}</p>
  :<p role="status">{translate(zh, "notes.loading2")}</p>;
}

export default function NotesView({syncPolicy='local',invoke,locale,available,visible=true,active=true,readOnly=false,lifecycle,contentRevision=0,entityChanges,compact,returnFromDetail}:NotesProps){
 const compactId=compact?.id;
 const assistant=useAssistantNavigation();
 const api=useMemo(()=>createNotesClient(invoke,syncPolicy),[invoke,syncPolicy]),authority=syncPolicy==='hub-authoritative',zh=locale==='zh',bodyEditor=useRef<MarkdownHandle|null>(null);
 const activeView=useRef(active),deferredRefresh=useRef(false),observedTree=useRef(0);
 activeView.current=active;
 const [navigation,setNavigation]=useState(false),documentPane=useRef<HTMLDivElement>(null),sidebarPane=useRef<HTMLElement|null>(null);
 const [modeTarget,setModeTarget]=useState<HTMLElement|null>(null),[outlineTarget,setOutlineTarget]=useState<HTMLElement|null>(null),[outlineQuery,setOutlineQuery]=useState(''),[countTarget,setCountTarget]=useState<HTMLElement|null>(null);
 const [refresh,setRefresh]=useState(0),[tagDraft,setTagDraft]=useState(''),[sidebarTag,setSidebarTag]=useState<{tag:string;serial:number}|null>(null);
 const openContextMenu=useContextMenu(),menuSerial=useRef(0);
 useEffect(()=>()=>{menuSerial.current++;},[available,visible]);
 const [tagEditing,setTagEditing]=useState(false),tagField=useRef<HTMLInputElement>(null);
 const tagInput=useRef(''),[action,setAction]=useState<'move'|'delete'|null>(null),actionRef=useRef(action);actionRef.current=action;
 const [branches,setBranches]=useState<Record<string,Branch>>({}),[expanded,setExpanded]=useState(new Set<string>());
 const branchesRef=useRef(branches);branchesRef.current=branches;
 const [current,setCurrent]=useState<OpenNote|null>(null),currentRef=useRef<OpenNote|null>(null);
 const deletedNoteId=useRef(''),[deletedDraft,setDeletedDraft]=useState(false);
 const [preview,setPreview]=useState<OpenNote|null>(null),previewRef=useRef<OpenNote|null>(null),shown=preview??current;
 const parked=useRef(new Map<string,{value:OpenNote;unconfirmed:typeof unconfirmed.current}>());
 const showPreview=(value:OpenNote|null)=>{previewRef.current=value;setPreview(value);};
 const sourceId=current?.file.fileId;
 const hover=useHoverPreview<NotePreviewTarget>({
  visible:visible&&available&&!compactId&&!preview&&!deletedDraft&&!!current?.file.revision,
  selector:'a[data-rf-wikilink],button[data-rf-note-preview]',
  identify:anchor=>{
   const title=anchor.textContent?.trim(),wiki=anchor.dataset.rfWikilink,fileId=anchor.dataset.rfNotePreview;
   if(!title)return;
   if(wiki&&sourceId)return {id:sourceId+':'+wiki,title,sourceId,wiki};
   if(fileId&&isReeflatId(fileId))return {id:fileId,title,fileId};
  },
  render:compactId?undefined:(target,protect)=><LinkedNotePreview target={target} api={api} sourceId={sourceId}
   view={{invoke,locale,available,visible,readOnly,lifecycle,contentRevision,entityChanges,syncPolicy}} protect={protect} open={id=>focusNote.current(id)}/>,
 });
 const wikiCompletion=useMemo(()=>({
  async search(query:string,signal:AbortSignal){
   const items:NoteRow[]=[];let cursor:string|undefined;
   // shortcut: limit inline suggestions to 20; add paging if broader browsing is needed.
   for(let page=0;page<4;page++){const result=await api.collection({kind:'link-targets',query},cursor,undefined,signal);items.push(...result.items);if(!result.nextCursor)break;cursor=result.nextCursor;}
   return items.map(row=>({id:row.fileId,label:row.title,detail:row.path!}));
  },
  async resolve(id:string){const value=currentRef.current;if(!value)throw Error('Note unavailable');const target=await api.resolveReference(value.file.fileId,{kind:'note',targetId:id});if(!target.wiki)throw Error('Note unavailable');return target.wiki;}
 }),[api]);
 const [nameError,setNameError]=useState('');
 const [error,setError]=useState(''),[status,setStatus]=useState(''),[titleDraft,setTitleDraft]=useState<string|null>(null);
 useEffect(()=>{
  if(error)notify(/^\w+Error:|^Error:/.test(error)?(translate(zh, "notes.noteOperationFailed")):error.slice(0,300),
    {tone:'error',duration:4500,key:'notes-'+(currentRef.current?.file.fileId??'list')});
 },[error,zh]);
 const [working,setWorking]=useState(false),[creating,setCreating]=useState(false),busy=working;
 const opening=useRef(false),saving=useRef(false),pending=useRef(false),invalidInput=useRef(false),resourceWrites=useRef(false),saveTask=useRef<Promise<boolean>|null>(null);
 const composingTag=useRef(false),composingTitle=useRef(false),composingBody=useRef(false),titleInput=useRef<HTMLInputElement>(null);
 const writable=useRef(!readOnly);writable.current=!readOnly;const readable=useRef(available);readable.current=available;
 const unconfirmed=useRef<{kind:'create'|'save';requestId:string;value:OpenNote;source:string;before?:OpenNote;rejected?:boolean}|null>(null);
 const publications=useRef(new Map<string,Parameters<typeof api.acknowledge>[0]>());
 const generation=useRef(0),inFlight=useRef(''),[editorReset,setEditorReset]=useState(0);
 const rejectedSaves=useRef(0),prepareFailures=useRef(0),mergeRequired=useRef(false);
 const [mergeNeeded,setMergeNeeded]=useState(false);
 const requireMerge=useCallback(()=>{clearTimeout(timer.current);pending.current=true;mergeRequired.current=true;setMergeNeeded(true);setError(translate(zh, "notes.bothDevicesEditedTheSameContentYourInput"));setStatus(translate(zh, "notes.mergeRequired"));},[zh]);
 const timer=useRef<ReturnType<typeof setTimeout>|undefined>(undefined),reads=useRef(new Map<string,AbortController>()),documentRead=useRef<AbortController|undefined>(undefined);
 const flushAfterSave=useRef(false);
 const scheduleSave=useCallback((delay=noteAutosaveDelayMs)=>{
  clearTimeout(timer.current);
  timer.current=setTimeout(()=>{timer.current=undefined;void saveRef.current();},delay);
 },[]);
 const syncCurrent=useCallback((value:OpenNote|null)=>{if(currentRef.current?.file.fileId!==value?.file.fileId){deletedNoteId.current='';setDeletedDraft(false);if(!composingTitle.current)setTitleDraft(null);setTagEditing(false);}currentRef.current=value;setCurrent(value);},[]);
 const updateRows=(value:OpenNote)=>setBranches(old=>Object.fromEntries(Object.entries(old).map(([key,branch])=>[key,{...branch,items:branch.items.map(row=>row.fileId===value.file.fileId?rowFromNote(value):row)}])));
 const loadBranch=useCallback(async(parentId:string|null,onFirst?:(row:NoteRow)=>void,append=false,findId?:string)=>{
  if(!readable.current||!activeView.current)return;const key=branchKey(parentId),prior=branchesRef.current[key]??emptyBranch();
  if(append&&(!prior.nextCursor||reads.current.has(key)))return;
  reads.current.get(key)?.abort();const controller=new AbortController();reads.current.set(key,controller);
  setBranches(old=>({...old,[key]:{...(old[key]??emptyBranch()),busy:true,error:''}}));
  let visible=prior.items.length;
  const show=(rows:readonly NoteRow[],nextCursor?:string|null)=>{
   visible=rows.length;
   const selected=currentRef.current;
   const items=rows.map(row=>selected?.file.fileId===row.fileId&&selected.file.revision>=row.revision?rowFromNote(selected):row);
   if(!controller.signal.aborted)setBranches(old=>({...old,[key]:{items,busy:nextCursor===undefined,loaded:nextCursor!==undefined,error:'',nextCursor}}));
  };
  try{
   let items=append?[...prior.items]:[],cursor=append?prior.nextCursor??undefined:undefined;
   let target=0;
   for(;;){
    const page=await api.children(parentId,cursor,!cursor&&!prior.loaded?rows=>{
     if(!visible||rows.length-visible>=20)show(rows);
    }:undefined,controller.signal).catch(cause=>{
     if(!append||!cursor||target||!isConflict(cause))throw cause;
     target=prior.items.length+1;
     return null;
    });
    if(!page){items=[];cursor=undefined;continue;}
    if(page.nextCursor&&!page.items.length)throw Error('Incomplete directory');
    const existing=new Set(items.map(row=>row.fileId));
    items.push(...page.items.filter(row=>!existing.has(row.fileId)));
    if(!page.nextCursor||items.length>=target&&(!findId||items.some(row=>row.fileId===findId))){
     show(items,page.nextCursor);
     if(items[0])onFirst?.(items[0]);
     return items;
    }
    cursor=page.nextCursor??undefined;
   }
  }catch(cause){if(!controller.signal.aborted)setBranches(old=>({...old,[key]:{...(old[key]??emptyBranch()),busy:false,error:String(cause)}}));}
  finally{if(reads.current.get(key)===controller)reads.current.delete(key);}
 },[api]);

 const adoptCloud=useCallback((value:OpenNote|null)=>{
  generation.current++;setEditorReset(generation.current);clearTimeout(timer.current);pending.current=false;unconfirmed.current=null;invalidInput.current=false;mergeRequired.current=false;composingTitle.current=false;composingBody.current=false;composingTag.current=false;tagInput.current='';setTagDraft('');setTitleDraft(null);setTagEditing(false);actionRef.current=null;setAction(null);setMergeNeeded(false);setNameError('');setError('');setStatus(translate(zh, "notes.synced"));syncCurrent(value);if(value)updateRows(value);
 },[syncCurrent,zh]);
 const confirmMissing=useCallback(async(fileId:string,token:number,signal?:AbortSignal)=>{
  if(token!==generation.current||currentRef.current?.file.fileId!==fileId)return false;
  if(deletedNoteId.current===fileId)return true;
  if(!await api.currentIsMissing(fileId,signal)||token!==generation.current||currentRef.current?.file.fileId!==fileId)return false;
  deletedNoteId.current=fileId;clearTimeout(timer.current);return true;
 },[api]);
 const retireMissing=useCallback((fileId:string)=>{
  if(currentRef.current?.file.fileId!==fileId)return true;
  if(saving.current||opening.current||resourceWrites.current||composingTitle.current||composingBody.current||composingTag.current||actionRef.current)return false;
  publications.current.delete(fileId);
  if(pending.current||unconfirmed.current||invalidInput.current||tagInput.current){setDeletedDraft(true);setMergeNeeded(false);setError('');setStatus(translate(zh,unconfirmed.current?"notes.saveUnconfirmed":"notes.unsaved"));}
  else{adoptCloud(null);setNavigation(true);setStatus(translate(zh,"notes.noteRemoved"));}
  return true;
 },[adoptCloud,zh]);
 const readCloud=async(fileId:string)=>{
  const token=generation.current;
  try{const value=await api.read(fileId);if(token===generation.current&&currentRef.current?.file.fileId===fileId)adoptCloud(value);return true;}
  catch(cause){if(isNotFound(cause)&&await confirmMissing(fileId,token))return false;throw cause;}
 };
 const acceptSaved=(before:OpenNote,canonical:OpenNote,requestId?:string)=>{
  const latest=currentRef.current;if(!latest||latest.file.fileId!==before.file.fileId)throw Error('Session changed');
  if(authority&&requestId&&canonical.file.requestId!==requestId){adoptCloud(canonical);return true;}
  const tail=Object.fromEntries(['title','icon','tags','parentId'].filter(key=>!sameValue(before.note.fields[key],latest.note.fields[key])).map(key=>[key,latest.note.fields[key]]));
  const note=authority?(latest.note.source===before.note.source?canonical.note:editNote(canonical.note,tail,latest.note.body,new Date().toISOString())):mergeNote(before.note,latest.note,canonical.note);if(!note)throw new NoteMergeError();
  const next={...canonical,note};syncCurrent(next);updateRows(next);pending.current=note.source!==canonical.note.source;
  setError('');setStatus(pending.current?(translate(zh, "notes.unsaved")):(translate(zh, "notes.saved")));return !pending.current;
 };
 const save=useCallback(async():Promise<boolean>=>{
  if(mergeRequired.current&&pending.current||saving.current||resourceWrites.current||unconfirmed.current||composingTitle.current||composingBody.current||invalidInput.current||actionRef.current||tagInput.current||composingTag.current)return false;
  const before=currentRef.current;
  if(before&&deletedNoteId.current===before.file.fileId)return false;
  if(!pending.current||!before)return true;if(!writable.current||before.file.revision===0)return false;
  clearTimeout(timer.current);timer.current=undefined;
  saving.current=true;setStatus(translate(zh, "notes.saving2"));
  const token=generation.current;
  let requestId='',value=before,again=false;
  let retryDelay:number|undefined;
  const retryPreparation=()=>{again=true;const maximum=Math.min(30000,1000*2**Math.min(++prepareFailures.current,5));retryDelay=maximum/2+Math.random()*maximum/2;};
  try{
   value=await api.prepareEdit(before);if(token!==generation.current||deletedNoteId.current===before.file.fileId)return false;
   if(value.baseline&&value.note.source===value.baseline.source){const complete=acceptSaved(before,{...value,note:value.baseline});prepareFailures.current=0;again=!complete;return complete;}
   requestId=newReeflatId();inFlight.current=requestId;
   const result=await api.writeSource(value.file.fileId,requestId,value.file.revision,value.note.source,value.file.versionId,value.baseline);
   if(token!==generation.current)return false;
   if(result.status!=='committed')throw new WriteAttemptError('unknown',result.status);
   if(result.conflicted){const conflict=await api.findConflict(value.file.fileId);if(conflict){syncCurrent({...currentRef.current!,file:result,conflict});requireMerge();return false;}}
   const canonical:OpenNote=result.conflicted||'publishedRevision' in result&&Number(result.publishedRevision)>result.revision?await api.read(value.file.fileId):{file:result,note:value.note,baseline:value.note};
   if(token!==generation.current)return false;if(canonical.conflict){syncCurrent({...currentRef.current!,file:result,conflict:canonical.conflict});requireMerge();return false;}
   rejectedSaves.current=0;prepareFailures.current=0;const complete=acceptSaved(before,canonical,requestId);again=!complete;return complete;
  }catch(cause){
   if(token!==generation.current)return false;
   if(authority&&requestId&&cause instanceof WriteAttemptError&&cause.phase==='committed'){
    try{
     const canonical=await api.read(value.file.fileId);if(token!==generation.current)return false;
     rejectedSaves.current=0;prepareFailures.current=0;const complete=acceptSaved(before,canonical,requestId);again=!complete;
     setError(translate(zh, "notes.contentSavedDocumentUpdatesArePending"));return complete;
    }catch{ /* Keep the original request protected until its canonical version can be read. */ }
    if(token!==generation.current)return false;
   }
   const rejection=cause instanceof WriteAttemptError&&cause.phase!=='unknown'?cause.cause:cause;
   if(isNotFound(rejection)&&await confirmMissing(before.file.fileId,token).catch(()=>false))return false;
   if(authority&&(isConflict(cause)||cause instanceof WriteAttemptError&&cause.phase==='rejected'&&isConflict(cause.cause))){
    try{return await readCloud(before.file.fileId);}catch{if(token!==generation.current)return false;}
   }
   if(isConflict(cause)&&++rejectedSaves.current<=3){again=true;retryDelay=noteConflictRetryDelayMs;setStatus(translate(zh, "notes.mergingChanges"));return false;}
   if(cause instanceof NoteTitleError){setNameError(titleErrorText(cause.reason,zh));setStatus(translate(zh, "notes.unsaved"));return false;}
   if(cause instanceof WriteAttemptError&&(cause.phase==='not-submitted'||cause.phase==='rejected')){
    if(cause.phase==='rejected'&&isConflict(cause.cause)&&++rejectedSaves.current<=3){again=true;retryDelay=noteConflictRetryDelayMs;setStatus(translate(zh, "notes.mergingChanges"));return false;}
    if(cause.phase==='not-submitted'&&!isKnownRejection(cause.cause))retryPreparation();
    setError(translate(zh, "notes.notSavedYourInputIsKeptRetry"));setStatus(translate(zh, "notes.unsaved"));return false;
   }
   if(cause instanceof NoteSyncConflictError){syncCurrent({...currentRef.current!,conflict:cause.conflict});requireMerge();return false;}
   if(cause instanceof NoteMergeError){requireMerge();return false;}
   if(!requestId&&!isKnownRejection(cause))retryPreparation();
   if(requestId)unconfirmed.current={kind:'save',requestId,value,source:value.note.source,before};
   setError(requestId?(translate(zh, "notes.checkingTheLocalSaveResultYourInputIs")):(translate(zh, "notes.notSubmittedYourInputIsKeptRetry")));
   setStatus(requestId?(translate(zh, "notes.saveUnconfirmed")):(translate(zh, "notes.unsaved")));return false;
  }finally{
   saving.current=false;inFlight.current='';refreshQueue.invalidate();
   const sameDocument=token===generation.current,flush=sameDocument&&flushAfterSave.current;
   flushAfterSave.current=false;
   if(sameDocument?again:pending.current)scheduleSave(retryDelay??(flush?0:noteAutosaveDelayMs));
  }
 },[api,syncCurrent,zh,authority,adoptCloud,confirmMissing,scheduleSave]);
 const saveRef=useRef(save);saveRef.current=()=>{if(saveTask.current)return saveTask.current;const task=save();saveTask.current=task;void task.finally(()=>{if(saveTask.current===task)saveTask.current=null;});return task;};
 const flushPendingSave=useCallback(()=>{
  if(!pending.current||previewRef.current)return;
  if(saving.current){flushAfterSave.current=true;return;}
  void saveRef.current();
 },[]);
 function saveOnEditorBlur(event:ReactFocusEvent<HTMLDivElement>){
  if(event.relatedTarget instanceof Node&&event.currentTarget.contains(event.relatedTarget))return;
  flushPendingSave();
 }
 useEffect(()=>{
  if(!visible){flushPendingSave();return;}
  window.addEventListener('blur',flushPendingSave);
  return()=>window.removeEventListener('blur',flushPendingSave);
 },[visible,flushPendingSave]);
 useEffect(()=>{if(available&&!readOnly){if(unconfirmed.current){void observeRef.current();return;}if(pending.current)scheduleSave();}},[available,readOnly,scheduleSave]);
 const protect=useCallback(()=>opening.current&&(!compactId||!documentRead.current)||previewRef.current||parked.current.size?Promise.resolve(false):saveRef.current(),[compactId]);
 useEffect(()=>lifecycle.beforeRetire(protect),[lifecycle,protect]);
 const protectPreview=compact?.protect;
 useLayoutEffect(()=>protectPreview?.(protect),[protectPreview,protect]);
 useEffect(()=>{const close=(event:BeforeUnloadEvent)=>{if(previewRef.current||parked.current.size||pending.current||saving.current||resourceWrites.current||opening.current||composingBody.current||composingTitle.current||actionRef.current||tagInput.current){event.preventDefault();event.returnValue='';}};window.addEventListener('beforeunload',close);return()=>{window.removeEventListener('beforeunload',close);clearTimeout(timer.current);};},[]);

 async function select(row:Pick<NoteRow,'fileId'>,open=true,requested=false){
  if(previewRef.current||opening.current&&(!requested||!documentRead.current)||resourceWrites.current||actionRef.current||!readable.current)return;
  opening.current=true;setWorking(true);documentRead.current?.abort();const controller=new AbortController();documentRead.current=controller;
  try{if(!await hover.dismiss()||!await saveRef.current()||controller.signal.aborted)return;const kept=parked.current.get(row.fileId),value=kept?.value??await api.read(row.fileId,undefined,controller.signal);if(!controller.signal.aborted){if(currentRef.current?.file.fileId!==row.fileId)generation.current++;if(!requested)originNote.current=undefined;syncCurrent(value);if(kept){parked.current.delete(row.fileId);unconfirmed.current=kept.unconfirmed;pending.current=!!kept.unconfirmed||value.note.source!==value.baseline?.source;}mergeRequired.current=false;setMergeNeeded(!!value.conflict);setError(value.conflict?(translate(zh, "notes.changesNeedMerging")):'');setStatus(value.conflict?(translate(zh, "notes.mergeRequired")):kept&&pending.current?(translate(zh, "notes.unsaved")):'');if(kept&&pending.current&&!unconfirmed.current)scheduleSave();if(open){setNavigation(false);requestAnimationFrame(()=>documentPane.current?.focus({preventScroll:true}));}return true;}}
  catch(cause){if(!controller.signal.aborted)setError(String(cause));}
  finally{if(documentRead.current===controller){documentRead.current=undefined;opening.current=false;setWorking(false);}}
 }
 const originNote=useRef<string|undefined>(undefined);
 const focusNote=useRef<(id:string)=>Promise<void>>(async()=>{});
 focusNote.current=async id=>{
  if(currentRef.current?.file.fileId===id&&!opening.current){if(await hover.dismiss())showDocument();return;}
  if(!await select({fileId:id},true,true))throw Error('Note unavailable');
 };
 useEffect(()=>{
  if(compactId)return;
  return lifecycle.onDetail?.(async(operation,{id})=>{
   if(operation!=='open-source-note'||!isReeflatId(id))throw Error('Invalid note navigation');
   await focusNote.current(id);
   originNote.current=id;
  });
 },[compactId,lifecycle]);
 const createFromGuide=useRef<()=>Promise<void>>(async()=>{});
 createFromGuide.current=()=>create(null);
 useEffect(()=>{
  if(!available||readOnly||compactId)return;
  return lifecycle.onCreate?.(()=>createFromGuide.current());
 },[available,readOnly,compactId,lifecycle]);
 useEffect(()=>{
  if(!active)return;
  if(compactId){
   if(available&&!currentRef.current)void select({fileId:compactId},false);
   return()=>documentRead.current?.abort();
  }
  const initial=createRefreshQueue(async()=>{
   let opened:ReturnType<typeof select>|undefined;
   const items=await loadBranch(null,row=>{if(!currentRef.current&&!opening.current)opened=select(row,false);});
   return !!items&&(!opened||!!await opened);
  });
  if(available&&!branchesRef.current.root?.loaded)initial.invalidate();
  return()=>{initial.close();for(const controller of reads.current.values())controller.abort();reads.current.clear();documentRead.current?.abort();};
 },[compactId,available,readOnly,api,loadBranch,active]);

 const protectedInput=()=>previewRef.current||saving.current||resourceWrites.current||opening.current||invalidInput.current||unconfirmed.current||composingTitle.current||composingBody.current||composingTag.current||actionRef.current||tagInput.current||!readable.current;
 const refreshQueue=useMemo(()=>createRefreshQueue(async signal=>{
  if(!activeView.current){deferredRefresh.current=true;return true;}
  if(!readable.current||previewRef.current)return false;
  const before=currentRef.current,token=generation.current;
  if(before?.file.versionId){
   const fileId=before.file.fileId;
   if(deletedNoteId.current===fileId)return retireMissing(fileId);
   if(protectedInput())return false;
  }
  for(const [id,result] of publications.current){await api.acknowledge(result);publications.current.delete(id);}
  if(!before||!before.file.versionId)return true;
  let value:OpenNote;
  try{value=await api.read(before.file.fileId,undefined,signal);}
  catch(cause){
   if(token!==generation.current||currentRef.current?.file.fileId!==before.file.fileId)return true;
   if(isNotFound(cause))return await confirmMissing(before.file.fileId,token,signal)&&retireMissing(before.file.fileId);
   throw cause;
  }
  const latest=currentRef.current;
  if(token!==generation.current||latest?.file.fileId!==before.file.fileId)return true;
  if(authority){
   if(latest.file.versionId!==before.file.versionId)return false;
   if(value.file.versionId!==before.file.versionId&&value.file.requestId!==inFlight.current&&value.file.requestId!==unconfirmed.current?.requestId)adoptCloud(value);
   return true;
  }
  if(latest!==before||protectedInput())return false;
  if(value.file.versionId===before.file.versionId&&value.file.revision===before.file.revision&&value.conflict?.fingerprint===before.conflict?.fingerprint)return true;
  if(pending.current){
   const note=before.baseline&&!value.conflict?mergeNote(before.baseline,before.note,value.note):null;
   if(!note){
    if(value.conflict)syncCurrent({...before,conflict:value.conflict});
    requireMerge();return true;
   }
   pending.current=note.source!==value.note.source;
   syncCurrent({...value,note});updateRows({...value,note});
   setError('');setStatus(translate(zh,pending.current?"notes.unsaved":"notes.saved"));
   if(pending.current)scheduleSave();
   return true;
  }
  syncCurrent(value);updateRows(value);setMergeNeeded(!!value.conflict);setError(value.conflict?translate(zh, "notes.changesNeedMerging"):'');setStatus(value.conflict?translate(zh, "notes.mergeRequired"):'');
  return true;
 },(_cause,attempt)=>{if(attempt>=3)setError(translate(zh, "notes.unableToReadUpdatesRetryingYourContentIs"));}),[api,syncCurrent,zh,authority,adoptCloud,confirmMissing,retireMissing,requireMerge,scheduleSave]);
 const treeRefresh=useMemo(()=>createRefreshQueue(async()=>{
  if(!activeView.current){deferredRefresh.current=true;return true;}
  // The directory and save operations share one plugin runtime.
  if(!readable.current||previewRef.current||saving.current)return false;
  setRefresh(value=>value+1);
  return true;
 }),[]);
 useEffect(()=>()=>treeRefresh.close(),[treeRefresh]);
 useEffect(()=>()=>refreshQueue.close(),[refreshQueue]);
 const invalidate=useCallback((fileId?:string,revision?:number)=>{
  if(!activeView.current){deferredRefresh.current=true;return;}
  if(!compactId)treeRefresh.invalidate();
  const value=currentRef.current;if(!fileId||value?.file.fileId===fileId)refreshQueue.invalidate();
 },[compactId,refreshQueue,treeRefresh]);
 const insertCreated=useCallback((value:OpenNote)=>{
  const row=rowFromNote(value),key=branchKey(row.parentId);
  setBranches(old=>{
   const branch=old[key]??emptyBranch(),previous=branch.items.find(item=>item.fileId===row.fileId);
   if(previous&&previous.revision>=row.revision)return old;
   const items=[...branch.items.filter(item=>item.fileId!==row.fileId),row].sort((left,right)=>left.title.localeCompare(right.title));
   return {...old,[key]:{...branch,items}};
  });
 },[]);
 useEffect(()=>{
  if(active&&deferredRefresh.current){deferredRefresh.current=false;invalidate();}
 },[active,invalidate]);
 useEffect(()=>api.subscribe(result=>{if(result.status==='committed')invalidate(result.fileId,Number(result.revision));}),[api,invalidate]);
 useEffect(()=>{if(available&&visible&&contentRevision>0)invalidate();},[available,visible,contentRevision,invalidate]);
 useEffect(()=>{
  if(!available||!visible||!entityChanges?.length)return;
  const current=currentRef.current;
  for(const change of entityChanges){
   if(change.kind==='entity.changed'&&change.type==='document'&&change.origin==='local'&&change.revision==='1'){
    if(!compactId&&change.entityId!==previewRef.current?.file.fileId&&change.entityId!==current?.file.fileId)
     void api.read(change.entityId,1).then(insertCreated,()=>treeRefresh.invalidate());
    continue;
   }
   if(change.kind==='query.changed'||change.type==='document'&&change.entityId===current?.file.fileId)refreshQueue.invalidate();
   if(!compactId)treeRefresh.invalidate();
  }
 },[available,visible,compactId,entityChanges,api,insertCreated,treeRefresh,refreshQueue]);
 useEffect(()=>{
  if(compactId||!available||!active||observedTree.current===refresh)return;
  observedTree.current=refresh;
  void loadBranch(null);
  for(const id of expanded)void loadBranch(id);
 },[compactId,refresh,available,active,loadBranch]);

 function change(title:string|undefined,body:string|undefined,metadata:{tags?:string[];icon?:string|null}={}){
  const draft=previewRef.current;
  if(draft){if(!writable.current)return false;try{showPreview({...draft,note:editNote(draft.note,{...metadata,...(title===undefined?{}:{title})},body??draft.note.body,new Date().toISOString())});return true;}catch(cause){setError(String(cause));return false;}}
  const value=currentRef.current,composing=composingTitle.current||composingBody.current;
  if(!value||actionRef.current||((deletedDraft||!authority&&unconfirmed.current&&unconfirmed.current.kind!=='create'||invalidInput.current||!writable.current)&&!composing))return false;
  if((title===undefined||title===value.note.fields.title)&&(body===undefined||body===value.note.body)&&Object.entries(metadata).every(([key,next])=>sameValue(next,value.note.fields[key])))return true;
  pending.current=true;setNameError('');setError('');
  try{
   const note=editNote(value.note,{...metadata,...(title===undefined?{}:{title})},body??value.note.body,new Date().toISOString());syncCurrent({...value,note});setStatus(translate(zh, "notes.unsaved"));
   if(writable.current&&!unconfirmed.current&&deletedNoteId.current!==value.file.fileId)scheduleSave();else clearTimeout(timer.current);return true;
  }catch(cause){invalidInput.current=true;setError(String(cause));return false;}
 }
 function showCreated(value:OpenNote){
  const parentId=rowFromNote(value).parentId;
  if(parentId)setExpanded(old=>new Set(old).add(parentId));
  insertCreated(value);
 }
 async function create(parentId:string|null,draft?:OpenNote,recoveringDeletion=false){
  if(previewRef.current||opening.current||busy||resourceWrites.current||actionRef.current||composingTitle.current||composingBody.current||tagInput.current||!writable.current||!readable.current)return;
  const id=draft?.file.fileId??newReeflatId(),requestId=newReeflatId(),base=translate(zh, "notes.untitled");
  let title=draft?String(draft.note.fields.title):base;
  if(!draft){const names=new Set((branchesRef.current[branchKey(parentId)]?.items??[]).map(row=>row.title.normalize('NFC').toLowerCase()));for(let suffix=2;names.has(title.normalize('NFC').toLowerCase());suffix++)title=base+' '+suffix;}
  const initial:OpenNote=draft??{file:{fileId:id,revision:0},note:createNote(id,title,new Date().toISOString(),'',[],parentId)};
  const previousSave=draft?Promise.resolve(true):saveRef.current();
  showPreview(initial);setCreating(true);setNavigation(false);setTitleDraft(null);
  const retainPrevious=()=>{const value=currentRef.current;if(value&&!recoveringDeletion&&value.file.fileId!==id&&(pending.current||unconfirmed.current))parked.current.set(value.file.fileId,{value,unconfirmed:unconfirmed.current});};
  try{
   await previousSave;
   const result=await api.create({noteId:id,requestId,title,body:initial.note.body,tags:initial.note.fields.tags as string[],parentId,autoTitle:!draft});
   if(result.status!=='committed')throw new WriteAttemptError('unknown',result.status);
   const canonical={file:result,note:parseNote(result.source,id)};await previousSave;retainPrevious();
   const entered=previewRef.current??initial,tail=Object.fromEntries(['title','icon','tags','parentId'].filter(key=>recoveringDeletion&&key==='icon'&&!!entered.note.fields.icon||!sameValue(initial.note.fields[key],entered.note.fields[key])).map(key=>[key,entered.note.fields[key]]));
   const note=entered.note.source===initial.note.source&&!Object.keys(tail).length?canonical.note:editNote(canonical.note,tail,entered.note.body,new Date().toISOString());
   generation.current++;showPreview(null);syncCurrent({...canonical,note,baseline:canonical.note});unconfirmed.current=null;invalidInput.current=false;mergeRequired.current=false;setMergeNeeded(false);setNameError('');setError('');
   pending.current=note.source!==canonical.note.source;setStatus(pending.current?(translate(zh, "notes.unsaved")):(translate(zh, "notes.saved")));
   showCreated({...canonical,note});if(pending.current)scheduleSave(0);
   if(!result.published){publications.current.set(id,result);refreshQueue.invalidate();}
  }catch(cause){
   await previousSave;retainPrevious();const entered=previewRef.current??initial;
   generation.current++;showPreview(null);syncCurrent(entered);pending.current=true;invalidInput.current=false;mergeRequired.current=false;setMergeNeeded(false);
   const rejected=cause instanceof WriteAttemptError&&(cause.phase==='not-submitted'||cause.phase==='rejected');
   unconfirmed.current={kind:'create',requestId,value:initial,source:initial.note.source,rejected};
   setError(translate(zh, rejected ? "notes.creationInputKept" : "notes.checkingSaveInputKept"));
   setStatus(translate(zh, rejected ? "notes.unsaved" : "notes.saveUnconfirmed"));
  }finally{setCreating(false);}
 }
 function recoverDeletedDraft(){
  const removed=currentRef.current;
  if(!removed||!deletedDraft||!writable.current||opening.current||busy||previewRef.current||unconfirmed.current||resourceWrites.current)return;
  const fileId=newReeflatId(),parentId=rowFromNote(removed).parentId;
  const title=(titleDraft??String(removed.note.fields.title)).trim()||translate(zh,"notes.untitled");
  const pendingTag=tagInput.current.trim(),tags=removed.note.fields.tags as string[];
  const now=new Date().toISOString();
  try{
   const note=createNote(fileId,title,now,removed.note.body,pendingTag&&!tags.includes(pendingTag)?[...tags,pendingTag]:tags,parentId);
   const icon=rowFromNote(removed).icon;
   const draftNote=icon?editNote(note,{icon},note.body,now):note;
   tagInput.current='';setTagEditing(false);setTagDraft('');
   void create(parentId,{file:{fileId,revision:0},note:draftNote},true);
  }catch{setNameError(translate(zh,"notes.creationInputKept"));}
 }
 async function observe(){
  const token=generation.current,original=unconfirmed.current;if(!original||original.rejected||opening.current||busy||!writable.current)return;opening.current=true;if(!authority)setWorking(true);
  try{
   const fileId=original.value.file.fileId;
   const result=await api.reconcile({fileId,requestId:original.requestId,expectedRevision:original.value.file.revision});if(token!==generation.current)return;
   if(deletedNoteId.current===fileId){
    if(result.requestId===original.requestId&&result.fileId===fileId&&(
     result.status==='committed'&&result.revision===original.value.file.revision+1||result.status==='superseded'&&'expectedRevision' in result&&result.expectedRevision===original.value.file.revision&&result.currentRevision>result.expectedRevision)){
     unconfirmed.current=null;setStatus(translate(zh,"notes.unsaved"));
    }
    return;
   }
   if(authority&&result.status==='superseded'){unconfirmed.current=null;await readCloud(fileId);return;}
   if(result.status==='superseded'){
    if(!('expectedRevision' in result)||!('currentRevision' in result))throw Error('Invalid reconciliation');
    if(result.fileId!==original.value.file.fileId||result.requestId!==original.requestId||result.expectedRevision!==original.value.file.revision||result.currentRevision<=original.value.file.revision)throw Error('Invalid reconciliation');
    const latest=currentRef.current;if(!latest||latest.file.fileId!==result.fileId)throw Error('Session changed');
    unconfirmed.current=null;const prepared=await api.prepareEdit(latest);syncCurrent(prepared);pending.current=true;setError('');setStatus(translate(zh, "notes.unsaved"));
   }else{
    if(result.status!=='committed'||result.fileId!==original.value.file.fileId||result.revision!==original.value.file.revision+1)return;
    const acknowledged=result;
    void api.acknowledge(result).catch(()=>refreshQueue.invalidate());
    if(acknowledged.status==="committed"&&acknowledged.conflicted){const conflict=await api.findConflict(result.fileId);if(conflict){unconfirmed.current=null;syncCurrent({...currentRef.current!,file:result,conflict});requireMerge();return;}}
    const canonical=await api.read(result.fileId);if(token!==generation.current)return;
    if(canonical.conflict){unconfirmed.current=null;syncCurrent({...currentRef.current!,file:result,conflict:canonical.conflict});requireMerge();return;}
    unconfirmed.current=null;
    acceptSaved(original.before??original.value,canonical,original.requestId);
    if(original.kind==='create')showCreated(canonical);
   }
   if(pending.current)scheduleSave();else if(!compactId&&original.kind!=='create')void loadBranch(currentRef.current?.note.fields.parentId as string|null??null);
  }catch(cause){
   if(token!==generation.current||deletedNoteId.current===original.value.file.fileId||isNotFound(cause)&&await confirmMissing(original.value.file.fileId,token).catch(()=>false))return;
   if(!authority&&cause instanceof NoteMergeError)requireMerge();else{setError(translate(zh, "notes.checkingTheLocalSaveResultYourInputIs"));setStatus(translate(zh, "notes.saveUnconfirmed"));}
  }
  finally{opening.current=false;setWorking(false);refreshQueue.invalidate();}
 }
 const observeRef=useRef(observe);observeRef.current=observe;
 const needsObservation=visible&&!!unconfirmed.current&&!unconfirmed.current.rejected;
 useEffect(()=>{if(!needsObservation)return;const timer=setInterval(()=>void observeRef.current(),5000);return()=>clearInterval(timer);},[needsObservation]);
 async function beginAction(kind:'move'|'delete'){if(busy||readOnly||actionRef.current||!currentRef.current||!await saveRef.current())return;actionRef.current=kind;setAction(kind);setError('');}
 const controlsDisabled=readOnly||!preview&&(deletedDraft||busy||mergeNeeded||!!current?.conflict||!authority&&!!unconfirmed.current&&unconfirmed.current.kind!=='create'||invalidInput.current||!!action);
 const resources=useNoteResources(api,shown?.file.revision&&!deletedDraft?shown.file.fileId:undefined,zh);
 const importNoteFiles=async(files:File[])=>{if(resourceWrites.current||!writable.current)throw Error('Import unavailable');resourceWrites.current=true;clearTimeout(timer.current);try{if(saveTask.current)await saveTask.current;if(unconfirmed.current||!writable.current)throw Error('Save unconfirmed');return await resources.importFiles(files);}finally{resourceWrites.current=false;if(pending.current)scheduleSave();}};
 const openReference=async(uri:string,reference?:string,wiki?:string)=>{if(isWebLink(uri))return api.openLink(uri);const value=currentRef.current;if(!value)return;const resolved=await api.resolveReference(value.file.fileId,{href:uri,...(reference?{reference}:{}),...(wiki?{wiki}:{})});if(resolved.kind==='note'){if(compact)return compact.open(resolved.id);const path=await api.collection({kind:'path',fileId:resolved.id});let row=path.items.find(row=>row.fileId===resolved.id),cursor=path.nextCursor;for(let step=0;!row&&cursor&&step<104;step++){const page=await api.collection({kind:'path',fileId:resolved.id},cursor);row=page.items.find(row=>row.fileId===resolved.id);cursor=page.nextCursor;}if(!row)throw Error('Note unavailable');return select(row);}return resources.openAsset(resolved);};
 async function withNote(row:NoteRow,run:()=>void){
  if(opening.current||actionRef.current||tagInput.current||composingTag.current||composingBody.current||composingTitle.current)return;
  if(currentRef.current?.file.fileId!==row.fileId&&!await select(row))return;
  if(currentRef.current?.file.fileId===row.fileId)run();
 }
 async function documentMenu(event:ReactMouseEvent<HTMLElement>,row:NoteRow){
  event.preventDefault();event.stopPropagation();const target=event.currentTarget.querySelector<HTMLElement>('.notes-note-entry')??event.currentTarget,rect=target.getBoundingClientRect();
  const {clientX:x,clientY:y}=event,serial=++menuSerial.current;
  const disabled=controlsDisabled||!available||!!tagDraft||composingTag.current||composingBody.current||composingTitle.current;
  const favorite=available&&!row.conflicted?await api.favoriteState(row.fileId).catch(()=>null):null;
  if(serial!==menuSerial.current||!target.isConnected)return;
  openContextMenu({x:x||rect.left,y:y||rect.bottom,label:row.title,returnFocus:target,actions:[
   {key:'favorite',icon:'reeflat-bookmark',label:favorite?.favorite?(translate(zh, "notes.removeFromFavorites")):(translate(zh, "notes.addToFavorites")),
    disabled:readOnly||!favorite,run:()=>{if(!favorite)return;const key='notes-favorite-'+row.fileId;
     void api.setFavorite(row.fileId,favorite).then(()=>notify(
      favorite.favorite?(translate(zh, "notes.removedFromFavorites")):(translate(zh, "notes.addedToFavorites")),{key,tone:'success',duration:1800}),
      error=>notify(isKnownRejection(error)?(translate(zh, "notes.unableToUpdateFavoritesTryAgain")):(translate(zh, "notes.checkingTheFavoriteChange")),
       {key,tone:isKnownRejection(error)?'error':'warning',duration:isKnownRejection(error)?4500:0}));
    }},
   {key:'rename',label:translate(zh, "notes.rename"),disabled,run:()=>{void withNote(row,()=>{titleInput.current?.focus();titleInput.current?.select();});}},
   {key:'child',label:translate(zh, "notes.newChildNote"),disabled,run:()=>{void create(row.fileId);}},
   {key:'move',label:translate(zh, "notes.move"),disabled,run:()=>{void withNote(row,()=>{void beginAction('move');});}},
   {key:'delete',label:translate(zh, "notes.delete"),group:'delete',disabled,run:()=>{void withNote(row,()=>{void beginAction('delete');});}},
  ]});
 }
 function finishTag(cancel=false){
  if(composingTag.current)return;
  const value=currentRef.current,tag=tagInput.current.trim();if(!value)return;
  const tags=value.note.fields.tags as string[];
  if(!cancel&&tag&&!tags.includes(tag)&&!change(undefined,undefined,{tags:[...tags,tag]}))return;
  tagInput.current='';setTagDraft('');setTagEditing(false);if(pending.current)void saveRef.current();
 }
 const startTag=()=>{setNavigation(false);setTagEditing(true);requestAnimationFrame(()=>tagField.current?.focus());};
 const locate=useCallback(async(path:NoteRow[],signal:AbortSignal)=>{
  for(const row of path){
   signal.throwIfAborted();
   const cached=branchesRef.current[branchKey(row.parentId)];
   if(cached?.items.some(item=>item.fileId===row.fileId&&item.parentId===row.parentId))continue;
   const items=await loadBranch(row.parentId,undefined,false,row.fileId);
   signal.throwIfAborted();
   if(!items?.some(item=>item.fileId===row.fileId))throw Error('Cannot reveal note');
  }
  setExpanded(old=>new Set([...old,...path.slice(0,-1).map(row=>row.fileId)]));
 },[loadBranch]);
 async function chooseIcon(row:NoteRow,icon:string|null){
  if(controlsDisabled||!available||tagInput.current||composingTitle.current||composingBody.current||composingTag.current)return false;
  if(currentRef.current?.file.fileId!==row.fileId&&!await select(row,false))return false;
  if(currentRef.current?.file.fileId!==row.fileId||!change(undefined,undefined,{icon}))return false;
  clearTimeout(timer.current);void saveRef.current();return true;
 }
 const treeNavigation=useRef<ListWindowNavigation>(null);
 const treeEntries=useMemo(()=>{
  const entries:TreeEntry[]=[],seen=new Set<string>();
  function visit(parentId:string|null,depth:number){
   const key=branchKey(parentId),branch=branches[key];
   if(!branch)return;
   for(const row of branch.items){
    if(seen.has(row.fileId))continue;
    seen.add(row.fileId);
    entries.push({key:row.fileId,row,depth});
    if(expanded.has(row.fileId))visit(row.fileId,depth+1);
   }
   if(branch.error||branch.nextCursor||branch.busy&&!branch.items.length)entries.push({key:'status-'+key,parentId,busy:branch.busy,error:branch.error,more:!!branch.nextCursor});
  }
  visit(null,0);
  return entries;
 },[branches,expanded]);
 const currentTree=useRef(treeEntries);
 currentTree.current=treeEntries;
 const revealTreeRow=useCallback((fileId:string,focus:boolean)=>{
  treeNavigation.current?.reveal(currentTree.current.findIndex(entry=>entry.key===fileId),focus?'.notes-note-entry':undefined);
 },[]);
 const tree=()=> <ListWindow rows={treeEntries} identify={treeEntryKey} active={visible} navigation={treeNavigation} render={(entry,index)=>{
  if(!('row' in entry))return entry.error
   ?<li key={entry.key} data-list-index={index} className="notes-list-error" role="alert">{translate(zh, "notes.cannotReadTheListInputKept")}<button type="button" disabled={!available||entry.busy} onClick={()=>void loadBranch(entry.parentId)}>{translate(zh, "notes.readAgain")}</button></li>
   :entry.more?<MoreBranch key={entry.key} index={index} zh={zh} enabled={active&&visible&&available} busy={entry.busy} load={()=>void loadBranch(entry.parentId,undefined,true)}/>
   :<li key={entry.key} data-list-index={index} role="status">{translate(zh, "notes.loading2")}</li>;
  const {row,depth}=entry;
  return <li key={row.fileId} data-list-index={index} aria-posinset={index+1} aria-setsize={treeEntries.length}><div className="notes-tree-row" style={{paddingLeft:`calc(${Math.min(depth,12)} * var(--rf-note-tree-indent))`}} data-note-id={row.fileId} onContextMenu={event=>documentMenu(event,row)}>
   <button type="button" className="notes-disclosure" aria-label={(translate(zh, "notes.expand"))+row.title} aria-expanded={expanded.has(row.fileId)} disabled={!available} onClick={()=>{if(expanded.has(row.fileId))setExpanded(old=>{const next=new Set(old);next.delete(row.fileId);return next;});else{setExpanded(old=>new Set(old).add(row.fileId));if(!reads.current.has(row.fileId))void loadBranch(row.fileId);}}}><Icon name={expanded.has(row.fileId)?"reeflat-chevron-down":"reeflat-chevron-right"} size={14}/></button>
   <DocumentIconPicker value={row.icon} locale={locale} label={(translate(zh, "notes.changeIcon"))+row.title} disabled={!available||controlsDisabled||!!tagDraft||!!preview} onSelect={icon=>chooseIcon(row,icon)}/>
   <button type="button" className="notes-note-entry" aria-current={row.fileId===shown?.file.fileId?'page':undefined} disabled={!available||busy||!!action||!!tagDraft} onClick={()=>void select(row)} onKeyDown={event=>{
    if(event.key!=='ArrowDown'&&event.key!=='ArrowUp')return;
    const direction=event.key==='ArrowDown'?1:-1;
    let next=index+direction;
    while(treeEntries[next]&&!('row' in treeEntries[next]))next+=direction;
    if(treeEntries[next]){event.preventDefault();treeNavigation.current?.reveal(next,'.notes-note-entry');}
   }} title={row.title}>{row.title|| (translate(zh, "notes.untitled"))}</button>
  </div></li>;
 }}/>;
 async function showTag(tag:string){if(!await saveRef.current())return;setSidebarTag(old=>({tag,serial:(old?.serial??0)+1}));setNavigation(true);requestAnimationFrame(()=>sidebarPane.current?.focus({preventScroll:true}));}
 async function showNavigation(){if(returnFromDetail&&originNote.current===currentRef.current?.file.fileId){await returnFromDetail().catch(()=>{});return;}if(!await saveRef.current())return;setNavigation(true);requestAnimationFrame(()=>sidebarPane.current?.focus({preventScroll:true}));}
 useEffect(()=>{const node=documentPane.current;if(node)return bindBackNavigation(node,showNavigation,()=>available&&!!current&&!navigation);},[available,current,navigation,returnFromDetail]);
 function showDocument(){setNavigation(false);requestAnimationFrame(()=>documentPane.current?.focus({preventScroll:true}));}
 useEffect(()=>{if(!preview)return;const frame=requestAnimationFrame(()=>documentPane.current?.querySelector<HTMLElement>('.cm-content')?.focus({preventScroll:true}));return()=>cancelAnimationFrame(frame);},[preview?.file.fileId]);
 const viewGeneration=generation.current;
 const deletedDraftNotice=deletedDraft&&!preview&&<div role="status" data-rf-part="note-save-state">
  <span>{translate(zh,"notes.deletedDraftKept")}</span>
  <button type="button" data-rf-variant="text" disabled={!available||readOnly||busy||!!unconfirmed.current} onClick={recoverDeletedDraft}>{translate(zh,"notes.saveDraftAsNewNote")}</button>
 </div>;
 const revealOutline=()=>new Promise<void>(resolve=>{setNavigation(false);requestAnimationFrame(()=>resolve());});
 const composition=(active:boolean)=>{
  composingBody.current=active;if(previewRef.current)return;
  if(active){clearTimeout(timer.current);pending.current=true;}
  else{if(pending.current&&!unconfirmed.current)scheduleSave();refreshQueue.invalidate();}
 };
 const mergeControl=!authority&&mergeNeeded&&shown&&<div className="notes-error"><NoteMerge key={shown.file.fileId} api={api} value={shown} locale={locale} disabled={!available||readOnly||busy} onDraft={value=>{syncCurrent(value);pending.current=true;mergeRequired.current=true;}} onApply={value=>{syncCurrent(value);pending.current=true;mergeRequired.current=false;setMergeNeeded(false);setError('');setStatus(translate(zh, "notes.unsaved"));scheduleSave(noteConflictRetryDelayMs);}}/></div>;
 if(compactId)return <div className="notes-hover-editor" onBlur={saveOnEditorBlur}>
  {shown?<><header><DocumentIcon value={shown.note.fields.icon as string|null}/><strong>{String(shown.note.fields.title)}</strong></header>
    {mergeControl}{deletedDraftNotice}
   <Editor profile="compact" options={{mode:'live',toolbar:false}} resetToken={editorReset} locale={locale}
    source={shown.note.body} onChange={body=>change(undefined,body)} onCompositionChange={composition} protectComposition preserveExternalUndo
     onResolveImage={available&&!deletedDraft?resources.resolveImage:undefined} onOpenLink={available&&!deletedDraft?openReference:undefined}
    label={translate(zh, "notes.markdownContent")} readOnly={controlsDisabled}/>
   {(error||status&&status!==(translate(zh, "notes.saved"))||readOnly)&&<div role="status" data-rf-part="note-save-state">
    {error||(readOnly?(translate(zh, "notes.readOnly")):status)}
    {error&&pending.current&&!unconfirmed.current&&!mergeNeeded&&<button type="button" data-rf-variant="text" disabled={!available||busy||readOnly} onClick={()=>void saveRef.current()}>{translate(zh, "notes.retry")}</button>}
   </div>}
  </>:error?<p role="status">{translate(zh, "notes.unableToLoadNote")} <button type="button" data-rf-variant="text" disabled={!available||busy} onClick={()=>void select({fileId:compactId},false)}>{translate(zh, "notes.retry")}</button></p>
    :<p role="status">{status||translate(zh, "notes.loading2")}</p>}
  <AttachmentFallback api={api} asset={resources.unopened} zh={zh}/>
 </div>;
 return <><section className="notes-view" ref={hover.scope} {...hover.triggers} data-navigation={navigation||!shown||undefined} aria-label={translate(zh, "notes.notes")} onKeyDown={event=>{if((event.ctrlKey||event.metaKey)&&event.key.toLowerCase()==='s'){event.preventDefault();event.stopPropagation();void saveRef.current();}}}><NotesSidebar onMount={element=>{sidebarPane.current=element;}} onBack={showDocument} api={api} lifecycle={lifecycle} locale={locale} available={available} readOnly={readOnly} disabled={!!preview||busy||!!action||!!tagDraft} createDisabled={!available||controlsDisabled||!!tagDraft||!!preview} creating={creating} current={shown} refresh={refresh} tagRequest={sidebarTag} onOutlineMount={setOutlineTarget} onOutlineQuery={setOutlineQuery} onOutlineFold={folded=>bodyEditor.current?.foldOutline(folded)} renderTree={tree} onReveal={revealTreeRow} onIconChoose={chooseIcon} onCreate={()=>void create(null)} onCollapse={()=>setExpanded(new Set())} onAddTag={startTag} onLocate={locate} onOpen={row=>void select(row)} onContextMenu={documentMenu}/><div className="notes-document" ref={documentPane} tabIndex={-1} onBlur={saveOnEditorBlur}>
   {mergeControl}{deletedDraftNotice}
  {shown?<><header className="notes-document-heading"><button type="button" className="notes-compact-back" aria-label={translate(zh, "notes.noteNavigation")} title={translate(zh, "notes.noteNavigation")} onClick={()=>void showNavigation()}><Icon name="reeflat-chevron-left"/></button><DocumentIconPicker value={shown.note.fields.icon as string|null??null} locale={locale} label={translate(zh, "notes.changeDocumentIcon")} disabled={!available||controlsDisabled||!!tagDraft||!!preview} onSelect={icon=>chooseIcon(rowFromNote(shown),icon)}/><input key={editorReset} ref={titleInput} aria-label={translate(zh, "notes.noteTitle")} value={titleDraft??String(shown.note.fields.title)} aria-invalid={!!nameError}
   onCompositionStart={event=>{composingTitle.current=true;setTitleDraft(event.currentTarget.value);if(!previewRef.current)pending.current=true;}}
   onCompositionEnd={event=>{if(change(event.currentTarget.value,undefined))setTitleDraft(null);composingTitle.current=false;if(pending.current)scheduleSave();refreshQueue.invalidate();}}
   onKeyDown={event=>{if(event.key==='Enter'&&!event.nativeEvent.isComposing&&!composingTitle.current){event.preventDefault();void saveRef.current();}}}
   onChange={event=>{setTitleDraft(event.target.value);if(!composingTitle.current&&change(event.target.value,undefined))setTitleDraft(null);}} readOnly={controlsDisabled}/>
   <div className="notes-document-actions">
    {assistant&&!deletedDraft&&shown.file.revision>0&&<button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "notes.shareWithAssistant")} title={translate(zh, "notes.shareWithAssistant")} onClick={()=>assistant.share({pluginKey:'notes',entityId:shown.file.fileId,title:String(shown.note.fields.title).slice(0,80)})}><Icon name="reeflat-assistant"/></button>}
    <div className="notes-document-mode" ref={setModeTarget}/>
   </div></header>
   {nameError&&<div className="notes-error" role="alert">{nameError}</div>}
   <div className="notes-tags" data-rf-part="note-tags">
    {(shown.note.fields.tags as string[]).map((tag,index)=><span className="notes-tag" key={tag}><button type="button" title={tag} disabled={!!action} onClick={()=>void showTag(tag)}>{tag}</button><button type="button" aria-label={(translate(zh, "notes.removeTag"))+tag} disabled={controlsDisabled} onClick={()=>change(undefined,undefined,{tags:(shown.note.fields.tags as string[]).filter((_,at)=>at!==index)})}><Icon name="reeflat-close" size={12}/></button></span>)}
    {tagEditing?<form onSubmit={event=>{event.preventDefault();finishTag();}}>
     <input ref={tagField} aria-label={translate(zh, "notes.documentTag")} placeholder={translate(zh, "notes.tagName")} value={tagDraft} disabled={readOnly||working||!!action} onCompositionStart={()=>{composingTag.current=true;}} onCompositionEnd={()=>{composingTag.current=false;if(document.activeElement!==tagField.current)finishTag();}} onChange={event=>{tagInput.current=event.target.value;setTagDraft(event.target.value);}} onBlur={()=>finishTag()} onKeyDown={event=>{if(event.key==='Escape'&&!event.nativeEvent.isComposing&&!composingTag.current){event.preventDefault();event.stopPropagation();finishTag(true);}}}/>
    </form>:<button className="notes-tag-add" type="button" disabled={controlsDisabled} onClick={startTag}><Icon name="reeflat-tag" size={14}/>{translate(zh, "notes.addDocumentTag")}</button>}
   </div>
   {action&&<NoteAction kind={action} value={shown} api={api} locale={locale} readOnly={readOnly} onCancel={()=>{actionRef.current=null;setAction(null);titleInput.current?.focus();}} onDone={async result=>{if(viewGeneration!==generation.current)return;if(action==='delete')syncCurrent(null);else syncCurrent(await api.read(shown.file.fileId,result.publishedRevision??result.revision));actionRef.current=null;setAction(null);setError('');setStatus(translate(zh, "notes.saved"));setRefresh(value=>value+1);}}/>}
   <Editor resetToken={editorReset} key={shown.file.fileId} locale={locale} handle={bodyEditor} modeTarget={modeTarget} outlineTarget={outlineTarget} outlineQuery={outlineQuery} onOutlineNavigate={revealOutline} countTarget={countTarget} status={<span role="status" data-rf-part="note-save-state" aria-live="polite">{preview?(translate(zh, "notes.saving2")):status||(readOnly?(translate(zh, "notes.readOnly")):(translate(zh, "notes.saved")))}
    {unconfirmed.current?.kind==='create'&&unconfirmed.current.rejected
     ? <button type="button" data-rf-variant="text" disabled={!available||busy||!!preview} onClick={()=>void create(shown.note.fields.parentId as string|null??null,shown)}>{translate(zh, "notes.retryCreate")}</button>
     : error&&pending.current&&!unconfirmed.current&&!mergeNeeded
       ? <button type="button" data-rf-variant="text" disabled={!available||busy||!!action} onClick={()=>void saveRef.current()}>{translate(zh, "notes.retry")}</button> : null}
    {parked.current.size>0&&<button type="button" data-rf-variant="text" disabled={!!preview||busy} onClick={()=>{const entry=parked.current.values().next().value;if(entry)void select(rowFromNote(entry.value));}}>{translate(zh, "notes.previousNoteUnsaved")}</button>}
    </span>} tools={!deletedDraft&&<ResourceTools api={api} fileId={shown.file.fileId} locale={locale} disabled={!!preview||shown.file.revision===0||readOnly||working||!!action||resourceWrites.current||!available} editor={bodyEditor} resources={{...resources,importFiles:importNoteFiles}}/>} onResolveImage={available&&!deletedDraft?resources.resolveImage:undefined} onImportFiles={available&&!readOnly&&!preview&&!deletedDraft&&shown.file.revision>0?importNoteFiles:undefined} onOpenLink={available&&!deletedDraft?openReference:undefined} onWikiCompletion={available&&!preview&&!deletedDraft?wikiCompletion:undefined} source={shown.note.body} onChange={body=>change(undefined,body)} onCompositionChange={composition} label={translate(zh, "notes.markdownContent")} readOnly={controlsDisabled}/><footer className="notes-document-footer" data-rf-part="note-footer">{shown.file.revision>0&&!deletedDraft&&<NoteReferences key={'refs:'+shown.file.fileId} api={api} fileId={shown.file.fileId} revision={shown.file.revision} locale={locale} onOpen={row=>void select(row)}/>}<div className="notes-footer-count" ref={setCountTarget}/></footer></>:branches.root?.loaded&&!busy&&!error&&<div className="notes-empty"><button type="button" onClick={()=>void create(null)} disabled={readOnly||busy}>{translate(zh, "notes.newNote")}</button></div>}
 </div><AttachmentFallback api={api} asset={resources.unopened} zh={zh}/></section>{hover.layer}</>;
}
