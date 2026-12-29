import {mount,signal,Text,View} from "nsh";
import {createNotesClient,type OpenNote} from "../../plugins/notes/src/client";
import {noteDraft} from "../../plugins/notes/src/draft";
import {createNote} from "../../plugins/notes/src/markdown";
import {HeadingReader} from "../../packages/markdown/src/headings";
import {WriteAttemptError} from "../../sdk/plugin/sync.js";

function Witness(){
 const result=signal("");
 let finish!:()=>void,entered!:()=>void,blocked=false;
 const hold=new Promise<void>(resolve=>finish=resolve);
 const visible=new Promise<void>(resolve=>entered=resolve);
 const name=(index:number)=>"01000000-0000-7000-8000-"+String(index).padStart(12,"0");
 const record=(id:string,body:string):OpenNote=>{
  const note=createNote(id,"Harbor","2026-01-01T00:00:00.000Z",body);
  return {file:{fileId:id,revision:1},note,baseline:note};
 };
 const original=record(name(1),"全文"),partial=record(name(2),"前缀");
 const api=createNotesClient(async()=>{throw Error("unexpected operation");});
 api.read=async(id,_revision,_signal,progress)=>{
  if(id===name(1))return original;
  if(id===name(2)){
   progress?.(8192,90000,partial);entered();await hold;return partial;
  }
  if(id===name(4))return {...record(id,"前缀"),file:{fileId:id,revision:2},window:{start:8192,end:8198,size:32000,unit:8100,index:{prefix:170,marks:[],reader:new HeadingReader()}}};
  throw Error("failed");
 };
 api.suggestTitle=async()=>"New";
 api.writeSource=async(_file,_request,_revision,_source,_version,_baseline,origin)=>{
  blocked=!!origin?.window;
  throw new WriteAttemptError("rejected",Error("full"));
 };
 const draft=noteDraft(api,()=>true,key=>key,true,()=>{});
 async function exercise(){
  await draft.select(name(1));
  const first=draft.select(name(2));
  await visible;
  const locked=draft.reading()&&!draft.edit("x");
  await draft.select(name(3));
  finish();await first;
  const restored=draft.current()===original&&!draft.pending()&&!draft.reading();
  await draft.select(name(4));
  draft.edit("草稿");draft.merge.set(true);
  const copy=draft.current();
  const saved=await draft.create(null,"Copy",copy!);
  result.set([locked,restored,blocked,!saved&&draft.current()===copy&&draft.pending()&&!draft.failedCreation()].join("|"));
 }
 void exercise();
 return <View><Text>{result()}</Text></View>;
}
mount(Witness);
