import {signal,host,cleanup,mount,View,Text} from "nsh";
import {TaskBody} from "../../plugins/tasks/src/Body";
import {createTasksClient} from "../../plugins/tasks/src/client";

function Witness(){
 const stage=signal(""),version=signal(1);
 let saved="A",revision=1,parent=0,uploads="",flush:()=>Promise<boolean>;
 const api=createTasksClient(async(operation,input)=>{
  const request=input as {expectedRevision:number;text:string};
  if(operation==="body-read"){stage.set("read "+revision);return {fileId:"file",revision,text:saved,nextOffset:null};}
  if(operation==="body-begin"){parent=request.expectedRevision;return null;}
  if(operation==="body-state")return {status:"uploading",revision:1,receivedBytes:0,ready:false};
  if(operation==="body-append"){uploads=request.text;return {status:"uploading",revision:2,receivedBytes:uploads.length,ready:true};}
  if(operation==="body-commit"&&parent===revision){
   saved=uploads;revision++;return {status:"committed",fileId:"file",revision};
  }
  throw Error(operation);
 },{allocateId:async()=>"request"});
 cleanup(host.on("external",value=>{saved=String(value);revision++;version.set(revision);}));
 cleanup(host.on("flush",async()=>{const result=await flush();stage.set([result,parent,saved].join("|"));}));
 return <View class="flex-1"><Text>{stage()}</Text><TaskBody id="task" disabled={false} bind={value=>flush=value} dirty={()=>{}}
  ctx={{api,touch:false,compact:false,locale:"zh",locked:false,get version(){return version();},t:key=>key,run:work=>work(),before:async()=>true,inspect:async()=>{}}}/></View>;
}
mount(Witness);
