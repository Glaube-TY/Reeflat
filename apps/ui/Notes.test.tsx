import {createAssetClient} from "../../sdk/plugin/assets-client";
import {taskOffset} from "./markdown/tasks";
import {validParents} from "../../plugins/notes/src/Actions";
import {createNote,parseNote} from "../../plugins/notes/src/markdown";
import {newReeflatId} from "../../packages/contracts/src/index";
import {imageCache} from "../../plugins/notes/src/Resources";
import {expect,test} from "nsh/test";
import {OperationError} from "../../packages/contracts/src/index";
import {createNotesClient,isKnownRejection} from "../../plugins/notes/src/client";
import {connectView,type Surface} from "./view-host";

test("附件复用前核对本地字节摘要",async()=>{
 const expected="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
 const assets=createAssetClient(async<T,>(operation:string,input:unknown)=>{
  expect(operation).toBe("asset-begin");
  expect((input as {hash:string}).hash).toBe(expected);
  return {status:"reused",asset:{hash:expected}} as T;
 });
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
