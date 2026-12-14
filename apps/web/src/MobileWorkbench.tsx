import {translate} from '../../../packages/i18n/messages.mts';
import {useUpdate} from './updates';
import {hasUpdate} from './update-state';
import {useEffect,useLayoutEffect,useRef,useState,useSyncExternalStore,type MouseEvent,type ReactNode,type RefObject} from 'react';
import type {PluginRow} from './native';
import {BeforePluginStop,PluginPanel,viewIdentity,type MobileEntry} from './PluginManager';
import {mobileHost} from './mobile';
import {layerState,observeLayers,notify} from '../../../sdk/plugin/ui.js';
import {Icon} from '../../../sdk/plugin/icons-react';
import {mobilePressFeedback} from '../../../sdk/plugin/page-react';
import {MobileSettings} from './MobileSettings';
import {useSyncStatus} from './SyncStatus';
import {MobileBento} from './MobileBento';
import {PluginAppIcon} from './PluginAppIcon';
import {useMobileHome} from './useMobileHome';
import {HomeRefresh,MobileRefresh} from './mobile-refresh';
import {bindHomePull,type PullPhase} from './mobile-pull-refresh';
import {MobileHomeEditor} from './MobileHomeEditor';
import {MobileSearch} from './MobileSearch';
import type {SearchRoute} from './mobile-search';
import type {SettingsTab} from './SettingsWindow';
import {bindBackNavigation} from '../../../sdk/plugin/gestures.js';
import './mobile-more.css';

function enterLayer(shell:HTMLElement,part:string,step:number){
 const reduce=matchMedia('(prefers-reduced-motion:reduce)');
 if(reduce.matches||document.hidden||document.documentElement.dataset.rfFocusMode==='keyboard')return;
 const layer=shell.querySelector<HTMLElement>('[data-rf-part='+part+']');
 if(!layer)return;
 const style=getComputedStyle(shell);
 const raw=style.getPropertyValue('--rf-mobile-page-duration').trim();
 const duration=parseFloat(raw)*(raw.endsWith('ms')?1:1000);
 if(!(duration>0))return;
 const easing=style.getPropertyValue('--rf-mobile-page-easing').trim();
 const width=window.innerWidth;
 const slide=layer.animate([
  {transform:'translateX('+(step>0?6:-6)+'%)',opacity:.8},
  {transform:'translateX(0)',opacity:1},
 ],{duration:duration*.8,easing:CSS.supports('transition-timing-function',easing)?easing:'linear'});
 const events=new AbortController(),{signal}=events;
 const cancel=()=>{
  if(signal.aborted)return;
  events.abort();
  if(slide.playState!=='finished')slide.cancel();
  slide.effect=null;
 };
 window.addEventListener('resize',()=>{if(window.innerWidth!==width)cancel();},{signal});
 window.addEventListener('pagehide',cancel,{signal});
 document.addEventListener('visibilitychange',cancel,{signal});
 reduce.addEventListener('change',cancel,{signal});
 slide.finished.then(cancel,cancel);
 return cancel;
}

type Locale='zh'|'en';
type RegisterGuard=(id:string,guard:()=>Promise<boolean>)=>()=>void;
type PrimaryEntry=MobileEntry&{route:string;title:{zh:string;en:string};iconKey:string;row:PluginRow};
export interface MobileController {
 select:(id:string,handoff?:boolean,entity?:string)=>Promise<{active:()=>boolean;restore:()=>void}>;
 finishNavigation:()=>void;
 showHome:()=>Promise<void>;
 showComponents:()=>Promise<void>;
}
interface Props {
 context:string;records:PluginRow[];locale:Locale;paused:boolean;blocked:boolean;modalOpen:boolean;
 notifications:ReactNode;feedback:ReactNode;controller:RefObject<MobileController|null>;registerGuard:RegisterGuard;
 beforeChange:(ids:string[])=>Promise<boolean>;onSettings:()=>void;onExtensions:()=>void;onSync:()=>void;
 onOpen:(moduleKey:string,viewKey:string)=>Promise<void>;
 onSearchResult:(route:SearchRoute)=>Promise<void>;refresh:()=>Promise<void>;catalogFailed:boolean;
 settingsOpen:boolean;onSettingsChange:(open:boolean)=>void;settingsPath:(SettingsTab|null)[];settingsPending:boolean;onSettingsTab:(tab:SettingsTab|null)=>void;
 settingsContent:ReactNode;settingsFeedback:ReactNode;
}
const directory='more';
function primaryEntries(records:PluginRow[]){
 return records.filter(row=>row.installed&&row.enabled&&row.registered&&row.available!==false&&!row.issue).flatMap(row=>
  row.views.filter(view=>view.role==='primary'&&view.hosts.includes('mobilePage')&&view.available!==false).map(view=>{
   const entry={moduleKey:row.key,viewKey:view.key,mount:'mobilePrimary' as const};
   return {...entry,route:viewIdentity(entry),title:view.title,iconKey:view.iconKey,row};
  }));
}

