import {diff3Merge} from 'node-diff3';

/** A bounded comparison also keeps the unresolved text available for manual review. */
export function planTextMerge(base,local,remote) {
 if(local===remote||remote===base)return [{text:local}];
 if(local===base)return [{text:remote}];
 const lines=text=>text.match(/[^\n]*\n|[^\n]+$/g)??[];
 const original=lines(base),left=lines(local),right=lines(remote);
 // Bound repeated-line matching; large single-sided edits use the fast paths above.
 if(Math.max(original.length,left.length,right.length)>4096||original.length*(left.length+right.length)>2000000)return [{base,local,remote}];
 return diff3Merge(left,original,right,{excludeFalseConflicts:true}).map(region=>'ok' in region?{text:region.ok.join('')}:{base:region.conflict.o.join(''),local:region.conflict.a.join(''),remote:region.conflict.b.join('')});
}
/** Resolve only explicit choices; untouched regions and their line endings remain unchanged. */
export function resolveTextMerge(parts,choices=[]) {
 let index=0,result='';
 for(const part of parts){
  if('text' in part){result+=part.text;continue;}
  const choice=choices[index++];
  if(choice==='local'||choice==='remote'){result+=part[choice];continue;}
  if(choice!=='both')return null;
  const lines=text=>text.match(/[^\n]*\n|[^\n]+$/g)??[],left=lines(part.local),right=lines(part.remote);
  let start=0,end=0;
  while(start<left.length&&start<right.length&&left[start]===right[start])start++;
  while(end<left.length-start&&end<right.length-start&&left[left.length-1-end]===right[right.length-1-end])end++;
  const a=left.slice(start,left.length-end).join(''),b=right.slice(start,right.length-end).join('');
  const newline=(part.base+part.local+part.remote).includes('\r\n')?'\r\n':'\n';
  result+=left.slice(0,start).join('')+a+(a&&b&&!a.endsWith('\n')?newline:'')+b+(end?left.slice(-end).join(''):'');
 }
 return result;
}
/** Conservative three-way merge; overlapping edits remain an explicit conflict. */
export function mergeText(base,local,remote) {return resolveTextMerge(planTextMerge(base,local,remote));}
export function sameValue(a,b) {
 if(Object.is(a,b))return true;
 if(Array.isArray(a)&&Array.isArray(b))return a.length===b.length&&a.every((v,i)=>sameValue(v,b[i]));
 if(!a||!b||typeof a!=='object'||typeof b!=='object'||Array.isArray(a)||Array.isArray(b))return false;
 const keys=Object.keys(a);return keys.length===Object.keys(b).length&&keys.every(key=>Object.hasOwn(b,key)&&sameValue(a[key],b[key]));
}
/** Merge independent fields without timestamps or last-writer-wins. */
export function mergeFields(base,local,remote,choices={}) {
 const result=Object.assign(Object.create(null),remote);
 for(const key of new Set([...Object.keys(base),...Object.keys(local)])){
  if(sameValue(base[key],local[key]))continue;
  if(!sameValue(base[key],remote[key])&&!sameValue(local[key],remote[key])){
   if(Object.hasOwn(choices,key)&&choices[key]==='remote')continue;
   if(!Object.hasOwn(choices,key)||choices[key]!=='local')return null;
  }
  if(Object.hasOwn(local,key))result[key]=local[key];else delete result[key];
 }
 return result;
}
export class WriteAttemptError extends Error {
 constructor(phase,cause){super(String(cause),{cause});this.phase=phase;this.name='WriteAttemptError';}
}
/** Retain invalidations while input/IME is protected; coalesce reads and retry without aborting on new hints. */
export function createRefreshQueue(read,onError=()=>{}) {
 let dirty=false,running=false,closed=false,timer,attempt=0;
 const controller=new AbortController();
 const schedule=delay=>{if(!closed&&timer===undefined)timer=setTimeout(()=>void run(),delay);};
 const run=async()=>{
  timer=undefined;if(closed||running||!dirty)return;running=true;dirty=false;
  try{if(await read(controller.signal)===false){dirty=true;attempt++;}else attempt=0;}
  catch(cause){if(!closed){dirty=true;attempt++;try{onError(cause,attempt);}catch{}}}
  finally{running=false;if(dirty)schedule(Math.min(5000,100*2**Math.min(attempt,6)));}
 };
 return Object.freeze({invalidate(){if(closed)return;dirty=true;if(!running){clearTimeout(timer);timer=undefined;schedule(50);}},close(){closed=true;clearTimeout(timer);controller.abort();}});
}

const channel = 'reeflat-entity-changes';

export function subscribeEntityChanges(domains, listener) {
 const receive = ({detail}) => {
  const affected = detail.filter(change => !change.domain || !domains.length || domains.includes(change.domain));
  if (affected.length) listener(affected);
 };
 globalThis.addEventListener(channel, receive);
 return () => globalThis.removeEventListener(channel, receive);
}

export function entityChangeReceiver(signal) {
 const revisions = new Map();
 const published = new Map();
 const pending = new Map();
 let spaceId = '', scheduled = false;
 const enqueue = change => {
  pending.set(JSON.stringify([change.domain, change.type, change.entityId]), change);
  if (!scheduled) {
   scheduled = true;
   queueMicrotask(() => {
    scheduled = false;
    const changes = [...pending.values()];
    pending.clear();
    if (!signal.aborted && changes.length) globalThis.dispatchEvent(new CustomEvent(channel, {detail: changes}));
   });
  }
 };
 return changes => {
  if (signal.aborted || !Array.isArray(changes)) return;
  if (!changes.length) {
   pending.clear();
   revisions.clear();
   published.clear();
   enqueue({kind: 'query.changed', domain: '', spaceId});
   return;
  }
  for (const change of changes) {
   if (!change || !['entity.changed', 'query.changed'].includes(change.kind) || typeof change.spaceId !== 'string' ||
       typeof change.domain !== 'string' || typeof change.serverSeq !== 'string' || !/^[0-9]{1,19}$/.test(change.serverSeq)) continue;
   if (spaceId && spaceId !== change.spaceId) continue;
   spaceId = change.spaceId;
   const sequence = BigInt(change.serverSeq);
   const observed = published.get(change.domain) ?? 0n;
   if (change.kind === 'query.changed' && sequence < observed) continue;
   if (sequence > observed) published.set(change.domain, sequence);
   if (change.kind === 'entity.changed') {
    if (typeof change.type !== 'string' || typeof change.entityId !== 'string' ||
        typeof change.revision !== 'string' || !/^[0-9]{1,19}$/.test(change.revision)) continue;
    const key = JSON.stringify([change.domain, change.type, change.entityId]);
    const revision = BigInt(change.revision);
    if (revision <= (revisions.get(key) ?? -1n)) continue;
    revisions.set(key, revision);
    if (revisions.size > 4096) revisions.delete(revisions.keys().next().value);
   }
   enqueue(change);
  }
 };
}
