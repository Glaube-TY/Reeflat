import {useSyncExternalStore} from 'react';
import {mobileApplicationUpdate,mobileHost,mobileUpdateLogs,onMobileUpdate} from './mobile';
import {onDesktopUpdate,tauriCall,tauriHost} from './tauri-host';
import {newerUpdate} from './update-state';
import type {ApplicationUpdate,UpdateRequest} from './native';

let snapshot:ApplicationUpdate|undefined;
let dismissed:ApplicationUpdate['postUpdate'];
const subscriptions=new Set<()=>void>();
function subscribe(listener:()=>void){
 subscriptions.add(listener);
 return ()=>{subscriptions.delete(listener);};
}
export const useUpdate=()=>useSyncExternalStore(subscribe,()=>snapshot);

function receive(next:ApplicationUpdate){
 if(!next||snapshot===newerUpdate(snapshot,next))return;
 const notice=next.postUpdate;
 snapshot=notice&&dismissed&&notice.outcome===dismissed.outcome&&notice.targetVersion===dismissed.targetVersion&&notice.fromVersion===dismissed.fromVersion
  ?{...next,postUpdate:undefined}:next;
 for(const listener of subscriptions)listener();
}

export function dismissPostUpdate(){
 if(!snapshot?.postUpdate)return;
 dismissed=snapshot.postUpdate;
 snapshot={...snapshot,postUpdate:undefined};
 for(const listener of subscriptions)listener();
}

export function reportUpdateBoot(state:{safeMode:boolean;starting:boolean;activating:boolean}){
 if(snapshot?.bootPending&&(state.safeMode||state.starting===false&&state.activating===false)){
  void requestUpdate({action:'reportBoot'}).catch(()=>{});
 }
}

export async function requestUpdate(request:UpdateRequest){
 if(mobileHost)return receive(await mobileApplicationUpdate(request));
 const {action,preferences,...candidate}=request;
 const reply=await tauriCall<ApplicationUpdate>('update.'+action,preferences??candidate);
 if(!reply.ok||!reply.result)throw Error(reply.code);
 receive(reply.result);
}

export async function updateLogs(){
 if(mobileHost)return (await mobileUpdateLogs()).text;
 if(!tauriHost)return '';
 const reply=await tauriCall<{text:string}>('update.logs');
 return reply.result?.text??'';
}

export function observeUpdates(){
 if(!tauriHost&&!mobileHost)return;
 const detach=tauriHost?onDesktopUpdate(receive):undefined;
 const mobile=mobileHost?onMobileUpdate(receive):undefined;
 let active=true;
 const check=()=>{
  if(active&&!document.hidden)void requestUpdate({action:'auto'}).catch(()=>{});
 };
 const frame=requestAnimationFrame(()=>{
  void Promise.resolve(mobile).then(()=>requestUpdate({action:'snapshot'})).then(check).catch(()=>{});
 });
 document.addEventListener('visibilitychange',check);
 const timer=tauriHost?window.setInterval(check,900000):undefined;
 return ()=>{
  active=false;
  cancelAnimationFrame(frame);
  window.clearInterval(timer);
  document.removeEventListener('visibilitychange',check);
  detach?.();
  void mobile?.then(subscription=>subscription.remove()).catch(()=>{});
 };
}
