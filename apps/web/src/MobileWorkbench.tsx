import {translate} from '../../../packages/i18n/messages.mts';
import {createContext,useContext,useEffect,useLayoutEffect,useRef,useState,type ReactNode,type RefObject} from 'react';
import {nativeInvoke,type PluginRow} from './native';
import {BeforePluginStop,PluginPanel,viewIdentity,type MobileEntry,type PanelEntry} from './PluginManager';
import {mobileHost} from './mobile';
import {layerState,notify} from '../../../sdk/plugin/ui.js';
import {Icon} from '../../../sdk/plugin/icons-react';
import {createPortal} from 'react-dom';
import {MobilePage,mobilePressFeedback} from '../../../sdk/plugin/page-react';
import type {PageControl} from '../../../sdk/plugin/page.js';
import {MobileSettings} from './MobileSettings';
import {SettingSelect} from './SettingSelect';
import {SettingsGroup} from './SettingsGroup';
import type {SettingsTab} from './SettingsWindow';
import {bindBackNavigation,bindHorizontalSwipe} from '../../../sdk/plugin/gestures.js';
import './mobile-more.css';

interface Navigation {pinned:string[];shortcut:string|null;slots:6|7;iconsOnly:boolean}
export interface MobileController {select:(id:string,handoff?:boolean)=>Promise<void>;finishNavigation:()=>void;showComponents:()=>Promise<void>}
type RegisterGuard=(id:string,guard:()=>Promise<boolean>)=>()=>void;
type PrimaryEntry=MobileEntry&{route:string;available:boolean;title:{zh:string;en:string};iconKey:string};
type NavigationSettings={entries:PrimaryEntry[];value:Navigation;save:(value:Navigation)=>void;locale:'zh'|'en'};
type Props={legacyPanels:PanelEntry[];records:PluginRow[];locale:'zh'|'en';registerGuard:RegisterGuard};
const NavigationContext=createContext<NavigationSettings|null>(null);
function useNavigation(legacyPanels:PanelEntry[],records:PluginRow[],locale:'zh'|'en'):NavigationSettings{
 const entries=records.flatMap(row=>row.views.filter(view=>view.role==='primary'&&view.hosts.includes('mobilePage')).map(view=>{
  const entry={moduleKey:row.key,viewKey:view.key,mount:'mobilePrimary' as const};
  return {...entry,route:viewIdentity(entry),title:view.title,iconKey:view.iconKey,available:row.installed&&row.enabled&&row.registered&&row.available!==false&&view.available!==false};
 }));
 const [original,setOriginal]=useState<Navigation>(),[current,save]=useState<Navigation>();
 useEffect(()=>{
  let live=true;
  void nativeInvoke<{configured:boolean;value:Navigation}>('platform.ui.mobile.read',{}).then(snapshot=>{
   if(!live||!snapshot.configured)return;
   setOriginal(snapshot.value);
  }).catch(()=>{if(live)notify(translate(locale,'workbench.cannotReadNavigation'),{key:'mobile-navigation'});});
  return()=>{live=false;};
 },[]);
 const routes=new Map(legacyPanels.map(entry=>[entry.panelId,entry.moduleKey+'/'+entry.viewKey]));
 const pins=original?[...new Set(original.pinned.flatMap(id=>routes.get(id)??[]))]:entries.filter(entry=>entry.available).map(entry=>entry.route);
 const source=current??{pinned:pins,shortcut:original?.shortcut&&routes.get(original.shortcut)||null,slots:original?.slots??6,iconsOnly:original?.iconsOnly??false};
 const value={...source,pinned:source.pinned.filter(route=>entries.some(entry=>entry.route===route))};
 return {entries,value,save,locale};
}
function MobileShortcutSetting({id,entries,locale,value,disabled,onChange}:Pick<NavigationSettings,'entries'|'locale'>&{
 id:string;value:string|null;disabled:boolean;onChange:(shortcut:string|null)=>void;
}){
 const zh=locale==='zh';
 const options:{value:string;label:string;disabled?:boolean}[]=[{value:'',label:translate(zh, "workbench.calendarDefault")}];
 for(const entry of entries){
  if(entry.available||value===entry.route){
   const name=entry.title[locale];
   options.push({value:entry.route,label:entry.available?name:name+(translate(zh, "workbench.unavailable")),disabled:!entry.available});
  }
 }
 return <SettingSelect id={id} label={translate(zh, "workbench.swipeRightDestination")} disabled={disabled}
  value={value??''} options={options} onChange={option=>onChange(option||null)}/>;
}
export function MobilePreferences(){
 const preferences=useContext(NavigationContext);
 if(!preferences)return null;
 const {entries,value,save,locale}=preferences,zh=locale==='zh';
 return <SettingsGroup title={translate(zh, "workbench.navigationAndExperience")} summary={translate(zh,'workbench.navigationSessionOnly')}>
   <MobileShortcutSetting id="mobile-shortcut" entries={entries} locale={locale}
    value={value.shortcut} disabled={false} onChange={shortcut=>save({...value,shortcut})}/>
   <SettingSelect id="mobile-navigation-mode" label={translate(zh, "workbench.bottomNavigation")} value={value.iconsOnly?'icons':'labels'}
    options={[{value:'labels',label:translate(zh, "workbench.iconsAndLabels")},{value:'icons',label:translate(zh, "workbench.iconsOnly")}]}
    onChange={option=>save({...value,iconsOnly:option==='icons'})}/>
   <SettingSelect id="mobile-visible-slots" label={translate(zh, "workbench.visibleShortcutLimit")} value={value.slots===6?'6':'7'}
    options={[{value:'6',label:'6'},{value:'7',label:'7'}]} onChange={option=>save({...value,slots:option==='6'?6:7})}/>
 </SettingsGroup>;
}

