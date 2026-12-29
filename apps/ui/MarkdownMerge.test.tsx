import {test,expect} from "nsh/test";
import {planTextMerge,resolveTextMerge} from "./markdown/merge";
import {mergeFrames,scanVersions} from "./markdown/merge-stream";
import {reviewEnd} from "./markdown/MergeReview";

const rows=(count:number)=>Array.from({length:count},(_,i)=>"第"+i+"行 海浪🌊\r\n").join("");
async function* frames(body:string,width:number){
 for(let start=0;start<body.length;start+=width)yield body.slice(start,start+width);
 if(!body.length)yield "";
}

test("跨区插入与尾行改写只合并有变化的行，复核跨行符与代理对",()=>{
 const base=rows(18000);
 const left=base.replace("第20行","🌊\r\n第20行"),right=base.replace("第16000行","十六");
 const result=planTextMerge(base,left,right);
 expect(resolveTextMerge(result)===left.replace("第16000行","十六")).toBe(true);
 expect(result.length>1).toBe(true);
 for(const pair of ["🌊","\r\n"]){
  const text="甲".repeat(2047)+pair+"乙";
  expect(reviewEnd(text,0)).toBe(2047);
  expect(reviewEnd(text,2047)).toBe(text.length);
 }
});

test("独立复核多个冲突，未选任何一区都不能提交",()=>{
 const base=rows(12000),local=base.replace("第1行","潮").replace("第11000行","海"),remote=base.replace("第1行","月").replace("第11000行","风");
 const plan=planTextMerge(base,local,remote);
 expect(plan.filter(part=>"local" in part).length).toBe(2);
 expect(resolveTextMerge(plan,["local"])===null).toBe(true);
 expect(resolveTextMerge(plan,["local","remote"])===base.replace("第1行","潮").replace("第11000行","风")).toBe(true);
 const long="文".repeat(90000),unknown=planTextMerge(long,"A"+long,"B"+long);
 expect(resolveTextMerge(unknown)===null).toBe(true);
 expect(resolveTextMerge(unknown,["local"])==="A"+long).toBe(true);
 expect(resolveTextMerge(unknown,["remote"])==="B"+long).toBe(true);
 const repeated=planTextMerge("重复\n重复\n","重复\n","修改\n重复\n");
 expect(resolveTextMerge(repeated)).toBe(null);
 expect(resolveTextMerge(repeated,["local"])).toBe("重复\n");
});

test("候选流按基版偏移拼接、校验差区原文与总长，预算外不伪造基版",async()=>{
 const base=rows(10000),local=base.replace("第12行","潮\n涌"),remote=base.replace("第9104行 海浪🌊\r\n","");
 const plan=await scanVersions(frames(base,707),frames(local,901),frames(remote,509));
 expect(!!plan).toBe(true);
 const changes=plan!.sections.map(({versions:{base,local,remote}})=>resolveTextMerge(planTextMerge(base,local,remote))!);
 const expected=local.replace("第9104行 海浪🌊\r\n","");
 let at=0;
 for await(const text of mergeFrames(frames(base,5),plan!,changes)){
  if(expected.slice(at,at+text.length)!==text)throw Error("different merge at "+at);
  at+=text.length;
 }
 expect(at).toBe(expected.length);
 async function refused(body:string){
  try{for await(const _ of mergeFrames(frames(body,1000),plan!,changes)){}}
  catch{return true;}
  return false;
 }
 expect(await refused(base+"尾")).toBe(true);
 expect(await refused(base.replace("第12行","第34行"))).toBe(true);
 const huge="🌊".repeat(50000);
 expect(await scanVersions(frames(huge,4000),frames(huge+"左",5000),frames(huge+"右",6000))).toBe(null);
});

test("超过十兆的不同步长流只保留差区，结果逐段回读",async()=>{
 const pages=192,body="岸".repeat(1170);
 const content=(i:number,side:"base"|"local"|"remote"|"merged")=>
  Array.from({length:16},(_,row)=>body+i+"-"+row+((row===3&&i===4&&(side==="local"||side==="merged"))?"甲":"")+((row===7&&i===pages-1&&(side==="remote"||side==="merged"))?"乙":"")+"\n").join("");
 async function* source(side:"base"|"local"|"remote"){
  for(let page=0;page<pages;page++)yield content(page,side);
 }
 const plan=await scanVersions(source("base"),source("local"),source("remote"));
 expect(!!plan).toBe(true);
 const edits=plan!.sections.map(({versions:{base,local,remote}})=>resolveTextMerge(planTextMerge(base,local,remote))!);
 expect(plan!.length*3>10*1024*1024).toBe(true);
 expect(edits.length).toBe(2);
 let page=0,tail="";
 for await(const text of mergeFrames(source("base"),plan!,edits)){
  tail+=text;
  while(page<pages&&tail.length>=content(page,"merged").length){
   const expected=content(page++,"merged");
   if(!tail.startsWith(expected))throw Error("different block "+page);
   tail=tail.slice(expected.length);
  }
 }
 expect(page).toBe(pages);
 expect(tail).toBe("");
});
