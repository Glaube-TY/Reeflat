import {View,Text,Image,Scroll,platform,signal,effect,cleanup,windowSize,type ViewRef} from "nsh";
import type {TextViewImage} from "nsh/base";
import type {JSX} from "nsh/jsx-runtime";
import {assetDataURL,AssetImportError,type Asset,type ResolvedReference} from "./assets";
import {translate} from "../i18n/messages.mts";
import type {NotesClient,NoteRow} from "./client";
import {layers,presentLayer} from "../../../apps/ui/LayerHost";
import {Button,shellTitlebar,Icon} from "../../../apps/ui/ShellControls";
import {InsufficientSpace,formatCapacity,pickAttachments,exportAttachment,openAttachment} from "../../../apps/ui/view-resources";
import type {ImportFile} from "../../../sdk/plugin/assets-client";
import {Field} from "../../../apps/ui/SettingsControls";
import {isWebLink} from "../../../apps/ui/markdown/references";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";

export function imageCache(api:Pick<NotesClient,"readAsset">){
 const urls=new Map<string,Promise<string>>();
 return {clear:()=>urls.clear(),get(id:string,revision:number){
  const key=id+":"+revision,previous=urls.get(key);
  if(previous)return previous;
  const pending=api.readAsset(id,revision).then(asset=>{
   if(asset.revision!==revision||!/^image\/(png|jpeg|gif|webp)$/.test(asset.mime))throw Error("invalid_image");
   return assetDataURL(asset.bytes,asset.mime);
  });
  if(urls.size===8)urls.delete(urls.keys().next().value!);
  urls.set(key,pending);
  void pending.catch(()=>{if(urls.get(key)===pending)urls.delete(key);});
  return pending;
 }};
}
export function noteDialog(title:string,width:number,body:()=>JSX.Element,canClose:()=>boolean,closed?:()=>void){
 const key="notes-dialog-"+ ++sequence;
 async function close(){if(layers.top()?.key===key)await layers.dismiss("programmatic");}
 presentLayer({key,kind:"modal",placement:"center",titlebar:shellTitlebar(),beforeClose:canClose,returnFocus:()=>closed?.(),
 content:()=><View role="dialog" accessibilityLabel={title} style={{width:Math.min(width,windowSize().width-32),maxHeight:windowSize().height-90,gap:12,padding:20,borderRadius:10,backgroundColor:theme()["dialog-bg"]}}>
  <View class="flex-row items-center"><Text style={{flex:1,color:theme().text,fontSize:18,fontWeight:600}}>{title}</Text>
   <Button variant="icon" label="×" icon="reeflat-close" press={close}/></View>{body()}</View>});
 return close;
}
let sequence=0;
export function noteResources(api:NotesClient,locale:"zh"|"en",id:()=>string,insert:(source:string)=>boolean,disabled:()=>boolean,open:(id:string)=>Promise<void>,touch:()=>boolean,position:()=>readonly unknown[]){
 const t=(name:string)=>translate(locale,"notes."+name),zh=locale==="zh";
 const progress=signal(""),importing=signal(false),pending=signal<string[]>([]);
 const cache=imageCache(api),busy=signal(false),error=signal(""),failures=signal<AssetImportError[]>([]);
 const localOnly=platform.os==="web"?(zh?"仅中枢 · 暂未同步":"Hub only · Not synced"):(zh?"仅本机 · 暂未同步":"Local only · Not synced");
 const keepOriginal=zh?"请保留原件，其他设备没有备份。":"Keep the original. Other devices have no backup.";
 const recent=signal<Asset[]>([]);
 let alive=true;
 effect(()=>{id();cache.clear();error.set("");});
 cleanup(()=>{alive=false;cache.clear();});
 function image(info:TextViewImage){
  const source=signal(""),fileId=id(),reader=new AbortController();
  cleanup(()=>reader.abort());
  if(!isWebLink(info.src))void api.resolveReference(fileId,{href:info.src},reader.signal).then(async reference=>{
   if(reference.kind!=="asset"||reader.signal.aborted||fileId!==id())return;
   const uri=await cache.get(reference.id,reference.revision);
   if(fileId===id()&&!reader.signal.aborted)source.set(uri);
  }).catch(()=>{});
  return <View>{source()?<Image src={source()} accessibilityLabel={info.alt} style={{width:240,height:150,objectFit:"contain"}}/>:<Text style={{color:theme()["text-secondary"]}}>{info.alt??""}</Text>}</View>;
 }
 function fallback(asset:ResolvedReference){
  const state=signal(""),saving=signal(false),preview=signal(""),thumbnail=signal("");
  if(asset.mime?.startsWith("image/")||/\.(csv|txt|tsv|md)$/i.test(asset.title)){
   void api.readAsset(asset.id,asset.revision).then(file=>{
    if(file.mime.startsWith("image/"))thumbnail.set(assetDataURL(file.bytes,file.mime));
    else preview.set(new TextDecoder().decode(file.bytes).split(/\r?\n/).slice(0,8).map(line=>line.slice(0,90)).join("\n"));
   }).catch(()=>state.set(zh?"无法预览，可另存原件":"Preview unavailable"));
  }
  async function external(){
   if(saving())return;
   saving.set(true);
   try{await openAttachment(asset.title,api.exportAsset(asset.id,asset.revision));}
   catch{state.set(t("couldNotConfirmOpeningThisAttachmentInIts"));}
   finally{saving.set(false);}
  }
  async function save(){
   if(saving())return;
   saving.set(true);
   try{
    const result=await exportAttachment(asset.title,api.exportAsset(asset.id,asset.revision));
    state.set(result===true?(zh?"已保存":"Saved"):result==="started"?(zh?"已发起下载":"Download started"):result===false?(zh?"已取消":"Canceled"):t("cannotReadTheAttachmentTryAgainLater"));
   }catch{state.set(t("cannotReadTheAttachmentTryAgainLater"));}finally{saving.set(false);}
  }
  noteDialog(t("openAttachment"),420,()=><><Text style={{color:theme().text}}>{asset.title}</Text>
   {asset.localOnly&&<Text style={{color:theme().text}}>{localOnly+"\n"+keepOriginal}</Text>}
   {!!thumbnail()&&<Image src={thumbnail()} accessibilityLabel={asset.title} style={{height:180,width:280,objectFit:"contain"}}/>}
   {!!preview()&&<Text style={{color:theme().text,numberOfLines:8}}>{preview()}</Text>}
   {!!state()&&<Text style={{color:theme()["text-secondary"]}}>{state()}</Text>}
   {platform.os!=="web"&&<Button label={zh?"用其他应用打开":"Open with"} disabled={saving()} press={external}/>}
   <Button label={t("saveAs")} disabled={saving()} press={save}/></>,()=>!saving());
 }
 async function link(uri:string,wiki=false){
  const fileId=id();
  try{
   if(!wiki&&isWebLink(uri))return await api.openLink(uri);
   const target=await api.resolveReference(fileId,wiki?{wiki:uri}:{href:uri});
   if(!alive||fileId!==id())return;
   if(target.kind==="note")return await open(target.id);
   fallback(target);
  }catch{error.set(t("cannotReadReferences"));}
 }
 async function upload(files:ImportFile[]|undefined,inline:boolean,retry?:AssetImportError){
  if(importing()||busy()||disabled())return;
  const fileId=id(),snapshot=position();
  const samePosition=()=>alive&&id()===fileId&&position().every((value,index)=>snapshot[index]===value)&&!disabled();
  importing.set(true);error.set("");progress.set("");
  const timer=setTimeout(()=>progress.set(zh?"正在导入":"Importing"),250);
  try{
   const selected=files??await pickAttachments(locale);
   if(!selected.length)return;
   const snippets:string[]=[],saved:string[]=[],unsynced:string[]=[];
   for(const file of selected){
    const asset=await api.importAsset(file,retry?.identity);
    saved.push(asset.assetId);
    if(asset.localOnly)unsynced.push(asset.name);
    recent.set([{...asset,status:"ready" as const},...recent().filter(row=>row.assetId!==asset.assetId)].slice(0,32));
    pending.set([...new Set([...pending(),asset.assetId])]);
    if(retry)failures.set(failures().filter(item=>item!==retry));
    if(inline&&samePosition())snippets.push((await api.resolveReference(fileId,{kind:"asset",targetId:asset.assetId})).markdown);
   }
   if(inline&&snippets.length===saved.length&&samePosition()&&insert(snippets.join("\n")))pending.set(pending().filter(key=>!saved.includes(key)));
   const location=platform.os==="web"?(zh?"已保存到中枢":"Saved to hub"):(zh?"已保存到本机":"Saved locally");
   const feedback=unsynced.length?localOnly+" · "+keepOriginal+(selected.length>1?" "+unsynced.join("、"):""):location;
   progress.set(feedback+(saved.some(key=>pending().includes(key))?(zh?" · 资源库待插入":" · Ready to insert"):""));
  }catch(reason){
   if(reason instanceof AssetImportError&&!retry)failures.set([...failures(),reason]);
   progress.set("");
   if(reason instanceof InsufficientSpace&&alive){
    const title=zh?"空间不足":"Not enough space";
    error.set(title);
    noteDialog(title,360,()=><Text style={{color:theme().text}}>{reason.message}</Text>,()=>true);
   }else error.set(t(reason instanceof AssetImportError?"importRemainsUnconfirmedTheOriginalFileAndRequest":"cannotReadResourcesTryAgain"));
  }finally{clearTimeout(timer);importing.set(false);}
 }
 function library(assets:boolean){
  const rows=signal<(Asset|NoteRow)[]>([]),query=signal(""),loading=signal(false),next=signal<string|null>(null),message=signal("");
  function visibleRows(){
   if(!assets||!pending().length)return rows();
   const needle=query().trim().toLowerCase(),added=recent().filter(row=>pending().includes(row.assetId)&&row.name.toLowerCase().includes(needle));
   const ids=new Set(added.map(row=>row.assetId));
   return [...added,...rows().filter(row=>!("assetId" in row)||!ids.has(row.assetId))];
  }
  let serial=0,timer:ReturnType<typeof setTimeout>;
  async function load(more=false){
   const ticket=++serial,cursor=more?next()??undefined:undefined,needle=query().trim();
   loading.set(true);message.set("");
   try{
    const page=assets?await api.assetList(needle,cursor):await api.collection(needle?{kind:"search",query:needle}:{kind:"all"},cursor);
    if(ticket===serial){rows.set([...(more?rows():[]),...page.items]);next.set(page.nextCursor);}
   }catch{if(ticket===serial)message.set(t(assets?"cannotReadResourcesTryAgain":"cannotReadNotes"));}finally{if(ticket===serial)loading.set(false);}
  }
  async function recover(asset:Asset){
   if(busy()||disabled())return;
   busy.set(true);
   try{
    const state=await api.assetState(asset.assetId,asset.hash);
    if(state.status==="uploading"&&state.ready||state.status==="committed"){
     await api.commitAsset(asset.assetId,asset.hash,state.requestId,state.revision);
     await load();
    }else message.set(t("chooseTheSameOriginalFileToContinueUploading"));
   }catch{message.set(t("theOriginalRequestIsUnconfirmedKeepTheFile"));}finally{busy.set(false);}
  }
  async function add(row:NoteRow|Asset){
   if(busy()||disabled())return;
   busy.set(true);
   try{
    const reference=await api.resolveReference(id(),"assetId" in row?{kind:"asset",targetId:row.assetId}:{kind:"note",targetId:row.fileId});
    if(!insert(reference.markdown))throw Error("unavailable");
    if("assetId" in row){pending.set(pending().filter(key=>key!==row.assetId));progress.set("");}
    busy.set(false);await close();
   }catch{message.set(t("couldNotInsertYourInputIsKept"));}finally{busy.set(false);}
  }
  const close=noteDialog(t(assets?"imagesAndAttachments":"insertWikilink"),480,()=><>
   <Field search label={t(assets?"searchResources":"searchReferenceNotes")} placeholder={t(assets?"searchResourceNames":"searchTitlesOrText")} value={query()} set={text=>{query.set(text);clearTimeout(timer);serial++;timer=setTimeout(()=>void load(),200);}}/>
   {assets&&<><Button label={t("importFiles")} disabled={busy()||importing()||disabled()} press={async()=>{await close();await upload(undefined,true);}}/>
    <Text style={{fontSize:13,color:theme()["text-secondary"]}}>{error()||progress()}</Text>
    {failures().map(item=><Button label={item.file.name+" · "+t("checkAndContinueImport")} disabled={busy()} press={async()=>{await upload([item.file],false,item);await load();}}/>)}</>}
   <Scroll style={{height:Math.min(280,windowSize().height*.38,Math.max(40,visibleRows().length*56+(next()?36:0)))}}>
    {visibleRows().map(row=><View role="button" focusable class="flex-row items-center" style={{gap:8,minHeight:40,paddingHorizontal:8}} hoverStyle={{backgroundColor:theme()["surface-soft"]}}
      onPress={()=>{if(!("assetId" in row)||row.status==="ready")void add(row);else void recover(row);}}>
     <Icon name={"assetId" in row&&row.mime.startsWith("image/")?"reeflat-image":"reeflat-notes"}/>
     {"assetId" in row&&row.status==="ready"&&<Button variant="text" label={zh?"查看":"View"} press={async()=>{await close();fallback({...row,id:row.assetId,kind:"asset",title:row.name,href:"",markdown:""});}}/>}
     <View style={{flex:1,paddingVertical:4}}><Text style={{numberOfLines:1,textOverflow:"ellipsis",color:theme().text}}>{"assetId" in row?row.name+(pending().includes(row.assetId)?(zh?" · 待插入":" · Ready to insert"):"")+(row.status==="pending"?" · "+t("importPending")+" · "+t("checkStatus"):" · "+formatCapacity(row.size)):row.title}</Text>
      {"assetId" in row&&row.localOnly&&<Text style={{fontSize:12,color:theme()["text-secondary"]}}>{localOnly}</Text>}
     </View></View>)}
    {loading()||!visibleRows().length?<Text style={{color:theme()["text-secondary"]}}>{t(loading()?"loading":assets?"noMatchingResources":"noMatchingNotes")}</Text>:null}
    {next()&&<Button label={t("loadMore")} press={()=>load(true)}/>}
   </Scroll>
   {!!message()&&<Button variant="text" label={message()+" · "+t("readAgain")} press={()=>load()}/>}
  </>,()=>!busy(),()=>{clearTimeout(timer);serial++;});
  void load();
 }
 const tools=()=><><Button variant="icon" height={touch()?44:32} width={touch()?44:32} icon="reeflat-image" label={t("imagesAndAttachments")} disabled={disabled()||busy()} press={()=>library(true)}/>
  <Button variant="icon" height={touch()?44:32} width={touch()?44:32} icon="reeflat-sticky-note" label={t("insertWikilink")} disabled={disabled()||busy()} press={()=>library(false)}/></>;
 function files(values:File[],reselect:boolean,large:boolean){
  if(reselect){error.set(t("chooseTheSameOriginalFileToContinueUploading"));library(true);return;}
  void upload(values,true).then(()=>{if(large)error.set(t("maximum1MibPerFile"));});
 }
 async function completions(query:string){
  const from=id(),page=await api.collection({kind:"link-targets",query});
  return Promise.all(page.items.map(async row=>({label:row.path??row.title,target:(await api.resolveReference(from,{kind:"note",targetId:row.fileId})).wiki!})));
 }
 return {link,image,tools,files,completions,busy,error,progress};
}

