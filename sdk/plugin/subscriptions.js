/** Subscribe with an already authorized Root-owner Broker caller. Plugin services use watchApi. */
export async function watchOperation(invoke, operationId, input, handler, onError = () => {}) {
 const subscribe=async()=>{
  const value=await invoke('platform.events.subscribe',{operationId,input});
  if(!value||value.kind!=='snapshot'||typeof value.subscriptionId!=='string'||!Number.isSafeInteger(value.sequence))throw Error('invalid_subscription');
  return value;
 };
 let current,sequence,active=true,suspended=false,failures=0,timer,finishWait,generation=0;
 const release=subscription=>invoke('platform.events.close',{subscriptionId:subscription.subscriptionId});
 const detach=async()=>{
  generation++;clearTimeout(timer);finishWait?.();
  const previous=current;current=undefined;
  if(previous)await release(previous);
 };
 const stop=async()=>{
  if(!active)return;
  active=false;
  globalThis.removeEventListener?.('pagehide',leave);
  globalThis.removeEventListener?.('pageshow',resume);
  await detach();
 };
 const leave=event=>{suspended=!!event.persisted;void (suspended?detach():stop()).catch(()=>{});};
 const resume=event=>{if(event.persisted&&active&&suspended){suspended=false;void pump(generation);}};
 const retryable=error=>error instanceof TypeError||['unknown','busy','plugin_busy','service_unavailable','internal_error','deadline_exceeded','cancelled','not_found'].includes(error?.code);
 const backoff=async()=>{
  const maximum=Math.min(30000,1000*2**Math.min(++failures,5));
  await new Promise(resolve=>{finishWait=resolve;timer=setTimeout(resolve,maximum/2+Math.random()*maximum/2);});
  finishWait=undefined;
 };
 const pump=async(epoch,opening=false)=>{
  while(active&&epoch===generation){
   let update;
   try{
    if(!current){
     const snapshot=await subscribe();
     if(!active||epoch!==generation){await release(snapshot).catch(()=>{});return;}
     current=snapshot;sequence=current.sequence;
     if(opening)return snapshot;
     update=snapshot;
    }else{
     const next=await invoke('platform.events.next',{subscriptionId:current.subscriptionId,afterSequence:sequence,waitMs:10000});
     if(!active||epoch!==generation)return;
     if(next?.subscriptionId!==current.subscriptionId||!Number.isSafeInteger(next.sequence)||next.sequence<sequence||!['changed','idle'].includes(next.kind))throw Error('invalid_subscription');
     sequence=next.sequence;failures=0;
     if(next.kind==='changed')update=next;
    }
   }catch(error){
    if(!active||epoch!==generation)return;
    if(!opening)try{onError(error);}catch{}
    if(!retryable(error)||opening&&failures>=8){
     await stop().catch(()=>{});
     if(opening)throw error;
     return;
    }
    const previous=current;current=undefined;
    if(previous)await release(previous).catch(()=>{});
    if(active&&epoch===generation)await backoff();
    continue;
   }
   if(update)try{await handler(update.value);}catch(error){
    if(epoch!==generation)return;
    try{onError(error);}catch{}
    await stop().catch(()=>{});
    return;
   }
  }
 };
 globalThis.addEventListener?.('pagehide',leave);
 const initial=await pump(generation,true);
 if(!initial){await stop().catch(()=>{});throw Error('subscription_closed');}
 globalThis.addEventListener?.('pageshow',resume);
 void pump(generation);return Object.freeze({value:initial.value,stop});
}
