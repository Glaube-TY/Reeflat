import {createAssetClient} from "../../sdk/plugin/assets-client";
import {taskOffset} from "./markdown/tasks";
import {validParents} from "../../plugins/notes/src/Actions";
import {createNote,parseNote} from "../../plugins/notes/src/markdown";
import {newReeflatId} from "../../packages/contracts/src/index";
import {imageCache} from "../../plugins/notes/src/Resources";
import {expect,open,test} from "nsh/test";
import {OperationError} from "../../packages/contracts/src/index";
import {createNotesClient,isKnownRejection} from "../../plugins/notes/src/client";
import {connectView,type Surface} from "./view-host";

test("资源选择器查看与插入使用独立触控目标",async()=>{
 const app=await open("./NoteEditorWitness.tsx",{width:360,height:620,platform:"android",host:{params:{library:true},handlers:{}}});
 try{
  await app.press("label:Images and attachments");await app.waitFor("label:Insert");
  const view=app.layout("label:View")!,insert=app.layout("label:Insert")!;
  expect(view.x+view.width<insert.x&&view.height>=48&&insert.height>=48).toBe(true);
  await app.press("label:View");await app.waitFor("label:Save as");
  expect(app.texts().includes("inserted")).toBe(false);
  await app.press("label:×");await app.press("label:Images and attachments");await app.waitFor("label:Insert");
  await app.press("label:Insert");await app.waitFor("text:inserted");
 }finally{app.dispose();}
});

test("宿主附件在资源库保留原始长度并按授权导出",async()=>{
 const length="4294967297",selection={ticket:"grant",name:"table.csv",size:length,hash:"a".repeat(64)};
 const calls:string[]=[];
 const assets=createAssetClient(async<T,>(operation:string,input:unknown)=>{
  calls.push(operation);
  const item={assetId:"issued",hash:selection.hash,size:length,status:"ready"};
  if(operation==="asset-begin"){
   expect((input as {length:string}).length).toBe(length);
   return {status:"reused",asset:item} as T;
  }
  if(operation==="asset-list")return {items:[item],nextCursor:null} as T;
  return {fileId:"issued",ticket:"export",revision:1} as T;
 });
 await assets.importAsset(selection);
 const [file]=(await assets.assetList()).items;
 expect(file.size).toBe(length);
 expect((await assets.exportAsset(file.assetId)).ticket).toBe("export");
 expect(calls.join(",")).toBe("asset-begin,asset-list,asset-read");
});

test("大文件粘贴只读取分片，宿主收据核对后再发布",async()=>{
 let calls=0,received=0,operations=0;
 const size=2*1024*1024+23;
 const asset=createAssetClient(async<T,>(operation:string,input:unknown)=>{
  operations++;
  expect(operation).toBe("asset-begin");
  expect((input as {ticket:string}).ticket).toBe("complete");
  return {status:"reused",asset:{hash:"verified",size:String(size)}} as T;
 },{allocateId:async()=>newReeflatId(),paste:async(bytes,part)=>{
  expect(part.upload).toBe(calls?String(calls):"");
  expect(part.offset).toBe(String(received));
  expect(part.size).toBe(String(size));
  expect(bytes.length<=524288).toBe(true);
  calls++;received+=bytes.length;
  if(received<size)return {upload:String(calls),offset:String(received)};
  expect(bytes[bytes.length-1]).toBe(29);
  return {ticket:"complete",hash:"verified",size:String(size)};
 }});
 const source=new Uint8Array(size);
 source[size-1]=29;
 const selected=new File([source],"notes.csv");
 const result=await asset.importAsset(selected);
 expect(result.size).toBe(String(size));
 expect(calls).toBe(5);
 expect(operations).toBe(1);
});

