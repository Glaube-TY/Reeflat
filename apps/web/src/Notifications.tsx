import {translate,type MessageKey} from '../../../packages/i18n/messages.mts';
import {useContext,useEffect,useRef,useState} from 'react';
import {MobileRefresh} from './mobile-refresh';
import {nativeInvoke,type NotificationPolicy} from './native';
import {mobileHost,openMobileExactAlarmSettings,openMobileNotificationSettings,requestMobileNotificationPermission,onMobileNotificationChange,onMobileNotificationActivate,readMobileNotificationPolicy,writeMobileNotificationPolicy} from './mobile';
import type {NotificationConflicts} from '../../../sdk/plugin';
import {moduleIcon} from './PluginManager';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {canAnchorLayer,notify,observeLayers} from '../../../sdk/plugin/ui.js';
import {watchOperation} from '../../../sdk/plugin/subscriptions.js';
import './notifications.css';

type Locale='zh'|'en';
type Feed='pending'|'upcoming'|'history';
interface Notice {
 jobId:string;provider:string;state:string;fireAt:number;deliveryState:string;status:string;conflictCount?:number;
 payload:{title:Record<Locale,string>;body:Record<Locale,string>};
}
interface Page {items:Notice[];unreadCount:number;unconfirmedCount:number;nextCursor:string|null;coverageUntil:number;errors:{provider:string;code:string}[]}
interface Settings extends NotificationPolicy {configurationState:'ready'|'unreadable';nativeSupported:boolean;permissionState:string}
export interface NotificationRoute {center?:boolean;jobId?:string;moduleKey?:string;viewKey?:string;detail?:{operationKey:string;entityId:string}}
const operation='platform.notifications.';
const pageArgs={feed:'pending',limit:10};
const statusLabels:Record<string,MessageKey>={
 accepted:'workbench.reminderDelivered',unknown:'workbench.systemDeliveryUnconfirmed',unavailable:'workbench.systemNotificationUnavailableReminderKept',
 failed:'workbench.systemNotificationFailed',missed:'workbench.reminderTimePassed','permission-denied':'workbench.systemNotificationPermissionDenied',dispatching:'workbench.submitting',
};
const feeds:Record<Feed,MessageKey>={pending:'workbench.notificationPending',upcoming:'workbench.notificationUpcoming',history:'workbench.notificationHistory'};
export const notificationTime=(locale:Locale,time:number)=>new Intl.DateTimeFormat(locale==='zh'?'zh-CN':'en',{month:'short',day:'numeric',hour:'2-digit',minute:'2-digit'}).format(time);
const sidebarOpener=()=>document.querySelector<HTMLButtonElement>('[data-rf-part=workspaces-entry]');

export function ReminderPreview({locale,fireAt,provider,id,registered}:{locale:Locale;fireAt:string;provider:string;id:string;registered:boolean}){
 const [conflict,setConflict]=useState<NotificationConflicts>();
 const valid=Number.isFinite(Date.parse(fireAt));
 useEffect(()=>{
  setConflict(undefined);
  if(!valid)return;
  let active=true;
  const delay=setTimeout(()=>{
   void nativeInvoke<NotificationConflicts>(operation+'conflicts',{fireAt,excludeProvider:provider,excludeNotificationId:id})
    .then(value=>{if(active)setConflict(value);}).catch(()=>{});
  },160);
  return()=>{active=false;clearTimeout(delay);};
 },[valid,fireAt,provider,id]);
 return <>
  {valid&&registered&&<span data-rf-ui="help">{translate(locale,'workbench.notificationRegistered',[notificationTime(locale,Date.parse(fireAt))])}</span>}
  {!!conflict?.count&&<span data-rf-ui="help">{translate(locale,'workbench.notificationCollision',[conflict.count,conflict.items[0]?.title[locale]??''])}</span>}
 </>;
}

