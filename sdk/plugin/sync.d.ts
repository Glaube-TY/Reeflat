/** Returns null when edits overlap or exceed the bounded merge budget. Preserves original line endings. */
export function mergeText(base:string,local:string,remote:string):string|null;
export type TextMergePart={text:string}|{base:string;local:string;remote:string};
export type MergeChoice='local'|'remote'|'both';
/** Large comparisons remain one explicit conflict instead of exceeding the merge budget. */
export function planTextMerge(base:string,local:string,remote:string):TextMergePart[];
export function resolveTextMerge(parts:readonly TextMergePart[],choices?:readonly (MergeChoice|undefined)[]):string|null;
export function sameValue(a:unknown,b:unknown):boolean;
/** Field values are compared recursively; conflicting updates to one field remain explicit. */
export function mergeFields<T extends Record<string,unknown>>(base:T,local:T,remote:T,choices?:Readonly<Record<string,'local'|'remote'>>):T|null;
export class WriteAttemptError extends Error {
 readonly phase:'not-submitted'|'rejected'|'unknown'|'committed';
 constructor(phase:WriteAttemptError['phase'],cause:unknown);
}
/** read returns false while input is protected. Closing aborts outstanding reads and cancels retries. */
export function createRefreshQueue(read:(signal:AbortSignal)=>Promise<boolean|void>,onError?:(cause:unknown,attempt:number)=>void):{invalidate():void;close():void};

export type EntityChange = {
 readonly kind:'entity.changed';
 readonly spaceId:string;
 readonly domain:string;
 readonly type:string;
 readonly entityId:string;
 readonly revision:string;
 readonly queryVersion:string;
 readonly origin:'sync'|'local';
 readonly requestId:string;
 readonly serverSeq:string;
 readonly workspaceId?:string;
} | {readonly kind:'query.changed';readonly domain:string;readonly spaceId:string};

export function subscribeEntityChanges(domains:readonly string[],listener:(changes:readonly EntityChange[])=>void):()=>void;
export function entityChangeReceiver(signal:AbortSignal):(value:unknown)=>void;
