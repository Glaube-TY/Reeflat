import {FormOutlet} from "./FormRequests";
import {cleanup,host,mount,signal,Text,View} from "nsh";
import {OperationError} from "../../packages/contracts/src/index";
import {createNotesClient} from "../../plugins/notes/src/client";
import {translate} from "../../plugins/notes/i18n/messages.mts";
import {noteDraft} from "../../plugins/notes/src/draft";
import {createNote} from "../../plugins/notes/src/markdown";
import {Editor,type MarkdownHandle} from "./markdown/Editor";
import {noteResources} from "../../plugins/notes/src/Resources";

function Witness(){
 const fileId="01000000-0000-7000-8000-000000000001",stamp="2026-01-01T00:00:00.000Z";
 let missing=false,deleteDuringWrite=false,denyStorage=false,identity="",received=0,step=0;
 let buffer:Uint8Array;
 let revision=1,stored=createNote(fileId,"First",stamp,host.params?.multiline?"A\n=\nZ":"A").source,parent=0;
 const version=()=>"01000000-0000-7000-8000-"+String(100+revision).padStart(12,"0");
 const client=createNotesClient(async(operation,request)=>{
  if(operation==="asset-list")return {items:[{assetId:"attachment",name:"Document.pdf",mime:"application/pdf",size:120,status:"ready",revision:1}],nextCursor:null};
  if(operation==="resolve-reference")return {markdown:"inserted"};
  if(operation==="read-chunk"){
   if(missing)throw new OperationError("not_found");
   const bytes=new TextEncoder().encode(stored);
   return {fileId:identity||fileId,revision,versionId:version(),fileExtension:"md",mime:"text/markdown",offset:0,nextOffset:null,size:bytes.length,contentBase64:btoa(String.fromCharCode(...bytes))};
  }
  const part=request as {totalBytes:number;fileId:string;revision:number;requestId:string;offset:number;contentBase64:string};
  if(operation==="create"){
   const input=request as {noteId:string;requestId:string;title:string};
   identity=input.noteId;
   const source=createNote(identity,input.title,stamp,"").source;
   draft.edit("本地");
   revision=2;stored=createNote(identity,input.title,stamp,"外部").source;
   return {fileId:identity,revision:1,versionId:"01000000-0000-7000-8000-000000000101",status:"committed",requestId:input.requestId,source,published:true,publishedRevision:2};
  }
  if(operation==="workspace")return {items:[],totalCount:0,nextCursor:null};
  if(operation==="check-title")return {error:null};
  if(operation==="publish")return {status:"ready",fileId:identity,revision:1};
  if(operation==="source-commit"){
   if(received!==buffer.length||step!==part.revision)throw Error("incomplete");
   stored=new TextDecoder().decode(buffer);
   return {status:"committed",requestId:part.requestId,fileId:identity,revision:1,versionId:version()};
  }
  if(operation==="source-begin"||operation==="source-append"){
   if(operation==="source-begin"){
    if(denyStorage)throw new OperationError("plugin_storage_quota_exceeded");
    identity=part.fileId;buffer=new Uint8Array(part.totalBytes);
   }
   else{
    if(part.revision!==step||part.offset!==received)throw Error("offset");
    const bytes=Uint8Array.from(atob(part.contentBase64),ch=>ch.charCodeAt(0));
    buffer.set(bytes,received);received+=bytes.length;step++;
   }
   return {status:"uploading",requestId:part.requestId,fileId:identity,revision:step,expectedRevision:0,totalBytes:buffer.length,receivedBytes:received,ready:received===buffer.length};
  }
  if(operation!=="replace")throw Error(operation);
  if(deleteDuringWrite){
   draft.composing.set(true);missing=true;throw new OperationError("not_found");
  }
  const {requestId,expectedRevision,expectedVersionId,source}=request as Record<string,string>;
  if(Number(expectedRevision)!==revision||expectedVersionId!==version())return {status:"superseded",requestId};
  parent=revision++;stored=source;
  return {fileId,requestId,status:"committed",revision,versionId:version()};
 });
 const locale=signal<"zh"|"en">("zh");
 const draft=noteDraft(client,()=>true,key=>host.params?.localized?translate(locale(),"notes."+key):key,true,()=>{}),stage=signal(""),ready=signal(false);
 if(host.params?.library){
  const resources=noteResources(client,"en",()=>fileId,markdown=>{stage.set(markdown);return true;},()=>false,async()=>{},()=>true,()=>[]);
  return <View class="flex-1">{resources.tools()}<Text>{stage()}</Text><FormOutlet/></View>;
 }
 let editor:MarkdownHandle;
 cleanup(host.on("language",value=>locale.set(value==="en"?"en":"zh")));
 cleanup(host.on("focus",()=>editor.navigate(1)));
 void draft.select(fileId).then(()=>{ready.set(true);stage.set("opened");});
 cleanup(host.on("external",async value=>{
  revision++;stored=createNote(fileId,"Second",stamp,String(value)).source;
  await draft.refreshCurrent();stage.set("read "+revision);
 }));
 cleanup(host.on("lateDeletion",async()=>{
  deleteDuringWrite=true;draft.edit("Ax");
  await draft.save();
  const held=!draft.deleted()&&draft.composing()&&draft.edit("Ax词");
  draft.resume();
  stage.set([held,draft.deleted(),draft.current()?.note.body,draft.pending()].join("|"));
 }));
 cleanup(host.on("lateCreation",async()=>{
  await draft.create(null,"New");
  const active=draft.current()!;
  stage.set([draft.merge(),active.file.revision,active.note.body,(await client.read(active.file.fileId)).note.body,draft.pending()].join("|"));
 }));
 cleanup(host.on("recover",async()=>{
  draft.composing.set(true);missing=true;
  await draft.refreshCurrent();
  draft.edit("A词");draft.resume();
  if(!draft.deleted()||draft.current()?.note.body!=="A词")throw Error("lost composition");
  const original=draft.current()!,large="雪".repeat(4000)+original.note.body;
  const copy={...original,note:createNote(fileId,"First",stamp,large)};
  denyStorage=true;
  if(await draft.create(null,"First",copy)||draft.current()?.note.body!==large||!draft.failedCreation()||draft.problem()!=="notSavedYourInputIsKeptRetry")throw Error("lost copy");
  const held=draft.current()!.file.fileId;
  denyStorage=false;
  const saved=await draft.create(null,"First",draft.current()!);
  stage.set([saved,step,identity===held,held!==fileId,stored===draft.current()?.note.source,draft.pending()].join("|"));
 }));
 cleanup(host.on("parallel",()=>{
  revision++;stored=createNote(fileId,"First",stamp,"A\n=\nB").source;stage.set("parallel");
 }));
 cleanup(host.on("save",async()=>{
  const saved=await draft.save(),reopened=await client.read(fileId);
  stage.set([saved,draft.merge(),parent,reopened.note.fields.title,reopened.note.body,draft.current()?.note.body].join("|"));
 }));
 return <View class="flex-1"><Text>{stage()}</Text>{host.params?.localized&&<Text>{draft.status()}</Text>}
  {ready()&&<Editor bind={actions=>editor=actions} resetToken={fileId} label="正文" options={{mode:"source"}} source={draft.body()} onAdopt={draft.adopt} onDiverge={draft.edit} onChange={draft.edit} onFocusChange={draft.focus} onCompositionChange={active=>active?draft.composing.set(true):draft.resume()}/>}
 </View>;
}
mount(Witness);
