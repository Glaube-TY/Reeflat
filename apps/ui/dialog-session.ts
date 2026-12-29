import type {MarkdownEditorOptions,MarkdownEditorProfile} from './editor-options';
export type DialogCall=(action:string,input?:Record<string,unknown>)=>Promise<{ok:boolean;result?:unknown;code?:string}>;
export type Names={en:string;zh:string};
export interface DialogReminder {enabledBy:string;provider:string;notificationId:string;registered:boolean}
export interface Prompt {kind:'alert'|'confirm'|'form'|'editor'|'markdown';title:Names;message?:Names;documentTitle?:string;editorProfile?:MarkdownEditorProfile;editorOptions?:MarkdownEditorOptions;fields?:{key:string;kind:string;label:Names;initial?:string|boolean;reminder?:DialogReminder;editorProfile?:MarkdownEditorProfile;editorOptions?:MarkdownEditorOptions;choices?:{key:string;label:Names}[]}[]}
export interface Metadata {requestId:string;revision:number;phase:string;prompt:Prompt;readOnly:boolean;textBytes:number;textEncoding?:"utf16le";valuesBytes:number;completed:boolean;code?:string}
export type Inputs={text:string;values:Record<string,string|boolean>};
const encode=(value:unknown)=>{const bytes=new TextEncoder().encode(JSON.stringify(value));let text='';for(const byte of bytes)text+=String.fromCharCode(byte);return btoa(text);};
export class DialogError extends Error {constructor(public code:string){super(code);}}
export class DialogSession {
 revision:number;
 saved:Inputs;
 constructor(private call:DialogCall,public metadata:Metadata,input:Inputs){this.revision=metadata.revision;this.saved=input;}
 static async invoke(call:DialogCall,action:string,input:Record<string,unknown>={}){
  const reply=await call(action,input);if(!reply.ok)throw new DialogError(reply.code??'unknown');return reply.result;
 }
 static async open(call:DialogCall){
  const metadata=await this.invoke(call,'read') as Metadata;
  if(metadata.completed)throw new DialogError(metadata.code||'conflict');
  async function read(part:'text'|'values',length:number){
   if(!length)return part==='text'?'':{};
   if(!Number.isSafeInteger(length)||length<0||part==="values"&&length>65536)throw new DialogError('invalid_response');
   const fields=part==="values"?new Uint8Array(length):null;
   if(!fields&&(metadata.textEncoding!=="utf16le"||length%2))throw new DialogError("invalid_response");
   const pieces:string[]=[];
   let offset=0;
   while(offset<length){
    const reply=await DialogSession.invoke(call,'read',{part,offset,revision:metadata.revision}) as {offset:number;totalBytes:number;contentBase64:string};
    const chunk=Uint8Array.from(atob(reply.contentBase64),letter=>letter.charCodeAt(0));
    if(reply.offset!==offset||reply.totalBytes!==length||!chunk.length||chunk.length>49152||offset+chunk.length>length)throw new DialogError('invalid_response');
    if(fields)fields.set(chunk,offset);
    else{
     if(chunk.length%2)throw new DialogError("invalid_response");
     const units=new Uint16Array(chunk.buffer);
     for(let i=0;i<units.length;i+=4096)pieces.push(String.fromCharCode(...units.subarray(i,i+4096)));
    }
    offset+=chunk.length;
   }
   return fields?JSON.parse(new TextDecoder("utf-8",{fatal:true}).decode(fields)):pieces.join("");
  }
  const text=await read('text',metadata.textBytes),values=await read('values',metadata.valuesBytes);
  return new DialogSession(call,metadata,{text,values});
 }
 async save(input:Inputs){
  if(this.metadata.readOnly)return;
  const edit=async(input:Record<string,unknown>)=>{const reply=await DialogSession.invoke(this.call,'edit',{revision:this.revision,...input}) as {revision:number};this.revision=reply.revision;};
  if(this.metadata.prompt.kind==='editor'){
   const before=this.saved.text,after=input.text;
   let start=0,end=before.length,tail=after.length;
   while(start<end&&start<tail&&before.charCodeAt(start)===after.charCodeAt(start))start++;
   while(end>start&&tail>start&&before.charCodeAt(end-1)===after.charCodeAt(tail-1)){end--;tail--;}
   const title=input.values.title,titleChanged=title!==this.saved.values.title;
   if(end!==start||tail!==start||titleChanged){
    let offset=start,first=true;
    do{
     const insert=after.slice(offset,Math.min(offset+8192,tail));
     await edit({start:offset,end:first?end:offset,insertBase64:encode(insert),...(first&&titleChanged?{titleBase64:encode(title)}:{})});
     const previous=this.saved.text;
     this.saved={text:previous.slice(0,offset)+insert+previous.slice(first?end:offset),values:first&&titleChanged?{...this.saved.values,title}:this.saved.values};
     offset+=insert.length;first=false;
    }while(offset<tail);
   }
  }else if(this.metadata.prompt.kind==='form'&&JSON.stringify(input.values)!==JSON.stringify(this.saved.values)){
   await edit({valuesBase64:encode(input.values)});
  }
  this.saved=input;
 }
 submit(confirmed:boolean){return DialogSession.invoke(this.call,'submit',{revision:this.revision,confirmed});}
 async status(){
  try{return await DialogSession.invoke(this.call,'read') as Metadata;}
  catch(reason){
   if(!(reason instanceof DialogError)&&(reason==="Busy"||reason instanceof Error&&reason.message==="Busy"))return;
   throw reason;
  }
 }
 ack(){return DialogSession.invoke(this.call,'ack');}
}
