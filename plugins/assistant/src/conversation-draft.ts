import {useEffect,useRef,useState} from 'react';
import type {AssistantBridge,AssistantReference} from '../../../sdk/plugin/assistant-react';
import type {ModelSelection} from './types';
import type {ChatAttachment} from './chat-attachments';

export type ConversationDraft={sessionId:string;revision:number;text:string;references:AssistantReference[];selection?:ModelSelection;attachments?:ChatAttachment[]};
type DraftEntry={value:ConversationDraft;saved:ConversationDraft;flight?:Promise<ConversationDraft|undefined>;failed:boolean;conflict?:ConversationDraft};

export function useConversationDraft(request:AssistantBridge['request']|undefined,registerGuard:AssistantBridge['registerDraftGuard']){
 const entries=useRef(new Map<string,DraftEntry>()),current=useRef<string|undefined>(undefined);
 const [value,setValue]=useState<ConversationDraft>(),[failed,setFailed]=useState(false),[conflict,setConflict]=useState(false);

 function publish(entry:DraftEntry){
  if(current.current!==entry.value.sessionId)return;
  setValue(entry.value);setFailed(entry.failed);setConflict(!!entry.conflict);
 }

 function restore(saved:ConversationDraft){
  let entry=entries.current.get(saved.sessionId);
  if(!entry||entry.value===entry.saved){
   entry={value:saved,saved,failed:false};
   entries.current.set(saved.sessionId,entry);
  }
  current.current=saved.sessionId;
  publish(entry);
 }

 async function flush(id=current.current){
  if(!request||id===undefined)return undefined;
  const entry=entries.current.get(id);
  if(!entry||entry.failed)return undefined;
  if(entry.flight)return entry.flight;
  if(entry.value===entry.saved)return entry.saved;
  entry.flight=(async()=>{
   while(entry.value!==entry.saved){
    const candidate=entry.value;
    try{
     const saved=await request<ConversationDraft>('draft.save',{...candidate,revision:entry.saved.revision});
     entry.saved=saved;
     if(entry.value===candidate)entry.value=saved;
     publish(entry);
    }catch{
     entry.failed=true;publish(entry);return undefined;
    }
   }
   return entry.saved;
  })();
  try{return await entry.flight;}finally{entry.flight=undefined;}
 }

 function change(patch:Partial<Pick<ConversationDraft,'text'|'references'|'selection'|'attachments'>>){
  const entry=current.current===undefined?undefined:entries.current.get(current.current);
  if(!entry)return;
  entry.value={...entry.value,...patch};publish(entry);
  void flush();
 }

 async function attach(upload:(saved:ConversationDraft)=>Promise<ConversationDraft>){
  const id=current.current;
  if(id===undefined)return false;
  const saved=await flush(id),entry=entries.current.get(id);
  if(!saved||!entry||entry.saved!==saved||entry.flight)return false;
  let failure:unknown;
  entry.flight=(async()=>{
   try{
    const updated=await upload(saved);
    entry.value=entry.value===saved?updated:{...entry.value,revision:updated.revision,attachments:updated.attachments};
    entry.saved=updated;
    publish(entry);
    return updated;
   }catch(error){
    failure=error;
    return undefined;
   }
  })();
  try{
   const updated=await entry.flight;
   if(failure)throw failure;
   return !!updated;
  }finally{
   entry.flight=undefined;
   if(entry.value!==entry.saved)void flush(id);
  }
 }

 function consumed(sent:ConversationDraft){
  const saved:ConversationDraft={sessionId:sent.sessionId,revision:sent.revision+1,text:'',references:[]};
  const entry={value:saved,saved,failed:false};
  entries.current.set(sent.sessionId,entry);publish(entry);
 }

 async function check(){
  const id=current.current,entry=id===undefined?undefined:entries.current.get(id);
  if(!request||id===undefined||!entry?.failed)return;
  try{
   const persisted=await request<ConversationDraft>('draft.read',{id});
   if(persisted.revision!==entry.saved.revision&&JSON.stringify({...persisted,revision:0})!==JSON.stringify({...entry.value,revision:0})){
    entry.conflict=persisted;publish(entry);return;
   }
   entry.conflict=undefined;entry.saved=persisted;entry.failed=false;
   publish(entry);
   await flush(id);
  }catch{}
 }

 useEffect(()=>registerGuard?.(async()=>{
  for(const [id,entry] of entries.current){
   if(entry.flight&&!await entry.flight)return false;
   if(entry.value!==entry.saved&&!await flush(id))return false;
  }
  return true;
 }),[registerGuard,request]);

 function saveThisDraft(){
  const entry=current.current===undefined?undefined:entries.current.get(current.current);
  if(!entry?.conflict)return;
  entry.saved=entry.conflict;entry.conflict=undefined;entry.failed=false;publish(entry);
  void flush();
 }

 function forget(id:string){entries.current.delete(id);}

 return {value,failed,conflict,restore,flush,change,attach,consumed,check,saveThisDraft,forget};
}
