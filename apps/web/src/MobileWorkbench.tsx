import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useLayoutEffect,useRef,useState,useSyncExternalStore,type MouseEvent,type ReactNode,type RefObject} from 'react';
import type {PluginRow} from './native';
import {BeforePluginStop,PluginPanel,viewIdentity,type MobileEntry} from './PluginManager';
import {mobileHost} from './mobile';
import {layerState,observeLayers} from '../../../sdk/plugin/ui.js';
import {Icon} from '../../../sdk/plugin/icons-react';
import {mobilePressFeedback} from '../../../sdk/plugin/page-react';
import type {PageControl} from '../../../sdk/plugin/page.js';
import {MobileSettings} from './MobileSettings';
import {useSyncStatus} from './SyncStatus';
import {MobileBento} from './MobileBento';
import {PluginAppIcon} from './PluginAppIcon';
import {useMobileHome} from './useMobileHome';
import {MobileHomeEditor} from './MobileHomeEditor';
import {MobileSearch} from './MobileSearch';
import type {SearchRoute} from './mobile-search';
import type {SettingsTab} from './SettingsWindow';
import {bindBackNavigation} from '../../../sdk/plugin/gestures.js';
import './mobile-more.css';

type Locale='zh'|'en';
type RegisterGuard=(id:string,guard:()=>Promise<boolean>)=>()=>void;
type PrimaryEntry=MobileEntry&{route:string;title:{zh:string;en:string};iconKey:string;row:PluginRow};
export interface MobileController {
 select:(id:string,handoff?:boolean)=>Promise<void>;
 finishNavigation:()=>void;
 showHome:()=>Promise<void>;
 showComponents:()=>Promise<void>;
}
interface Props {
 context:string;records:PluginRow[];locale:Locale;paused:boolean;blocked:boolean;modalOpen:boolean;
 notifications:ReactNode;feedback:ReactNode;controller:RefObject<MobileController|null>;registerGuard:RegisterGuard;
 beforeChange:(ids:string[])=>Promise<boolean>;onSettings:()=>void;onExtensions:()=>void;onSync:()=>void;
 onOpen:(moduleKey:string,viewKey:string)=>Promise<void>;
 onSearchResult:(route:SearchRoute)=>Promise<void>;refresh:()=>Promise<void>;
 settingsOpen:boolean;onSettingsChange:(open:boolean)=>void;settingsTab:SettingsTab|null;onSettingsTab:(tab:SettingsTab|null)=>void;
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
 const label=translate(locale,failed?'sync.statusUnavailable':attention?'settings.syncNeedsAttention':pending?'settings.syncing':'sync.syncStatus');
 return <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={label} title={label} onClick={onSync}>
  <Icon name="reeflat-sync"/>{(failed||!!attention||!!pending)&&<span aria-hidden="true" data-rf-part="mobile-sync-mark" data-attention={failed||!!attention||undefined}/>}
 </button>;
}