function dayGroup(now:Date,stamp:number):MessageKey{
 const tomorrow=new Date(now.getFullYear(),now.getMonth(),now.getDate()+1),nextDay=new Date(now.getFullYear(),now.getMonth(),now.getDate()+2);
 const nextWeek=new Date(now.getFullYear(),now.getMonth(),now.getDate()+7-(now.getDay()+6)%7);
 return stamp<+tomorrow?'workbench.notificationToday':stamp<+nextDay?'workbench.notificationTomorrow':
  stamp<+nextWeek?'workbench.notificationThisWeek':'workbench.notificationLater';
}

function Center({locale,feed,error,highlight,pendingRefresh,onRetry,onOpen}:{locale:Locale;feed?:Page;error:boolean;highlight:string;pendingRefresh:number;onRetry:()=>void;onOpen:(jobId:string)=>void}){
 const [history,setHistory]=useState(false),[pages,setPages]=useState<Partial<Record<Feed,Page>>>({}),[settings,setSettings]=useState<Settings>();
 const [fault,setFault]=useState(false),[revision,retry]=useState(0),[busy,setBusy]=useState(false);
 const live=useRef(true),epoch=useRef(0),row=useRef<HTMLButtonElement>(null);
 const now=new Date();
 useEffect(()=>{live.current=true;return()=>{live.current=false;};},[]);
 useEffect(()=>{
  const sequence=++epoch.current;
  const query=history?'history':'upcoming';
  setFault(false);
  void nativeInvoke<Page>(operation+'list',{feed:query,limit:10}).then(page=>{if(epoch.current===sequence)setPages(old=>({...old,[query]:page}));}).catch(()=>{if(epoch.current===sequence)setFault(true);});
  void nativeInvoke<Settings>(operation+'settings',{}).then(value=>{if(epoch.current===sequence)setSettings(value);}).catch(()=>{if(epoch.current===sequence)setFault(true);});
  return()=>{epoch.current++;};
 },[history,pendingRefresh,revision]);
 useEffect(()=>{if(feed)setPages(old=>({...old,pending:feed}));},[feed]);
 useEffect(()=>{row.current?.focus({preventScroll:true});},[highlight,pages.pending,pages.upcoming,pages.history]);
 const refresh=()=>{retry(value=>value+1);onRetry();};
 const more=async(key:Feed)=>{
  const cursor=pages[key]?.nextCursor;
  if(!cursor||busy)return;
  setBusy(true);
  setFault(false);
  const sequence=epoch.current;
  try{
   const page=await nativeInvoke<Page>(operation+'list',{feed:key,limit:10,cursor});
   if(live.current&&epoch.current===sequence)setPages(old=>({...old,[key]:{...page,items:[...(old[key]?.items??[]),...page.items.filter(item=>!old[key]?.items.some(previous=>previous.jobId===item.jobId))]}}));
  }catch{if(live.current)setFault(true);}
  finally{if(live.current)setBusy(false);}
 };
 const dismiss=async(item:Notice)=>{
  if(busy)return;
  setBusy(true);
  setFault(false);
  try{
   await nativeInvoke(operation+'dismiss',{jobId:item.jobId,state:item.state});
   if(live.current)setPages(old=>old.pending?{...old,pending:{...old.pending,items:old.pending.items.filter(row=>row.jobId!==item.jobId)}}:old);
   onRetry();
  }catch{if(live.current)setFault(true);}
  finally{if(live.current)setBusy(false);}
 };
 const renderFeed=(key:Feed)=>{
  const page=pages[key];
  let group:MessageKey|undefined;
  return <section key={key} aria-label={translate(locale,feeds[key])}>
   <h4>{translate(locale,feeds[key])}</h4>
   {key==='upcoming'&&page&&<p data-rf-ui="help">{translate(locale,'workbench.notificationCoverage',[notificationTime(locale,page.coverageUntil)])}</p>}
   {!page&&!fault&&!error&&<p role="status">{translate(locale,'workbench.loadingNotifications')}</p>}
   {page&&!page.items.length&&!page.errors.length&&<p data-rf-ui="help">{translate(locale,key==='upcoming'?'workbench.notificationNoUpcoming':key==='history'?'workbench.notificationNoHistory':'workbench.noUnreadNotifications')}</p>}
   <ul data-rf-part="notification-list">{page?.items.map(item=>{
    const next=key==='upcoming'?dayGroup(now,item.fireAt):undefined;
    const heading=next&&next!==group?translate(locale,next):undefined;
    group=next;
    const label=statusLabels[item.deliveryState];
    return <li key={item.jobId}>
     {heading&&<p data-rf-part="notification-day">{heading}</p>}
     <article>
      <button ref={highlight===item.jobId?row:undefined} type="button" onClick={()=>onOpen(item.jobId)} data-rf-variant="ghost" data-rf-part="notification-card">
       <span data-rf-part="notification-source"><Icon name={moduleIcon(item.provider)} size={16}/>{translate(locale,item.provider==='tasks'?'workbench.notificationSourceTasks':item.provider==='calendar'?'workbench.calendar':'workbench.notificationSourceExtension',item.provider==='tasks'||item.provider==='calendar'?[]:[item.provider])}</span>
       <strong>{item.payload.title[locale]}</strong>
       {key!=='upcoming'&&item.payload.body[locale]&&<span>{item.payload.body[locale]}</span>}
       <span data-rf-part="notification-actions">
        <time dateTime={new Date(item.fireAt).toISOString()}>{notificationTime(locale,item.fireAt)}</time>
        {item.conflictCount&&<span data-rf-ui="badge" data-rf-size="sm">{translate(locale,'workbench.notificationSameTime',[item.conflictCount])}</span>}
       </span>
       {label&&<span data-rf-ui="help">{translate(locale,label)}</span>}
      </button>
      {key==='pending'&&item.status!=='dispatching'&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void dismiss(item)}>{translate(locale,'workbench.markRead')}</button>}
     </article>
    </li>;
   })}</ul>
   {page?.nextCursor&&<button type="button" data-rf-variant="text" disabled={busy} aria-busy={busy} onClick={()=>void more(key)}>{translate(locale,'workbench.moreNotifications')}</button>}
  </section>;
 };
 const denied=mobileHost&&(settings?.permissionState==='denied'||settings?.permissionState==='channel-disabled');
 const stale=[...new Set(Object.values(pages).flatMap(page=>page.errors.map(issue=>issue.provider)))];
 return <section tabIndex={-1} data-rf-part="notification-center" aria-label={translate(locale,'workbench.notifications')}>
  <header><h3>{translate(locale,'workbench.notifications')}</h3><button type="button" data-rf-variant="text" onClick={()=>setHistory(value=>!value)}>{translate(locale,history?'workbench.notificationCurrent':'workbench.notificationHistory')}</button></header>
  {settings?.configurationState==='ready'&&!settings.enabled&&<p data-rf-ui="help">{translate(locale,'workbench.notificationPaused')}</p>}
  {mobileHost&&settings?.enabled&&settings.backgroundPlanExpired&&<p data-rf-ui="help">{translate(locale,'workbench.notificationAlarmPlanExpired')}</p>}
  {denied&&<div data-rf-ui="help"><span>{translate(locale,settings.permissionState==='denied'?'workbench.systemNotificationPermissionDenied':'workbench.notificationChannelDisabled')}</span><button type="button" data-rf-variant="text" onClick={()=>void openMobileNotificationSettings().catch(()=>setFault(true))}>{translate(locale,'workbench.notificationSystemSettings')}</button></div>}
  {(error||fault||!!feed?.unconfirmedCount||stale.length>0)&&<div data-rf-ui="alert" data-rf-tone="warning" role="alert">
   <p>{translate(locale,'workbench.notificationStateIsUnconfirmedRefreshToCheck')}</p>{stale.length>0&&<p>{stale.join(' · ')}</p>}
   <button type="button" data-rf-variant="text" onClick={refresh}>{translate(locale,'workbench.refresh')}</button>
  </div>}
  {history?renderFeed('history'):<>{renderFeed('pending')}{renderFeed('upcoming')}</>}
 </section>;
}