function SyncEntry({context,locale,active,onSync}:{context:string;locale:Locale;active:boolean;onSync:()=>void}){
 const {status,failed}=useSyncStatus(context,active);
 const attention=status&&(status.conflicts||status.validationFailed||status.pendingMaterialization);
 const pending=status&&(status.pendingReceive||status.pendingSend);
 const label=translate(locale,'settings.section.sync')+' · '+translate(locale,failed?'sync.statusUnavailable':attention?'settings.syncNeedsAttention':pending?'settings.syncing':'sync.syncStatus');
 return <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={label} title={label} data-rf-part="mobile-sync-entry" onClick={onSync}>
  <Icon name="reeflat-sync"/>{(failed||!!attention||!!pending)&&<span aria-hidden="true" data-rf-part="mobile-sync-mark" data-attention={failed||!!attention||undefined}/>}
 </button>;
}

function MobileLibrary({entries,records,locale,onSelect,onExtensions,hidden}:{hidden:boolean;entries:PrimaryEntry[];records:PluginRow[];locale:Locale;onSelect:(route:string)=>void;onExtensions:()=>void}){
 const desktopOnly=records.filter(row=>row.installed&&!row.issue&&row.appIcon&&row.views.some(view=>view.hosts.includes('desktopCanvas'))&&!row.views.some(view=>view.hosts.includes('mobilePage')));
 return <div data-rf-part="mobile-library-scroll" hidden={hidden} inert={hidden||undefined}>
  <ul data-rf-ui="mobile-settings-group">
   {entries.map(entry=><li key={entry.route}><button type="button" data-rf-variant="ghost" onClick={()=>onSelect(entry.route)}>
    <PluginAppIcon row={entry.row} iconKey={entry.iconKey}/><span>{entry.title[locale]}</span><Icon name="reeflat-chevron-right"/>
   </button></li>)}
   {desktopOnly.map(row=><li key={row.key}><button type="button" data-rf-variant="ghost" disabled>
    <PluginAppIcon row={row} iconKey={row.views[0].iconKey}/><span>{row.name[locale]}</span><small>{translate(locale,'workbench.unavailableOnThisDevice3')}</small>
   </button></li>)}
   <li><button type="button" data-rf-variant="ghost" onClick={onExtensions}>
    <Icon name="reeflat-puzzle"/><span>{translate(locale,'workbench.mobileExtensions')}</span><Icon name="reeflat-chevron-right"/>
   </button></li>
  </ul>
 </div>;
}

