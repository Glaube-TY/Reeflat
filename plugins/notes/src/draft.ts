import {signal,cleanup,effect,untracked} from "nsh";
import {allocate} from "../../../apps/ui/workbench";
import {OperationError} from "../../../packages/contracts/src/index";
import {editorProtection} from "../../../apps/ui/view-host";
import {WriteAttemptError,sameValue} from "../../../sdk/plugin/sync.js";
import {NoteMergeError,NoteTitleError,titleErrorText,type OpenNote,type NotesClient} from "./client";
import {createNote,editNote,parseNote} from "./markdown";
import {mergeNote} from "./merge.ts";
import {noteNameError} from "./paths";

type Attempt={requestId:string;before:OpenNote;submitted:OpenNote;creating:boolean};
type Parked={value:OpenNote;attempt?:Attempt;failedCreation:boolean};
export function noteDraft(api:NotesClient,writable:()=>boolean,t:(name:string)=>string,zh:boolean,refresh:()=>void){
 const current=signal<OpenNote|null>(null),pending=signal(false),status=signal(""),problem=signal(""),titleError=signal(""),deleted=signal(false),merge=signal(false);
 const saving=signal(false),creating=signal(false),reading=signal(false),attempt=signal<Attempt|undefined>(undefined),failedCreation=signal(false),parked=signal(new Map<string,Parked>());
 const composing=signal(false),blocked=signal(false),invalid=signal(false);
 const protect=editorProtection();
 let generation=0,conflicts=0,alive=true,timer:ReturnType<typeof setTimeout>,observeTimer:ReturnType<typeof setTimeout>,flight:Promise<boolean>|undefined;
 let reader:AbortController|undefined;
 const unsaved=()=>pending()||!!attempt()||creating()||saving()||composing()||invalid()||blocked()||!!parked().size;
 effect(()=>protect(unsaved()));
 cleanup(()=>{alive=false;generation++;reader?.abort();clearTimeout(timer);clearTimeout(observeTimer);protect(false);});
 function schedule(delay=1500){
  clearTimeout(timer);
  if(alive&&pending()&&!deleted()&&!merge()&&!attempt()&&!creating())timer=setTimeout(()=>void save(),delay);
 }
 function show(value:OpenNote|null,dirty=false){
  clearTimeout(timer);clearTimeout(observeTimer);generation++;conflicts=0;
  current.set(value);pending.set(dirty);merge.set(!!value?.conflict);deleted.set(false);attempt.set(undefined);failedCreation.set(false);
  problem.set("");titleError.set("");invalid.set(false);status.set(t(dirty?"unsaved":"saved"));
 }
 function change(fields:{title?:string;tags?:string[];icon?:string|null},body?:string){
  const before=current();
  if(!before||!writable()||deleted()||attempt()&&!attempt()?.creating)return false;
  if(body===before.note.body&&!Object.keys(fields).length)return true;
  pending.set(true);status.set(t("unsaved"));problem.set("");titleError.set("");
  try{
   const note=editNote(before.note,fields,body??before.note.body,new Date().toISOString());
   current.set({...before,note});invalid.set(false);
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
  let note=canonical.note;
  if(creating){
   const changes=Object.fromEntries(["title","tags","parentId","icon"].filter(key=>!sameValue(before.note.fields[key],latest.note.fields[key])||key==="icon"&&latest.note.fields.icon).map(key=>[key,latest.note.fields[key]]));
   if(Object.keys(changes).length||before.note.body!==latest.note.body)note=editNote(note,changes,latest.note.body,new Date().toISOString());
  }else{
   const merged=mergeNote(before.note,latest.note,canonical.note);
   if(!merged){merge.set(true);pending.set(true);problem.set(t("mergeRequired"));return false;}
   note=merged;
  }
  current.set({...canonical,note,baseline:canonical.note});
  const dirty=note.source!==canonical.note.source;
  conflicts=0;pending.set(dirty);merge.set(!!canonical.conflict);problem.set("");status.set(t(dirty?"unsaved":"saved"));refresh();
  if(dirty)schedule();
  return !dirty&&!canonical.conflict;
 }
 function watch(original:Attempt){
  attempt.set(original);status.set(t("saveUnconfirmed"));problem.set(t("checkingSaveInputKept"));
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
    const prepared=await api.prepareEdit(current()!);
    if(!alive||attempt()!==original)return;
    current.set(prepared);attempt.set(undefined);pending.set(true);problem.set("");schedule();return;
   }
   if(result.status!=="committed"||result.revision!==revision+1)throw Error("unknown");
   await api.acknowledge(result);
   const canonical=await api.read(fileId);
   if(!alive||attempt()!==original)return;
   attempt.set(undefined);accept(before,canonical,creating);
  }catch{if(alive&&attempt()===original)watch(original);}
 }
 async function persist():Promise<boolean>{
  const before=current();
  if(!before||!pending())return true;
  if(!writable()||!before.file.revision||merge()||deleted()||titleError())return false;
  const ticket=generation;
  saving.set(true);clearTimeout(timer);status.set(t("saving2"));
  let requestId="",submitted=before;
  try{
   submitted=await api.prepareEdit(before);
   if(ticket!==generation)return false;
   if(submitted.baseline?.source===submitted.note.source)return accept(before,submitted);
   requestId=await allocate();
   if(ticket!==generation)return false;
   const result=await api.writeSource(submitted.file.fileId,requestId,submitted.file.revision,submitted.note.source,submitted.file.versionId,submitted.baseline);
   if(ticket!==generation)return false;
   if(result.status!=="committed")throw new WriteAttemptError("unknown",result.status);
   const canonical=result.conflicted||"publishedRevision" in result&&Number(result.publishedRevision)>result.revision?await api.read(result.fileId):{file:result,note:submitted.note};
   if(ticket!==generation)return false;
   return accept(before,canonical);
  }catch(error){
   if(ticket!==generation)return false;
   const reason=error instanceof WriteAttemptError?error.cause:error;
   status.set(t("unsaved"));
   if(error instanceof NoteMergeError){merge.set(true);problem.set(t("mergeRequired"));}
   else if(reason instanceof NoteTitleError)titleError.set(titleErrorText(reason.reason,zh));
   else if(error instanceof WriteAttemptError&&["committed","unknown"].includes(error.phase))watch({before,submitted,requestId,creating:false});
   else if(reason instanceof OperationError&&reason.code==="conflict"&&++conflicts<=3){status.set(t("mergingChanges"));schedule(350);}
   else if(reason instanceof OperationError&&reason.code==="not_found"&&await api.currentIsMissing(before.file.fileId).catch(()=>false)){
    deleted.set(true);problem.set(t("deletedDraftKept"));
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
 async function select(fileId:string){
  if(current()?.file.fileId===fileId)return true;
  if(!await save()||!alive)return false;
  reader?.abort();reader=new AbortController();
  const abort=reader;
  reading.set(true);
  try{
   const retained=parked().get(fileId),value=retained?.value??await api.read(fileId,undefined,abort.signal);
   if(!alive||abort.signal.aborted||pending())return false;
   show(value,!!retained);
   if(retained){
    const others=new Map(parked());others.delete(fileId);parked.set(others);
    if(retained.attempt)watch(retained.attempt);
    else if(retained.failedCreation)failedCreation.set(true);else schedule();
   }
   return true;
  }catch{if(!abort.signal.aborted)problem.set(t("cannotReadTheListInputKept"));return false;}
  finally{if(reader===abort)reading.set(false);}
 }
 async function create(parentId:string|null,title:string,source?:OpenNote){
  if(!writable()||blocked()||creating()||composing()||reading()||invalid())return false;
  const previous=current(),recovering=deleted();
  creating.set(true);
  let id:string,requestId:string;
  try{
   [id,requestId]=await Promise.all([source&&!source.file.revision?source.file.fileId:allocate(),allocate()]);
  }catch{problem.set(t("notSavedYourInputIsKeptRetry"));return false;}
  finally{creating.set(false);}
  if(!alive||!writable()||blocked()||current()!==previous)return false;
  const initial:OpenNote=source&&!source.file.revision?source:{file:{fileId:id,revision:0},note:createNote(id,title,new Date().toISOString(),source?.note.body??"",source?.note.fields.tags as string[]??[],parentId)};
  if(previous&&!recovering&&previous.file.fileId!==id&&!await save()){
   if(!current())return false;
   parked.set(new Map(parked()).set(previous.file.fileId,{value:current()!,attempt:attempt(),failedCreation:failedCreation()}));
  }
  if(!alive)return false;
  show(initial,true);creating.set(true);status.set(t("saving2"));
  try{
   const result=await api.create({noteId:id,requestId,title,body:initial.note.body,tags:initial.note.fields.tags as string[],parentId,autoTitle:!source});
   if(!alive)return false;
   if(result.status!=="committed")throw new WriteAttemptError("unknown",result.status);
   const canonical={file:result,note:parseNote(result.source,id)};
   if(recovering&&source?.note.fields.icon)change({icon:String(source.note.fields.icon)});
   accept(initial,canonical,true);
   if(!result.published)void api.acknowledge(result).catch(()=>problem.set(t("contentSavedDocumentUpdatesArePending")));
   return true;
  }catch(error){
   if(error instanceof WriteAttemptError&&["not-submitted","rejected"].includes(error.phase)){
    failedCreation.set(true);problem.set(t("notSavedYourInputIsKeptRetry"));status.set(t("unsaved"));
   }else watch({before:initial,submitted:initial,requestId,creating:true});
   return false;
  }finally{creating.set(false);if(!failedCreation()&&pending())schedule();}
 }
 async function refreshCurrent(){
  const before=current();
  if(!before||!before.file.revision||saving()||attempt()||reading()||creating()||deleted())return;
  const ticket=generation;
  try{
   const latest=await api.read(before.file.fileId);
   if(ticket!==generation||current()!==before||saving()||composing()||blocked())return;
   if(latest.conflict){current.set({...before,conflict:latest.conflict});merge.set(true);return;}
   if(!pending()&&latest.file.revision>=before.file.revision)show(latest);
  }catch(error){
   if(error instanceof OperationError&&error.code==="not_found"&&await api.currentIsMissing(before.file.fileId).catch(()=>false)&&ticket===generation){
    if(unsaved()){deleted.set(true);problem.set(t("deletedDraftKept"));}else show(null);
   }
  }
 }
 function resume(){composing.set(false);if(pending())schedule();}
 function resolved(value:OpenNote){show(value,value.note.source!==value.baseline?.source);if(pending())schedule(0);refresh();}
 return {current,creating,reading,composing,saving,attempt,status,problem,titleError,deleted,merge,failedCreation,blocked,pending,parked,
  canLeave:()=>!reading()&&!unsaved()&&!deleted()&&!flight,leave,save,select,create,change,refreshCurrent,resume,resolved,clear:()=>untracked(()=>show(null))};
}
