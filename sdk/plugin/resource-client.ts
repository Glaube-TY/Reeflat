import type {Invoke} from '@reeflat/contracts';
export interface ResourceItem{id:string;title:string;revision?:number;uri?:string;kind:'file'|'directory'|'system'|'link'|'application'|'local'}
export const resourceObject=(value:unknown):value is Record<string,unknown>=>!!value&&typeof value==='object'&&!Array.isArray(value);
export async function resourceRead(invoke:Invoke,operation:string,input:Record<string,unknown>={},signal?:AbortSignal):Promise<unknown>{for(let attempt=0;;attempt++){signal?.throwIfAborted();try{const value=await invoke(operation,input);signal?.throwIfAborted();return value;}catch(error){signal?.throwIfAborted();if(attempt>=2||!resourceObject(error)||error.code!=='execution_limit')throw error;await new Promise(resolve=>setTimeout(resolve,150));}}}
export type ResourceOrder={sort:"name"|"type"|"default";descending:boolean;query?:string};
export type SnapshotPage={bound:boolean;state?:string|null;displayName:string|null;nextCursor:string|null;previousCursor?:string|null;progressCursor?:string;scanned?:number};
export function resourceReader<T extends SnapshotPage>(invoke:Invoke,inputs:Record<string,unknown>,decode:(reply:unknown,after?:string)=>T,progress:(count:number)=>void){
 let first:T|undefined;
 return async({cursor,signal}:{cursor?:string;signal:AbortSignal}):Promise<T>=>{
  let scanned=0;
  try{
   for(;;){
    signal.throwIfAborted();
    const request={...inputs,...(cursor?{cursor}:{})};
    const result=decode(await resourceRead(invoke,"browse",request),cursor);
    if(first&&(first.bound!==result.bound||first.state!==result.state||first.displayName!==result.displayName))throw Error("resource_changed");
    first??=result;
    if(!result.progressCursor){signal.throwIfAborted();return result;}
    if(!Number.isSafeInteger(result.scanned)||(result.scanned??0)<=scanned||!/^([1-9]\d*):0$/.test(result.progressCursor))throw Error("invalid_progress");
    scanned=result.scanned!;
    cursor=result.progressCursor;
    if(!signal.aborted)progress(scanned);
    await new Promise(resolve=>setTimeout(resolve,0));
   }
  }finally{
   if(scanned){
    if(signal.aborted)void invoke("browse",{...inputs,cursor,cancel:true}).catch(()=>{});
    else progress(0);
   }
  }
 };
}