function useHomeReturn(away:boolean){
 const home=useRef<HTMLElement>(null);
 const origin=useRef<{button:HTMLElement;cardId?:string;item?:string;scrollTop:number;listTop?:number}>(null);
 const remember=(event:MouseEvent<HTMLElement>)=>{
  const button=event.target instanceof Element&&event.target.closest<HTMLElement>('button');
  if(button&&button.closest('[data-rf-part=mobile-home-icons],[data-card-id],[data-rf-part=mobile-home-toolbar],[data-rf-part=home-edit]')){
   origin.current={button,cardId:button.closest<HTMLElement>('[data-card-id]')?.dataset.cardId,item:button.dataset.rfSummaryItem,scrollTop:event.currentTarget.scrollTop,listTop:button.closest('[data-rf-part=summary-content]')?.scrollTop};
  }
 };
 useLayoutEffect(()=>{
  const page=home.current,saved=origin.current;
  if(away||!page||!saved)return;
  origin.current=null;
  page.scrollTop=saved.scrollTop;
  const restore=()=>{
   if(document.activeElement!==document.body&&document.activeElement?.getClientRects().length&&!document.activeElement.closest('[data-rf-ui=mobile-nav]'))return true;
   const card=saved.cardId?page.querySelector<HTMLElement>('[data-card-id="'+CSS.escape(saved.cardId)+'"]'):null;
   const button=saved.button.isConnected?saved.button:saved.item?card?.querySelector<HTMLElement>('[data-rf-summary-item="'+CSS.escape(saved.item)+'"]'):card?.querySelector<HTMLElement>('h2 button');
   if(!button||button.matches(':disabled')||button.closest('[inert],[hidden]'))return false;
   const list=button.closest('[data-rf-part=summary-content]');
   if(list&&saved.listTop!==undefined)list.scrollTop=saved.listTop;
   button.focus({preventScroll:true});return true;
  };
  if(restore())return;
  const observer=new MutationObserver(()=>{if(restore())observer.disconnect();});
  observer.observe(page,{subtree:true,childList:true,attributes:true,attributeFilter:['disabled']});
  const timeout=window.setTimeout(()=>observer.disconnect(),3000);
  return()=>{observer.disconnect();window.clearTimeout(timeout);};
 },[away]);
 return {ref:home,onClickCapture:remember};
}
function markPointerFocus(){
 document.documentElement.dataset.rfFocusMode='pointer';
}
function bindMobileFocusMode(){
 const navigate=(event:KeyboardEvent)=>{
  if(!event.isTrusted||event.isComposing||event.altKey||event.ctrlKey||event.metaKey)return;
  if(['Tab','ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Home','End','PageUp','PageDown'].includes(event.key))document.documentElement.dataset.rfFocusMode='keyboard';
 };
 markPointerFocus();
 window.addEventListener('pointerdown',markPointerFocus,true);
 window.addEventListener('reeflat-back',markPointerFocus,true);
 window.addEventListener('keydown',navigate,true);
 return()=>{
  window.removeEventListener('pointerdown',markPointerFocus,true);
  window.removeEventListener('reeflat-back',markPointerFocus,true);
  window.removeEventListener('keydown',navigate,true);
  delete document.documentElement.dataset.rfFocusMode;
 };
}
function useBrowserBack(routed:boolean) {
 const layered=useSyncExternalStore(observeLayers,()=>layerState().count>0);
 const needed=routed||layered;
 const active=useRef(needed),moving=useRef(false);
 const reconcile=()=>{
  if(mobileHost||moving.current)return;
  if(active.current&&!history.state?.reeflatMobile)history.pushState({reeflatMobile:true},'');
  if(!active.current&&history.state?.reeflatMobile){moving.current=true;history.back();}
 };
 useLayoutEffect(()=>{
  if(mobileHost)return;
  let live=true;
  const back=async(event:PopStateEvent)=>{
   if(moving.current){moving.current=false;reconcile();return;}
   if(event.state?.reeflatMobile||!active.current){reconcile();return;}
   markPointerFocus();
   moving.current=true;
   let result:Promise<unknown>|undefined;
   if(layerState().count)window.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));
   else window.dispatchEvent(new CustomEvent('reeflat-navigate-back',{cancelable:true,detail:(pending:Promise<unknown>)=>{result=pending;}}));
   await result;
   requestAnimationFrame(()=>{if(live){moving.current=false;reconcile();}});
  };
  window.addEventListener('popstate',back);
  return()=>{live=false;window.removeEventListener('popstate',back);};
 },[]);
 useLayoutEffect(()=>{active.current=needed;reconcile();},[needed]);
}

type Visit={id:string;root?:boolean;entity?:string;trigger?:HTMLElement};
export function visitRoute(trail:Visit[],visit:Visit){
 if(visit.root)return [visit];
 return trail.at(-1)?.id===visit.id?trail:[...trail,visit];
}

