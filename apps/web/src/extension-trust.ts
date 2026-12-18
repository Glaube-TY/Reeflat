import {createContext,useEffect,useRef,useState} from 'react';
import {translate,type Language} from '../../../packages/i18n/messages.mts';
import {notify,openDialog} from '../../../sdk/plugin/ui.js';
import {nativeInvoke,type PluginRow} from './native';

type TrustStatus={context:string;state:string;value:'unset'|'declined'|'trusted'};
const readTrust=()=>nativeInvoke<TrustStatus>('platform.extensions.trust.status',{});

export const ExtensionTrust=createContext({
 market:()=>{},
 install:async(_context:string)=>false,
});

export function useExtensionTrust(locale:Language,active:boolean,safeMode:boolean,showMarket:()=>void,refresh:()=>Promise<void>){
 const [status,setStatus]=useState<TrustStatus>(),[busy,setBusy]=useState(false);
 const pending=useRef<AbortController|null>(null);
 useEffect(()=>{
  setBusy(false);
  return ()=>{pending.current?.abort();pending.current=null;};
 },[active,safeMode]);
 const request=async(source:'market'|'install'|'button',context?:string)=>{
  if(!active||safeMode||pending.current)return false;
  const controller=new AbortController(),{signal}=controller;
  pending.current=controller;setBusy(true);
  try{
   let current=await readTrust();
   if(signal.aborted||context&&current.context!==context)return false;
   setStatus(current);
   if(current.value==='trusted')return true;
   if(current.value==='declined'&&source!=='button'){
    if(source==='install')showMarket();
    return false;
   }
   const decision=current.value==='declined'?'trusted':await askTrust(locale,current,signal);
   if(signal.aborted)return false;
   if(decision){
    current=await nativeInvoke<TrustStatus>('platform.extensions.trust.set',{context:current.context,state:current.state,value:decision});
   }else current=await readTrust();
   if(signal.aborted)return false;
   setStatus(current);
   if(current.value==='trusted')void refresh().catch(()=>{});
   return !signal.aborted&&decision==='trusted'&&current.value==='trusted';
  }catch{
   if(!signal.aborted){
    const actual=await readTrust().catch(()=>undefined);
    if(!signal.aborted){
     setStatus(actual);
     if(actual?.value==='trusted')void refresh().catch(()=>{});
     else notify(translate(locale,'extension.trustFailed'),{tone:'error'});
    }
   }
   return false;
  }finally{
   if(pending.current===controller){pending.current=null;setBusy(false);}
  }
 };
 const market=()=>{showMarket();void request('market');};
 return {status,busy,market,install:(context:string)=>request('install',context),accept:()=>void request('button',status?.context)};
}

function askTrust(locale:Language,current:TrustStatus,signal:AbortSignal){
 const content=document.createElement('form'),heading=document.createElement('strong'),text=document.createElement('p'),footer=document.createElement('footer');
 const cancel=document.createElement('button'),accept=document.createElement('button');
 content.dataset.rfPart='confirmation';
 heading.textContent=translate(locale,'extension.trustTitle');
 text.textContent=translate(locale,'extension.trustMessage');
 cancel.type='button';cancel.textContent=translate(locale,'extension.decline');
 accept.type='submit';accept.textContent=translate(locale,'extension.trust');
 footer.append(cancel,accept);content.append(heading,text,footer);
 return new Promise<'trusted'|'declined'|undefined>(resolve=>{
  const dialog=openDialog(content,{label:heading.textContent!,width:460,onClose:reason=>{
   clearInterval(timer);signal.removeEventListener('abort',dismiss);
   resolve(reason==='programmatic'?undefined:reason==='confirm'?'trusted':'declined');
  }});
  const dismiss=()=>dialog.close('programmatic');
  signal.addEventListener('abort',dismiss,{once:true});
  cancel.onclick=()=>dialog.close('cancel');
  content.onsubmit=event=>{event.preventDefault();dialog.close('confirm');};
  cancel.focus();
  let checking=false;
  const timer=setInterval(async()=>{
   if(checking)return;
   checking=true;
   const latest=await readTrust().catch(()=>undefined);
   if(latest&&(latest.context!==current.context||latest.state!==current.state))dismiss();
   checking=false;
  },1000);
 });
}

export function stopExtension(row:PluginRow,uninstall:boolean){
 if(row.rescueVersion)return nativeInvoke('platform.extensions.rescue',{context:row.context,key:row.key,version:row.rescueVersion,uninstall});
 const target={key:row.key,revision:row.revision};
 return uninstall?nativeInvoke('platform.plugins.uninstall',target):nativeInvoke('platform.plugins.enable',{...target,enabled:false});
}