async function claimToast(jobId:string,active:()=>boolean):Promise<boolean>{
 if(window.reeflat?.notificationPolicy||mobileHost)return true;
 if(!navigator.locks)return false;
 return navigator.locks.request('reeflat-reminder-toast',()=>{
  if(!active()||document.hidden)return false;
  const key='reeflat-reminder-toast';
  const previous=JSON.parse(localStorage.getItem(key)??'[]') as string[];
  if(previous.includes(jobId))return false;
  localStorage.setItem(key,JSON.stringify([...previous.slice(-63),jobId]));
  return true;
 });
}

function useNotificationChanges(handler:()=>void){
 const latest=useRef(handler);
 latest.current=handler;
 useEffect(()=>{
  const refresh=()=>{if(!document.hidden)latest.current();};
  const stop=window.reeflat?.notificationPolicy?.onChange(refresh);
  const mobileStop=mobileHost?onMobileNotificationChange(refresh):undefined;
  document.addEventListener('visibilitychange',refresh);
  return()=>{stop?.();mobileStop?.();document.removeEventListener('visibilitychange',refresh);};
 },[]);
}

export function NotificationCenterControl({locale,ready,compact=false,navigate,reveal}:{locale:Locale;ready:boolean;compact?:boolean;navigate:(route:NotificationRoute)=>Promise<void>;reveal?:()=>Promise<void>}){
 const [feed,setFeed]=useState<Page>(),[error,setError]=useState(false),[revision,retry]=useState(0),[refreshCount,refresh]=useState(0),[highlight,setHighlight]=useState('');
 const session=useContext(MobileRefresh);
 const entry=useRef<HTMLSpanElement>(null),dialog=useRef<DialogControl>(null),language=useRef(locale),navigation=useRef(navigate);
 const revealBell=useRef(reveal);
 const [retainCenter,setRetainCenter]=useState(false);
 const returning=useRef(false),deferred=useRef<ReturnType<typeof notify>|null>(null);
 revealBell.current=reveal;
 language.current=locale;
 navigation.current=navigate;
 const action=useRef<(input:{jobId:string}|{token:string})=>Promise<void>>(async()=>{});
 const showCenter=useRef<()=>void>(null);
 action.current=async input=>{
  let jobId:string|undefined;
  const fromCenter=compact&&'jobId' in input&&!!document.querySelector('[data-rf-part=notification-center]');
  try{
   const route=await nativeInvoke<NotificationRoute>(operation+'open',input);
   jobId=route.jobId??('jobId' in input?input.jobId:undefined);
   if(route.center){
    setHighlight(route.jobId??'');
    showCenter.current?.();
    return;
   }
   const center=document.querySelector<HTMLElement>('[data-rf-part=notification-center]');
   if(center){
    if(!canAnchorLayer(center))throw Error('navigation_unavailable');
    if(fromCenter){returning.current=true;setRetainCenter(true);}
    dialog.current?.close();
    const until=performance.now()+1000;
    while(center.isConnected&&performance.now()<until)await new Promise(resolve=>setTimeout(resolve,20));
    if(center.isConnected)throw Error('navigation_unavailable');
   }
   const deadline=performance.now()+8000;
   for(;;){
    try{await navigation.current(route);break;}
    catch(error){
     if(!mobileHost||!('token' in input)||!route.jobId||!showCenter.current||performance.now()>=deadline||
      !(error instanceof Error)||!['navigation_unavailable','component_unavailable'].includes(error.message))throw error;
     await new Promise(resolve=>setTimeout(resolve,100));
     const current=await nativeInvoke<NotificationRoute>(operation+'open',{jobId:route.jobId});
     if(current.moduleKey!==route.moduleKey||current.viewKey!==route.viewKey||
      current.detail?.operationKey!==route.detail?.operationKey||current.detail?.entityId!==route.detail?.entityId)throw error;
    }
   }
  }catch(cause){
   if(compact&&jobId&&cause instanceof Error&&['protected_input','navigation_unavailable'].includes(cause.message)){
    const pendingId=jobId;
    deferred.current?.close();
    const notice=notify(translate(language.current,'workbench.resolveUnsavedPanelInputFirst'),{duration:0,key:'pending-notification'});
    deferred.current=notice;
    const open=document.createElement('button');
    open.type='button';open.dataset.rfVariant='text';open.textContent=translate(language.current,'workbench.notificationView');
    open.onclick=()=>{notice.close();void action.current({jobId:pendingId});};
    notice.element.insertBefore(open,notice.element.lastElementChild);
    return;
   }
   if(compact&&!fromCenter&&entry.current?.getClientRects().length)showCenter.current?.();
   notify(translate(language.current,'workbench.notificationTargetUnavailable'),{key:'reminder-target-unavailable'});
  }finally{
   if(fromCenter&&returning.current)requestAnimationFrame(()=>showCenter.current?.());
  }
 };
 useEffect(()=>{
  if(!ready){setFeed(undefined);return;}
  let active=true,stop:(()=>Promise<void>)|undefined;
  const since=Date.now(),seen=new Set<string>(),notices=new Set<ReturnType<typeof notify>>();
  let reading:Promise<Page>|undefined,received=0;
  const summary=()=>reading??=nativeInvoke<Page>(operation+'list',pageArgs).finally(()=>{reading=undefined;});
  const manual=async(signal:AbortSignal)=>{
   const previous=received;
   const page=await summary();
   if(active&&!signal.aborted&&received===previous){setFeed(page);setError(false);}
  };
  if(session)session.notifications=manual;
  const accept=async(page:Page,initial=false)=>{
   if(!active)return;
   received++;
   setFeed(page);
   setError(false);
   if(!initial)refresh(value=>value+1);
   for(const item of page.items){
    if(!active)return;
    if(seen.has(item.jobId)||item.status==='dispatching')continue;
    seen.add(item.jobId);
    if(initial||document.hidden||item.fireAt<since-1500||!['unavailable','permission-denied','failed'].includes(item.status))continue;
    for(const toast of notices)if(!toast.element.isConnected)notices.delete(toast);
    if(notices.size>=3||!await claimToast(item.jobId,()=>active).catch(()=>false)||!active||document.hidden)continue;
    try{
     const locale=language.current;
     const toast=notify(item.payload.title[locale],{key:'reminder-'+item.jobId,duration:9000});
     const open=document.createElement('button');
     open.type='button';open.dataset.rfVariant='text';open.textContent=translate(locale,'workbench.notificationView');
     open.addEventListener('click',()=>{toast.close();void action.current({jobId:item.jobId});});
     toast.element.insertBefore(open,toast.element.lastElementChild);
     notices.add(toast);
    }catch(cause){if(!(cause instanceof Error)||cause.message!=='notification_limit')throw cause;}
   }
  };
  if(mobileHost){
   let flight=false;
   const load=async(initial=false)=>{
    if(!active||document.hidden||flight)return;
    flight=true;
    try{await accept(await summary(),initial);}
    catch{if(active)setError(true);}
    finally{flight=false;}
   };
   const resumed=()=>void load();
   const off=onMobileNotificationChange(resumed);
   document.addEventListener('visibilitychange',resumed);
   void load(true);
   return()=>{active=false;if(session?.notifications===manual)session.notifications=undefined;off();document.removeEventListener('visibilitychange',resumed);for(const toast of notices)toast.close();};
  }
  void watchOperation<Page>((method,input)=>{
   if(!active&&method!=='platform.events.close')throw Error('subscription_closed');
   return nativeInvoke(method,input);
  },operation+'list',pageArgs,accept,()=>{if(active)setError(true);}).then(handle=>{
   if(active){stop=handle.stop;void accept(handle.value,true);}else void handle.stop().catch(()=>{});
  }).catch(async()=>{
   if(!active)return;
   try{await accept(await summary(),true);}catch{if(active)setError(true);}
  });
  return()=>{active=false;if(session?.notifications===manual)session.notifications=undefined;void stop?.().catch(()=>{});for(const toast of notices)toast.close();};
 },[ready,revision,session]);
 useEffect(()=>{
  if(!ready)return;
  let pending=false;
  const open=()=>{
   if(!pending)return;
   const bell=entry.current?.querySelector('button');
   if(!bell||!canAnchorLayer(bell))return;
   if(!bell.getClientRects().length){if(!revealBell.current)sidebarOpener()?.click();return;}
   pending=false;
   dialog.current?.open();
  };
  showCenter.current=()=>{
   pending=true;
   if(revealBell.current&&!entry.current?.querySelector('button')?.getClientRects().length){
    void revealBell.current().then(()=>requestAnimationFrame(open)).catch(()=>{pending=false;});
   }else open();
  };
  const unobserve=observeLayers(open);
  const activate=(token:string)=>void action.current({token});
  const stop=mobileHost?onMobileNotificationActivate(activate):window.reeflat?.notifications?.onActivate(activate);
  return()=>{pending=false;deferred.current?.close();stop?.();unobserve();showCenter.current=null;};
 },[ready]);
 const count=feed?.unreadCount??0;
 const label=translate(locale,'workbench.notifications')+(count?translate(locale,'workbench.unreadNotifications',[count]):'');
 const returnFocus=()=>{const bell=entry.current?.querySelector('button');return bell?.getClientRects().length?bell:sidebarOpener()??false;};
 const content=()=><Center locale={locale} feed={feed} error={error} highlight={highlight} pendingRefresh={refreshCount} onRetry={()=>retry(value=>value+1)} onOpen={jobId=>{if(compact)setHighlight(jobId);void action.current({jobId});}}/>;
 return <span ref={entry} data-rf-part="notification-entry"><DialogTrigger label={label} disabled={!ready} variant="ghost" size="icon" control={dialog} toggleOnClick
  options={{position:compact?'bottom':'anchor-side',width:compact?undefined:400,initialFocus:'[data-rf-part=notification-center]',returnFocus}}
  onActivate={()=>{if(returning.current){returning.current=false;setRetainCenter(false);return;}setHighlight('');refresh(value=>value+1);}}
  content={retainCenter?content():content}>
  <Icon name="reeflat-bell"/>{count>0&&<span data-rf-ui="badge" data-rf-size="sm" data-rf-tone="info" aria-hidden="true">{count>9?'9+':count}</span>}
 </DialogTrigger></span>;
}

