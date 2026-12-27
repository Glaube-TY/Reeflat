import {View,Text,signal,untracked,type ViewRef} from "nsh";
import {Input} from "../../../apps/ui/FormControls";
import {Button,ring,confirmAction} from "../../../apps/ui/ShellControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {DateInput,TimeInput,anchored} from "../../../apps/ui/DateControls";
import {allocate,pickAttachments,InsufficientSpace} from "../../../apps/ui/view-resources";
import {Editor,type MarkdownHandle} from "../../../apps/ui/markdown/Editor";
import {codePoints} from "../../../apps/ui/markdown/revisions";
import {AttachmentIcon,journalResources} from "./Attachments";
import {dateInput,timeLabel} from "./dates.js";
import {AssetImportError,blankEntry,contentLimit,draftFrom,isRejected,sameInput,type Draft,type Entry,type JournalClient,type Translate} from "./client";
import {MoodPicker} from "./MoodPicker";
import {Templates} from "./Templates";

type CloseEntry=()=>Promise<{allowed:boolean;retained?:Draft}>;
export type JournalContext={touch:boolean;locale:"zh"|"en";t:Translate;client:JournalClient;narrow:boolean};
type Workspace=JournalContext&{jot:boolean;targetDay:number;showDate:boolean;readOnly:boolean;onSaved:(entry:Entry)=>void;onRemove:(id:string)=>void;onClose:()=>void;onExpand:()=>void;onShare?:(entry:Entry)=>Promise<void>};
export function composer(p:Workspace,initial:Draft,recovered=false){
 const {client,t,touch,onSaved,onRemove}=p,bar=touch?48:36;
 const item=signal(initial),state=signal<"idle"|"saving"|"saved"|"failed">(recovered?"failed":initial.revision?"saved":"idle");
 const durable=signal(recovered),protectionFailed=signal(false),cleanupFailed=signal(false),attachmentError=signal<AssetImportError|null>(null);
 const setDurable=durable.set,setProtectionFailed=protectionFailed.set,setCleanupFailed=cleanupFailed.set;
 const composing=signal(false),busy=signal(false),message=signal(""),removalRequest=signal<string|null>(null);
 const expanded=signal(false),pinned=signal(false),jotSaved=signal(false),toolbar=signal(false),uploading=signal(false);
 let writing:Promise<boolean>|null=null,protecting:Promise<boolean>|null=null,removed=false,base:Entry|null=recovered?null:initial;
 let savedDraftId=recovered?initial.entryId:null,protectedSource=recovered?initial:null,timer:ReturnType<typeof setTimeout>,disposed=false;
 let editor:MarkdownHandle|undefined,templates:ViewRef,dateButton:ViewRef;
 const resources=journalResources(client,t,touch,()=>item().body);
 const substantive=(value:Entry)=>!!value.body.trim()||value.mood!==null;
 const dirty=()=>!!item().attempt||item().conflict||!base||!sameInput(base,item());
 const pending=()=>substantive(item())||!!item().attempt||item().conflict||cleanupFailed()||uploading()||!!attachmentError();
 const blocked=()=>p.readOnly||busy()||!!removalRequest()||p.jot&&saving();
 const saving=()=>state()==="saving";
 function schedule(){
  clearTimeout(timer);
  if(disposed||p.readOnly||composing()||busy()||saving()||!dirty())return;
  timer=setTimeout(()=>{
   if(disposed||writing||busy()||composing()||p.readOnly)return;
   if(p.jot&&!substantive(item())&&!item().attempt&&!item().revision&&!item().conflict){
    void clearProtection();state.set("idle");
   }else if(p.jot||state()==="failed")void protect();
   else void commit();
  },260);
 }
 function update(next:Draft){setDurable(next===protectedSource);item.set(next);schedule();}
 function setState(value:ReturnType<typeof state>){state.set(value);schedule();}
 function change(value:Partial<Draft>){
  const current=item(),first=p.jot&&!substantive(current)&&!current.attempt&&!current.revision,now=new Date();
  update({...current,...(first?{day:pinned()?current.day:p.targetDay,minutes:now.getHours()*60+now.getMinutes()}:{}),...value});
  jotSaved.set(false);
 }
 function composition(value:boolean){composing.set(value);schedule();}
 async function protect(snapshot?: Draft): Promise<boolean> {
  while (protecting) await protecting;
  const value = snapshot ?? item();
  if (protectedSource === value) return true;
  savedDraftId = value.entryId;
  const task = client.protectDraft(value).then(() => {
   protectedSource = value;
   setProtectionFailed(false);
   setDurable(item() === value);
   return true;
  }).catch(() => {
   setProtectionFailed(true);
   setDurable(false);
   return false;
  });
  protecting = task;
  try { return await task; }
  finally { if (protecting === task) protecting = null; }
 }

 async function clearProtection() {
  while (protecting) await protecting;
  const entryId = savedDraftId;
  if (!entryId) return true;
  const task = client.clearDraft(entryId).then(() => {
   savedDraftId = null;
   protectedSource = null;
   setDurable(false);
   setCleanupFailed(false);
   setProtectionFailed(false);
   return true;
  }).catch(() => {
   setCleanupFailed(true);
   return false;
  });
  protecting = task;
  try { return await task; }
  finally { if (protecting === task) protecting = null; }
 }

 async function adopt(value: Entry, submitted: Entry) {
  base = value;
  const current = item();
  const next = sameInput(current, submitted) ? draftFrom(value) :
   {...current, revision: value.revision, versionId: value.versionId, attempt: null, conflict: false};
  update(next);
  onSaved(value);
  if (sameInput(next, value)) await clearProtection();
  else if (savedDraftId) await protect(next);
  setState('saved');
 }

 async function commit(retry = false): Promise<boolean> {
  if (writing) return writing;
  if (removed || !dirty()) return clearProtection();
  if (composing() || p.readOnly || busy() || (!retry && state() === 'failed')) return false;
  const current = item();
  if (!substantive(current) && current.revision === 0 && !current.attempt && !current.conflict) return clearProtection();
  const work = async () => {
   if (current.conflict || !substantive(current) && !current.attempt || contentLimit(current) && !current.attempt) {
    setState('failed');
    await protect();
    return false;
   }
   setState('saving');
   let requestId=current.attempt?.requestId;
   if(!requestId){
    try{requestId=await allocate();}catch{setState("failed");await protect();return false;}
   }
   try {
    if (current.attempt) {
     const result = await client.outcome(requestId, current, current.attempt.revision, true);
     if (result?.outcome === 'rejected') {
      update({...item(), attempt: null, conflict: result.error === 'conflict' || result.error === 'not_found'});
      setState('failed');
      await protect();
      return false;
     }
     if (result?.outcome !== 'confirmed') throw Error('unconfirmed');
     const latest = await client.entry(current.entryId);
     if (!latest || latest.revision !== result.revision || latest.versionId !== result.versionId) {
      update({...item(), attempt: null, conflict: true});
      setState('failed');
      await protect();
      return false;
     }
     await adopt(latest, latest);
     return true;
    }
    if (p.jot || savedDraftId) {
     const attempted = {...current, attempt: {requestId, revision: current.revision}};
     if (!await protect(attempted)) {
      setState('failed');
      return false;
     }
    }
    const saved = await client.save(current, requestId);
    await adopt({...current, ...saved}, current);
    return true;
   } catch (error) {
    const rejected = !current.attempt && isRejected(error);
    update({...item(), attempt: rejected ? null : current.attempt ?? {requestId, revision: current.revision},
     conflict: rejected && ['conflict', 'not_found'].includes(error.code)});
    setState('failed');
    await protect();
    return false;
   }
  };
  const flight = work();
  writing = flight;
  try { return await flight; }
  finally { if (writing === flight) writing = null; }
 }

 async function close(): ReturnType<CloseEntry> {
  clearTimeout(timer);
  if (busy() || attachmentError() || composing() || removalRequest()) return {allowed: false};
  if (writing) await writing;
  while (!busy() && !composing()) {
   const current = item();
   if (!dirty() || !substantive(current) && !current.revision && !current.attempt && !current.conflict) {
    if (!await clearProtection()) return {allowed: false};
    if (current === item()) return {allowed: !busy() && !composing()};
   } else if (p.jot || !await commit()) {
    const kept = await protect();
    if (!kept || busy() || composing()) return {allowed: false};
    if (protectedSource === item()) return {allowed: true, retained: item()};
   }
  }
  return {allowed: false};
 }
 async function keepAsNew() {
  if (writing || p.readOnly || busy() || composing()) return;
  busy.set(true);
  try {
   if (protecting) await protecting;
   const current = item();
   const nextBase = await blankEntry(current.day);
   const next = {...current, entryId: nextBase.entryId, revision: 0, versionId: null, attempt: null, conflict: false};
   await client.protectDraft(next, current.entryId);
   const latest = item();
   savedDraftId = next.entryId;
   protectedSource = next;
   base = nextBase;
   update({...latest, entryId: next.entryId, revision: 0, versionId: null, attempt: null, conflict: false});
   setState('idle');
  } catch {
   message.set(t("journal.couldNotSaveAsNewYourInputIs"));
  } finally {
   busy.set(false);schedule();
  }
 }

 async function remove() {
  if (!base?.revision || dirty() || p.readOnly || busy()) return;
  if (dirty() || busy() || composing()) return;
  const current = item();
  const prior=removalRequest();
  busy.set(true);
  try {
   const requestId=prior??await allocate();
   removalRequest.set(requestId);
   if(!prior){
    try { await client.remove(current, requestId); }
    catch (error) {
     if (isRejected(error)) {
      removalRequest.set(null);
      throw error;
     }
     if ((await client.outcome(requestId, current))?.outcome !== 'confirmed') throw error;
    }
   } else {
    const result = await client.outcome(requestId, current);
    if (result?.outcome === 'rejected') removalRequest.set(null);
    if (result?.outcome !== 'confirmed') throw Error('unconfirmed');
   }
   removed=true;
   onRemove(current.entryId);
  } catch {
   message.set(t("journal.deletionIsUnconfirmed"));
  } finally {
   busy.set(false);
  }
 }


 async function importFiles(files?:import("../../../sdk/plugin/assets-client").ImportFile[],original?:AssetImportError){
  if(blocked()||composing())return;
  busy.set(true);uploading.set(true);attachmentError.set(null);message.set("");
  try{
   for(const file of files??await pickAttachments(p.locale)){
    const link="\n"+await client.importAttachment(file,original)+"\n";
    if(p.jot||!editor?.insert(link))change({body:item().body+link});
    if(p.jot)expanded.set(true);
   }
  }catch(cause){
   if(cause instanceof AssetImportError)attachmentError.set(cause);
   message.set(cause instanceof InsufficientSpace?cause.message:t("journal.attachmentNotSavedTheSelectedFileIsKept"));
  }finally{busy.set(false);uploading.set(false);schedule();}
 }
 async function submitJot(){
  if(blocked()||writing||composing()||!await commit(true)||dirty()||savedDraftId)return;
  busy.set(true);
  try{
   const next=draftFrom(await blankEntry(p.targetDay));
   base=next;update(next);setState("idle");pinned.set(false);expanded.set(false);jotSaved.set(true);
  }catch{message.set(t("journal.cannotOpenThisEntry"));}
  finally{busy.set(false);}
 }
 function expand(){
  if(blocked()||writing||composing())return;
  if(!pending())change({});
  p.onExpand();schedule();
 }
 function datePicker(){
  void anchored(dateButton,"entry-date",226,()=> <>
   <Text style={{color:theme().text}}>{t(p.jot?"journal.jotDate":"journal.entryDate2")}</Text>
   <DateInput value={dateInput(jotDay())} locale={p.locale} touch={touch} label={t("journal.entryDate2")} disabled={blocked()}
    change={value=>{pinned.set(true);change({day:Number(value.replaceAll("-",""))});}}/>
   {!p.jot&&<><Text style={{color:theme().text}}>{t("journal.entryTime")}</Text>
    <TimeInput value={timeLabel(item().minutes)} locale={p.locale} touch={touch} label={t("journal.entryTime")} disabled={blocked()}
     change={value=>change({minutes:+value.slice(0,2)*60+Number(value.slice(3))})}/></>}
  </>);
 }
 const jotDay=()=>!p.jot||pinned()||pending()?item().day:p.targetDay;
 function addButton(){
  return <View class="items-center justify-center" role="button" focusable focusVisibleStyle={ring()} disabled={blocked()||composing()} accessibilityLabel={t("journal.addAttachment")}
   onPress={()=>void importFiles()} style={{width:bar,height:bar,borderRadius:6}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}><AttachmentIcon/></View>;
 }
 function expandButton(){return <Button label={t("journal.expandToEditor")} variant="icon" icon="reeflat-expand" height={bar} width={bar} disabled={blocked()||composing()} press={expand}/>;}
 function picker(){return <MoodPicker value={item().mood} t={t} touch={touch} disabled={blocked()||composing()} change={mood=>change({mood})}/>;}
 const feedback=()=>message()||(uploading()?t("journal.savingAttachment"):state()==="failed"?t(item().conflict?"journal.theOriginalEntryChangedYourInputIsKept":
  contentLimit(item())&&!item().attempt?"journal.shortenTheEntryTo64KibAndTry":durable()?"journal.saveIncompleteDraftKeptOnThisDevice":"journal.saveIncompleteYourInputIsHere"):
  cleanupFailed()?t("journal.theDraftRemainsOnThisDevice"):protectionFailed()?t("journal.draftNotProtectedKeepThisPageOpen"):"");
 function problem(){
  return <>{!!feedback()&&<View class="flex-row items-center" style={{padding:6,gap:8,flexWrap:"wrap"}}>
   <Text role="alert" style={{flexShrink:1,color:theme().danger,fontSize:13}}>{feedback()}</Text>
   {!!attachmentError()&&<>
    <Text style={{color:theme().text,flexShrink:1}}>{attachmentError()!.file.name}</Text>
    <Button label={t("journal.resumeImport")} variant="text" height={bar} press={()=>importFiles([attachmentError()!.file],attachmentError()!)}/>
    <Button label={t("journal.stopImport")} variant="text" height={bar} press={()=>{attachmentError.set(null);message.set("");}}/></>}
   {state()==="failed"&&<Button variant="text" height={bar} label={t(item().conflict?"journal.saveAsANewEntry":item().attempt?"journal.checkSave":"journal.retrySave")}
    disabled={blocked()||composing()} press={()=>item().conflict?keepAsNew():p.jot?submitJot():commit(true)}/>}
   {cleanupFailed()&&<Button label={t("journal.clearDraft")} height={bar} variant="text" press={()=>p.jot&&item().revision?submitJot():clearProtection()}/>}
  </View>}</>;
 }
 function jot(inline:boolean){
  return <View style={{paddingHorizontal:inline&&!p.narrow?16:8,paddingVertical:4,gap:4,borderRadius:8,borderWidth:inline?0:1,borderColor:theme()["border-soft"],backgroundColor:inline?"transparent":theme()["surface-soft"]}}
   captureKeys={composing()?[]:["mod+Enter"]} onKeyDown={e=>{if(e.key==="Enter"&&(e.modifiers.control||e.modifiers.platform)&&!e.isComposing&&!e.repeat&&substantive(item()))void submitJot();}}>
   <View class="flex-row items-center">
    <Input variant="joined" accessibilityLabel={t("journal.quickJotBody")} placeholder={t("journal.jotDownThisMoment")} value={item().body} readonly={blocked()} multiline
     onFocus={()=>{if(!p.readOnly)expanded.set(true);}} onBlur={()=>setTimeout(()=>{if(!pending()&&!composing())expanded.set(false);},180)}
     onCompositionChange={e=>composition(e.composing)} onChange={e=>change({body:e.value})}
     style={{flex:1,fontSize:14,color:theme().text,paddingVertical:expanded()?12:6,paddingHorizontal:0,height:expanded()?74:bar,placeholderColor:theme()["text-muted"]}}/>
    {!expanded()&&expandButton()}
   </View>
   {expanded()&&<View class="flex-row items-center" style={{flexWrap:"wrap",gap:4}}>
    <View style={{width:p.narrow?"100%":undefined}}>{picker()}</View>{addButton()}{expandButton()}<View style={{flex:1}}/>
    <Button label={t("journal.saveJot")} variant="primary" height={bar} disabled={blocked()||composing()||state()==="failed"||!substantive(item())} press={submitJot}/>
   </View>}
   {(p.showDate||jotDay()!==p.targetDay)&&<View class="flex-row items-center" style={{gap:6}}>
    <Text style={{color:theme()["text-muted"]}}>{t("journal.entryDate")}</Text>
    <Button bind={node=>dateButton=node} label={dateInput(jotDay())} variant="text" height={bar} press={datePicker} disabled={blocked()||!!item().attempt}/>
   </View>}
   {problem()}{(saving()||jotSaved())&&<Text role="status" style={{fontSize:12,color:theme()["text-secondary"]}}>{t(saving()?"journal.saving":"journal.jotSaved")}</Text>}
  </View>;
 }
 function insert(text:string){
  if(text)editor?.insert((item().body.trim()?"\n\n":"")+text);
 }
 function full(){
  return <View class="flex-1" style={{maxWidth:720,width:"100%",alignSelf:"center"}}>
   <View class="flex-row items-center" style={{borderBottomWidth:1,borderColor:theme()["border-soft"],paddingVertical:8,flexWrap:"wrap"}}>
    <Button variant="icon" height={bar} width={bar} label={t("journal.backToEntries")} icon="reeflat-chevron-left" press={p.onClose}/>
    <View role="button" focusable focusVisibleStyle={ring()} ref={node=>dateButton=node} accessibilityLabel={t("journal.changeEntryDateAndTime")} disabled={blocked()} onPress={datePicker}
     class="flex-row items-center" style={{minHeight:bar,gap:6}}>
     <Text style={{color:theme()["text-secondary"],fontSize:12.13}}>{p.locale==="zh"?Math.floor(item().day/10000)+"年"+Math.floor(item().day/100)%100+"月"+item().day%100+"日":dateInput(item().day)}</Text>
     <Text style={{color:theme()["text-muted"],fontSize:12}}>{timeLabel(item().minutes)}</Text>
    </View>
    <View class="flex-row items-center" style={{marginLeft:"auto"}}>
     {!p.readOnly&&<>
      <Button variant="icon" width={bar} height={bar} icon="reeflat-list" bind={node=>templates=node} label={t("journal.writingTemplates")} disabled={composing()} press={()=>anchored(templates,"journal-templates",322,close=><Templates t={t} touch={touch} expanded insert={text=>{insert(text);close();}}/>)}/>
      <Button variant="icon" width={bar} height={bar} icon="reeflat-type" selected={toolbar()} label={t("journal.toggleFormattingToolbar")} press={()=>toolbar.set(!toolbar())}/>
      {addButton()}
   {!!item().revision&&!!p.onShare&&<Button variant="icon" width={bar} height={bar} icon="reeflat-assistant" label={t("journal.shareWithAssistant")} disabled={!base||dirty()||busy()} press={()=>base?.revision&&!dirty()&&p.onShare?.(base)}/>}
     </>}
     {item().body.includes(' "rf-asset:')&&<Button variant="icon" height={bar} width={bar} icon="reeflat-link" label={t("journal.viewAttachments")} press={()=>resources.open()}/>}
     {!!item().revision&&!p.readOnly&&<Button variant="icon" width={bar} height={bar} icon="reeflat-delete" disabled={state()!=="saved"||dirty()||busy()} label={t(removalRequest()?"journal.checkDeletion":"journal.deleteEntry")}
      press={()=>removalRequest()?remove():confirmAction(p.locale,t("journal.deleteThisEntry")+" "+t("journal.restoreThisEntryFromRecentlyDeletedIfYou"),t("journal.delete"),remove)}/>}
    </View>
   </View>
   {!p.readOnly&&!item().revision&&!item().body.trim()&&!item().attempt&&<Templates t={t} touch={touch} insert={insert}/>}
   <Editor embedded resetToken={item().entryId} bind={value=>editor=value} source={item().body} onChange={body=>{if(item().body!==body)change({body});}} label={t("journal.journalBody")}
    profile="compact" touch={touch} locale={p.locale} readOnly={p.readOnly||!!removalRequest()} onCompositionChange={composition}
    options={{mode:p.readOnly?"preview":"live",toolbar:toolbar(),placeholder:t("journal.captureThisMoment")}}
    onFiles={(files,uri,large)=>{if(large||uri)message.set(t("journal.chooseAttachmentsUpTo1Mb"));else void importFiles(files);}}
    onLink={resources.link} image={resources.image}/>
   <View class="flex-row items-center" style={{borderTopWidth:1,borderColor:theme()["border-soft"],paddingTop:6,paddingBottom:12,flexWrap:"wrap",gap:6}}>
    {picker()}<Text role="status" style={{marginLeft:"auto",fontSize:12,color:theme()["text-muted"]}}>{codePoints(item().body)+t("journal.chars")+"  "+(saving()?t("journal.saving"):state()==="saved"&&!dirty()?t("journal.savedLocally"):"")}</Text>
   </View>
   {problem()}
  </View>;
 }
 return {item,close,pending:()=>pending()||expanded(),dirty:()=>dirty()&&!durable()&&(substantive(item())||!!item().revision||!!item().attempt||item().conflict)||busy()||composing()||!!attachmentError()||cleanupFailed(),full:()=>untracked(full),jot:(inline:boolean)=>untracked(()=>jot(inline)),dispose:()=>{disposed=true;clearTimeout(timer);}};
}
