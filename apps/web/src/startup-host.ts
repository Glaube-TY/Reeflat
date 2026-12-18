import {mobileHost,mobileStartupEvent} from './mobile';
import {tauriCall,tauriHost} from './tauri-host';
import {nativeInvoke} from './native';

export interface LaunchState {
 instance:string;
 attempt:string;
 stage:string;
 safeMode:boolean;
}

let current:LaunchState|undefined;
let recovery:HTMLDialogElement|undefined;

export async function startupEvent(action:'stage'|'ready'|'restart'|'safe'|'failed',state=current){
 if(state)current=state;
 const instance=state?.instance??'',attempt=state?.attempt??'',stage=state?.stage??'kernel';
 if(tauriHost){
  const response=await tauriCall('lifecycle.startup',{action,instance,attempt,stage});
  if(!response.ok)throw Error('startup_unavailable');
 }else if(mobileHost){
  await mobileStartupEvent(action,instance,attempt,stage);
 }else if(action==='restart'||action==='safe'||action==='failed'){
  showServiceRecovery(action);
 }
}

export function startupFailed(){
 void startupEvent('failed').catch(()=>{});
}

function showServiceRecovery(action:string){
 if(recovery?.open)return;
 const zh=!document.documentElement.lang.startsWith('en');
 const dialog=document.createElement('dialog');
 recovery=dialog;
 dialog.dataset.rfPart='service-recovery';
 const heading=document.createElement('h2'),message=document.createElement('p'),status=document.createElement('p');
 heading.textContent=zh?'Reeflat 服务恢复':'Reeflat service recovery';
 status.role='status';
 dialog.append(heading,message,status);
 let checking=false;
 const check=async()=>{
  if(checking||!dialog.open)return;
  checking=true;
  try{
   const next=await nativeInvoke<LaunchState>('platform.safety.read',{});
   if(!dialog.open)return;
   if(next.instance&&next.instance!==current?.instance&&next.stage==='ready'){
    status.textContent=zh?'服务已重连。请刷新此页。':'Reconnected. Refresh this page.';
    clearInterval(timer);
   }
  }catch{}finally{checking=false;}
 };
 const timer=setInterval(()=>void check(),3000);
 const instructions=(safe:boolean)=>{
  message.textContent=safe
   ?zh?'请由部署者使用 REEFLAT_SAFE_MODE=1 或 --safe-mode 重启容器。保留原数据卷。':'Ask the operator to restart the container with REEFLAT_SAFE_MODE=1 or --safe-mode. Keep the volume.'
   :zh?'请由部署者重启容器。退出安全模式时，先停服务，撤掉强制选项并移除空间同级的 .reeflat-safe-mode 标记。':'Ask the operator to restart the container. To exit safe mode, stop it first, remove forced options and the .reeflat-safe-mode marker beside the space.';
  status.textContent=zh?'等待服务重连。此页不会重启容器。':'Waiting to reconnect. This page cannot restart the container.';
 };
 const button=(label:string,activate:()=>void)=>{
  const control=document.createElement('button');
  control.type='button';control.textContent=label;control.onclick=activate;dialog.append(control);
  return control;
 };
 const normal=button(zh?'直接重启软件':'Restart',()=>instructions(false));
 const safe=button(zh?'以安全模式重启':'Restart in safe mode',()=>instructions(true));
 button(zh?'直接关闭':'Close',()=>{dialog.close();window.close();if(!window.closed)location.replace('about:blank');});
 const copy=button(zh?'复制故障摘要':'Copy failure summary',()=>{
  const stage=['kernel','builtins','extensions','sync','ready','failed'].find(value=>value===current?.stage)??'unknown';
  const summary=['NAS',current?.safeMode?'safe':'normal',stage,Math.floor(performance.now()/1000)+'s','service unavailable'].join(' · ');
  if(!navigator.clipboard){status.textContent=summary;return;}
  void navigator.clipboard.writeText(summary).then(()=>{copy.textContent=zh?'已复制':'Copied';},()=>{status.textContent=summary;});
 });
 copy.dataset.rfVariant='text';
 dialog.onclose=()=>{clearInterval(timer);dialog.remove();};
 document.body.append(dialog);
 instructions(action==='safe');
 dialog.showModal();
 (action==='safe'?safe:normal).focus();
}
