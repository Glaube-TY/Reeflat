import {translate} from '../../../packages/i18n/messages.mts';
import {useCallback,useEffect,useLayoutEffect,useRef,useState,type ReactNode,type RefObject} from 'react';
import {nativeInvoke,type PluginRow} from './native';
import {PluginPanel,moduleIcon,type PanelEntry} from './PluginManager';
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

interface Navigation {pinned:string[];selected:string|null;shortcut:string|null;slots:6|7;iconsOnly:boolean}
interface Snapshot {state:string;configured:boolean;value:Navigation}
export interface MobileController {select:(id:string)=>Promise<void>;finishNavigation:()=>Promise<void>;showComponents:()=>Promise<void>}
type RegisterGuard=(id:string,guard:()=>Promise<boolean>)=>()=>void;
type Props={panels:PanelEntry[];records:PluginRow[];locale:'zh'|'en';registerGuard:RegisterGuard};
const read=()=>nativeInvoke<Snapshot>('platform.ui.mobile.read',{});
const changed=()=>window.dispatchEvent(new Event('reeflat-mobile-navigation'));
const entryAvailable=(entry:PanelEntry,records:PluginRow[])=>{const row=records.find(row=>row.key===entry.moduleKey);return !!row?.enabled&&!!row.registered&&row.available!==false&&row.views.some(view=>view.key===entry.viewKey&&view.available!==false);};
function initial(value:Snapshot,panels:PanelEntry[],records:PluginRow[]):Navigation {
 if(value.configured){
  const live=new Set(panels.map(entry=>entry.panelId));
  return {...value.value,pinned:value.value.pinned.filter(id=>live.has(id)),selected:value.value.selected&&live.has(value.value.selected)?value.value.selected:null,shortcut:value.value.shortcut&&live.has(value.value.shortcut)?value.value.shortcut:null};
 }
 const available=panels.filter(entry=>entryAvailable(entry,records));
 return {pinned:available.map(entry=>entry.panelId),selected:available[0]?.panelId??null,shortcut:available.find(entry=>entry.moduleKey==='calendar')?.panelId??null,slots:6,iconsOnly:false};
}
function useNavigation(active:boolean,panels:PanelEntry[],records:PluginRow[],registerGuard:RegisterGuard) {
 const [snapshot,setSnapshot]=useState<Snapshot>(),[error,setError]=useState(false),[busy,setBusy]=useState(false),[retained,setRetained]=useState(false);
 const pending=useRef<Navigation|null>(null),working=useRef(false),live=useRef(true);
 const refresh=useCallback(async()=>{const next=await read();if(!live.current)return;if(pending.current&&JSON.stringify(next.value)!==JSON.stringify(pending.current)){setError(true);return;}pending.current=null;setSnapshot(next);setError(false);setRetained(false);},[]);
 useEffect(()=>{live.current=true;if(active)void refresh().catch(()=>setError(true));const update=()=>{if(active&&!working.current)void refresh().catch(()=>setError(true));};window.addEventListener('reeflat-mobile-navigation',update);return()=>{live.current=false;window.removeEventListener('reeflat-mobile-navigation',update);};},[active,refresh]);
 useEffect(()=>registerGuard('mobile-navigation',async()=>pending.current===null),[registerGuard]);
 const value=snapshot?initial(snapshot,panels,records):undefined;
 const save=async(next:Navigation)=>{
  if(!snapshot||working.current||pending.current)throw Error('unconfirmed_navigation');
  working.current=true;setBusy(true);pending.current=next;setRetained(true);
  try{const saved=await nativeInvoke<Snapshot>('platform.ui.mobile.write',{state:snapshot.state,value:next});if(live.current){setSnapshot(saved);setError(false);setRetained(false);}pending.current=null;}
  catch(error){if(live.current)setError(true);throw error;}
  finally{working.current=false;if(live.current)setBusy(false);}
 };
 const adopt=async()=>{const next=await read();pending.current=null;setSnapshot(next);setError(false);setRetained(false);changed();};
 const settled=useCallback(()=>pending.current===null,[]);
 return {value,draft:pending.current??value,error,busy,retained,save,refresh,adopt,settled};
}
function label(entry:PanelEntry,records:PluginRow[],locale:'zh'|'en') {const row=records.find(row=>row.key===entry.moduleKey);return row?.views.find(view=>view.key===entry.viewKey)?.title[locale]??row?.name[locale]??entry.moduleKey;}
function NavigationFeedback({state,zh}:{state:ReturnType<typeof useNavigation>;zh:boolean}){
 if(!state.error)return null;
 return <div data-rf-part="settings-feedback" data-rf-navigation-feedback>
  <p role="alert" data-rf-ui="settings-diagnostic">
   <span>{state.retained?(translate(zh, "workbench.navigationChangeUnconfirmedYourOriginalChoiceIsKept")):(translate(zh, "workbench.cannotReadNavigation"))}</span>
  </p>
  <div data-rf-part="settings-actions">
   <button type="button" data-rf-variant="text" disabled={state.busy} onClick={()=>void state.refresh().catch(()=>{})}>{translate(zh, "workbench.checkState")}</button>
   {state.retained&&<button type="button" data-rf-variant="text" disabled={state.busy} onClick={()=>void state.adopt().catch(()=>{})}>{translate(zh, "workbench.useCurrentState")}</button>}
  </div>
 </div>;
}
function MobileShortcutSetting({id,panels,records,locale,value,disabled,onChange}:Pick<Props,'panels'|'records'|'locale'>&{
 id:string;value:string|null;disabled:boolean;onChange:(shortcut:string|null)=>void;
}){
 const zh=locale==='zh';
 const options:{value:string;label:string;disabled?:boolean}[]=[{value:'',label:translate(zh, "workbench.calendarDefault")}];
 for(const entry of panels){
  const available=entryAvailable(entry,records);
  if(available||value===entry.panelId){
   const name=label(entry,records,locale);
   options.push({value:entry.panelId,label:available?name:name+(translate(zh, "workbench.unavailable")),disabled:!available});
  }
 }
 return <SettingSelect id={id} label={translate(zh, "workbench.swipeRightDestination")} disabled={disabled}
  value={value??''} options={options} onChange={option=>onChange(option||null)}/>;
}
export function MobilePreferences({panels,records,locale,active,registerGuard}:{active:boolean}&Props){
 const state=useNavigation(active,panels,records,registerGuard),zh=locale==='zh',value=state.draft,disabled=state.busy||state.error;
 return <SettingsGroup title={translate(zh, "workbench.navigationAndExperience")}>
  <NavigationFeedback state={state} zh={zh}/>
  {value&&<>
   <MobileShortcutSetting id="mobile-shortcut" panels={panels} records={records} locale={locale}
    value={value.shortcut} disabled={disabled} onChange={shortcut=>void state.save({...value,shortcut}).catch(()=>{})}/>
   <SettingSelect id="mobile-navigation-mode" label={translate(zh, "workbench.bottomNavigation")} disabled={disabled} value={value.iconsOnly?'icons':'labels'}
    options={[{value:'labels',label:translate(zh, "workbench.iconsAndLabels")},{value:'icons',label:translate(zh, "workbench.iconsOnly")}]}
    onChange={option=>void state.save({...value,iconsOnly:option==='icons'}).catch(()=>{})}/>
   <SettingSelect id="mobile-visible-slots" label={translate(zh, "workbench.visibleShortcutLimit")} disabled={disabled} value={value.slots===6?'6':'7'}
    options={[{value:'6',label:'6'},{value:'7',label:'7'}]} onChange={option=>void state.save({...value,slots:option==='6'?6:7}).catch(()=>{})}/>
  </>}
 </SettingsGroup>;
}

