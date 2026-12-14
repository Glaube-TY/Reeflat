import {watchOperation} from '../../../sdk/plugin/subscriptions.js';
import {entityChangeReceiver} from '../../../sdk/plugin/sync.js';
import {browserHost} from './browser-host';
import {nativeInvoke} from './native';

const target = 'platform.events.entities';

function retryDelay(header:string|null) {
 if(!header)return 0;
 const ms=/^\d+$/.test(header)?Number(header)*1000:Date.parse(header)-Date.now();
 return Math.max(0,Math.min(30000,ms||0));
}

async function browserEvents(receive:(value:unknown)=>void, signal:AbortSignal, healthy:()=>void) {
 const token = sessionStorage.getItem('reeflat_session_token');
 if (!token) return;
 const response = await fetch('/api/events', {
  method:'POST', signal, headers:{'Content-Type':'application/json', Authorization:'Bearer '+token, 'X-Reeflat-View':'workbench'},
  body:JSON.stringify({operationId:target,input:{}}),
 });
 if (!response.ok || !response.body) {
  void response.body?.cancel().catch(()=>{});
  if (response.status === 401 || response.status === 403) return;
  return retryDelay(response.headers.get('Retry-After'));
 }
 const reader = response.body.getReader(), decoder = new TextDecoder('utf-8',{fatal:true});
 const frame = new Uint8Array(65536);
 let length = 0;
 try {
  while (!signal.aborted) {
   const {value,done} = await reader.read();
   if (done || signal.aborted) return 0;
   for (const byte of value) {
    if (length === frame.length) throw Error('event_frame_too_large');
    frame[length++] = byte;
    if (byte !== 10 || length < 2 || frame[length-2] !== 10) continue;
    const line = decoder.decode(frame.subarray(0,length)).split('\n').find(row=>row.startsWith('data: '));
    length = 0;
    if (!line) continue;
    const event = JSON.parse(line.slice(6)) as {kind:string;value?:unknown;code?:string};
    if (event.kind === 'closed') return event.code === 'forbidden' || event.code === 'unauthorized' ? undefined : 0;
    if (event.kind === 'changed' || event.kind === 'idle') healthy();
    if (event.kind === 'snapshot' || event.kind === 'changed') receive(event.value);
   }
  }
 } finally {
  await reader.cancel().catch(()=>{});
 }
}

function startEntityEvents() {
 const controller = new AbortController(), {signal} = controller, receive = entityChangeReceiver(signal);
 let reconnect:ReturnType<typeof setTimeout>|undefined, stop:(()=>Promise<void>)|undefined;
 let failures=0;
 const connect = async () => {
  let minimum=0;
  try {
   if (browserHost) {
    const delay=await browserEvents(receive,signal,()=>{failures=0;});
    if (delay===undefined) return;
    minimum=delay;
   } else {
    const subscription = await watchOperation(nativeInvoke,target,{},receive);
    if (signal.aborted) void subscription.stop().catch(()=>{});
    else {
     stop = subscription.stop;
     receive(subscription.value);
    }
    return;
   }
  } catch (error) {
   if (error && typeof error==='object' && 'code' in error && ['forbidden','unauthorized'].includes(String(error.code))) return;
  }
  const ceiling=Math.min(30000,2000*2**Math.min(failures++,4));
  if (!signal.aborted) reconnect=setTimeout(()=>void connect(),Math.max(minimum,ceiling*(0.5+Math.random()/2)));
 };
 void connect();
 return () => {
  controller.abort();
  clearTimeout(reconnect);
  void stop?.().catch(()=>{});
 };
}

export function connectEntityEvents() {
 let stop:(()=>void)|undefined;
 const resume=()=>{stop??=startEntityEvents();};
 const suspend=()=>{stop?.();stop=undefined;};
 window.addEventListener('pagehide',suspend);
 window.addEventListener('pageshow',resume);
 resume();
 return ()=>{
  window.removeEventListener('pagehide',suspend);
  window.removeEventListener('pageshow',resume);
  suspend();
 };
}
