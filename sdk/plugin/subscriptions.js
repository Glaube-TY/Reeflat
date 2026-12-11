/** Subscribe with an already authorized Root-owner Broker caller. Plugin services use watchApi. */
export async function watchOperation(invoke, operationId, input, handler, onError = () => {}) {
 const subscribe=async()=>{
  const value=await invoke('platform.events.subscribe',{operationId,input});
  if(!value||value.kind!=='snapshot'||typeof value.subscriptionId!=='string'||!Number.isSafeInteger(value.sequence))throw Error('invalid_subscription');
  return value;
 };
 const initial=await subscribe();let current=initial,active=true,sequence=initial.sequence,failures=0,timer,finishWait;
 const stop=async()=>{if(!active)return;active=false;clearTimeout(timer);finishWait?.();globalThis.removeEventListener?.('pagehide',leave);await invoke('platform.events.close',{subscriptionId:current.subscriptionId});};
 const leave=()=>{void stop().catch(()=>{});};globalThis.addEventListener?.('pagehide',leave,{once:true});
 const retryable=error=>error instanceof TypeError||['unknown','busy','internal_error','deadline_exceeded','cancelled','not_found'].includes(error?.code);
 const pump=async()=>{
  while(active){
   let next;
   try{next=await invoke('platform.events.next',{subscriptionId:current.subscriptionId,afterSequence:sequence,waitMs:10000});}
   catch(error){
    if(!active)return;try{onError(error);}catch{}
    if(!retryable(error)){await stop().catch(()=>{});return;}
    failures++;const maximum=Math.min(30000,1000*2**Math.min(failures,5));
    await new Promise(resolve=>{finishWait=resolve;timer=setTimeout(resolve,maximum/2+Math.random()*maximum/2);});finishWait=undefined;if(!active)return;
    let value;
    try{
     await invoke('platform.events.close',{subscriptionId:current.subscriptionId}).catch(()=>{});
     if(!active)return;value=await subscribe();if(!active){await invoke('platform.events.close',{subscriptionId:value.subscriptionId}).catch(()=>{});return;}
     current=value;sequence=value.sequence;
    }catch(cause){if(!retryable(cause)){try{onError(cause);}catch{}await stop().catch(()=>{});return;}continue;}
    try{await handler(value.value);}catch(cause){try{onError(cause);}catch{}await stop().catch(()=>{});return;}
    continue;
   }
   if(!active)return;
   if(next?.subscriptionId!==current.subscriptionId||!Number.isSafeInteger(next.sequence)||next.sequence<sequence||!['changed','idle'].includes(next.kind)){try{onError(Error('invalid_subscription'));}catch{}await stop().catch(()=>{});return;}
   sequence=next.sequence;failures=0;
   if(next.kind==='changed')try{await handler(next.value);}catch(error){try{onError(error);}catch{}await stop().catch(()=>{});return;}
  }
 };
 void pump();return Object.freeze({value:initial.value,stop});
}