function HomeRefreshControl({session,locale,enabled,canStart,inputs}:{
 session:HomeRefresh;locale:Locale;enabled:boolean;canStart:()=>boolean;inputs:Parameters<HomeRefresh['start']>[0];
}){
 const [message,setMessage]=useState<'refreshing'|'updated'|'incomplete'|'cardFailed'|'deferred'|'partial'>();
 const generation=useRef(0),timer=useRef<number|undefined>(undefined);
 const button=useRef<HTMLButtonElement>(null),motion=useRef<ReturnType<typeof bindHomePull>|null>(null);
 const [phase,setPhase]=useState<PullPhase>('idle');
 const reset=()=>{
  motion.current?.cancel();
  generation.current++;
  session.cancel();clearTimeout(timer.current);setMessage(undefined);
 };
 useLayoutEffect(()=>{
  if(!enabled){reset();return;}
  const hide=()=>{if(document.hidden)reset();};
  document.addEventListener('visibilitychange',hide);
  window.addEventListener('pagehide',reset);
  return ()=>{
   document.removeEventListener('visibilitychange',hide);
   window.removeEventListener('pagehide',reset);
   generation.current++;session.cancel();clearTimeout(timer.current);
  };
 },[enabled,session]);
 const start=()=>{
  if(!enabled||!canStart()||document.hidden||session.busy||layerState().count)return false;
  const round=++generation.current,started=performance.now();
  clearTimeout(timer.current);setMessage('refreshing');
  const done=(result:typeof message)=>{motion.current?.finish();setMessage(result);};
  timer.current=window.setTimeout(()=>done(undefined),3000);
  const finish=(result:Exclude<typeof message,'refreshing'>)=>{
   if(generation.current!==round)return;
   clearTimeout(timer.current);
   timer.current=window.setTimeout(()=>done(result),Math.max(0,480-(performance.now()-started)));
  };
  void session.start(inputs).then(result=>finish(result.failed?'cardFailed':result.incomplete?'incomplete':result.deferred?'deferred':result.skipped?'partial':'updated'),()=>finish('incomplete'));
  return true;
 };
 const latest=useRef({canStart,start});
 useLayoutEffect(()=>{latest.current={canStart,start};});
 useLayoutEffect(()=>{
  const page=button.current?.closest<HTMLElement>('[data-rf-part=mobile-home]');
  if(!page||!enabled)return;
  const binding=bindHomePull(page,()=>latest.current.canStart()&&!session.busy&&!layerState().count,setPhase,()=>latest.current.start());
  motion.current=binding;
  const off=observeLayers(()=>{if(layerState().count)binding.cancel();});
  return ()=>{off();binding.close();motion.current=null;};
 },[session,enabled]);
 const action=phase==='pulling'?'pull':phase==='armed'?'release':message;
 return <>
  <button ref={button} type="button" data-rf-part="home-refresh" disabled={!enabled} onClick={start}>{translate(locale,'mobileHome.refresh')}</button>
  <span role="status" aria-live="polite" data-rf-part="mobile-home-pull" data-refresh={message} data-phase={phase}>
   {(phase==='pulling'||phase==='armed'||message==='refreshing')&&<Icon name={message==='refreshing'?'reeflat-refresh':'reeflat-chevron-down'} size={16}/>}
   {action&&translate(locale,`mobileHome.${action}`)}
  </span>
 </>;
}