export function NotificationSettings({locale,active}:{locale:Locale;active:boolean}){
 const [value,setValue]=useState<Settings>(),[draft,setDraft]=useState<Partial<NotificationPolicy>>(),[busy,setBusy]=useState(false),[blocked,setBlocked]=useState(false),[error,setError]=useState(false);
 const live=useRef(true),working=useRef(false),refreshPending=useRef(false),changed=useRef(false);
 const canConfigure=mobileHost||!!window.reeflat?.notificationPolicy;
 useEffect(()=>{live.current=true;return()=>{live.current=false;};},[]);
 const read=async()=>{
  if(working.current){refreshPending.current=true;return;}
  working.current=true;
  setBusy(true);
  try{
   const result=await nativeInvoke<Settings>(operation+'settings',{});
   const installed=mobileHost?await readMobileNotificationPolicy():await window.reeflat?.notificationPolicy?.read();
   if(live.current){
    const policy=installed?.ok?installed.result:undefined;
    setValue(policy?{...result,...policy,configurationState:'ready'}:result);
    setError(!policy&&canConfigure||result.configurationState!=='ready'&&!policy);
    if(changed.current&&policy)setBlocked(false);
   }
  }catch{if(live.current)setError(true);}
  finally{working.current=false;if(live.current)setBusy(false);}
 };
 useEffect(()=>{if(active)void read();},[active]);
 useNotificationChanges(()=>{if(active){changed.current=true;void read();}});
 const change=async(field:'enabled'|'showPreview',selected:boolean)=>{
  if(!value||working.current||blocked)return;
  const next={state:value.state,enabled:value.enabled,showPreview:value.showPreview,[field]:selected};
  working.current=true;
  changed.current=false;
  setBusy(true);
  setDraft({[field]:selected});
  try{
   const reply=mobileHost?await writeMobileNotificationPolicy(next):await window.reeflat?.notificationPolicy?.configure(next);
   if(!reply?.ok||!reply.result)throw Error('notification_policy_unavailable');
   if(live.current){setValue({...value,...reply.result});setDraft(undefined);setError(false);}
   if(live.current&&mobileHost&&field==='enabled'&&selected&&!value.enabled&&reply.result.permissionState==='denied'){
    const {permissionState}=await requestMobileNotificationPermission();
    if(live.current)setValue(current=>current&&{...current,permissionState});
   }
  }catch{if(live.current){setBlocked(true);setError(true);}}
  finally{
   working.current=false;
   if(live.current){setBusy(false);if(refreshPending.current){refreshPending.current=false;void read();}}
  }
 };
 return <>
  {(['enabled','showPreview'] as const).map(field=><label key={field} data-rf-part="setting-toggle" data-rf-settings-pending={!!draft&&busy||undefined}>
   <span data-rf-part="setting-copy">{translate(locale,field==='enabled'?'workbench.reminders':'workbench.notificationPreview')}</span>
   <input type="checkbox" role="switch" checked={draft?.[field]??value?.[field]??false} disabled={!value||busy||blocked||!canConfigure} onChange={event=>void change(field,event.target.checked)}/>
  </label>)}
  {!canConfigure&&<p data-rf-ui="help">{translate(locale,'workbench.notificationInstallationOnly')}</p>}
  {mobileHost&&value&&<div data-rf-part="settings-feedback">
   <p>{translate(locale,value.permissionState==='granted'?'workbench.notificationGranted':value.permissionState==='channel-disabled'?'workbench.notificationChannelDisabled':'workbench.systemNotificationPermissionDenied')}</p>
   {value.permissionState!=='granted'&&<button type="button" data-rf-variant="text" onClick={()=>void openMobileNotificationSettings().catch(()=>setError(true))}>{translate(locale,'workbench.notificationSystemSettings')}</button>}
   {(draft?.enabled??value.enabled)&&value.exactAlarmState==='granted'&&<p>{translate(locale,'workbench.notificationExactAlarmGranted')}</p>}
   {(draft?.enabled??value.enabled)&&value.exactAlarmState==='denied'&&<>
    <p>{translate(locale,'workbench.notificationExactAlarmDenied')}</p>
    <button type="button" data-rf-variant="text" onClick={()=>void openMobileExactAlarmSettings().catch(()=>setError(true))}>{translate(locale,'workbench.notificationExactAlarmSettings')}</button>
   </>}
  </div>}
  {(error||blocked)&&<div data-rf-part="settings-feedback">
   {error&&<p role="alert">{translate(locale,'workbench.notificationSettingsAreUnconfirmedYourOriginalChoiceIs')}</p>}
   {error&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void read()}>{translate(locale,'workbench.checkState')}</button>}
   {blocked&&!error&&<button type="button" data-rf-variant="text" onClick={()=>{setDraft(undefined);setBlocked(false);}}>{translate(locale,'workbench.useCurrentState')}</button>}
  </div>}
 </>;
}
