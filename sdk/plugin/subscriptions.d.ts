/** Trusted Root-owner caller, such as authenticated HTTP/MCP or the workbench bridge. */
export type BrokerInvoker = (operationId:string, input:unknown)=>Promise<unknown>;
/** Commit-driven read projections coalesce changes. Transient transport failures reconnect with bounded jittered backoff and deliver a fresh snapshot; permission failures close. Callback failures are not replayed. */
export function watchOperation<T>(invoke:BrokerInvoker,operationId:string,input:unknown,handler:(value:T)=>void|Promise<void>,onError?:(error:unknown)=>void):Promise<{readonly value:T;stop():Promise<void>}>;