export function NoteReferences(p:{api:NotesClient;fileId:string;locale:"zh"|"en";touch:boolean;open:(id:string)=>Promise<void>;hover:(id:string,node:ViewRef)=>void;leave:()=>void}){
 const t=(key:string)=>translate(p.locale,"notes."+key),expanded=signal(false),outgoing=signal(false),rows=signal<NoteRow[]>([]),next=signal<string|null>(null),failed=signal(false);
 let ticket=0;
 async function read(cursor?:string){
  const request=++ticket;
  failed.set(false);
  try{
   const page=await p.api.collection({kind:outgoing()?"outgoing":"backlinks",fileId:p.fileId},cursor);
   if(request===ticket){rows.set(cursor?[...rows(),...page.items]:page.items);next.set(page.nextCursor);}
  }catch{if(request===ticket)failed.set(true);}
 }
 effect(()=>{if(expanded())void read();});
 const height=()=>p.touch?44:24;
 return <View style={{flexShrink:1}}>
  <Button variant="ghost" height={height()} fontSize={12} color={theme()["text-muted"]} icon={expanded()?"reeflat-chevron-down":"reeflat-chevron-right"} label={t("noteLinks")} press={()=>expanded.set(!expanded())}/>
  {expanded()&&<><View class="flex-row">{[false,true].map(value=><Button variant="ghost" height={height()} selected={value===outgoing()} label={t(value?"outgoingLinks":"backlinks")} press={()=>outgoing.set(value)}/>)}</View>
   <Scroll style={{height:90}}>
    {rows().map(row=>{let origin:ViewRef;return <View role="link" focusable ref={node=>origin=node} onMouseEnter={()=>p.hover(row.fileId,origin)} onMouseLeave={p.leave} onPress={()=>void p.open(row.fileId)} style={{minHeight:height(),justifyContent:"center"}}><Text style={{color:theme().accent}}>{row.title}</Text></View>;})}
    {failed()||next()?<Button label={t(failed()?"readAgain":"moreNotes")} press={()=>read(next()??undefined)}/>:!rows().length&&<Text style={{color:theme()["text-secondary"]}}>{t("noReferences")}</Text>}
   </Scroll></>}
 </View>;
}
