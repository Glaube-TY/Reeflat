import {View,Text,Scroll,signal,windowSize} from "nsh";
import {allocate} from "../../../apps/ui/workbench";
import {OperationError} from "../../../packages/contracts/src/index";
import {planTextMerge,resolveTextMerge,sameValue} from "../../../sdk/plugin/sync.js";
import type {FileConflictSelection} from "../../../sdk/plugin/index.js";
import {Button} from "../../../apps/ui/ShellControls";
import {Input} from "../../../apps/ui/FormControls";
import {translate as message} from "../../../apps/ui/language";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {mergeNote} from "./merge.ts";
import {noteDialog} from "./Resources";
import {translate} from "../i18n/messages.mts";
import type {NotesClient,NoteComparison,OpenNote} from "./client";

type Side="local"|"remote";
type Choice=Side|"both";
export function noteMerge(api:NotesClient,value:OpenNote,locale:"zh"|"en",disabled:()=>boolean,apply:(note:OpenNote)=>void,done:()=>void){
 const t=(key:string)=>translate(locale,"notes."+key),zh=locale==="zh";
 const comparison=signal<NoteComparison|undefined>(undefined),fields=signal<Record<string,Side>>({}),parts=signal<Choice[]>([]),body=signal<string|null>(null);
 const stale=signal(false),error=signal(""),busy=signal(false),paths=signal<Record<string,string>>({});
 let draft=value,request:FileConflictSelection|undefined;
 const names={title:"title",tags:"tags",icon:"icon",parentId:"location"};
 const conflicts=()=>Object.keys(names).filter(key=>{
  const pair=comparison()!,original=pair.base.fields[key],left=pair.local.note.fields[key],right=pair.remote.note.fields[key];
  return !sameValue(left,right)&&!sameValue(left,original)&&!sameValue(right,original);
 });
 function show(pair:NoteComparison){
  comparison.set(pair);fields.set({});parts.set([]);stale.set(false);error.set("");
  body.set(resolveTextMerge(plan(),[]) as string|null);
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
 function plan(){
  const pair=comparison()!;
  return planTextMerge(pair.base.body,pair.local.note.body,pair.remote.note.body);
 }
 function choose(index:number,choice:Choice){
  const selected=parts().slice();selected[index]=choice;parts.set(selected);body.set(resolveTextMerge(plan(),selected) as string|null);
 }
 function label(key:string,side:Side){
  const field=comparison()![side].note.fields[key];
  if(key==="parentId")return field?paths()[String(field)]??t("nestedLocation"):t("root");
  return (Array.isArray(field)?field.join(", "):String(field??""))||t("none");
 }
 const locked=()=>disabled()||busy()||stale();
 async function confirm(){
  const pair=comparison(),merged=body();
  if(locked()||!pair||merged===null||conflicts().some(key=>!fields()[key]))return;
  const note=mergeNote(pair.base,pair.local.note,pair.remote.note,{body:merged,fields:fields()});
  if(!note){error.set(t("documentPropertiesStillConflictYourOriginalInputIs"));return;}
  draft={...pair.remote,note,baseline:pair.remote.note};busy.set(true);
  try{
   const recovery=pair.recovery;
   if(recovery){
    if(recovery.at<recovery.versions.length){show(api.nextComparison(recovery,draft));return;}
    const selected=recovery.versions.find(item=>item.value.file.versionId===pair.local.file.versionId)??recovery.versions[0];
    request??={requestId:await allocate(),fileId:recovery.conflict.fileId,conflictFingerprint:recovery.conflict.fingerprint,transactionId:selected.version.transactionId};
    draft=await api.resolveRecovery(pair,draft,request);request=undefined;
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
 const close=noteDialog(t("mergeChanges"),800,()=><>
  {comparison()?<Scroll style={{height:Math.min(366,windowSize().height-240)}}>
   <Text style={{color:theme().text,paddingBottom:8}}>{message(locale,"markdown.reviewAndEditTheFinalTextThenSave")}</Text>
   {conflicts().map(key=><View style={{gap:8,padding:12,marginBottom:8,borderWidth:1,borderRadius:6,borderColor:theme().border}}>
    <Text style={{color:theme().text,fontWeight:600}}>{t(names[key as keyof typeof names])}</Text>
    <View class="flex-row flex-wrap" style={{gap:4}}>{(["local","remote"] as const).map(side=><Button selected={fields()[key]===side} disabled={locked()||!!request} label={t(side==="local"?"thisDevice":"otherDevices")+label(key,side)} press={()=>fields.set({...fields(),[key]:side})}/>)}</View>
   </View>)}
   {plan().filter(part=>!("text" in part)).map((part,index)=><View style={{gap:8,paddingVertical:8}}>
    {(["local","remote"] as const).map(side=><View style={{gap:4}}><Button label={t(side==="local"?"thisDevice":"otherDevices")} selected={parts()[index]===side} disabled={locked()||!!request} press={()=>choose(index,side)}/>
     <Text style={{fontFamily:"monospace",color:theme().text}}>{"local" in part?part[side]:""}</Text></View>)}
    <Button label={zh?"保留两者":"Keep both"} selected={parts()[index]==="both"} disabled={locked()||!!request} press={()=>choose(index,"both")}/>
   </View>)}
   {body()!==null&&<Input multiline accessibilityLabel={t("mergeChanges")} value={body()!} onChange={event=>body.set(event.value)} style={{height:240,marginBottom:6,padding:16,color:theme().text,backgroundColor:theme()["input-bg"],borderRadius:6,borderWidth:1,borderColor:theme().border}} disabled={locked()||!!request}/>}
  </Scroll>:busy()&&<Text style={{color:theme().text}}>{t("readingBothVersions")}</Text>}
  {!!error()&&<Text role="alert" style={{color:theme().danger}}>{error()}</Text>}
  {stale()?<Button label={t("compareAgain")} disabled={busy()} press={compare}/>:<Button variant="primary" label={message(locale,"markdown.mergeAndSave")} disabled={locked()||!comparison()||body()===null||conflicts().some(key=>!fields()[key])} press={confirm}/>}
 </>,()=>!busy()&&!request,done);
 void compare();
}
