import {newReeflatId,OperationError} from '@reeflat/contracts';
import type {AssistantBridge} from '../../../sdk/plugin/assistant-react';
import type {ConversationDraft} from './conversation-draft';

export type ChatAttachment={id:string;name:string;mime:string;size:number};
export const attachmentCountLimit=3;
export const attachmentByteLimit=128*1024;
const attachmentTextLimit=32*1024;
const attachmentChunkBytes=8*1024;
const attachmentImages=new Set(['image/png','image/jpeg','image/gif']);
const attachmentExtensions:Readonly<Record<string,string>>={
 png:'image/png',jpg:'image/jpeg',jpeg:'image/jpeg',gif:'image/gif',
 md:'text/markdown',markdown:'text/markdown',txt:'text/plain',csv:'text/plain',json:'text/plain',log:'text/plain',
};

export function describeAttachment(file:File):ChatAttachment|undefined{
 const name=file.name.trim(),extension=name.split('.').at(-1)?.toLowerCase()??'';
 const mime=Object.hasOwn(attachmentExtensions,extension)?attachmentExtensions[extension]:undefined;
 if(!mime||name==='.'||name==='..'||/[\\/:]/.test(name)||/\p{Cc}/u.test(name)||
  new TextEncoder().encode(name).byteLength>120||file.size===0||
  file.size>(attachmentImages.has(mime)?attachmentByteLimit:attachmentTextLimit))return;
 return {id:newReeflatId(),name,mime,size:file.size};
}

export function attachmentBytes(attachments:readonly ChatAttachment[]){
 return attachments.reduce((bytes,attachment)=>bytes+attachment.size,0);
}

type UploadProgress={nextOffset:number;draft?:ConversationDraft};

export async function uploadChatAttachment(request:AssistantBridge['request'],draft:ConversationDraft,attachment:ChatAttachment,file:File){
 const confirmsAttachment=(updated:ConversationDraft|undefined):updated is ConversationDraft=>
  updated?.sessionId===draft.sessionId&&updated.revision===draft.revision+1&&
  updated.attachments?.some(item=>item.id===attachment.id&&item.name===attachment.name&&item.mime===attachment.mime&&item.size===attachment.size)===true;
 try{
  for(let offset=0;offset<attachment.size;){
   const contents=new Uint8Array(await file.slice(offset,offset+attachmentChunkBytes).arrayBuffer());
   const expectedOffset=offset+contents.byteLength;
   const progress=await request<UploadProgress>('draft.attach',{
    sessionId:draft.sessionId,revision:draft.revision,attachment,offset,
    contentBase64:btoa(String.fromCharCode(...contents)),
   });
   if(progress.nextOffset!==expectedOffset)throw new OperationError('plugin_outcome_unknown');
   if(expectedOffset===attachment.size){
    if(!confirmsAttachment(progress.draft))throw new OperationError('plugin_outcome_unknown');
    return progress.draft;
   }
   if(progress.draft)throw new OperationError('plugin_outcome_unknown');
   offset=expectedOffset;
  }
 }catch(error){
  if(error instanceof OperationError&&['invalid_argument','body_too_large','forbidden'].includes(error.code))throw error;
  const readback=await request<ConversationDraft>('draft.read',{id:draft.sessionId}).catch(()=>undefined);
  if(confirmsAttachment(readback))return readback;
  throw error;
 }
 throw new OperationError('invalid_argument');
}