test("附件复用前核对本地字节摘要",async()=>{
 const expected="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
 const assets=createAssetClient(async<T,>(operation:string,input:unknown)=>{
  expect(operation).toBe("asset-begin");
  expect((input as {hash:string}).hash).toBe(expected);
  return {status:"reused",asset:{hash:expected,size:"3"}} as T;
 },{allocateId:async()=>newReeflatId(),paste:async bytes=>{
  expect(new TextDecoder().decode(bytes)).toBe("abc");
  return {ticket:"paste",hash:expected,size:"3"};
 }});
 const file={name:"sheet.csv",size:3,arrayBuffer:async()=>new Uint8Array([97,98,99]).buffer} as File;
 expect((await assets.importAsset(file)).hash).toBe(expected);
});

test("新建文档保留标题、标签与正文",()=>{
 const id=newReeflatId(),initial=createNote(id,"文档",new Date().toISOString(),"正文",["阅读"],null);
 expect(parseNote(initial.source,id).body).toBe("正文");
 expect(initial.fields.tags).toEqual(["阅读"]);
});

test("移动排除自身、后代、断链、循环及冲突分支",()=>{
 const row=(fileId:string,parentId:string|null=null,conflicted=false)=>({fileId,parentId,conflicted,revision:1,title:fileId,tags:[],icon:null,updated:""});
 const rows=[row("root"),row("normal","root"),row("self","root"),row("child","self"),row("lost","absent"),row("loop","loop"),row("bad",null,true),row("blocked","bad")];
 expect(validParents(rows,"self").map(note=>note.fileId)).toEqual(["root","normal"]);
});

test("预览待办按渲染顺序定位嵌套、中文重复行、脚注，跳过代码围栏",()=>{
 const source=["围栏[^1]","~~~","- [ ] 重复","~~~","","- [ ] 重复","  - [x] 嵌套","- [ ] 重复","","[^1]:","    - [ ] 注释"].join("\n");
 const positions=[...source.matchAll(/\[[ x]\]/g)].map(match=>match.index+1);
 expect(taskOffset(source,0,true)).toBe(positions[1]);
 expect(taskOffset(source,1,false)).toBe(positions[2]);
 expect(taskOffset(source,2,true)).toBe(positions[3]);
 expect(taskOffset(source,3,true)).toBe(positions[4]);
 expect(taskOffset(source,1,true)).toBe(undefined);
 expect(taskOffset(source,4,true)).toBe(undefined);
});

test("图片按修订先进先出，失败和换文档不复用",async()=>{
 const calls:string[]=[];
 const images=imageCache({readAsset:async(id,revision=1)=>{
  calls.push(id+revision);
  if(id==="bad")throw Error("missing");
  return {mime:"image/png",bytes:new Uint8Array([1]),revision};
 }});
 for(const key of "abcdefghaiab")await images.get(key,1);
 expect(calls.join("")).toBe("a1b1c1d1e1f1g1h1i1a1b1");
 await images.get("b",2);images.clear();await images.get("b",2);
 for(let index=0;index<2;index++)await images.get("bad",1).catch(()=>{});
 expect(calls.slice(-4)).toEqual(["b2","b2","bad1","bad1"]);
});

test("笔记客户端保留业务失败和写结果不明的区别",async()=>{
 const error=new OperationError("conflict",{revision:2});
 const client=createNotesClient(async()=>{throw error;});
 let cause:unknown;
 try{await client.favoriteState("x");}catch(reason){cause=reason;}
 expect(cause===error).toBe(true);
 expect(isKnownRejection(cause)).toBe(true);
 expect(isKnownRejection(new Error("conflict"))).toBe(false);
 expect(isKnownRejection(new OperationError("not_found"))).toBe(true);
 expect(isKnownRejection(new OperationError("plugin_outcome_unknown"))).toBe(false);
});

test("仅移动卡片的显式交互携带当前代次，拒绝后不重发",async()=>{
 for(const mount of ["desktop","mobilePrimary","mobileBento"] as const){
  const surface:Surface={moduleKey:"notes",viewKey:"recent",mount,surfaceId:"a",sessionId:"s",generation:8,contentRevision:1,readOnly:false,trustedBuiltin:true};
  const calls:string[]=[];
  const session=connectView(surface,"zh",0,async()=>surface,()=>{},async<T,>(key:string,input?:object)=>{
   if(key.endsWith("describe"))return surface as T;
   calls.push(key+":"+("generation" in input! ? String(input.generation):"none"));
   throw new OperationError("forbidden");
  });
  await session.operation("recent-preferences").catch(()=>{});
  await session.operation("set-recent-preferences",{},true).catch(()=>{});
  expect(calls).toEqual(["platform.views.invoke:none",mount==="mobileBento"?"platform.views.interact:8":"platform.views.invoke:none"]);
  session.close();
 }
});

