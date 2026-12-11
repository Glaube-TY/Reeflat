import {watchOperation} from '../../../sdk/plugin/subscriptions.js';
import {entityChangeReceiver} from '../../../sdk/plugin/sync.js';
import {browserHost} from './browser-host';
import {nativeInvoke} from './native';

const target = 'platform.events.entities';

async function browserEvents(receive:(value:unknown)=>void, signal:AbortSignal) {
 const token = sessionStorage.getItem('reeflat_session_token');
 if (!token) return true;
 const response = await fetch('/api/events', {
  method:'POST', signal, headers:{'Content-Type':'application/json', Authorization:'Bearer '+token, 'X-Reeflat-View':'workbench'},
  body:JSON.stringify({operationId:target,input:{}}),
 });
 if (response.status === 401 || response.status === 403) return true;
 if (!response.ok || !response.body) throw Error('event_stream_unavailable');
 const reader = response.body.getReader(), decoder = new TextDecoder();
 let buffer = '';
 try {
  while (!signal.aborted) {
   const {value,done} = await reader.read();
   if (done) return false;
   buffer += decoder.decode(value,{stream:true});
   let end:number;
   while ((end = buffer.indexOf('\n\n')) !== -1) {
    const frame = buffer.slice(0,end), line = frame.split('\n').find(row=>row.startsWith('data: '));
    buffer = buffer.slice(end+2);
    if (!line) continue;
    const event = JSON.parse(line.slice(6)) as {kind:string;value?:unknown;code?:string};
    if (event.kind === 'closed') return event.code === 'forbidden' || event.code === 'unauthorized';
    if (event.kind === 'snapshot' || event.kind === 'changed') receive(event.value);
   }
   if (buffer.length > 65536) throw Error('event_frame_too_large');
  }
  return true;
 } finally {
  await reader.cancel().catch(()=>{});
 }
}

export function connectEntityEvents() {
 const controller = new AbortController(), {signal} = controller, receive = entityChangeReceiver(signal);
 let reconnect:ReturnType<typeof setTimeout>|undefined, stop:(()=>Promise<void>)|undefined;
 const connect = async () => {
  try {
   if (browserHost) {
    if (await browserEvents(receive,signal)) return;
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
  if (!signal.aborted) reconnect=setTimeout(()=>void connect(),1000);
 };
 void connect();
 return () => {
  controller.abort();
  clearTimeout(reconnect);
  void stop?.().catch(()=>{});
 };
}
