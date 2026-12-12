import {isReeflatId} from '@reeflat/contracts';
import {mobileHost,saveMobileSyncDifference} from './mobile';
import {nativeInvoke} from './native';

const maximumSize=256*1024*1024;
type Progress=(percent:number)=>void;
export type Difference={id:string;size:number;path:string};

export async function uploadDifference(context:string,file:File,progress:Progress){
 if(!file.size||file.size>maximumSize||!file.name.toLowerCase().endsWith('.zip'))throw Error('invalid_difference');
 let id:string|undefined,offset=0;
 while(offset<file.size){
  const bytes=new Uint8Array(await file.slice(offset,offset+8192).arrayBuffer());
  const chunk=btoa(String.fromCharCode(...bytes));
  const next:{id:string;offset:number}=await nativeInvoke('platform.sync.maintenance.change',{context,action:'upload',id,offset,chunk});
  if(!bytes.length||!isReeflatId(next.id)||id&&next.id!==id||next.offset!==offset+bytes.length)throw Error('invalid_difference');
  id=next.id;
  offset=next.offset;
  progress(Math.floor(offset*100/file.size));
 }
 if(!id)throw Error('invalid_difference');
 return id;
}

export async function saveDifference(context:string,{id,size}:Difference,progress:Progress){
 if(!isReeflatId(id)||!Number.isSafeInteger(size)||size<1||size>maximumSize)throw Error('invalid_difference');
 if(mobileHost)return saveMobileSyncDifference(id);
 const archive=new Uint8Array(size);
 let offset=0;
 while(offset<size){
  const reply=await nativeInvoke<{chunk:string;size:number}>('platform.sync.maintenance.read',{context,id,offset});
  if(reply.size!==size)throw Error('invalid_difference');
  const bytes=Uint8Array.from(atob(reply.chunk),value=>value.charCodeAt(0));
  if(!bytes.length||bytes.length>8192||offset+bytes.length>size)throw Error('invalid_difference');
  archive.set(bytes,offset);
  offset+=bytes.length;
  progress(Math.floor(offset*100/size));
 }
 const link=document.createElement('a');
 link.href=URL.createObjectURL(new Blob([archive],{type:'application/zip'}));
 link.download=id+'.zip';
 try{link.click();}finally{setTimeout(()=>URL.revokeObjectURL(link.href),60000);}
}
