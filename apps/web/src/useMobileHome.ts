import {useCallback,useEffect,useRef,useState} from 'react';
import {OperationError} from '@reeflat/contracts';
import {translate} from '../../../packages/i18n/messages.mts';
import {createRefreshQueue,sameValue,subscribeEntityChanges} from '../../../sdk/plugin/sync.js';
import {confirm} from '../../../sdk/plugin/ui.js';
import {nativeInvoke} from './native';
import {homeRequest,homeSizeError,jsonSize,mobileHome,type HomeLayout,type HomeSnapshot} from './mobile-home';

type Guard=(id:string,guard:()=>Promise<boolean>)=>()=>void;
type Edit={base:HomeSnapshot;value:HomeLayout};
const readHome=()=>nativeInvoke<HomeSnapshot>('platform.settings.shared.read',{key:'mobile-home',defaultValue:mobileHome});

export function useMobileHome(locale:'zh'|'en',registerGuard:Guard,beforeChange:(ids:string[])=>Promise<boolean>){
 const [snapshot,setSnapshot]=useState<HomeSnapshot>();
 const [edit,setEdit]=useState<Edit>();
 const [busy,setBusy]=useState(false),[failed,setFailed]=useState(false);
 const [error,setError]=useState('');
 const confirmed=useRef<HomeSnapshot>(undefined),pending=useRef<ReturnType<typeof homeRequest>>(undefined);
 const refresh=useRef<()=>void>(()=>{}),writing=useRef(false);
 const protectedCards=useRef(new Map<string,number>()),deferred=useRef(false);
 const reading=useRef<Promise<HomeSnapshot>|null>(null);
 const protect=useCallback<Guard>((id,guard)=>{
  const release=registerGuard(id,guard),cards=protectedCards.current;
  cards.set(id,(cards.get(id)??0)+1);
  return ()=>{
   release();
   const remaining=(cards.get(id)??1)-1;
   if(remaining)cards.set(id,remaining);
   else if(cards.delete(id)&&deferred.current)refresh.current();
  };
 },[registerGuard]);
 const retire=useRef(beforeChange);
 retire.current=beforeChange;
 const allowChange=async(value:HomeLayout)=>{
  const removed=confirmed.current?.value.cards.filter(card=>!value.cards.some(next=>next.id===card.id&&next.view===card.view))??[];
  return !removed.length||await retire.current(removed.map(card=>card.view+'/'+card.id));
 };
 const accept=(next:HomeSnapshot)=>{
  setFailed(false);
  deferred.current=false;
  if(next.state===confirmed.current?.state&&sameValue(next.value,confirmed.current?.value))return;
  confirmed.current=next;
  setSnapshot(next);
 };
 const refreshSnapshot=async(signal:AbortSignal)=>{
  if(writing.current||pending.current||signal.aborted)return;
  const next=await (reading.current??=readHome().finally(()=>{reading.current=null;}));
  if(signal.aborted||writing.current||pending.current)return;
  const previous=confirmed.current?.value;
  if(previous?.cards.some(card=>protectedCards.current.has(card.view+'/'+card.id)&&
   !next.value.cards.some(item=>item.id===card.id&&item.view===card.view&&item.size===card.size&&sameValue(item.options,card.options)))){
   deferred.current=true;
   return {layout:previous,deferred:true};
  }
  accept(next);
  return {layout:next.value,deferred:false};
 };
 useEffect(()=>{
  const queue=createRefreshQueue(async signal=>{
   await refreshSnapshot(signal);
  },()=>setFailed(true));
  const unsubscribe=subscribeEntityChanges(['platform'],events=>{
   if(events.some(event=>event.kind==='query.changed'||event.type==='managed-file'))queue.invalidate();
  });
  refresh.current=queue.invalidate;
  const resume=()=>{if(!document.hidden)queue.invalidate();};
  for(const name of ['focus','pageshow','online','visibilitychange'])window.addEventListener(name,resume);
  queue.invalidate();
  return ()=>{
   queue.close();unsubscribe();
   for(const name of ['focus','pageshow','online','visibilitychange'])window.removeEventListener(name,resume);
  };
 },[]);
 const dirty=!!edit&&!sameValue(edit.base.value,edit.value);
 const discard=async()=>!writing.current&&!pending.current&&(!dirty||await confirm({
  label:translate(locale,'mobileHome.edit'),message:translate(locale,'mobileHome.discard'),
  confirmLabel:translate(locale,'sdk.ok'),cancelLabel:translate(locale,'settings.cancel'),tone:'danger',
 }));
 useEffect(()=>edit?registerGuard('mobile-home',discard):undefined,[registerGuard,dirty,!!edit,locale]);
 const start=()=>{
  const base=confirmed.current;
  if(!base||failed){refresh.current();return;}
  setEdit({base,value:base.value});setError('');
 };
 const cancel=async()=>{if(await discard())setEdit(undefined);};
 const submit=async()=>{
  if(!edit||writing.current)return;
  const request=pending.current??homeRequest(edit.base,edit.value);
  if(!edit.base.fileId||homeSizeError(request.value)||jsonSize(request)>8192){
   setError(translate(locale,'mobileHome.overSize'));return;
  }
  writing.current=true;setBusy(true);setError('');
  try{
   if(!await allowChange(request.value)){setError(translate(locale,'mobileHome.blocked'));return;}
   pending.current=request;
   await nativeInvoke('platform.settings.shared.change',request);
   const latest=await readHome();
   if(!await allowChange(latest.value)){setError(translate(locale,'mobileHome.blocked'));return;}
   accept(latest);
   pending.current=undefined;
   setEdit(undefined);
  }catch(cause){
   if(cause instanceof OperationError&&['conflict','invalid_argument','body_too_large','forbidden','capability_unavailable','not_found'].includes(cause.code)){
    pending.current=undefined;
    if(cause.code!=='conflict')setError(translate(locale,'mobileHome.saveFailed'));
   }
  }finally{
   writing.current=false;setBusy(false);refresh.current();
  }
 };
 const editor=edit&&{
  value:edit.value,candidates:edit.base.conflict?.branches??[],remoteChanged:snapshot?.state!==edit.base.state,
  busy,uncertain:!!pending.current,waiting:!edit.base.fileId,error:failed?translate(locale,'mobileHome.loadFailed'):error,
  onChange:(value:HomeLayout)=>{setEdit({...edit,value});setError('');},
  onCancel:cancel,onSubmit:submit,onRefresh:async()=>{
   if(pending.current){await submit();return;}
   refresh.current();if(await discard())start();
  },
 };
 return {layout:snapshot?.value,editor,start,cancel,protect,refreshSnapshot,label:translate(locale,failed?'mobileHome.loadFailed':snapshot?.conflict?'mobileHome.conflict':snapshot?.fileId?'mobileHome.edit':'mobileHome.pending'),attention:failed||!!snapshot?.conflict};
}
