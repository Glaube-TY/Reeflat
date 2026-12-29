import {expect,test,open} from "nsh/test";
import {newReeflatId} from "@reeflat/contracts";
import {createNotesClient} from "../../plugins/notes/src/client";
import {createNote} from "../../plugins/notes/src/markdown";
import {findLiteral,writtenWindow} from "../../plugins/notes/src/document";
import {HeadingReader} from "../../packages/markdown/src/headings";

const encoder=new TextEncoder();
const stamp="2026-01-01T00:00:00.000Z";

test("连续切文新请求失败，恢复完整旧稿，窗口另存失败不以片段重试",async()=>{
 let sequence=5;
 const app=await open("./NoteReadWitness.tsx",{host:{handlers:{
  command:(packet:unknown)=>JSON.stringify({ok:true,id:JSON.parse(String(packet)).id,result:"01000000-0000-7000-8000-"+String(++sequence).padStart(12,"0")})
 }}});
 try{await app.waitFor("text:true|true|true|true");}finally{app.dispose();}
});

function sample(length:number){
 const fileId=newReeflatId(),versionId=newReeflatId(),requestId=newReeflatId(),readTicket=newReeflatId();
 const header="\uFEFF"+createNote(fileId,"Harbor",stamp).source.replace(/\n/g,"\r\n");
 const bytes=new Uint8Array(encoder.encode(header).length+length*3+4096);
 let size=0,units=0;
 const append=(part:string)=>{
  const encoded=encoder.encode(part);
  bytes.set(encoded,size);size+=encoded.length;units+=part.length;
 };
 append(header);units=0;
 append("# 港口\r\n\r\n[海图][海]\n\n~~~\n# invisible\n~~~\n\n");
 append("潮".repeat(2048));
 append("x".repeat(8190-size));
 const match=units;
 append("🌊浪e\u0301\r\n");
 const headings=[0];
 while(units<length-17000){
  headings.push(units);
  append("## "+headings.length+"\n\n"+"潮".repeat(15950)+"\n\n");
 }
 append("潮".repeat(length-units-31));
 append("\n\n[海]: https://example.org\n\n");
 headings.push(units);
 append("# 尾");
 let reads=0,edit:unknown,mismatch=false;
 const client=createNotesClient(async(operation,input)=>{
  const request=input as {offset:number;revision?:number;readTicket?:string;patch?:unknown;totalBytes:number};
  if(operation==="source-begin"){
   edit=request.patch;return {status:"uploading",fileId,requestId,expectedRevision:1,revision:1,ready:true,totalBytes:request.totalBytes,receivedBytes:request.totalBytes};
  }
  if(operation==="source-commit")return {status:"committed",fileId,requestId,revision:2,versionId:newReeflatId()};
  if(operation!=="read-chunk")throw Error(operation);
  if(request.readTicket&&request.readTicket!==readTicket||request.revision&&request.revision!==1)throw Error("unpinned");
  const offset=request.offset,end=Math.min(size,offset+8192);
  const version=mismatch&&reads&&offset===0?newReeflatId():versionId;
  reads++;
  return {fileId,versionId:version,revision:1,fileExtension:"md",mime:"text/markdown",offset,readTicket,size,nextOffset:end<size?end:null,contentBase64:btoa(String.fromCharCode(...bytes.subarray(offset,end)))};
 });
 return {client,fileId,requestId,match,size,units,headings,reads:()=>reads,edit:()=>edit,change:()=>mismatch=true};
}

test("首窗固定父版，前缀不等全文，索引与跨片查找按原文位置对拍",async()=>{
 for(const length of [100000,500000,1000000,3700000]){
  const fixture=sample(length),{fileId,client}=fixture;
  let first=0,shown=0,peak=0;
  const start=Date.now();
  const value=await client.read(fileId,undefined,undefined,(_done,_total,preview)=>{
   if(!preview)return;
   if(!shown){first=Date.now()-start;expect(fixture.reads()).toBe(1);}
   shown++;peak=Math.max(peak,preview.note.source.length);
   expect(preview.note.body.startsWith("# 港口\r\n")).toBe(true);
  });
  const ready=Date.now()-start;
  expect(shown===2&&peak<80000).toBe(true);
  expect(fixture.reads()).toBe(Math.ceil(fixture.size/8192)+1);
  const window=value.window;
  const index=window?.index.reader.headings??value.catalog!.headings();
  expect(index.map(row=>row.from)).toEqual(fixture.headings);
  const signal=new AbortController().signal;
  const found=await findLiteral(client.bodyParts(value,signal),"🌊浪e\u0301",0,signal,()=>{});
  expect(found).toBe(fixture.match);
  const located=Date.now();
  const tail=await client.moveWindow(value,fixture.units-2,signal);
  expect(tail.note.body.endsWith("# 尾")).toBe(true);
  if(window){
   expect(window.index.reader.definitions.has("海")).toBe(true);
   expect(value.note.body.length<150000&&tail.window!.start>0).toBe(true);
   const back=await client.moveWindow(tail,0,signal);
   expect(back.note.body).toBe(value.note.body);
   const changed={...tail,note:{...tail.note,source:tail.note.source+"声",body:tail.note.body+"声"}};
   await client.writeSource(fileId,fixture.requestId,1,changed.note.source,tail.file.versionId,tail.baseline,changed);
   const patch=fixture.edit() as {start:number;end:number;text:string};
   expect([patch.start,patch.end,patch.text]).toEqual([fixture.size,fixture.size,"声"]);
   expect(writtenWindow(changed).size).toBe(window.size+3);
  }else expect(value.note.body.length).toBe(fixture.units);
  console.log(JSON.stringify({units:fixture.units,bytes:fixture.size,prefixMs:first,readyMs:ready,tailAndReturnMs:Date.now()-located,outline:index.length,match:found,window:!!window,peakPrefix:peak,initialUnits:value.note.body.length,readCalls:fixture.reads()}));
 }
},60000);

test("受权前缀后撤权或切文档，未校验正文不得进入可写态",async()=>{
 for(const cancel of [true,false]){
  const file=sample(100000),abort=new AbortController();
  const result=await file.client.read(file.fileId,undefined,abort.signal,()=>cancel?abort.abort():file.change()).then(()=>true,()=>false);
  expect(result).toBe(false);
  if(cancel)expect(file.reads()).toBe(1);
 }
});

test("流式标题跨换行、围栏和单巨段，字面查找可取消并保留重叠边界",async()=>{
 const reader=new HeadingReader();
 reader.push("一\r");reader.push("\n===\r\n~~~\n# 不是标题\n~~");reader.push("~\n"+"海".repeat(70000));
 reader.push("\r\n# "+"风".repeat(90000)+"\n## 尾",true);
 expect(reader.headings.map(item=>item.text.length)).toEqual([1,256,1]);
 const abort=new AbortController();
 async function* parts(){yield "海海";yield "海风";yield "帆";}
 expect(await findLiteral(parts(),"海海风",0,abort.signal,()=>{})).toBe(1);
 expect(await findLiteral(parts(),"帆",0,abort.signal,()=>abort.abort()).then(()=>false,()=>true)).toBe(true);
});