test("跨 UTF-8 边界分片写入可超过一千零二十四帧",async()=>{
 const fileId=newReeflatId(),requestId=newReeflatId(),limit=8388609;
 const raw=createNote(fileId,"文档",new Date().toISOString(),"",["标签"],null).source;
 const source=raw+"a".repeat(8191-new TextEncoder().encode(raw).length)+"🌊"+"b".repeat(limit-8195),received=new Uint8Array(limit);
 let offset=0,revision=0;
 const client=createNotesClient(async(operation,input)=>{
  const part=input as {revision:number;offset:number;contentBase64:string};
  if(operation==="workspace")return {items:[],totalCount:0,nextCursor:null};
  if(operation==="check-title")return {error:null};
  if(operation==="publish")return {status:"ready",fileId,revision:1};
  if(operation==="source-commit")return {status:"committed",fileId,requestId,revision:1,versionId:newReeflatId()};
  if(operation==="source-append"){
   const bytes=Uint8Array.from(atob(part.contentBase64),char=>char.charCodeAt(0));
   if(part.offset!==offset||part.revision!==revision||!bytes.length||bytes.length>8192)throw Error("slice");
   new TextDecoder("utf-8",{fatal:true}).decode(bytes);
   received.set(bytes,offset);offset+=bytes.length;revision++;
   if(revision%16===0)await new Promise(resolve=>setTimeout(resolve,0));
  }else if(operation!=="source-begin")throw Error(operation);
  return {status:"uploading",fileId,requestId,revision,expectedRevision:0,totalBytes:limit,receivedBytes:offset,ready:offset===limit};
 });
 expect((await client.writeSource(fileId,requestId,0,source)).status).toBe("committed");
 expect(revision>1024).toBe(true);expect(new TextDecoder().decode(received)===source).toBe(true);
},60000);

test("原生导入只提交暂存身份，回读跨帧保持授权与外部原文",async()=>{
 const fileId=newReeflatId(),requestId=newReeflatId(),versionId=newReeflatId(),readTicket=newReeflatId(),contentHash="a".repeat(64);
 const body="\ufeff---\r\nid: "+newReeflatId()+"\r\n---\r\n"+"🌊".repeat(1100)+"\r\n";
 const source=createNote(fileId,"Voyage",new Date().toISOString(),body).source;
 const bytes=new TextEncoder().encode(source),operations:string[]=[];
 const client=createNotesClient(async(operation,input)=>{
  operations.push(operation);
  if(operation==="source-commit"){
   expect(input).toEqual({requestId,revision:7});
   return {status:"committed",fileId,requestId,revision:1,versionId,size:bytes.length,contentHash};
  }
  if(operation==="publish")return {status:"ready",fileId,revision:1};
  if(operation!=="read-chunk")throw Error(operation);
  const part=input as {offset:number;readTicket?:string};
  if(part.offset&&part.readTicket!==readTicket)throw Error("ticket");
  const end=Math.min(bytes.length,part.offset+3);
  return {fileId,revision:1,versionId,fileExtension:"md",mime:"text/markdown",size:String(bytes.length),readTicket,contentHash,
   offset:String(part.offset),nextOffset:end===bytes.length?null:String(end),contentBase64:btoa(String.fromCharCode(...bytes.subarray(part.offset,end)))};
 });
 await client.importDocument({title:"Voyage",fileId,requestId,revision:7,totalBytes:String(bytes.length),contentHash});
 expect(operations.join(",")).toBe("source-commit,publish");
 expect((await client.read(fileId)).note.body).toBe(body);
 expect(operations.length>1026).toBe(true);
},30000);
