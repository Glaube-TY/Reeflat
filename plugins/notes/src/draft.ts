import {signal,cleanup,effect,untracked} from "nsh";
import {allocate} from "../../../apps/ui/workbench";
import {OperationError} from "../../../packages/contracts/src/index";
import {editorProtection} from "../../../apps/ui/view-host";
import {WriteAttemptError,sameValue} from "../../../sdk/plugin/sync.js";
import {NoteMergeError,NoteTitleError,titleErrorText,type OpenNote,type NotesClient} from "./client";
import {createNote,editNote,parseNote,type Note} from "./markdown";
import {mergeNote} from "./merge.ts";
import {writtenWindow} from "./document";
import {noteNameError} from "./paths";

type Attempt={copy?:OpenNote;requestId:string;before:OpenNote;submitted:OpenNote;creating:boolean};
type Parked={value:OpenNote;attempt?:Attempt;failedCreation:boolean};
export function noteDraft(api:NotesClient,writable:()=>boolean,t:(name:string)=>string,zh:boolean,refresh:()=>void,preview?:()=>void,count?:()=>boolean){
 const current=signal<OpenNote|null>(null),pending=signal(false),statusKey=signal(""),problem=signal(""),titleError=signal(""),deleted=signal(false),merge=signal(false);
 const saving=signal(false),creating=signal(false),reading=signal(false),attempt=signal<Attempt|undefined>(undefined),failedCreation=signal(false),parked=signal(new Map<string,Parked>());
 const composing=signal(false),blocked=signal(false),invalid=signal(false);
 const offered=signal<OpenNote|null>(null);
 let focused=false,removed=false;
 function markDeleted(){
  removed=false;offered.set(null);deleted.set(true);pending.set(true);problem.set(t("deletedDraftKept"));
 }
 const protect=editorProtection();
 const headers=new WeakMap<Note,Note>();
 function editDraft(note:Note,fields:Parameters<typeof editNote>[1],body:string){
  const prefix=headers.get(note)??{...note,source:note.source.slice(0,note.bodyStart),body:""};
  const stamped=editNote(prefix,fields,"",new Date().toISOString());
  const header=body&&!stamped.source.endsWith("\n")?parseNote(stamped.source+"\n"):stamped;
  const next=Object.freeze({...header,source:header.source+body,body});
  headers.set(next,header);return next;
 }
 let generation=0,conflicts=0,alive=true,timer:ReturnType<typeof setTimeout>,observeTimer:ReturnType<typeof setTimeout>,flight:Promise<boolean>|undefined;
 let reader:AbortController|undefined,moving:AbortController|undefined;
 const progress=signal<number|null>(null),turning=signal(false);
 let fallback:OpenNote|null=null;
 const unsaved=()=>pending()||!!attempt()||creating()||saving()||composing()||invalid()||blocked()||!!parked().size;
 effect(()=>protect(unsaved()));
 cleanup(()=>{alive=false;generation++;reader?.abort();moving?.abort();clearTimeout(timer);clearTimeout(observeTimer);protect(false);});
 function schedule(delay=1500){
  clearTimeout(timer);
  if(alive&&pending()&&!deleted()&&!merge()&&!attempt()&&!creating())timer=setTimeout(()=>void save(),delay);
 }
 function show(value:OpenNote|null,dirty=false){
  clearTimeout(timer);clearTimeout(observeTimer);generation++;conflicts=0;
  offered.set(null);removed=false;
  current.set(value);pending.set(dirty);merge.set(!!value?.conflict);deleted.set(false);attempt.set(undefined);failedCreation.set(false);
  problem.set("");titleError.set("");invalid.set(false);statusKey.set(dirty?"unsaved":"saved");
 }
 function change(fields:{title?:string;tags?:string[];icon?:string|null},body?:string){
  const before=current();
  if(!before||reading()||turning()||!writable()||deleted()||attempt()&&!attempt()?.creating)return false;
  if(body===before.note.body&&!Object.keys(fields).length)return true;
  pending.set(true);statusKey.set("unsaved");problem.set("");titleError.set("");
  try{
   const note=editDraft(before.note,fields,body??before.note.body);
   const latest=offered();
   offered.set(null);
   if(latest){
    const merged=before.window||latest.window?null:mergeNote(before.baseline??before.note,note,latest.note);
    if(merged&&merged.body===note.body)current.set({...latest,note:merged});
    else{current.set({...before,note});merge.set(true);problem.set(t("mergeRequired"));}
   }else current.set({...before,note});
   invalid.set(false);
   if(fields.title!==undefined){
    const error=noteNameError(fields.title);
    if(error)titleError.set(titleErrorText(error,zh));
   }
   schedule();return true;
  }catch{
   invalid.set(true);problem.set(t("notSavedYourInputIsKeptRetry"));return false;
  }
 }
 function accept(before:OpenNote,canonical:OpenNote,creating=false){
  const latest=current();
  if(!latest||latest.file.fileId!==before.file.fileId)return false;
  if(creating&&(canonical.file.revision>1||canonical.note.body!==before.note.body)){
   current.set({...latest,file:{fileId:before.file.fileId,revision:1},baseline:before.note});
   creating=false;
  }
  let note=canonical.note;
  if(creating){
   const changes=Object.fromEntries(["title","tags","parentId","icon"].filter(key=>!sameValue(before.note.fields[key],latest.note.fields[key])||key==="icon"&&latest.note.fields.icon).map(key=>[key,latest.note.fields[key]]));
   if(Object.keys(changes).length||before.note.body!==latest.note.body)note=editNote(note,changes,latest.note.body,new Date().toISOString());
  }else{
   const merged=mergeNote(before.note,latest.note,canonical.note);
   if(!merged){merge.set(true);pending.set(true);problem.set(t("mergeRequired"));return false;}
   note=merged;
  }
  const dirty=note.source!==canonical.note.source;
  const confirmed={...canonical,note,baseline:canonical.note};
  if(note.body!==latest.note.body&&!creating){
   if(dirty){merge.set(true);pending.set(true);problem.set(t("mergeRequired"));return false;}
   offered.set(confirmed);
  }else current.set(confirmed);
  conflicts=0;pending.set(dirty);merge.set(!!canonical.conflict);problem.set("");statusKey.set(dirty?"unsaved":"saved");refresh();
  if(dirty)schedule();
  return !dirty&&!canonical.conflict;
 }
 function watch(original:Attempt){
  attempt.set(original);statusKey.set("saveUnconfirmed");problem.set(t("checkingSaveInputKept"));
  clearTimeout(observeTimer);observeTimer=setTimeout(()=>void observe(original),5000);
 }
 async function observe(original:Attempt){
  if(!alive||attempt()!==original)return;
  const {requestId,submitted,before,creating}=original,{fileId,revision}=submitted.file;
  try{
   const result=await api.reconcile({requestId,fileId,expectedRevision:revision});
   if(!alive||attempt()!==original)return;
   if(result.requestId!==requestId||result.fileId!==fileId)throw Error("unknown");
   if(result.status==="superseded"&&"expectedRevision" in result&&result.expectedRevision===revision&&result.currentRevision>revision){
    if(original.copy){attempt.set(undefined);problem.set(t("notSavedYourInputIsKeptRetry"));return;}
    const prepared=await api.prepareEdit(current()!);
    if(!alive||attempt()!==original)return;
    attempt.set(undefined);pending.set(true);
    if(prepared.window||prepared.note.body!==current()?.note.body){merge.set(true);problem.set(t("mergeRequired"));return;}
    current.set(prepared);problem.set("");schedule();return;
   }
   if(result.status!=="committed"||result.revision!==revision+1)throw Error("unknown");
   await api.acknowledge(result);
   if(submitted.window&&!result.conflicted){
    const pinned={...submitted,file:{...submitted.file,...result},window:writtenWindow(submitted)};
    const matches=await api.sameHead(pinned);
    if(!alive||attempt()!==original)return;
    attempt.set(undefined);
    if(matches)accept(before,pinned);
    else{merge.set(true);problem.set(t("mergeRequired"));}
    return;
   }
   const canonical=await api.read(fileId);
   if(!alive||attempt()!==original)return;
   attempt.set(undefined);
   if(original.copy){
    if(current()===original.copy&&canonical.file.versionId===result.versionId)show(canonical);
    else problem.set(t("notSavedYourInputIsKeptRetry"));
    refresh();return;
   }
   if(canonical.window||submitted.window){merge.set(true);problem.set(t("mergeRequired"));return;}
   accept(before,canonical,creating);
  }catch{if(alive&&attempt()===original)watch(original);}
 }
 async function persist():Promise<boolean>{
  const before=current();
  if(!before||!pending())return true;
  if(!writable()||!before.file.revision||merge()||deleted()||titleError())return false;
  const ticket=generation;
  saving.set(true);clearTimeout(timer);statusKey.set("saving2");
  let requestId="",submitted=before;
  try{
   submitted=await api.prepareEdit(before);
   if(ticket!==generation)return false;
   if(submitted.baseline?.source===submitted.note.source)return accept(before,submitted);
   requestId=await allocate();
   if(ticket!==generation)return false;
   const result=await api.writeSource(submitted.file.fileId,requestId,submitted.file.revision,submitted.note.source,submitted.file.versionId,submitted.baseline,submitted);
   if(ticket!==generation)return false;
   if(result.status!=="committed")throw new WriteAttemptError("unknown",result.status);
   const changed=result.conflicted||"publishedRevision" in result&&Number(result.publishedRevision)>result.revision;
   if(changed&&submitted.window)throw new NoteMergeError();
   const canonical=changed?await api.read(result.fileId):submitted.window?
    {file:{...submitted.file,...result},note:submitted.note,window:writtenWindow(submitted)}:{file:result,note:submitted.note};
   if(ticket!==generation)return false;
   return accept(before,canonical);
  }catch(error){
   if(ticket!==generation)return false;
   const reason=error instanceof WriteAttemptError?error.cause:error;
   statusKey.set("unsaved");
   if(error instanceof NoteMergeError){merge.set(true);problem.set(t("mergeRequired"));}
   else if(reason instanceof NoteTitleError)titleError.set(titleErrorText(reason.reason,zh));
   else if(error instanceof WriteAttemptError&&["committed","unknown"].includes(error.phase))watch({before,submitted,requestId,creating:false});
   else if(reason instanceof OperationError&&reason.code==="conflict"&&before.window){merge.set(true);problem.set(t("mergeRequired"));}
   else if(reason instanceof OperationError&&reason.code==="conflict"&&++conflicts<=3){statusKey.set("mergingChanges");schedule(350);}
   else if(reason instanceof OperationError&&reason.code==="not_found"&&await api.currentIsMissing(before.file.fileId).catch(()=>false)){
    if(ticket!==generation||!alive)return false;
    if(composing())removed=true;else markDeleted();
   }else problem.set(t("notSavedYourInputIsKeptRetry"));
   return false;
  }finally{saving.set(false);}
 }
 function save():Promise<boolean>{
  if(flight)return flight;
  if(attempt()||creating()||invalid()||blocked()||composing()||deleted())return Promise.resolve(false);
  flight=persist().finally(()=>flight=undefined);return flight;
 }
 async function leave(){
  if(reading()||parked().size||!await save())return false;
  return !unsaved();
 }
 async function move(offset:number){
  if(turning()||reading()||composing()||merge()||!current()?.window)return false;
  const intended=current()!.file.fileId;
  if(pending()&&!await save())return false;
  const previous=current();
  if(!previous?.window||previous.file.fileId!==intended||pending()||composing()||reading()||saving()||blocked()||attempt()||!alive)return false;
  const abort=new AbortController();
  moving?.abort();moving=abort;turning.set(true);
  try{
   const next=await api.moveWindow(previous,offset,abort.signal);
   if(!alive||abort.signal.aborted||current()!==previous||composing()||pending())return false;
   current.set(next);return true;
  }catch{
   if(alive&&!abort.signal.aborted)problem.set(t("cannotReadTheListInputKept"));
   return false;
  }finally{if(moving===abort)turning.set(false);}
 }
 async function select(fileId:string){
  if(current()?.file.fileId===fileId&&!reading())return true;
  if(!await save()||!alive||pending()||composing()||deleted())return false;
  if(!reading())fallback=current();
  moving?.abort();reader?.abort();reader=new AbortController();
  const abort=reader;
  let verified=false;
  reading.set(true);progress.set(null);
  try{
   const retained=parked().get(fileId),value=retained?.value??await api.read(fileId,undefined,abort.signal,(done,total,sample)=>{
    if(!alive||abort.signal.aborted)return;
    if(sample){
     if(progress()===null){show(sample);preview?.();}
     else current.set(sample);
    }
    progress.set(Math.min(99,Math.floor(100*done/total)));
   },count);
   if(!alive||abort.signal.aborted||pending()||composing()||deleted())return false;
   verified=true;show(value,!!retained);
   if(retained){
    const others=new Map(parked());others.delete(fileId);parked.set(others);
    if(retained.attempt)watch(retained.attempt);
    else if(retained.failedCreation)failedCreation.set(true);else schedule();
   }
   return true;
  }catch{
   if(alive&&!abort.signal.aborted){
    if(current()!==fallback)show(fallback);
    problem.set(t("cannotReadTheListInputKept"));
   }
   return false;
  }finally{if(reader===abort){
   if(alive&&!verified&&current()!==fallback)show(fallback);
   reading.set(false);progress.set(null);fallback=null;
  }}
 }
 async function create(parentId:string|null,title:string,source?:OpenNote){
  if(!writable()||blocked()||creating()||composing()||reading()||invalid())return false;
  const previous=current(),recovering=deleted();
  creating.set(true);
  let id:string,requestId:string;
  try{
   if(source?.file.revision&&!recovering)title=await api.suggestTitle(title,parentId);
   [id,requestId]=await Promise.all([source&&!source.file.revision?source.file.fileId:allocate(),allocate()]);
  }catch{problem.set(t("notSavedYourInputIsKeptRetry"));return false;}
  finally{creating.set(false);}
  if(!alive||!writable()||blocked()||current()!==previous)return false;
  let initial:OpenNote;
  try{
   initial=source&&!source.file.revision?source:{file:{fileId:id,revision:0},note:createNote(id,title,new Date().toISOString(),source?.note.body??"",source?.note.fields.tags as string[]??[],parentId)};
   if(source?.file.revision&&source.note.fields.icon)initial={...initial,note:editNote(initial.note,{icon:source.note.fields.icon},initial.note.body,String(initial.note.fields.updated))};
  }catch{problem.set(t("notSavedYourInputIsKeptRetry"));return false;}
  if(source?.window||source&&merge()){
   if(source!==current()||attempt())return false;
   creating.set(true);statusKey.set("saving2");
   try{
    const result=await api.writeSource(id,requestId,0,initial.note.source,undefined,undefined,source);
    if(result.status!=="committed")throw new WriteAttemptError("unknown",result.status);
    const canonical=await api.read(id);
    if(!alive||current()!==source||result.versionId!==canonical.file.versionId)return false;
    show(canonical);refresh();return true;
   }catch(error){
    if(error instanceof WriteAttemptError&&["committed","unknown"].includes(error.phase))watch({before:source,submitted:initial,requestId,creating:true,copy:source});
    else problem.set(t("notSavedYourInputIsKeptRetry"));
    return false;
   }finally{creating.set(false);}
  }
  if(previous&&!recovering&&previous.file.fileId!==id&&!await save()){
   if(!current())return false;
   parked.set(new Map(parked()).set(previous.file.fileId,{value:current()!,attempt:attempt(),failedCreation:failedCreation()}));
  }
  if(!alive||composing()||previous&&current()?.file.fileId!==previous.file.fileId)return false;
  show(initial,true);creating.set(true);statusKey.set("saving2");
  try{
   const created=source?undefined:await api.create({noteId:id,requestId,title,body:initial.note.body,tags:initial.note.fields.tags as string[],parentId,autoTitle:true});
   const result=created??await api.writeSource(id,requestId,0,initial.note.source,undefined,undefined,source);
   if(!alive)return false;
   if(result.status!=="committed")throw new WriteAttemptError("unknown",result.status);
   const canonical=result.conflicted||"publishedRevision" in result&&Number(result.publishedRevision)>result.revision?await api.read(id):{file:result,note:created?parseNote(created.source,id):initial.note};
   if(!alive)return false;
   accept(initial,canonical,true);
   if(created&&!created.published)void api.acknowledge(created).catch(()=>problem.set(t("contentSavedDocumentUpdatesArePending")));
   return true;
  }catch(error){
   if(error instanceof NoteTitleError||error instanceof WriteAttemptError&&["not-submitted","rejected"].includes(error.phase)){
    if(error instanceof NoteTitleError)titleError.set(titleErrorText(error.reason,zh));
    failedCreation.set(true);problem.set(t("notSavedYourInputIsKeptRetry"));statusKey.set("unsaved");
   }else watch({before:initial,submitted:initial,requestId,creating:true});
   return false;
  }finally{creating.set(false);if(!failedCreation()&&pending())schedule();}
 }
 async function refreshCurrent(){
  const before=current();
  if(!before||!before.file.revision||turning()||saving()||attempt()||reading()||creating()||deleted())return;
  const ticket=generation;
  try{
   if(await api.sameHead(before))return;
   const latest=await api.read(before.file.fileId);
   if(ticket!==generation||current()!==before||reading()||turning()||saving()||composing()||blocked())return;
   if(latest.conflict){current.set({...before,conflict:latest.conflict});merge.set(true);return;}
   if(!pending()&&latest.file.revision>=Math.max(before.file.revision,offered()?.file.revision??0)){
    if(latest.note.body===before.note.body)show(latest);else offered.set(latest);
   }
  }catch(error){
   if(error instanceof OperationError&&error.code==="not_found"&&await api.currentIsMissing(before.file.fileId).catch(()=>false)&&ticket===generation){
    offered.set(null);
    if(composing())removed=true;else if(unsaved()||focused)markDeleted();else show(null);
   }
  }
 }
 function resume(){composing.set(false);if(removed)markDeleted();else if(pending())schedule();}
 function resolved(value:OpenNote){show(value,value.note.source!==value.baseline?.source);if(pending())schedule(0);refresh();}
 return {current,creating,reading,turning,move,progress,composing,saving,attempt,status:()=>statusKey()?t(statusKey()):"",problem,titleError,deleted,merge,failedCreation,blocked,pending,parked,
  body:()=>offered()?.note.body??current()?.note.body??"",
  focus:(active:boolean)=>focused=active,
  adopt:(body:string)=>{const next=offered();if(next&&next.note.body===body&&!pending()&&next.file.fileId===current()?.file.fileId)show(next);},
  edit:(body:string)=>change({},body),
  canLeave:()=>!reading()&&!unsaved()&&!deleted()&&!flight,leave,save,select,create,change,refreshCurrent,resume,resolved,clear:()=>untracked(()=>show(null))};
}
