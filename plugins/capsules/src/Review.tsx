import {View,Text,Scroll,signal,effect,cleanup,untracked} from "nsh";
import {Input} from "../../../apps/ui/FormControls";
import {Editor} from "../../../apps/ui/markdown/Editor";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {Button,Icon,ring} from "../../../apps/ui/ShellControls";
import {Segments} from "../../../apps/ui/SettingsControls";
import {allocate} from "../../../apps/ui/workbench";
import {type Context,discard,small,toolbar,field} from "./Capture";
import {isRejected,type Material,type Mode,type NoteOption,type NoteTarget,type Review,type Selection} from "./client";
import {fitsBody,reviewBudget} from "./limits";

export type ReviewStart={items:Selection[];title:string;body:string;saved?:Review;originals?:Material[]};
function TargetPicker(p:{ctx:Context;chosen?:NoteOption;choose:(option?:NoteOption)=>void;disabled:boolean}){
 const {ctx}=p,{client,t}=ctx,query=signal(""),error=signal(false),busy=signal(false),size=ctx.touch?44:36;
 const page=signal<Awaited<ReturnType<typeof client.noteTargets>>|undefined>(undefined);
 let request:AbortController|undefined,timer:ReturnType<typeof setTimeout>;
 function stop(){clearTimeout(timer);request?.abort();}
 async function load(more=false){
  stop();
  const controller=request=new AbortController(),prior=more?page():undefined;
  busy.set(true);error.set(false);
  try{
   const result=await client.noteTargets(query().trim(),controller.signal,prior?.nextCursor??undefined);
   if(!controller.signal.aborted)page.set({...result,items:[...prior?.items??[],...result.items]});
  }catch{if(!controller.signal.aborted)error.set(true);}
  finally{if(!controller.signal.aborted)busy.set(false);}
 }
 effect(()=>{
  stop();
  if(p.chosen||!ctx.active)return;
  const delay=query()?160:0;
  error.set(false);page.set(undefined);timer=setTimeout(()=>void load(),delay);
 });
 cleanup(stop);
 return <>{p.chosen?<View class="flex-row items-center"><Text style={{color:theme().text,flex:1,numberOfLines:1,textOverflow:"ellipsis"}}>{p.chosen!.path}</Text>
  <Button variant="text" height={size} width={ctx.touch?52:42} label={t("change")} disabled={p.disabled} press={()=>p.choose()}/></View>:
  <View style={{gap:4}}>
   <Input value={query()} placeholder={t("findANote")} accessibilityLabel={t("findANote")} maxLength={160} disabled={p.disabled} style={field(size)} onChange={e=>query.set(e.value)}/>
   {error()?<Button alignStart fontSize={12.13} color={theme()["text-secondary"]} variant="text" height={size} label={t("retryLoadingNotes")} press={()=>load()}/>:!page()?.items.length?
    <Text role="status" style={small()}>{t(page()?"noMatchingNotes":"loadingNotes")}</Text>:
    page()!.items.map(item=><View role="button" accessibilityLabel={item.path} disabled={p.disabled} focusable focusVisibleStyle={ring()} onPress={()=>p.choose(item)} class="justify-center" style={{minHeight:ctx.touch?44:28}}>
     <Text style={{color:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{item.path}</Text></View>)}
   {!!page()?.nextCursor&&<Button label={t("moreNotes")} height={size} variant="text" disabled={busy()||p.disabled} press={()=>load(true)}/>}
  </View>}</>;
}
const modes:Mode[]=["new","append","only"];
export function reviewSession(ctx:Context,initial:ReviewStart,back:()=>Promise<boolean>,archived:()=>void){
 const {client,t}=ctx,saved=signal(initial.saved),mode=signal<Mode>(initial.saved?.mode??"new"),title=signal(initial.title),body=signal(initial.body);
 const parent=signal(!!initial.saved?.parentId),target=signal<NoteOption|undefined>(undefined),basis=signal<NoteTarget|undefined>(undefined);
 const busy=signal(false),composing=signal(false),error=signal(""),expanded=signal(false),originals=signal<Material[]|null|undefined>(initial.originals);
 const attempt=signal(initial.saved?.status==="pending"?initial.saved.reviewId:"");
 let choosing=0,reading=false;
 const pending=()=>!!attempt()||saved()?.status==="pending",disabled=()=>ctx.readOnly||busy()||pending(),items=()=>saved()?.items??initial.items;
 const changed=()=>body()!==initial.body||title()!==initial.title||mode()!==(initial.saved?.mode??"new")||!!target();
 const valid=()=>mode()==="only"||fitsBody(body(),reviewBudget)&&!!body().trim()&&(mode()==="new"?!!title().trim()&&(!parent()||!!target()):!!basis());
 const dirty=()=>busy()||composing()||saved()?.status!=="pending"&&(!!attempt()||changed());
 async function leave(){
  if(busy()||composing()||attempt()&&saved()?.status!=="pending")return false;
  return !dirty()||discard(ctx,t("discardThisDraft")+" "+t("yourOriginalMaterialStaysInTheCapsule"),t("discardDraft"));
 }
 async function read(){
  if(reading)return;
  reading=true;originals.set(undefined);
  try{originals.set(await Promise.all(items().map(item=>client.read(item.capsuleId))));}
  catch{originals.set(null);}finally{reading=false;}
 }
 async function choose(option?:NoteOption){
  const ticket=++choosing;
  target.set(option);basis.set(undefined);
  if(!option||mode()!=="append")return;
  try{
   const checked=await client.noteTarget(option.fileId);
   if(ticket===choosing&&checked.fileId===option.fileId)basis.set(checked);
  }catch{if(ticket===choosing)error.set(t("unableToReadTheNoteChooseItAgain"));}
 }
 function show(result:Review|null){
  if(!result)throw Error("unconfirmed");
  saved.set(result);
  if(result.status==="pending"){error.set(t("archiveUnconfirmedYourDraftIsSaved"));return;}
  attempt.set("");
  if(result.status==="archived")archived();
  else{
   error.set(t(result.failure==="conflict"?"theDestinationChangedChooseItAgainAndConfirm":"theNoteCouldNotBeSavedCheckThe"));
   void choose();
  }
 }
 async function submit(){
  if(busy()||ctx.readOnly||composing()||!pending()&&!valid())return;
  busy.set(true);error.set("");
  try{
   if(attempt()){show(await client.reconcile(attempt()));return;}
   const reviewId=await allocate();
   attempt.set(reviewId);
   show(await client.archive({reviewId,...(saved()?.status==="rejected"?{previousReviewId:saved()!.reviewId}:{}),
    mode:mode(),title:title(),body:mode()==="only"?"":body(),items:items().map(({capsuleId,revision})=>({capsuleId,revision})),
    ...(mode()==="new"&&target()?{parentId:target()!.fileId}:{}),...(mode()==="append"?basis():{})
   }).catch(async cause=>{
    const persisted=await client.review(reviewId).catch(()=>null);
    if(persisted)return persisted;
    if(isRejected(cause))attempt.set("");
    throw cause;
   }));
  }catch{error.set(t(attempt()?"unableToConfirmCheckTheOriginalRequest":"archiveIncompleteYourDraftIsKept"));}
  finally{busy.set(false);}
 }
 const height=ctx.touch?44:36,bar=ctx.touch?48:36;
 function original(item:Selection){
  const full="body" in item?item as Material:null;
  return <View style={{paddingVertical:8,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
   <Text style={{color:theme().text,lineHeight:24}}>{full?.body||item.preview}</Text>
   {!!full?.sourceUrl&&<Text style={small()}>{full!.sourceUrl}</Text>}
   {!!full?.attachments.length&&<Text style={small()}>{full!.attachments.map(a=>a.name).join(" · ")}</Text>}
  </View>;
 }
 function render(){
  return <View class="flex-1">
   <View class="flex-row items-center" style={toolbar()}><Button icon="reeflat-chevron-left" variant="icon" width={bar} height={bar} press={back} label={t("back")} disabled={busy()}/>
    <Text style={{flex:1,color:theme().text,fontWeight:600}}>{t("organizeMaterial")}</Text><Text style={small()}>{t("items",items().length)}</Text></View>
   <Scroll style={{flex:1}}><View style={{gap:12,padding:16}}>
    <View class="flex-row"><Segments plain touch={ctx.touch} options={[t("newNote"),t("appendToNote"),t("archiveOnly")]} selected={modes.indexOf(mode())} disabled={disabled()||composing()}
     change={i=>{mode.set(modes[i]);error.set("");void choose();}}/></View>
    {mode()==="only"?<><Text style={small()}>{t("archiveOnlyDescription")}</Text><View>{items().map(original)}</View></>:<>
     <View><Button alignStart fontSize={12.13} size={14} variant="text" icon={expanded()?"reeflat-chevron-down":"reeflat-chevron-right"} height={ctx.touch?44:24} label={t("viewOriginals",items().length)} color={theme()["text-secondary"]} press={()=>{expanded.set(!expanded());if(expanded()&&!originals())void read();}}/>
      {expanded()&&<>
       {!originals()&&<Text style={small()}>{t(originals()===null?"unableToReadTheOriginalMaterial":"loading")}</Text>}
       {originals()===null&&<Button alignStart fontSize={12.13} color={theme()["text-secondary"]} label={t("retry")} height={height} variant="text" press={read}/>}
       {(originals()??items()).map(original)}
      </>}</View>
     {mode()==="new"&&<Input value={title()} accessibilityLabel={t("noteTitle")} placeholder={t("noteTitle")} style={field(height)} maxLength={160} readonly={disabled()} onChange={e=>title.set(e.value)} onCompositionChange={e=>composing.set(e.composing)}/>}
     {!pending()&&mode()==="new"&&<View class="flex-row items-center" style={{gap:6,minHeight:ctx.touch?44:22}} role="checkbox" accessibilityLabel={t("chooseAParentNote")} accessibilityState={{checked:parent()}} focusable focusVisibleStyle={ring()} disabled={disabled()}
      onPress={()=>{parent.set(!parent());if(!parent())void choose();}}>
      <View class="items-center justify-center" style={{width:15,height:15,borderWidth:1,borderColor:parent()?theme().accent:theme()["text-muted"],backgroundColor:parent()?theme().accent:"transparent",borderRadius:3}}>{parent()&&<Icon name="reeflat-check" color={theme()["on-accent"]} size={13}/>}</View>
      <Text style={{color:theme().text}}>{t("chooseAParentNote")}</Text></View>}
     {!pending()&&(mode()==="append"||parent())&&<TargetPicker ctx={ctx} disabled={disabled()} chosen={target()} choose={choose}/>}
     <View style={{height:206}}><Editor source={body()} onChange={body.set} locale={ctx.locale} touch={ctx.touch} profile="compact" options={{mode:"live",toolbar:false}}
      label={t("reviewDraft")} readOnly={disabled()} onCompositionChange={composing.set}/></View>
     {!fitsBody(body(),reviewBudget)&&<Text style={small()}>{t("shortenThisDraftOrFileItInParts")}</Text>}
    </>}
   </View></Scroll>
   <View class="flex-row items-center" style={{gap:4,paddingVertical:8,paddingHorizontal:12,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
    <Text role="status" style={{...small(),flex:1,color:error()?theme().danger:small().color}}>{error()||(pending()?t("draftSavedCheckItsResult"):"")}</Text>
    <Button variant="primary" height={bar} disabled={ctx.readOnly||busy()||composing()||!pending()&&!valid()} press={submit} label={t(pending()?"checkResult":mode()==="only"?"confirmArchive":"saveNoteAndArchive")}/>
   </View>
  </View>;
 }
 return {render:()=>untracked(render),leave,dirty};
}
