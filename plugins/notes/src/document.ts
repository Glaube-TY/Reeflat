import {OperationError,type FileMetadata} from "@reeflat/contracts";
import {streamedDirectory} from "../../../apps/ui/markdown/structure";
import {HeadingReader} from "../../../packages/markdown/src/headings.ts";
import {frameOffset,textBytes} from "../../../apps/ui/text-frames";
import {parseNotePrefix,type Note} from "./markdown";
import type {OpenNote} from "./client";

const pageBytes=64*1024;
const residentBytes=8*1024*1024;
export type Frame=FileMetadata&{offset:number;contentBase64:string;nextOffset:number|null;readTicket?:string};
type ReadFrame=(offset:number,revision?:number,ticket?:string)=>Promise<Frame>;
type Mark={byte:number;unit:number};
export type PageIndex={prefix:number;marks:Mark[];reader:HeadingReader;points?:number;stale?:boolean};
export type NoteWindow={start:number;end:number;size:number;unit:number;index:PageIndex};
export type ReadProgress=(bytes:number,size:number,preview?:OpenNote)=>void;
const invalid=():never=>{throw new OperationError("capability_unavailable");};

function frame(part:Frame,pin:Frame,offset:number){
 const size=frameOffset(part.size);
 if(part.fileId!==pin.fileId||!Number.isSafeInteger(part.revision)||part.revision<1||part.revision!==pin.revision||
  part.versionId!==pin.versionId||part.contentHash!==pin.contentHash||part.size!==pin.size||frameOffset(part.offset)!==offset||
  part.fileExtension!=="md"||part.mime!=="text/markdown"||part.deleted||typeof part.contentBase64!=="string"||part.contentBase64.length>10924)invalid();
 const binary=atob(part.contentBase64),bytes=new Uint8Array(binary.length);
 for(let i=0;i<binary.length;i++)bytes[i]=binary.charCodeAt(i);
 const next=offset+bytes.length;
 if(!bytes.length||bytes.length>8192||next>size||(next===size?part.nextOffset!==null:part.nextOffset===null||frameOffset(part.nextOffset)!==next))invalid();
 return bytes;
}

export function withBody(header:Note,body:string):Note{
 return Object.freeze({...header,body,source:header.source.slice(0,header.bodyStart)+body});
}

function safeBreak(text:string){
 const line=text.lastIndexOf("\n",text.length-2);
 if(line>=text.length/2)return line+1;
 let at=text.length;
 do{
  at--;
  if(at&&/[\uDC00-\uDFFF]/.test(text[at]))at--;
 }while(at>0&&(/^[\p{M}\u200d\uFE0F\u{1f3fb}-\u{1f3ff}]/u.test(text.slice(at,at+2))||/[\u200d\r]/.test(text[at-1])));
 return at||text.length;
}

export async function readDocument(fileId:string,revision:number|undefined,fetch:ReadFrame,signal?:AbortSignal,progress?:ReadProgress,count?:()=>boolean):Promise<OpenNote>{
 const decoder=new TextDecoder("utf-8",{fatal:true,ignoreBOM:true});
 let first:Frame|undefined,offset=0,header:Note|undefined,pending="",head="",shown=0,last=0,units=0,bytes=0;
 const index:PageIndex={prefix:0,marks:[{byte:0,unit:0}],reader:new HeadingReader(),points:0};
 const pieces:string[]=[];
 const encoder=new TextEncoder();
 let turn=Date.now(),yieldAt=0;
 let build:ReturnType<typeof streamedDirectory>|undefined;
 for(;;){
  signal?.throwIfAborted();
  const part=await fetch(offset,revision,first?.readTicket);
  signal?.throwIfAborted();
  first??=part;
  revision??=part.revision;
  if(part.fileId!==fileId||part.revision!==revision)invalid();
  const chunk=frame(part,first,offset),size=frameOffset(first.size),done=part.nextOffset===null;
  offset+=chunk.length;
  const windowed=size>residentBytes;
  const decoded=decoder.decode(chunk,{stream:!done});
  if(decoded.includes("\0"))invalid();
  let body=decoded;
  if(!header){
   pending+=decoded;
   if(!done&&!pending.includes("\n")){if(pending.length>pageBytes)invalid();continue;}
   const prefix=parseNotePrefix(pending,done);
   if(!prefix)continue;
   if(prefix.fields.id!==fileId)invalid();
   header=withBody(prefix,"");index.prefix=textBytes(header.source);
   body=pending.slice(header.bodyStart);pending="";
  }
  if(windowed)index.reader.push(body,done);
  if(!windowed&&progress&&!done&&!build)build=streamedDirectory();
  const catalog=build?.(body,done);
  if(count&&!count())index.points=undefined;
  else if(index.points!==undefined)index.points+=body.replace(/[\uD800-\uDBFF](?=[\uDC00-\uDFFF])/g,"").length;
  if(!windowed&&!build)pieces.push(body);
  if(windowed||progress&&shown<2)pending+=body;
  if(!done&&progress&&shown<2&&pending.length>1&&(shown===0||offset>=pageBytes)){
   const preview=withBody(header,pending.slice(0,safeBreak(pending)));
   if(preview.body.trim()){
    progress(offset,size,{file:first,note:preview});
    shown++;last=offset;
   }
  }else if(!done&&progress&&offset-last>=pageBytes){progress(offset,size);last=offset;}
  if(windowed&&(done||offset-index.prefix-bytes>=pageBytes)){
   const split=done?pending.length:safeBreak(pending);
   const page=pending.slice(0,split);
   bytes+=encoder.encode(page).length;units+=split;
   if(index.marks.length<=2)head+=page;
   if(bytes>index.marks[index.marks.length-1].byte)index.marks.push({byte:bytes,unit:units});
   pending=pending.slice(split);
  }
  if(!done){
   if(offset===last&&shown===1||Date.now()-turn>=10&&offset-yieldAt>=pageBytes){
    await new Promise<void>(resolve=>setTimeout(resolve,0));turn=Date.now();yieldAt=offset;
   }
   continue;
  }
  if(progress&&offset>chunk.length){
   const check=await fetch(0);
   signal?.throwIfAborted();
   frame(check,first,0);
  }
  const note=withBody(header,windowed?head:catalog?.source??pieces.join(""));
  if(!windowed)return {file:first,note,baseline:note,catalog,points:index.points};
  if(bytes+index.prefix!==size)invalid();
  return {file:first,note,baseline:note,window:{index,start:0,end:textBytes(head),size:bytes,unit:0}};
 }
}

