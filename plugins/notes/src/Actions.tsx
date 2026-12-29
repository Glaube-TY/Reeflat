import {View,Text,signal,cleanup} from "nsh";
import {StreamList,streamWindow} from "../../../apps/ui/StreamList";
import {allocate} from "../../../apps/ui/workbench";
import {Button,Icon,ring} from "../../../apps/ui/ShellControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {isKnownRejection,type NotesClient,type NoteRow,type OpenNote,type NoteMutation} from "./client";
import {translate} from "../i18n/messages.mts";

export function validParents(rows:NoteRow[],id:string){
 const byId=new Map(rows.map(row=>[row.fileId,row]));
 if(byId.size!==rows.length)throw Error("duplicate");
 return rows.filter(row=>{
  const visited=new Set([id]);
  let current:NoteRow|undefined=row;
  while(current){
   if(visited.has(current.fileId)||current.conflicted)return false;
   visited.add(current.fileId);
   if(!current.parentId)return true;
   current=byId.get(current.parentId);
  }
  return false;
 });
}
export function NoteAction(p:{kind:"move"|"delete";api:NotesClient;value:OpenNote;locale:"zh"|"en";readOnly:boolean;cancel:()=>void;done:()=>Promise<void>}){
 const t=(key:string,args?:string[])=>translate(p.locale,"notes."+key,args);
 const move=p.kind==="move",original=p.value,from=String(original.note.fields.parentId??"");
 const tree=streamWindow<NoteRow>(row=>row.fileId),path=signal<NoteRow[]>([]);
 const parent=()=>path().at(-1)?.fileId??"";
 const loading=tree.busy,failed=tree.error,busy=signal(false),refused=signal(false),uncertain=signal(false);
 let request:NoteMutation|undefined,timer:ReturnType<typeof setTimeout>,alive=true;
 cleanup(()=>{alive=false;tree.cancel();clearTimeout(timer);});
 async function navigate(next:NoteRow[],around?:string){
  if(!move||request)return;
  path.set(next);
  const id=parent()||null;
  await tree.start(({cursor,signal,around})=>p.api.children(id,cursor,undefined,signal,around),around);
 }
 if(move)void navigate([]);
 const locked=()=>p.readOnly||busy()||refused()||uncertain();
 const cannotSubmit=()=>locked()||move&&(parent()===from||loading()||!!failed());
 function candidate(row:NoteRow){
  const invalid=()=>locked()||!!row.conflicted||row.fileId===original.file.fileId||path().some(item=>item.fileId===row.fileId);
  return <View role="button" focusable disabled={invalid()} accessibilityLabel={row.title} focusVisibleStyle={ring(2)}
   onPress={()=>{if(!invalid())void navigate([...path(),row]);}} class="flex-row items-center"
   style={{height:40,paddingHorizontal:10,gap:8,borderRadius:6}} hoverStyle={{backgroundColor:theme()["surface-soft"]}}>
   <Icon name="reeflat-note-tree" size={14} color={theme()["text-muted"]}/>
   <Text style={{flex:1,color:invalid()?theme()["button-disabled-text"]:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{row.title||t("untitled")}</Text>
   {!invalid()&&<Icon name="reeflat-chevron-right" size={14} color={theme()["text-muted"]}/>}
  </View>;
 }
 async function check(){
  if(!request||!alive)return;
  try{
   const outcome=await p.api.outcome(request.requestId);
   if(!alive)return;
   if(outcome.status==="superseded"){p.cancel();return;}
   if(outcome.status!=="committed"||outcome.fileId!==request.fileId||outcome.requestId!==request.requestId||outcome.revision!==request.expectedRevision+1)throw Error("unknown");
   await p.api.acknowledge(outcome);await p.done();
  }catch{if(alive)timer=setTimeout(()=>void check(),5000);}
 }
 async function submit(){
  if(request||cannotSubmit())return;
  busy.set(true);
  let requestId:string;
  try{requestId=await allocate();}catch{refused.set(true);busy.set(false);return;}
  request={fileId:original.file.fileId,expectedRevision:original.file.revision,requestId,...(move?{parentId:parent()||null}:{})};
  let committed=false;
  try{
   const outcome=await p.api.mutate(p.kind,request);
   if(outcome.status!=="committed")throw Error("unknown");
   committed=true;await p.done();
  }catch(error){
   if(!committed&&isKnownRejection(error))refused.set(true);
   else{uncertain.set(true);void check();}
  }finally{busy.set(false);}
 }
 return <View style={{paddingHorizontal:24,paddingVertical:12,gap:6,borderTopWidth:1,borderBottomWidth:1,borderColor:theme().border,backgroundColor:theme()["surface-soft"]}}>
  <Text style={{color:theme().text,fontWeight:600}}>{t(move?"moveNote":"moveToTrashPrompt")}</Text>
  <Text style={{color:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{String(original.note.fields.title)}</Text>
  {move&&<View style={{gap:4}}>
   <View class="flex-row items-center" style={{height:36,gap:8}}>
    {path().length>0&&<Button variant="icon" icon="reeflat-chevron-left" label={t("parentNote")} width={36} height={36} disabled={locked()} press={()=>navigate(path().slice(0,-1),parent())}/>}
    <Text style={{color:theme()["text-secondary"]}}>{t("parentNote")}</Text>
    <Text style={{flex:1,color:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{path().at(-1)?.title||t("documentsRoot")}</Text>
    {loading()&&<Text style={{color:theme()["text-muted"]}}>{t("loading")}</Text>}
   </View>
   {tree.rows().length>0&&<View style={{height:136,borderRadius:8,padding:4,backgroundColor:theme()["input-bg"],borderWidth:1,borderColor:theme()["input-border"]}}>
    <StreamList rows={tree.rows()} identify={row=>row.fileId} render={candidate} estimatedItemSize={40}
     onVisible={tree.mark} onEnd={()=>void tree.next()} onStart={()=>void tree.previous()}/>
   </View>}
   {!!failed()&&<View class="flex-row items-center"><Text role="alert" style={{color:theme().danger}}>{p.locale==="zh"?"无法读取父文档。":"Cannot read parent notes."}</Text><Button label={t("retry")} variant="text" press={()=>tree.retry()}/></View>}
  </View>}
  {(refused()||uncertain())&&<Text role="alert" style={{color:theme().danger}}>{t(refused()?"changeRefusedWithoutRetryCancelAndReadThe":"theOperationIsUnconfirmedTheNoteAndOriginal")}</Text>}
  {!uncertain()&&<View class="flex-row" style={{gap:8}}><Button label={t(move?"move":"moveToTrash")} disabled={cannotSubmit()} press={submit}/><Button label={t("cancel")} disabled={busy()} press={p.cancel}/></View>}
 </View>;
}