function MobileLibrary({panels,records,locale,state,value,editing,blocked,addBlocked,library,onEdit,onDone,onSelect,onAdd,onSettings,onExtensions}:Omit<Props,'registerGuard'>&{
 state:ReturnType<typeof useNavigation>;value:Navigation;editing:boolean;blocked:boolean;addBlocked:boolean;library:RefObject<HTMLElement|null>;
 onEdit:()=>void;onDone:()=>void;onSelect:(id:string)=>void;onAdd:(row:PluginRow,viewKey:string)=>void;
 onSettings:()=>void;onExtensions:()=>void;
}){
 const zh=locale==='zh',disabled=blocked||state.busy||state.error;
 const available=panels.filter(entry=>entryAvailable(entry,records));
 const availableIds=new Set(available.map(entry=>entry.panelId));
 const unpinned=available.filter(entry=>!value.pinned.includes(entry.panelId));
 const unavailable=panels.filter(entry=>!availableIds.has(entry.panelId));
 const panelsById=new Map(panels.map(entry=>[entry.panelId,entry]));
 const pinned=value.pinned.map(id=>panelsById.get(id)!);
 const groups=[
  {title:translate(zh, "workbench.moreFeatures"),entries:unpinned},
  {title:translate(zh, "workbench.bottomBarShortcuts"),entries:pinned.filter(entry=>availableIds.has(entry.panelId))},
 ];
 const missing=editing?[]:records.filter(row=>row.enabled&&row.registered&&row.available!==false).flatMap(row=>
  row.views.filter(view=>view.available!==false&&['component','web'].includes(view.kind)&&!panels.some(panel=>panel.moduleKey===row.key&&panel.viewKey===view.key)).map(view=>({row,view})));
 const save=(next:Navigation)=>void state.save(next).catch(()=>{});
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
     disabled={editing?state.busy||state.retained:disabled} onClick={editing?onDone:onEdit}>
     {editing?(translate(zh, "workbench.done")):(translate(zh, "workbench.edit"))}
    </button>
    {!editing&&<button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "workbench.settings")} title={translate(zh, "workbench.settings")} onClick={onSettings}><Icon name="reeflat-settings"/></button>}
   </div>
  </header>
  <NavigationFeedback state={state} zh={zh}/>
  <div key={editing?'edit':'browse'} data-rf-part="mobile-library-scroll">
   {editing?<>

    <SettingsGroup title={translate(zh, "workbench.pinnedToBottomBar")}
     summary={translate(zh, "workbench.pinnedVisibleSlots", [pinned.length, value.slots])}>
     {pinned.length===0?<p data-rf-part="mobile-more-empty">{translate(zh, "workbench.noShortcutsPinnedYet")}</p>:
      <ul data-rf-part="mobile-more-list">{pinned.map((entry,index)=>{
       const name=label(entry,records,locale),remove=(translate(zh, "workbench.unpin"))+name;
       const up=(translate(zh, "workbench.moveUp"))+name,down=(translate(zh, "workbench.moveDown"))+name;
       return <li key={entry.panelId} data-rf-part="mobile-more-row">
        <button type="button" data-rf-variant="ghost" data-rf-size="icon" data-rf-tone="danger" aria-label={remove} title={remove}
         disabled={disabled} onClick={()=>save({...value,pinned:value.pinned.filter(id=>id!==entry.panelId)})}><Icon name="reeflat-minus"/></button>
        <Icon name={moduleIcon(entry.moduleKey)}/>
        <span data-rf-part="mobile-more-name">{name}{!availableIds.has(entry.panelId)&&<small>{translate(zh, "workbench.unavailable2")}</small>}</span>
        <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={up} title={up}
         disabled={disabled||index===0} onClick={()=>movePinned(index,-1)}><Icon name="reeflat-chevron-up"/></button>
        <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={down} title={down}
         disabled={disabled||index===pinned.length-1} onClick={()=>movePinned(index,1)}><Icon name="reeflat-chevron-down"/></button>
       </li>;
      })}</ul>}
    </SettingsGroup>

    {unpinned.length>0&&<SettingsGroup title={translate(zh, "workbench.pinToBottomBar")}>
     <ul data-rf-part="mobile-more-list">{unpinned.map(entry=>{
      const name=label(entry,records,locale),pin=(translate(zh, "workbench.pin"))+name;
      return <li key={entry.panelId} data-rf-part="mobile-more-row">
       <button type="button" data-rf-variant="ghost" data-rf-size="icon" data-rf-tone="accent" aria-label={pin} title={pin}
        disabled={disabled} onClick={()=>save({...value,pinned:[...value.pinned,entry.panelId]})}><Icon name="reeflat-add"/></button>
       <Icon name={moduleIcon(entry.moduleKey)}/><span data-rf-part="mobile-more-name">{name}</span>
      </li>;
     })}</ul>
    </SettingsGroup>}

    <SettingsGroup title={translate(zh, "workbench.gestures")}>
     <MobileShortcutSetting id="mobile-more-shortcut" panels={panels} records={records} locale={locale}
      value={value.shortcut} disabled={disabled} onChange={shortcut=>save({...value,shortcut})}/>
    </SettingsGroup>

   </>:<>

    {groups.filter(group=>group.entries.length>0).map(({title,entries})=><SettingsGroup key={title} title={title}>
     <ul data-rf-part="mobile-more-grid">{entries.map(entry=>{
      const name=label(entry,records,locale);
      return <li key={entry.panelId}><button type="button" data-rf-variant="ghost" title={name}
       disabled={disabled} onClick={()=>onSelect(entry.panelId)}>
       <Icon name={moduleIcon(entry.moduleKey)}/><span>{name}</span>
      </button></li>;
     })}</ul>
    </SettingsGroup>)}

    <SettingsGroup title={translate(zh, "workbench.extensionsAndManagement")}>
     <ul data-rf-part="mobile-more-list">
      {missing.map(({row,view})=><li key={row.key+'/'+view.key}>
       <button type="button" data-rf-variant="ghost" data-rf-part="mobile-more-link" disabled={disabled||addBlocked}
        aria-label={(translate(zh, "workbench.add"))+view.title[locale]} onClick={()=>onAdd(row,view.key)}>
        <Icon name={moduleIcon(row.key)}/><span data-rf-part="mobile-more-name">{view.title[locale]}</span><Icon name="reeflat-add"/>
       </button>
      </li>)}
      <li><button type="button" data-rf-variant="ghost" data-rf-part="mobile-more-link" onClick={onExtensions}>
       <Icon name="reeflat-puzzle"/><span data-rf-part="mobile-more-name">{translate(zh, "workbench.installAndManageExtensions")}</span><Icon name="reeflat-chevron-right"/>
      </button></li>
     </ul>
    </SettingsGroup>

    {unavailable.length>0&&<details data-rf-part="mobile-more-unavailable">
     <summary><span>{translate(zh, "workbench.unavailableOnThisDevice")} · {unavailable.length}</span><Icon name="reeflat-chevron-down"/></summary>
     <ul data-rf-part="settings-card" className="mobile-more-unavailable-list">{unavailable.map(entry=><li key={entry.panelId} data-rf-part="mobile-more-row">
      <Icon name={moduleIcon(entry.moduleKey)}/><span data-rf-part="mobile-more-name">
       {label(entry,records,locale)}<small>{translate(zh, "workbench.unavailableDataIsKept")}</small>
      </span>
     </li>)}</ul>
    </details>}

   </>}
  </div>
 </section>;
}
function MobilePanel({side,sideMount,selected,entry,row,locale,active,visible,registerGuard}:{side:boolean;sideMount:HTMLDivElement|null;selected:boolean;entry:PanelEntry;row:PluginRow|undefined;locale:'zh'|'en';active:boolean;visible:boolean;registerGuard:RegisterGuard}){
 const main=useRef<HTMLDivElement>(null),[container]=useState(()=>{const node=document.createElement('div');node.dataset.rfPart='mobile-component';return node;});
 // Move the existing surface between page slots without remounting its editor or lease.
 useLayoutEffect(()=>{const slot=side?sideMount:main.current;if(slot&&container.parentElement!==slot)slot.appendChild(container);},[side,sideMount,container]);
 return <><div ref={main} data-rf-part="mobile-component" hidden={!selected||side}/>{createPortal(<PluginPanel entry={entry} row={row} locale={locale} active={active} visible={visible} editing={false} registerGuard={registerGuard}/>,container)}</>;
}
export function MobileWorkbench({paused,notifications,panels,records,locale,blocked,addBlocked,modalOpen,controller,beforeChange,onWorkspace,onSettings,onExtensions,onAdd,feedback,registerGuard,settingsOpen,onSettingsChange,settingsTab,onSettingsTab,settingsContent,settingsFeedback}:Props&{paused:boolean;notifications:ReactNode;settingsOpen:boolean;onSettingsChange:(open:boolean)=>void;settingsTab:SettingsTab|null;onSettingsTab:(tab:SettingsTab|null)=>void;settingsContent:ReactNode;settingsFeedback:ReactNode;blocked:boolean;addBlocked:boolean;modalOpen:boolean;controller:RefObject<MobileController|null>;beforeChange:(ids:string[])=>Promise<boolean>;onWorkspace:(id:string)=>Promise<unknown>;onSettings:()=>void;onExtensions:()=>void;onAdd:(row:PluginRow,viewKey:string)=>Promise<string|undefined>;feedback:ReactNode;registerGuard:(id:string,guard:()=>Promise<boolean>)=>()=>void}){
 const state=useNavigation(true,panels,records,registerGuard),value=state.value,zh=locale==='zh';
 const [created,setCreated]=useState<string|null>(null),[adding,setAdding]=useState(false),[held,setHeld]=useState<string[]>([]),[shortcutOpen,setShortcutOpen]=useState(false),[shortcutPresent,setShortcutPresent]=useState(false),[settingsPresent,setSettingsPresent]=useState(false);
 const [editingNavigation,setEditingNavigation]=useState(false),library=useRef<HTMLElement>(null);
 const {settled}=state;
 const finishEditing=useCallback(()=>{if(settled())setEditingNavigation(false);},[settled]);
 useEffect(()=>{if(editingNavigation&&library.current)return bindBackNavigation(library.current,finishEditing,()=>true);},[editingNavigation,finishEditing]);
 const root=useRef<HTMLElement>(null),strip=useRef<HTMLDivElement>(null),shortcut=useRef<PageControl|null>(null),settingsPage=useRef<PageControl|null>(null),visited=useRef(new Set<string>()),flight=useRef(false);
 const [sideMount,setSideMount]=useState<HTMLDivElement|null>(null);
 const [selection,setSelection]=useState<{panelId:string|null}>();
 const selected=selection?selection.panelId:value?.selected??null,selectedEntry=panels.find(entry=>entry.panelId===selected);
 const target=value?.shortcut?panels.find(entry=>entry.panelId===value.shortcut):panels.find(entry=>entry.moduleKey==='calendar'&&entryAvailable(entry,records));
 const covered=settingsPresent||shortcutPresent;
 if(selected)visited.current.add(selected);if(shortcutPresent&&target)visited.current.add(target.panelId);
 const select=async(id:string,handoff=false)=>{
  if(flight.current||blocked||state.error||!settled()||!value)throw Error('navigation_unavailable');const entry=panels.find(entry=>entry.panelId===id);if(!entry||!entryAvailable(entry,records))throw Error('component_unavailable');if(selected===id)return;
  flight.current=true;
  try{
   if(selected){if(handoff)setHeld(current=>[...new Set([...current,selected])]);else if(!await beforeChange([selected]))throw Error('protected_input');}
   setEditingNavigation(false);
   setSelection({panelId:id});
   await onWorkspace(entry.workspaceId);
   await state.save({...value,selected:id});
  }finally{setSelection(undefined);flight.current=false;}
 };
 useEffect(()=>{if(created&&panels.some(entry=>entry.panelId===created)){setCreated(null);void select(created).catch(()=>{});}},[created,panels]);
 useEffect(()=>{controller.current={select:id=>select(id,true),finishNavigation:async()=>{if(!await beforeChange(held))return;setHeld([]);await shortcut.current?.close();},showComponents:toMore};return()=>{controller.current=null;};});
 const gesture=useRef({modalOpen,blocked,error:state.error,covered,editingNavigation,target,selected});gesture.current={modalOpen,blocked,error:state.error,covered,editingNavigation,target,selected};
 useEffect(()=>{const node=root.current;if(!node)return;let page:PageControl|null=null;return bindHorizontalSwipe(node,()=>{},()=>{const current=gesture.current;return !current.modalOpen&&!current.blocked&&!current.error&&!current.covered&&!current.editingNavigation;},{onStart:direction=>{const current=gesture.current;if(direction==='right'&&current.target?.panelId===current.selected)return false;page=direction==='left'?settingsPage.current:shortcut.current;return page?.begin()??false;},onMove:dx=>page?.move(dx),onEnd:async end=>{await page?.end(end);page=null;}});},[]);
 useEffect(()=>{const node=root.current,nav=strip.current?.parentElement;if(!node||!nav)return;const observer=new ResizeObserver(([entry])=>{const count=Math.max(2,Math.min(value?.slots??6,(value?.pinned.length??0)+2,Math.floor(entry.contentRect.width/48)));node.style.setProperty('--rf-mobile-tab-width',entry.contentRect.width/count+'px');});observer.observe(nav);return()=>observer.disconnect();},[value?.slots,value?.pinned.length]);
 useEffect(()=>{const node=strip.current?.querySelector<HTMLElement>('[aria-current=page]');if(!node||!strip.current)return;const area=strip.current;if(node.offsetLeft<area.scrollLeft)area.scrollLeft=node.offsetLeft;else if(node.offsetLeft+node.offsetWidth>area.scrollLeft+area.clientWidth)area.scrollLeft=node.offsetLeft+node.offsetWidth-area.clientWidth;},[selected,value?.pinned.join(',')]);
 const toMore=async()=>{if(!value||!selected||flight.current||blocked||state.error)return;flight.current=true;try{if(!await beforeChange([selected]))return;setSelection({panelId:null});await state.save({...value,selected:null});}catch{}finally{setSelection(undefined);flight.current=false;}};
 const add=(row:PluginRow,viewKey:string)=>{
  if(addBlocked)return;
  setAdding(true);
  void onAdd(row,viewKey).then(id=>{if(id)setCreated(id);}).catch(()=>{}).finally(()=>setAdding(false));
 };
 return <section {...mobilePressFeedback} ref={root} data-rf-ui="mobile-shell" data-panel-headers="hidden" aria-label={translate(zh, "workbench.mobileWorkbench")}>
 <div data-rf-part="mobile-page-base" inert={covered||undefined}><div data-rf-part="mobile-pages">
  {feedback}{(!value||selected)&&<NavigationFeedback state={state} zh={zh}/>}
  {!value&&!state.error&&<p role="status">{translate(zh, "workbench.loadingNavigation")}</p>}
  {value&&!selected&&<MobileLibrary panels={panels} records={records} locale={locale} state={state} value={value}
   editing={editingNavigation} blocked={blocked||adding} addBlocked={addBlocked} library={library} onEdit={()=>setEditingNavigation(true)} onDone={finishEditing}
   onSelect={id=>void select(id).catch(()=>{})} onAdd={add} onSettings={onSettings} onExtensions={onExtensions}/>}
  {selected&&!selectedEntry&&<p role="alert">{translate(zh, "workbench.theOriginalPanelIsUnavailableChooseAnotherIn")}</p>}
  {!paused&&panels.filter(entry=>visited.current.has(entry.panelId)).map(entry=><MobilePanel key={entry.panelId} entry={entry} row={records.find(row=>row.key===entry.moduleKey)} locale={locale} selected={selected===entry.panelId} side={shortcutPresent&&target?.panelId===entry.panelId} sideMount={sideMount} active={selected===entry.panelId||shortcutPresent&&target?.panelId===entry.panelId||held.includes(entry.panelId)} visible={!modalOpen&&!blocked&&(shortcutPresent?target?.panelId===entry.panelId:selected===entry.panelId&&!covered)} registerGuard={registerGuard}/>)}
 </div>
 <nav data-rf-ui="mobile-nav" data-rf-mode={value?.iconsOnly?'icons':'labels'} aria-label={translate(zh, "workbench.favoriteComponents")}>
  <div ref={strip} data-rf-ui="scroll-tabs">{value?.pinned.map(id=>{const entry=panels.find(entry=>entry.panelId===id),available=!!entry&&entryAvailable(entry,records),name=entry?label(entry,records,locale):(translate(zh, "workbench.unavailable3"));return <button key={id} type="button" data-rf-ui="mobile-nav-item" inert={editingNavigation||undefined} aria-current={selected===id?'page':undefined} aria-label={name} title={name} disabled={!available||blocked||state.error} onClick={()=>void select(id).catch(()=>{})}>
   <span data-rf-part="mobile-nav-indicator"><Icon name={moduleIcon(entry?.moduleKey??'')}/></span><span data-rf-part="mobile-nav-label">{name}</span>
  </button>;})}</div>
  <div data-rf-part="mobile-notifications" inert={editingNavigation||undefined}>{notifications}</div>
  <button type="button" data-rf-ui="mobile-nav-item" data-rf-part="mobile-more" inert={editingNavigation||undefined} aria-current={!selected||!value?.pinned.includes(selected)?'page':undefined} aria-label={translate(zh, "workbench.more")} disabled={blocked||state.error} onClick={()=>void toMore()}>
   <span data-rf-part="mobile-nav-indicator"><Icon name="reeflat-more"/></span><span data-rf-part="mobile-nav-label">{translate(zh, "workbench.more")}</span>
  </button>
 </nav><div data-rf-part="mobile-page-shade" aria-hidden="true"/></div>
 <MobilePage open={shortcutOpen} onOpenChange={setShortcutOpen} onPresenceChange={setShortcutPresent} beforeClose={()=>target?beforeChange([target.panelId]):Promise.resolve(state.settled())} control={shortcut} side="left" title={target?label(target,records,locale):(translate(zh, "workbench.calendar"))} backLabel={translate(zh, "workbench.backToComponent")}>{target?<div ref={setSideMount} data-rf-part="mobile-shortcut"/>:<div data-rf-ui="empty"><Icon name="reeflat-calendar"/><p>{translate(zh, "workbench.noCalendarComponentSelected")}</p></div>}</MobilePage>
 <MobileSettings open={settingsOpen} onOpenChange={onSettingsChange} onPresenceChange={setSettingsPresent} tab={settingsTab} onTabChange={onSettingsTab} locale={locale} control={settingsPage} beforeClose={()=>beforeChange(['mobile-navigation'])} feedback={settingsFeedback}>{settingsContent}</MobileSettings>
 </section>;
}
