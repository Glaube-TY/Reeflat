import {View,Text,signal,cleanup} from "nsh";
import {Select} from "nsh/base";
import {allocate} from "../../../apps/ui/workbench";
import {Button,Icon} from "../../../apps/ui/ShellControls";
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
 const rows=signal<NoteRow[]>([]),parent=signal(from),loading=signal(false),failed=signal(false),busy=signal(false),refused=signal(false),uncertain=signal(false);
 let request:NoteMutation|undefined,timer:ReturnType<typeof setTimeout>,alive=true;
 const reader=new AbortController();
 cleanup(()=>{alive=false;reader.abort();clearTimeout(timer);});
 async function load(){
  if(!move||request||loading())return;
  loading.set(true);failed.set(false);
  const all:NoteRow[]=[];
  try{
   let cursor:string|undefined;
   for(let step=0;step<=103;step++){
    const page=await p.api.collection({kind:"all"},cursor,undefined,reader.signal);
    all.push(...page.items);
    if(!page.nextCursor){rows.set(validParents(all,original.file.fileId));return;}
    cursor=page.nextCursor;
   }
   throw Error("limit");
  }catch{if(alive)failed.set(true);}finally{loading.set(false);}
 }
 if(move)void load();
 const disabled=()=>p.readOnly||busy()||loading()||refused()||failed()||uncertain();
 const triggerColor=()=>disabled()?theme()["button-disabled-text"]:theme().text;
 const cannotSubmit=()=>disabled()||move&&(parent()===from||!!parent()&&!rows().some(row=>row.fileId===parent()));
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
  {move&&<View style={{gap:4}}><Text style={{color:theme().text}}>{t("parentNote")}</Text>
   <Select trigger={<View class="flex-row items-center" style={{height:34,paddingHorizontal:10,gap:8}}><Text style={{flex:1,color:triggerColor(),numberOfLines:1,textOverflow:"ellipsis"}}>{parent()?rows().find(row=>row.fileId===parent())?.title??t("loading"):t("documentsRoot")}</Text><Icon name="reeflat-chevron-down" size={14} color={triggerColor()}/></View>} popupStyle={{padding:6,backgroundColor:theme().surface,borderRadius:8}} itemStyle={{color:theme().text,padding:6}} style={{height:36,borderRadius:6,backgroundColor:disabled()?theme()["button-disabled-bg"]:theme()["input-bg"],borderWidth:1,borderColor:theme()["input-border"]}} accessibilityLabel={t("parentNote")} value={parent()} disabled={disabled()} items={[{value:"",title:t("documentsRoot")},...rows().map(row=>({value:row.fileId,title:row.title||t("untitled")}))]} onChange={event=>parent.set(event.value??"")}/>
  </View>}
  {loading()&&<Text style={{color:theme()["text-secondary"]}}>{t("loading")}</Text>}
  {failed()&&<View class="flex-row items-center"><Text role="alert" style={{color:theme().danger}}>{p.locale==="zh"?"无法读取父文档。":"Cannot read parent notes."}</Text><Button label={t("retry")} variant="text" press={load}/></View>}
  {(refused()||uncertain())&&<Text role="alert" style={{color:theme().danger}}>{t(refused()?"changeRefusedWithoutRetryCancelAndReadThe":"theOperationIsUnconfirmedTheNoteAndOriginal")}</Text>}
  {!uncertain()&&<View class="flex-row" style={{gap:8}}><Button label={t(move?"move":"moveToTrash")} disabled={cannotSubmit()} press={submit}/><Button label={t("cancel")} disabled={busy()} press={p.cancel}/></View>}
 </View>;
}
