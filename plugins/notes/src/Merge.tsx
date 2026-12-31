import {batch,View,Text,Scroll,signal,windowSize} from "nsh";
import {allocate} from "../../../apps/ui/workbench";
import {OperationError} from "../../../packages/contracts/src/index";
import {sameValue} from "../../../sdk/plugin/sync.js";
import {planTextMerge,resolveTextMerge,type MergeChoice,type MergePart,type MergeVersions} from "../../../apps/ui/markdown/merge";
import type {FileConflictSelection} from "../../../sdk/plugin/index.js";
import {Button} from "../../../apps/ui/ShellControls";
import {MergeChoices,MergeDraft} from "../../../apps/ui/markdown/MergeReview";
import {translate as message} from "../../../apps/ui/language";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {mergeNote} from "./merge.ts";
import {noteDialog} from "./Resources";
import {translate} from "../i18n/messages.mts";
import type {NotesClient,NoteComparison,OpenNote} from "./client";

type Side="local"|"remote";
export function noteMerge(api:NotesClient,value:OpenNote,locale:"zh"|"en",disabled:()=>boolean,apply:(note:OpenNote)=>void,done:()=>void){
 const t=(key:string)=>translate(locale,"notes."+key);
 const comparison=signal<NoteComparison|undefined>(undefined),fields=signal<Record<string,Side>>({}),parts=signal<MergeChoice[]>([]),body=signal<string|null>(null);
 const overlaps=signal<MergeVersions[]>([]),composing=signal(false),edited=signal(false),selection=signal("");
 let plan:MergePart[]=[];
 const stale=signal(false),error=signal(""),busy=signal(false),paths=signal<Record<string,string>>({});
 let draft=value,request:FileConflictSelection|undefined;
 const names={title:"title",tags:"tags",icon:"icon",parentId:"location"};
 const conflicts=()=>Object.keys(names).filter(key=>{
  const pair=comparison()!,original=pair.base.fields[key],left=pair.local.note.fields[key],right=pair.remote.note.fields[key];
  return !sameValue(left,right)&&!sameValue(left,original)&&!sameValue(right,original);
 });
 function whole(pair:NoteComparison){
  return !!(pair.local.window||pair.remote.window||pair.recovery&&(!pair.recovery.conflict.base||pair.recovery.windowed));
 }
 function show(pair:NoteComparison){
  plan=whole(pair)?[]:planTextMerge(pair.base.body,pair.local.note.body,pair.remote.note.body);
  batch(()=>{
   fields.set({});parts.set([]);selection.set("");edited.set(false);stale.set(false);error.set("");
   overlaps.set(plan.filter(part=>"local" in part));
   body.set(whole(pair)||overlaps().length?null:resolveTextMerge(plan));
   comparison.set(pair);
  });
 }
 async function compare(){
  busy.set(true);error.set("");
  try{
   const pair=await api.compareEdit(draft),labels:Record<string,string>={};
   for(const note of [pair.local,pair.remote]){
    const id=note.note.fields.parentId;
    if(typeof id==="string"&&!labels[id]){
     const page=await api.collection({kind:"path",fileId:id});
     labels[id]=page.items.find(item=>item.fileId===id)?.path??t("nestedLocation");
    }
   }
   paths.set(labels);show(pair);
  }catch{error.set(t("cannotReadBothVersionsYourInputIsKept"));stale.set(true);}finally{busy.set(false);}
 }
 function choose(index:number,choice:MergeChoice){
  const selected=parts().slice();selected[index]=choice;parts.set(selected);
  if(!overlaps().some((_,i)=>!selected[i]))body.set(resolveTextMerge(plan,selected));
 }
 function label(key:string,side:Side){
  const field=comparison()![side].note.fields[key];
  if(key==="parentId")return field?paths()[String(field)]??t("nestedLocation"):t("root");
  return (Array.isArray(field)?field.join(", "):String(field??""))||t("none");
 }
 const locked=()=>disabled()||busy()||stale();
 const ready=()=>{
  const pair=comparison();
  if(!pair||locked()||composing())return false;
  return whole(pair)?!!selection():body()!==null&&!conflicts().some(key=>!fields()[key]);
 };
 async function confirm(){
  const pair=comparison();
  if(!pair||!ready())return;
  if(!whole(pair)){
   const note=mergeNote(pair.base,pair.local.note,pair.remote.note,{body:body()!,fields:fields()});
   if(!note){error.set(t("documentPropertiesStillConflictYourOriginalInputIs"));return;}
   draft={...pair.remote,note,baseline:pair.remote.note};
  }
  busy.set(true);
  try{
   const recovery=pair.recovery;
   if(recovery){
    if(!whole(pair)&&recovery.at<recovery.versions.length){show(api.nextComparison(recovery,draft));return;}
    const selected=whole(pair)?selection():(recovery.versions.find(item=>item.value.file.versionId===pair.local.file.versionId)??recovery.versions[0]).version.transactionId;
    request??={requestId:await allocate(),fileId:recovery.conflict.fileId,conflictFingerprint:recovery.conflict.fingerprint,transactionId:selected};
    draft=whole(pair)?await api.resolveVersion(recovery,request):await api.resolveRecovery(pair,draft,request);request=undefined;
   }else{
    const latest=await api.read(value.file.fileId);
    if(latest.file.revision!==pair.remote.file.revision||latest.file.versionId!==pair.remote.file.versionId||latest.conflict){
     stale.set(true);error.set(t("otherDevicesMadeMoreChangesYourMergedResult"));return;
    }
   }
   apply(draft);busy.set(false);await close();
  }catch(reason){
   if(reason instanceof OperationError&&["conflict","forbidden","invalid_argument"].includes(reason.code)){request=undefined;stale.set(true);}
   error.set(t(pair.recovery?"mergeIsNotConfirmedYourContentIsKept":"cannotCheckTheLatestVersionYourMergedResult"));
  }finally{busy.set(false);}
 }
 const hasDraft=()=>!value.baseline||value.note.source!==value.baseline.source;
 const wholeReview=(pair:NoteComparison)=>hasDraft()?<Text style={{color:theme().text}}>{message(locale,"markdown.saveDraftFirst")}</Text>:<View style={{gap:12}}>
  <Text style={{color:theme().text}}>{pair.recovery?message(locale,"markdown.chooseVersion"):t("otherDevicesMadeMoreChangesYourMergedResult")}</Text>
  {pair.recovery?.versions.map(({version,value})=><View style={{gap:4}}>
   <Button label={t(version.local?"thisDevice":"otherDevices")+String(value.note.fields.title)+" · "+String(value.note.fields.updated)}
    disabled={locked()||!!request} selected={selection()===version.transactionId} press={()=>selection.set(version.transactionId)}/>
   <Text style={{color:theme().text,numberOfLines:3}}>{value.note.body.slice(0,192)}</Text>
  </View>)}
 </View>;
 const close=noteDialog(t("mergeChanges"),800,()=><>
  {comparison()?<Scroll smoothWheel style={{height:Math.max(96,Math.min(366,windowSize().height-240))}}>
   {whole(comparison()!)?wholeReview(comparison()!):<>
   <Text style={{color:theme().text,paddingBottom:8}}>{message(locale,"markdown.reviewAndEditTheFinalTextThenSave")}</Text>
   {conflicts().map(key=><View style={{gap:8,padding:12,marginBottom:8,borderWidth:1,borderRadius:6,borderColor:theme().border}}>
    <Text style={{color:theme().text,fontWeight:600}}>{t(names[key as keyof typeof names])}</Text>
    <View class="flex-row flex-wrap" style={{gap:4}}>{(["local","remote"] as const).map(side=><Button selected={fields()[key]===side} disabled={locked()||!!request} label={t(side==="local"?"thisDevice":"otherDevices")+label(key,side)} press={()=>fields.set({...fields(),[key]:side})}/>)}</View>
   </View>)}
   {overlaps().length>0&&<MergeChoices conflicts={overlaps()} locale={locale} selected={parts()} locked={locked()||!!request||composing()||edited()} choose={choose}/>}
   {body()!==null&&<MergeDraft body={body()!} locale={locale} locked={locked()||!!request} onChange={value=>{edited.set(true);body.set(value);}} onCompositionChange={value=>composing.set(value)}/>}
   </>}
  </Scroll>:busy()&&<Text style={{color:theme().text}}>{t("readingBothVersions")}</Text>}
  {!!error()&&<Text role="alert" style={{color:theme().danger}}>{error()}</Text>}
  {stale()?<Button label={t("compareAgain")} disabled={busy()} press={compare}/>:<Button variant="primary" label={message(locale,"markdown.mergeAndSave")} disabled={!ready()} press={confirm}/>}
 </>,()=>!busy()&&!request&&!composing(),done);
 void compare();
}