export function MobileWorkbench({context,records,locale,paused,blocked,modalOpen,notifications,feedback,controller,registerGuard,beforeChange,onSettings,onExtensions,onSync,onOpen,onSearchResult,refresh,catalogFailed,settingsOpen,onSettingsChange,settingsPath,settingsPending,onSettingsTab,settingsContent,settingsFeedback}:Props){
 const updateAvailable=hasUpdate(useUpdate());
 const [trail,setTrail]=useState<Visit[]>([]),[held,setHeld]=useState<string>(),[settingsPresent,setSettingsPresent]=useState(false);
 const [search,setSearch]=useState(false),[dialogTarget,setDialogTarget]=useState(false);
 const openingResult=useRef(false),composing=useRef(false);
 const root=useRef<HTMLElement>(null),visited=useRef(new Map<string,PrimaryEntry>()),flight=useRef(false);
 const trigger=useRef<HTMLElement|null>(null),settingsTrigger=useRef<HTMLElement|null>(null);
 const entries=paused?[]:primaryEntries(records);
 const ordered=(keys:readonly string[])=>keys.flatMap(key=>entries.find(entry=>entry.route===key)??[]);
 const home=useMobileHome(locale,registerGuard,beforeChange);
 const [session]=useState(()=>new HomeRefresh());
 const tabs=ordered(home.layout?.tabs??[]);
 const icons=ordered(home.layout?.icons??[]);
 const current=trail.at(-1),selected=current?.id;
 const secondary=!!current&&!current.root;
 const covered=settingsOpen||settingsPresent;
 const searchVisible=search&&(!selected||dialogTarget);
 const homeVisible=!selected&&!covered&&!home.editor&&!search;
 const homeReturn=useHomeReturn(!!selected||!!home.editor||search||covered);
 const latest=useRef({trail,entries,covered});
 useLayoutEffect(()=>{
  latest.current={trail,entries,covered};
  const valid=trail.filter(visit=>visit.id===directory||entries.some(entry=>entry.route===visit.id));
  if(valid.length!==trail.length)setTrail(valid);
 },[trail,records,paused,covered]);
 const restore=(node?:HTMLElement|null)=>requestAnimationFrame(()=>{
  if(node?.isConnected&&!node.closest('[inert],[hidden]')&&!layerState().count)node.focus({preventScroll:true});
 });
 useLayoutEffect(()=>{
  if(covered||!settingsTrigger.current)return;
  restore(settingsTrigger.current);
  settingsTrigger.current=null;
 },[covered]);
 const protect=()=>{
  if(!composing.current&&!blocked&&!modalOpen&&!settingsPending&&!root.current?.querySelector('[data-rf-settings-pending]'))return true;
  notify(translate(locale,'workbench.resolveUnsavedPanelInputFirst'),{key:'mobile-protected'});
  return false;
 };
 const navigate=async(next:Visit[],handoff=false)=>{
  if(home.editor||flight.current||blocked||modalOpen||covered||held||composing.current||latest.current.trail!==trail)throw Error('navigation_unavailable');
  const valid=()=>!!root.current&&!latest.current.covered&&latest.current.trail===trail;
  if(selected!==next.at(-1)?.id){
   flight.current=true;
   try{
    if(selected&&selected!==directory&&!await beforeChange([selected]))throw Error('protected_input');
    if(!valid())throw Error('navigation_unavailable');
    const id=next.at(-1)?.id,entry=latest.current.entries.find(item=>item.route===id);
    if(id&&id!==directory&&!entry)throw Error('component_unavailable');
    if(handoff)setHeld(selected);
    if(entry)visited.current.set(entry.route,entry);
    if(next.length<trail.length)restore(current?.trigger);
    setTrail(next);
   }finally{flight.current=false;}
  }
 };
 const select=async(id:string,handoff=false,entity?:string)=>{
  const next=visitRoute(trail,{id,entity,trigger:trigger.current??undefined});
  await navigate(next,handoff);
  const target=selected===id?trail:next;
  return {
   active:()=>!!root.current&&latest.current.trail===target&&!latest.current.covered,
   restore:()=>{if(root.current&&latest.current.trail===target&&target!==trail){setTrail(trail);restore(target.at(-1)?.trigger);}}
  };
 };
 const showHome=async()=>{await navigate([]);setSearch(false);};
 const closeSearch=()=>{if(!openingResult.current&&!modalOpen&&!composing.current)setSearch(false);};
 const back=async()=>{if(!openingResult.current)await navigate(trail.slice(0,-1));};
 const showResult=async(route:SearchRoute)=>{
  if(openingResult.current)throw Error('navigation_unavailable');
  openingResult.current=true;
  setDialogTarget(!route.focus);
  try{await onSearchResult(route);}
  finally{openingResult.current=false;setDialogTarget(false);}
 };
 const showComponents=()=>navigate(visitRoute(trail,{id:directory,trigger:trigger.current??undefined}));
 const go=(id:string)=>void select(id).catch(()=>{});
 useLayoutEffect(()=>{controller.current={select,finishNavigation:()=>setHeld(undefined),showHome,showComponents};return()=>{controller.current=null;};});
 useLayoutEffect(bindMobileFocusMode,[]);
 const depth=trail.filter(visit=>!visit.root).length+Number(search)+Number(!!home.editor);
 const previousDepth=useRef(depth);
 const part=home.editor?'mobile-home-editor':searchVisible?'mobile-search':'mobile-pages';
 useLayoutEffect(()=>{
  const step=depth-previousDepth.current;
  previousDepth.current=depth;
  if(step&&!covered&&root.current)return enterLayer(root.current,part,step);
 },[depth,part,covered]);
 useBrowserBack(!!selected||covered||!!home.editor||search);
 useLayoutEffect(()=>{
  const node=root.current;
  if(!node||covered)return;
  if(home.editor)return bindBackNavigation(node,home.cancel,()=>true);
  if(searchVisible)return bindBackNavigation(node,closeSearch,()=>true);
  if(selected)return bindBackNavigation(node,back,()=>true);
 });
 useEffect(()=>{
  const escape=(event:KeyboardEvent)=>{
   if(event.key!=='Escape'||event.isComposing||event.defaultPrevented||event.repeat||layerState().count||covered)return;
   if(!window.dispatchEvent(new Event('reeflat-navigate-back',{cancelable:true})))event.preventDefault();
  };
  window.addEventListener('keydown',escape);
  return()=>window.removeEventListener('keydown',escape);
 },[covered]);
 const pageTitle=(id?:string)=>id===directory?translate(locale,'workbench.mobileComponents'):id&&visited.current.get(id)?.title[locale];
 const title=pageTitle(selected);
 const editHome=<button type="button" data-rf-part="home-edit" data-rf-variant={home.attention?undefined:'ghost'} disabled={blocked} onClick={home.start}><Icon name="reeflat-rename" size={16}/>{home.label}</button>;
 const homeLabel=translate(locale,'workbench.mobileHome'),moreLabel=translate(locale,'workbench.more');
 const source=searchVisible?translate(locale,'workbench.mobileSearch'):title||homeLabel;
 const parent=pageTitle(trail.at(-2)?.id)||(search?translate(locale,'workbench.mobileSearch'):homeLabel);
 return <section {...mobilePressFeedback} ref={root} onCompositionStartCapture={()=>{composing.current=true;}} onCompositionEndCapture={()=>{composing.current=false;}}
  onClickCapture={event=>{if(!covered&&event.target instanceof Element)trigger.current=event.target.closest<HTMLElement>('button,a,[tabindex]');}} data-rf-ui="mobile-shell" data-panel-headers="hidden" aria-label={translate(locale,'workbench.mobileWorkbench')}>
  <div data-rf-part="mobile-page-base" inert={covered||!!home.editor||searchVisible&&!selected||undefined}>
   <div data-rf-part="mobile-pages" data-secondary={secondary||undefined}>
    {secondary&&<header data-rf-ui="mobile-page-header">
     <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(locale,'workbench.mobileBackTo',[parent])} onClick={()=>window.dispatchEvent(new Event('reeflat-navigate-back',{cancelable:true}))}><Icon name="reeflat-chevron-left"/></button>
     <h2>{title}</h2>
    </header>}
    {feedback}
    <section {...homeReturn} data-rf-part="mobile-home" hidden={!!selected} aria-label={homeLabel}>
     <MobileRefresh value={session}>
     <HomeRefreshControl session={session} locale={locale} enabled={homeVisible&&!blocked&&!modalOpen&&!settingsPending&&!held&&!paused}
      canStart={()=>!flight.current&&!composing.current&&!openingResult.current}
      inputs={{layout:home.layout,records,catalogFailed,refreshSnapshot:home.refreshSnapshot,refresh}}/>
     <div data-rf-part="mobile-home-content">
     <header data-rf-part="mobile-home-toolbar">
      <button type="button" data-rf-variant="ghost" data-rf-size="icon" data-rf-part="mobile-settings-entry" data-update-available={updateAvailable||undefined} aria-label={translate(locale,'workbench.settings')+(updateAvailable?' · '+translate(locale,'settings.updateBadge'):'')} title={translate(locale,'workbench.settings')} onClick={onSettings}><Icon name="reeflat-settings"/></button>
      <button type="button" data-rf-variant="ghost" data-rf-part="mobile-home-search" disabled={blocked} onClick={()=>setSearch(true)}>
       <Icon name="reeflat-search"/><span>{translate(locale,'workbench.mobileSearch')}</span>
      </button>
      <SyncEntry context={context} locale={locale} active={homeVisible} onSync={onSync}/>
      <div data-rf-part="mobile-notifications">{notifications}</div>
     </header>
     {home.attention&&editHome}
     <nav data-rf-part="mobile-home-icons" aria-label={translate(locale,'workbench.mobileComponents')}>
      {icons.map(entry=><button key={entry.route} type="button" data-plugin-key={entry.moduleKey} data-rf-variant="ghost" disabled={blocked} onClick={()=>go(entry.route)}>
       <span data-rf-part="mobile-home-tile"><PluginAppIcon row={entry.row} iconKey={entry.iconKey}/></span><span>{entry.title[locale]}</span>
      </button>)}
      <button type="button" data-rf-variant="ghost" onClick={()=>go(directory)}><span data-rf-part="mobile-home-tile"><Icon name="reeflat-more"/></span><span>{moreLabel}</span></button>
     </nav>
     {!paused&&entries.length>0&&home.layout&&<MobileBento cards={home.layout.cards} records={records} locale={locale} active={homeVisible} registerGuard={home.protect} onOpen={onOpen}/>}
     {!home.attention&&editHome}
     </div>
     </MobileRefresh>
    </section>
    {trail.some(item=>item.id===directory)&&<MobileLibrary hidden={selected!==directory} entries={entries} records={paused?[]:records} locale={locale} onSelect={go} onExtensions={onExtensions}/>}
    {!paused&&[...visited.current.values()].map(entry=><div key={entry.route} data-rf-part="mobile-component" inert={entry.route!==selected||undefined} hidden={entry.route!==selected}>
     <PluginPanel entry={entry} returnFromDetail={current?.entity&&entry.route===selected?back:undefined} row={records.find(row=>row.key===entry.moduleKey)} locale={locale} active={entry.route===selected||entry.route===held}
      visible={entry.route===selected&&!covered&&!modalOpen&&!blocked} editing={false} registerGuard={registerGuard}/>
    </div>)}
   </div>
   {!secondary&&tabs.length>0&&<nav data-rf-ui="mobile-nav" aria-label={translate(locale,'workbench.favoriteComponents')}>
    {[{route:'',iconKey:'reeflat-grid-3x3',title:{zh:homeLabel,en:homeLabel}},...tabs].map(entry=>
     <button type="button" key={entry.route} data-rf-ui="mobile-nav-item" aria-current={entry.route===(selected??'')?'page':undefined} disabled={blocked} onClick={()=>void (entry.route?navigate([{id:entry.route,root:true}]):showHome()).catch(()=>{})}>
      <span data-rf-part="mobile-nav-indicator"><Icon name={entry.iconKey}/></span>
      <span data-rf-part="mobile-nav-label">{entry.title[locale]}</span>
     </button>)}
   </nav>}
   <div data-rf-part="mobile-page-shade" aria-hidden="true"/>
  </div>
  {search&&<MobileSearch entries={entries} favorites={tabs.map(entry=>entry.route)} records={records} locale={locale} visible={searchVisible} covered={covered||modalOpen} paused={paused}
   refresh={refresh} onEntry={async id=>{await select(id);}} onResult={showResult} onBack={closeSearch} onExtensions={onExtensions}/>}
  {home.editor&&<MobileHomeEditor covered={covered||modalOpen} locale={locale} records={records} {...home.editor} onCancel={()=>window.dispatchEvent(new Event('reeflat-navigate-back',{cancelable:true}))}/>}
  {covered&&<MobileSettings open={settingsOpen} onOpenChange={onSettingsChange} onPresenceChange={present=>{
   setSettingsPresent(present);
   if(present)settingsTrigger.current=trigger.current;
  }} source={source} path={settingsPath} onTabChange={onSettingsTab} locale={locale} beforeClose={protect} feedback={settingsFeedback}>
   <BeforePluginStop value={key=>beforeChange([...visited.current.keys()].filter(route=>route.startsWith(key+'/')))}>{settingsContent}</BeforePluginStop>
  </MobileSettings>}
 </section>;
}