function MobileLibrary({entries,records,locale,onSelect,onExtensions}:{entries:PrimaryEntry[];records:PluginRow[];locale:Locale;onSelect:(route:string)=>void;onExtensions:()=>void}){
 const desktopOnly=records.filter(row=>row.installed&&!row.issue&&row.appIcon&&row.views.some(view=>view.hosts.includes('desktopCanvas'))&&!row.views.some(view=>view.hosts.includes('mobilePage')));
 return <div data-rf-part="mobile-library-scroll">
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
  if(button&&button.closest('[data-rf-part=mobile-home-icons],[data-card-id],[data-rf-part=mobile-home-search],[data-rf-part=home-edit]')){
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
   if(!button||button.matches(':disabled'))return false;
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
function useBrowserBack(routed:boolean) {
 const layered=useSyncExternalStore(observeLayers,()=>layerState().count>0);
 const needed=routed||layered;
 const removing=useRef(false);
 useEffect(()=>{
  if(mobileHost)return;
  const back=()=>{
   if(removing.current){removing.current=false;return;}
   if(layerState().count)window.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));
   else if(window.dispatchEvent(new Event('reeflat-navigate-back',{cancelable:true})))return;
   history.pushState({reeflatMobile:true},'');
  };
  window.addEventListener('popstate',back);
  return()=>window.removeEventListener('popstate',back);
 },[]);
 useEffect(()=>{
  if(mobileHost)return;
  if(needed&&!history.state?.reeflatMobile)history.pushState({reeflatMobile:true},'');
  if(!needed&&history.state?.reeflatMobile){removing.current=true;history.back();}
 },[needed]);
}
export function MobileWorkbench({context,records,locale,paused,blocked,modalOpen,notifications,feedback,controller,registerGuard,beforeChange,onSettings,onExtensions,onSync,onOpen,onSearchResult,refresh,settingsOpen,onSettingsChange,settingsTab,onSettingsTab,settingsContent,settingsFeedback}:Props){
 const [trail,setTrail]=useState<string[]>([]),[held,setHeld]=useState<string>(),[settingsPresent,setSettingsPresent]=useState(false);
 const [search,setSearch]=useState(false),[detail,setDetail]=useState<string>(),[dialogTarget,setDialogTarget]=useState(false);
 const openingResult=useRef(false);
 const root=useRef<HTMLElement>(null),settingsPage=useRef<PageControl|null>(null),visited=useRef(new Map<string,PrimaryEntry>()),flight=useRef(false);
 const entries=paused?[]:primaryEntries(records);
 const ordered=(keys:readonly string[])=>keys.flatMap(key=>entries.find(entry=>entry.route===key)??[]);
 const home=useMobileHome(locale,registerGuard,beforeChange);
 const tabs=ordered(home.layout?.tabs??[]);
 const icons=ordered(home.layout?.icons??[]);
 const selected=paused&&trail.at(-1)!==directory?undefined:trail.at(-1);
 const isTab=(route:string)=>tabs.some(entry=>entry.route===route);
 const secondary=!!selected&&!isTab(selected);
 const searchVisible=search&&(!selected||dialogTarget);
 const homeVisible=!selected&&!settingsPresent&&!home.editor&&!search;
 const homeReturn=useHomeReturn(!!selected||!!home.editor||search);
 const navigate=async(next:string[],handoff=false)=>{
  if(home.editor||flight.current||blocked||modalOpen||settingsPresent||held)throw Error('navigation_unavailable');
  const id=next.at(-1),entry=entries.find(item=>item.route===id);
  if(id&&id!==directory&&!entry)throw Error('component_unavailable');
  if(selected===id)return;
  flight.current=true;
  try{
   if(selected&&selected!==directory&&!await beforeChange([selected]))throw Error('protected_input');
   if(handoff)setHeld(selected);
   if(entry)visited.current.set(entry.route,entry);
   setTrail(next);
  }finally{flight.current=false;}
 };
 const select=(id:string,handoff=false)=>{
  const stack=trail.filter(route=>route!==directory);
  const previous=stack.indexOf(id);
  return navigate(isTab(id)?[id]:previous<0?[...stack,id]:stack.slice(0,previous+1),handoff);
 };
 const showHome=async()=>{await navigate([]);setSearch(false);setDetail(undefined);};
 const closeSearch=()=>{if(!openingResult.current&&!modalOpen)setSearch(false);};
 const returnToSearch=async()=>{await navigate([]);setDetail(undefined);};
 const showResult=async(route:SearchRoute)=>{
  if(openingResult.current)throw Error('navigation_unavailable');
  openingResult.current=true;
  setDialogTarget(!route.focus);
  if(route.focus)setDetail(route.moduleKey+'/'+route.viewKey);
  try{
   await onSearchResult(route);
   if(!route.focus)setTrail([]);
  }catch(cause){
   setTrail([]);setDetail(undefined);throw cause;
  }finally{
   openingResult.current=false;setDialogTarget(false);
  }
 };
 const showComponents=()=>navigate([directory]);
 const go=(route:string)=>void (route===directory?showComponents():route?select(route):showHome()).catch(()=>{});
 useLayoutEffect(()=>{controller.current={select,finishNavigation:()=>setHeld(undefined),showHome,showComponents};return()=>{controller.current=null;};});
 useBrowserBack(!!selected||settingsPresent||!!home.editor||search);
 useLayoutEffect(()=>{
  const node=root.current;
  if(!node||settingsPresent)return;
  if(home.editor)return bindBackNavigation(node,home.cancel,()=>true);
  if(searchVisible)return bindBackNavigation(node,closeSearch,()=>true);
  if(!selected)return;
  if(search&&trail.length===1)return bindBackNavigation(node,returnToSearch,()=>true);
  return bindBackNavigation(node,()=>navigate(isTab(selected)?[]:trail.slice(0,-1).filter(route=>entries.some(entry=>entry.route===route))),()=>true);
 });
 const title=selected===directory?translate(locale,'workbench.mobileComponents'):selected&&visited.current.get(selected)?.title[locale];
 const editHome=<button type="button" data-rf-part="home-edit" data-rf-variant={home.attention?undefined:'ghost'} disabled={blocked} onClick={home.start}><Icon name="reeflat-rename" size={16}/>{home.label}</button>;
 const homeLabel=translate(locale,'workbench.mobileHome'),moreLabel=translate(locale,'workbench.more');
 return <section {...mobilePressFeedback} ref={root} data-rf-ui="mobile-shell" data-panel-headers="hidden" aria-label={translate(locale,'workbench.mobileWorkbench')}>
  <div data-rf-part="mobile-page-base" inert={settingsPresent||!!home.editor||searchVisible&&!selected||undefined}>
   <div data-rf-part="mobile-pages" data-secondary={secondary||undefined}>
    {secondary&&<header data-rf-ui="mobile-page-header">
     <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(locale,'workbench.mobileBack')} onClick={()=>window.dispatchEvent(new Event('reeflat-navigate-back',{cancelable:true}))}><Icon name="reeflat-chevron-left"/></button>
     <h2>{title}</h2>
    </header>}
    {feedback}
    <section {...homeReturn} data-rf-part="mobile-home" hidden={!!selected} aria-label={homeLabel}>
     <header data-rf-part="mobile-home-toolbar">
      <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(locale,'workbench.mobileAccountSettings')} onClick={onSettings}><Icon name="reeflat-account"/></button>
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
     {!paused&&entries.length>0&&home.layout&&<MobileBento cards={home.layout.cards} records={records} locale={locale} active={homeVisible} registerGuard={registerGuard} onOpen={onOpen}/>}
     {!home.attention&&editHome}
    </section>
    {selected===directory&&<MobileLibrary entries={entries} records={paused?[]:records} locale={locale} onSelect={go} onExtensions={onExtensions}/>}
    {!paused&&[...visited.current.values()].map(entry=><div key={entry.route} data-rf-part="mobile-component" hidden={entry.route!==selected}>
     <PluginPanel entry={entry} returnFromDetail={search&&entry.route===detail?returnToSearch:undefined} row={records.find(row=>row.key===entry.moduleKey)} locale={locale} active={entry.route===selected||entry.route===held}
      visible={entry.route===selected&&!settingsPresent&&!modalOpen&&!blocked} editing={false} registerGuard={registerGuard}/>
    </div>)}
   </div>
   {!secondary&&tabs.length>0&&<nav data-rf-ui="mobile-nav" aria-label={translate(locale,'workbench.favoriteComponents')}>
    {[{route:'',iconKey:'reeflat-grid-3x3',title:{zh:homeLabel,en:homeLabel}},...tabs].map(entry=>
     <button type="button" key={entry.route} data-rf-ui="mobile-nav-item" aria-current={entry.route===(selected??'')?'page':undefined} disabled={blocked} onClick={()=>go(entry.route)}>
      <span data-rf-part="mobile-nav-indicator"><Icon name={entry.iconKey}/></span>
      <span data-rf-part="mobile-nav-label">{entry.title[locale]}</span>
     </button>)}
   </nav>}
   <div data-rf-part="mobile-page-shade" aria-hidden="true"/>
  </div>
  {search&&<MobileSearch entries={entries} favorites={tabs.map(entry=>entry.route)} records={records} locale={locale} visible={searchVisible} paused={paused}
   refresh={refresh} onEntry={select} onResult={showResult} onBack={closeSearch} onExtensions={()=>{closeSearch();onExtensions();}}/>}
  {home.editor&&<MobileHomeEditor locale={locale} records={records} {...home.editor}/>}
  <MobileSettings open={settingsOpen} onOpenChange={onSettingsChange} onPresenceChange={setSettingsPresent} tab={settingsTab} onTabChange={onSettingsTab} locale={locale} control={settingsPage} beforeClose={()=>Promise.resolve(true)} feedback={settingsFeedback}>
   <BeforePluginStop value={key=>beforeChange([...visited.current.keys()].filter(route=>route.startsWith(key+'/')))}>{settingsContent}</BeforePluginStop>
  </MobileSettings>
 </section>;
}