function MobileLibrary({entries,locale,save,value,editing,blocked,library,onEdit,onDone,onSelect,onSettings,onExtensions}:NavigationSettings&{
 editing:boolean;blocked:boolean;library:RefObject<HTMLElement|null>;
 onEdit:()=>void;onDone:()=>void;onSelect:(id:string)=>void;
 onSettings:()=>void;onExtensions:()=>void;
}){
 const zh=locale==='zh',disabled=blocked;
 const unpinned=entries.filter(entry=>entry.available&&!value.pinned.includes(entry.route));
 const unavailable=entries.filter(entry=>!entry.available);
 const pinned=value.pinned.map(id=>entries.find(entry=>entry.route===id)!);
 const groups=[
  {title:translate(zh, "workbench.moreFeatures"),entries:unpinned},
  {title:translate(zh, "workbench.bottomBarShortcuts"),entries:pinned.filter(entry=>entry.available)},
 ];
 const movePinned=(index:number,step:-1|1)=>{
  const reordered=[...value.pinned],destination=index+step;
  [reordered[index],reordered[destination]]=[reordered[destination],reordered[index]];
  save({...value,pinned:reordered});
 };
 return <section ref={library} data-rf-part="mobile-library" data-rf-editing={editing||undefined} aria-label={translate(zh, "workbench.moreComponents")}>
  <header data-rf-ui="mobile-toolbar">
   <h2>{editing?(translate(zh, "workbench.editNavigation")):(translate(zh, "workbench.more"))}</h2>
   <div data-rf-part="mobile-more-actions">
    <button type="button" data-rf-variant="ghost" data-rf-part="mobile-edit-mode"
     disabled={disabled} onClick={editing?onDone:onEdit}>
     {editing?(translate(zh, "workbench.done")):(translate(zh, "workbench.edit"))}
    </button>
    {!editing&&<button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "workbench.settings")} title={translate(zh, "workbench.settings")} onClick={onSettings}><Icon name="reeflat-settings"/></button>}
   </div>
  </header>
  <div key={editing?'edit':'browse'} data-rf-part="mobile-library-scroll">
   {editing?<>

    <SettingsGroup title={translate(zh, "workbench.pinnedToBottomBar")}
     summary={translate(zh,'workbench.navigationSessionOnly')}>
     {pinned.length===0?<p data-rf-part="mobile-more-empty">{translate(zh, "workbench.noShortcutsPinnedYet")}</p>:
      <ul data-rf-part="mobile-more-list">{pinned.map((entry,index)=>{
       const name=entry.title[locale],remove=(translate(zh, "workbench.unpin"))+name;
       const up=(translate(zh, "workbench.moveUp"))+name,down=(translate(zh, "workbench.moveDown"))+name;
       return <li key={entry.route} data-rf-part="mobile-more-row">
        <button type="button" data-rf-variant="ghost" data-rf-size="icon" data-rf-tone="danger" aria-label={remove} title={remove}
         disabled={disabled} onClick={()=>save({...value,pinned:value.pinned.filter(id=>id!==entry.route)})}><Icon name="reeflat-minus"/></button>
        <Icon name={entry.iconKey}/>
        <span data-rf-part="mobile-more-name">{name}{!entry.available&&<small>{translate(zh, "workbench.unavailable2")}</small>}</span>
        <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={up} title={up}
         disabled={disabled||index===0} onClick={()=>movePinned(index,-1)}><Icon name="reeflat-chevron-up"/></button>
        <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={down} title={down}
         disabled={disabled||index===pinned.length-1} onClick={()=>movePinned(index,1)}><Icon name="reeflat-chevron-down"/></button>
       </li>;
      })}</ul>}
    </SettingsGroup>

    {unpinned.length>0&&<SettingsGroup title={translate(zh, "workbench.pinToBottomBar")}>
     <ul data-rf-part="mobile-more-list">{unpinned.map(entry=>{
      const name=entry.title[locale],pin=(translate(zh, "workbench.pin"))+name;
      return <li key={entry.route} data-rf-part="mobile-more-row">
       <button type="button" data-rf-variant="ghost" data-rf-size="icon" data-rf-tone="accent" aria-label={pin} title={pin}
        disabled={disabled} onClick={()=>save({...value,pinned:[...value.pinned,entry.route]})}><Icon name="reeflat-add"/></button>
       <Icon name={entry.iconKey}/><span data-rf-part="mobile-more-name">{name}</span>
      </li>;
     })}</ul>
    </SettingsGroup>}

    <SettingsGroup title={translate(zh, "workbench.gestures")}>
     <MobileShortcutSetting id="mobile-more-shortcut" entries={entries} locale={locale}
      value={value.shortcut} disabled={disabled} onChange={shortcut=>save({...value,shortcut})}/>
    </SettingsGroup>

   </>:<>

    {groups.filter(group=>group.entries.length>0).map(({title,entries})=><SettingsGroup key={title} title={title}>
     <ul data-rf-part="mobile-more-grid">{entries.map(entry=>{
      const name=entry.title[locale];
      return <li key={entry.route}><button type="button" data-rf-variant="ghost" title={name}
       disabled={disabled} onClick={()=>onSelect(entry.route)}>
       <Icon name={entry.iconKey}/><span>{name}</span>
      </button></li>;
     })}</ul>
    </SettingsGroup>)}

    <SettingsGroup title={translate(zh, "workbench.extensionsAndManagement")}>
     <ul data-rf-part="mobile-more-list">
      <li><button type="button" data-rf-variant="ghost" data-rf-part="mobile-more-link" onClick={onExtensions}>
       <Icon name="reeflat-puzzle"/><span data-rf-part="mobile-more-name">{translate(zh, "workbench.installAndManageExtensions")}</span><Icon name="reeflat-chevron-right"/>
      </button></li>
     </ul>
    </SettingsGroup>

    {unavailable.length>0&&<details data-rf-part="mobile-more-unavailable">
     <summary><span>{translate(zh, "workbench.unavailableOnThisDevice")} · {unavailable.length}</span><Icon name="reeflat-chevron-down"/></summary>
     <ul data-rf-part="settings-card" className="mobile-more-unavailable-list">{unavailable.map(entry=><li key={entry.route} data-rf-part="mobile-more-row">
      <Icon name={entry.iconKey}/><span data-rf-part="mobile-more-name">
       {entry.title[locale]}<small>{translate(zh, "workbench.unavailableDataIsKept")}</small>
      </span>
     </li>)}</ul>
    </details>}

   </>}
  </div>
 </section>;
}
function MobilePanel({side,sideMount,selected,entry,row,locale,active,visible,registerGuard}:{side:boolean;sideMount:HTMLDivElement|null;selected:boolean;entry:MobileEntry;row:PluginRow|undefined;locale:'zh'|'en';active:boolean;visible:boolean;registerGuard:RegisterGuard}){
 const main=useRef<HTMLDivElement>(null),[container]=useState(()=>{const node=document.createElement('div');node.dataset.rfPart='mobile-component';return node;});
 // Move the existing surface between page slots without remounting its editor or lease.
 useLayoutEffect(()=>{const slot=side?sideMount:main.current;if(slot&&container.parentElement!==slot)slot.appendChild(container);},[side,sideMount,container]);
 return <><div ref={main} data-rf-part="mobile-component" hidden={!selected||side}/>{createPortal(<PluginPanel entry={entry} row={row} locale={locale} active={active} visible={visible} editing={false} registerGuard={registerGuard}/>,container)}</>;
}
function useBrowserBack(needed:boolean) {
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
export function MobileWorkbench({paused,notifications,legacyPanels,records,locale,blocked,modalOpen,controller,beforeChange,onSettings,onExtensions,feedback,registerGuard,settingsOpen,onSettingsChange,settingsTab,onSettingsTab,settingsContent,settingsFeedback}:Props&{paused:boolean;notifications:ReactNode;settingsOpen:boolean;onSettingsChange:(open:boolean)=>void;settingsTab:SettingsTab|null;onSettingsTab:(tab:SettingsTab|null)=>void;settingsContent:ReactNode;settingsFeedback:ReactNode;blocked:boolean;modalOpen:boolean;controller:RefObject<MobileController|null>;beforeChange:(ids:string[])=>Promise<boolean>;onSettings:()=>void;onExtensions:()=>void;feedback:ReactNode}){
 const preferences=useNavigation(legacyPanels,records,locale),{entries,value}=preferences,zh=locale==='zh';
 const [trail,setTrail]=useState<string[]>([]),[held,setHeld]=useState<string[]>([]),[shortcutOpen,setShortcutOpen]=useState(false),[shortcutPresent,setShortcutPresent]=useState(false),[settingsPresent,setSettingsPresent]=useState(false);
 const [editingNavigation,setEditingNavigation]=useState(false),library=useRef<HTMLElement>(null);
 const root=useRef<HTMLElement>(null),strip=useRef<HTMLDivElement>(null),shortcut=useRef<PageControl|null>(null),settingsPage=useRef<PageControl|null>(null),visited=useRef(new Map<string,PrimaryEntry>()),flight=useRef(false);
 const [sideMount,setSideMount]=useState<HTMLDivElement|null>(null);
 const selected=trail.at(-1),selectedEntry=entries.find(entry=>entry.route===selected);
 const target=entries.find(entry=>entry.route===(value.shortcut??'calendar/main')&&entry.available);
 const covered=settingsPresent||shortcutPresent;
 if(selectedEntry)visited.current.set(selectedEntry.route,selectedEntry);
 if(shortcutPresent&&target)visited.current.set(target.route,target);
 const navigate=async(next:string[],handoff=false)=>{
  if(flight.current||blocked||modalOpen||settingsPresent||held.length)throw Error('navigation_unavailable');
  const id=next.at(-1);
  if(id&&(paused||!entries.some(entry=>entry.route===id&&entry.available)))throw Error('component_unavailable');
  if(selected===id&&!shortcutPresent)return;
  flight.current=true;
  try{
   if(selected&&selected!==id&&!await beforeChange([selected]))throw Error('protected_input');
   if(handoff)setHeld([selected,shortcutPresent&&target?.route].filter((route):route is string=>!!route));
   if(shortcutPresent&&!await shortcut.current?.close())throw Error('protected_input');
   setEditingNavigation(false);
   setTrail(next);
  }finally{flight.current=false;}
 };
 const select=(id:string,handoff=false)=>navigate(trail.includes(id)?trail.slice(0,trail.indexOf(id)+1):[...trail,id],handoff);
 const toMore=()=>navigate([]);
 useEffect(()=>{controller.current={select,finishNavigation:()=>setHeld([]),showComponents:toMore};return()=>{controller.current=null;};});
 useBrowserBack(!!selected||covered||editingNavigation||modalOpen);
 useEffect(()=>{
  const node=root.current;
  if(!node||covered||!selected&&!editingNavigation)return;
  return bindBackNavigation(node,async()=>{
   if(editingNavigation){setEditingNavigation(false);return;}
   const previous=trail.slice(0,-1).filter(route=>entries.some(entry=>entry.route===route&&entry.available));
   await navigate(previous);
  },()=>true);
 });
 const gesture=useRef({modalOpen,blocked,covered,editingNavigation,target,selected});gesture.current={modalOpen,blocked,covered,editingNavigation,target,selected};
 useEffect(()=>{const node=root.current;if(!node)return;let page:PageControl|null=null;return bindHorizontalSwipe(node,()=>{},()=>{const current=gesture.current;return !current.modalOpen&&!current.blocked&&!current.covered&&!current.editingNavigation&&!flight.current;},{onStart:direction=>{const current=gesture.current;if(direction==='right'&&current.target&&current.target.route===current.selected)return false;page=direction==='left'?settingsPage.current:shortcut.current;return page?.begin()??false;},onMove:dx=>page?.move(dx),onEnd:async end=>{await page?.end(end);page=null;}});},[]);
 useEffect(()=>{const node=root.current,nav=strip.current?.parentElement;if(!node||!nav)return;const observer=new ResizeObserver(([entry])=>{const count=Math.max(2,Math.min(value?.slots??6,(value?.pinned.length??0)+2,Math.floor(entry.contentRect.width/48)));node.style.setProperty('--rf-mobile-tab-width',entry.contentRect.width/count+'px');});observer.observe(nav);return()=>observer.disconnect();},[value?.slots,value?.pinned.length]);
 useEffect(()=>{const node=strip.current?.querySelector<HTMLElement>('[aria-current=page]');if(!node||!strip.current)return;const area=strip.current;if(node.offsetLeft<area.scrollLeft)area.scrollLeft=node.offsetLeft;else if(node.offsetLeft+node.offsetWidth>area.scrollLeft+area.clientWidth)area.scrollLeft=node.offsetLeft+node.offsetWidth-area.clientWidth;},[selected,value?.pinned.join(',')]);
 return <section {...mobilePressFeedback} ref={root} data-rf-ui="mobile-shell" data-panel-headers="hidden" aria-label={translate(zh, "workbench.mobileWorkbench")}>
 <div data-rf-part="mobile-page-base" inert={covered||undefined}><div data-rf-part="mobile-pages">
  {feedback}
  {!selected&&<MobileLibrary {...preferences} editing={editingNavigation} blocked={blocked} library={library} onEdit={()=>setEditingNavigation(true)} onDone={()=>setEditingNavigation(false)}
   onSelect={id=>void select(id).catch(()=>{})} onSettings={onSettings} onExtensions={onExtensions}/>}
  {!paused&&[...visited.current.values()].map(entry=><MobilePanel key={entry.route} entry={entry} row={records.find(row=>row.key===entry.moduleKey)} locale={locale} selected={selected===entry.route} side={shortcutPresent&&target?.route===entry.route} sideMount={sideMount} active={selected===entry.route||shortcutPresent&&target?.route===entry.route||held.includes(entry.route)} visible={!modalOpen&&!blocked&&(shortcutPresent?target?.route===entry.route:selected===entry.route&&!covered)} registerGuard={registerGuard}/>)}
 </div>
 <nav data-rf-ui="mobile-nav" data-rf-mode={value?.iconsOnly?'icons':'labels'} aria-label={translate(zh, "workbench.favoriteComponents")}>
  <div ref={strip} data-rf-ui="scroll-tabs">{value.pinned.map(id=>{const entry=entries.find(entry=>entry.route===id);if(!entry)return null;const name=entry.title[locale];return <button key={id} type="button" data-rf-ui="mobile-nav-item" inert={editingNavigation||undefined} aria-current={selected===id?'page':undefined} aria-label={name} title={name} disabled={!entry.available||blocked} onClick={()=>void select(id).catch(()=>{})}>
   <span data-rf-part="mobile-nav-indicator"><Icon name={entry.iconKey}/></span><span data-rf-part="mobile-nav-label">{name}</span>
  </button>;})}</div>
  <div data-rf-part="mobile-notifications" inert={editingNavigation||undefined}>{notifications}</div>
  <button type="button" data-rf-ui="mobile-nav-item" data-rf-part="mobile-more" inert={editingNavigation||undefined} aria-current={!selected||!value?.pinned.includes(selected)?'page':undefined} aria-label={translate(zh, "workbench.more")} disabled={blocked} onClick={()=>void toMore().catch(()=>{})}>
   <span data-rf-part="mobile-nav-indicator"><Icon name="reeflat-more"/></span><span data-rf-part="mobile-nav-label">{translate(zh, "workbench.more")}</span>
  </button>
 </nav><div data-rf-part="mobile-page-shade" aria-hidden="true"/></div>
 <MobilePage open={shortcutOpen} onOpenChange={setShortcutOpen} onPresenceChange={setShortcutPresent} beforeClose={()=>target?beforeChange([target.route]):Promise.resolve(true)} control={shortcut} side="left" title={target?target.title[locale]:(translate(zh, "workbench.calendar"))} backLabel={translate(zh, "workbench.backToComponent")}>{target?<div ref={setSideMount} data-rf-part="mobile-shortcut"/>:<div data-rf-ui="empty"><Icon name="reeflat-calendar"/><p>{translate(zh, "workbench.noCalendarComponentSelected")}</p></div>}</MobilePage>
 <NavigationContext value={preferences}><MobileSettings open={settingsOpen} onOpenChange={onSettingsChange} onPresenceChange={setSettingsPresent} tab={settingsTab} onTabChange={onSettingsTab} locale={locale} control={settingsPage} beforeClose={()=>Promise.resolve(true)} feedback={settingsFeedback}>
  <BeforePluginStop value={key=>beforeChange([...visited.current.keys()].filter(route=>route.startsWith(key+'/')))}>{settingsContent}</BeforePluginStop>
 </MobileSettings></NavigationContext>
 </section>;
}
