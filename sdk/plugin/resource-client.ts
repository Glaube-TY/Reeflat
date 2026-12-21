import type {Invoke} from '@reeflat/contracts';
export interface ResourceItem{id:string;title:string;uri?:string;kind:'file'|'directory'|'system'|'link'|'application'|'local'}
export const resourceObject=(value:unknown):value is Record<string,unknown>=>!!value&&typeof value==='object'&&!Array.isArray(value);
export async function resourceRead(invoke:Invoke,operation:string,input:Record<string,unknown>={},signal?:AbortSignal):Promise<unknown>{for(let attempt=0;;attempt++){signal?.throwIfAborted();try{const value=await invoke(operation,input);signal?.throwIfAborted();return value;}catch(error){signal?.throwIfAborted();if(attempt>=2||!resourceObject(error)||error.code!=='execution_limit')throw error;await new Promise(resolve=>setTimeout(resolve,150));}}}