export async function* readSpan(first:Frame,fetch:ReadFrame,start:number,end:number,signal?:AbortSignal){
 if(start<0||end<start||end>frameOffset(first.size))invalid();
 const decoder=new TextDecoder("utf-8",{fatal:true,ignoreBOM:true});
 let ticket:string|undefined,turn=Date.now(),yieldAt=start;
 while(start<end){
  signal?.throwIfAborted();
  const part=await fetch(start,first.revision,ticket);
  signal?.throwIfAborted();
  const bytes=frame(part,first,start).subarray(0,end-start);
  ticket??=part.readTicket;
  start+=bytes.length;
  yield decoder.decode(bytes,{stream:start<end});
  if(start<end&&start-yieldAt>=pageBytes&&Date.now()-turn>=10){
   await new Promise<void>(resolve=>setTimeout(resolve,0));turn=Date.now();yieldAt=start;
  }
 }
}

export function writtenWindow(value:OpenNote){
 const {start,end,size,index,unit}=value.window!,{body}=value.note;
 const shift=textBytes(body)-(end-start),unitChange=body.length-value.baseline!.body.length;
 const marks=index.marks.filter(mark=>mark.byte<=start);
 for(let i=0,byte=start;i<body.length;){
  const piece=body.slice(i,i+16384);
  const length=i+piece.length===body.length?piece.length:safeBreak(piece);
  byte+=textBytes(piece.slice(0,length));i+=length;
  marks.push({byte,unit:unit+i});
 }
 for(const mark of index.marks)if(mark.byte>end)marks.push({byte:mark.byte+shift,unit:mark.unit+unitChange});
 return {start,end:end+shift,size:size+shift,unit,index:{marks,prefix:textBytes(value.note.source.slice(0,value.note.bodyStart)),stale:true,reader:index.reader}};
}

export function pageBounds(window:NoteWindow,offset:number){
 const marks=window.index.marks;
 let low=0,high=marks.length-1;
 while(low+1<high){
  const mid=Math.floor((low+high)/2);
  if(marks[mid].unit<=offset)low=mid;else high=mid;
 }
 const start=marks[Math.max(0,low-1)],end=marks[Math.min(marks.length-1,low+2)];
 return {...window,start:start.byte,end:end.byte,unit:start.unit};
}

export async function findLiteral(parts:AsyncIterable<string>,query:string,from:number,signal:AbortSignal,progress:(units:number)=>void){
 if(!query)return;
 const fallback=new Uint32Array(query.length);
 for(let i=1,k=0;i<query.length;i++){
  while(k&&query[k]!==query[i])k=fallback[k-1];
  if(query[k]===query[i])k++;
  fallback[i]=k;
 }
 let offset=0,matched=0,first:number|undefined;
 for await(const text of parts){
  signal.throwIfAborted();
  for(let i=0;i<text.length;i++){
   while(matched&&text[i]!==query[matched])matched=fallback[matched-1];
   if(text[i]===query[matched])matched++;
   if(matched===query.length){
    const at=offset+i-query.length+1;
    if(at>=from)return at;
    first??=at;
    matched=fallback[matched-1];
   }
  }
  offset+=text.length;progress(offset);
 }
 signal.throwIfAborted();
 return first;
}
