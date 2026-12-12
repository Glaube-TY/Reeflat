import {translate} from '../../../packages/i18n/messages.mts';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {bindPopover} from '../../../sdk/plugin/ui.js';
import {useLayoutEffect,useRef,useState,type RefObject} from 'react';
import {canAddPanel,type PluginRow} from './native';
import {moduleIcon,type PanelEntry} from './PluginManager';

export const panelTransfer='application/x-reeflat-panel';

const isVisualView=(view:PluginRow['views'][number])=>view.hosts.includes('desktopCanvas')&&(view.kind==='component'||view.kind==='web');
interface Props {
 active:boolean;records:PluginRow[];panels:PanelEntry[];locale:'zh'|'en';busy:boolean;
 palette:RefObject<HTMLElement|null>;onAdd:(row:PluginRow,viewKey:string)=>Promise<void>;
 onFinish:()=>void;snap:boolean;setSnap:(enabled:boolean)=>void;interacting:boolean;
 canUndo:boolean;canRedo:boolean;onUndo:()=>void;onRedo:()=>void;onArrange:()=>void;onClear:()=>void;
}

export function PanelPicker({active,records,panels,locale,busy,palette,onAdd,onFinish,snap,setSnap,interacting,canUndo,canRedo,onUndo,onRedo,onArrange,onClear}:Props){
 const controls=useRef<HTMLDivElement>(null),anchor=useRef<HTMLDivElement>(null),trigger=useRef<HTMLButtonElement>(null);
 const searchBox=useRef<HTMLInputElement>(null);
 const [shown,setShown]=useState(false),[error,setError]=useState(false),[query,setQuery]=useState('');
 const [detail,setDetail]=useState<{key:string;query:string}|null>(null),[bundled,setBundled]=useState(true);
 useLayoutEffect(()=>{
  const node=palette.current;
  if(!active||!node){setShown(false);setDetail(null);return;}
  const detach=bindPopover(node,{
   position:'anchor',anchor:anchor.current!,initialFocus:'input[type=search]',returnFocus:trigger.current,
   contains:target=>target instanceof Node&&!!controls.current?.contains(target),
  });
  const update=()=>{
   const open=node.matches(':popover-open');
   setShown(open);
   if(!open)setDetail(null);
  };
  node.addEventListener('toggle',update);
  return()=>{node.removeEventListener('toggle',update);detach();};
 },[active,palette]);

 const add=async(row:PluginRow,viewKey:string)=>{
  if(busy)return;
  setError(false);
  try{await onAdd(row,viewKey);}catch{setError(true);}
 };
 if(!active)return null;
 const zh=locale==='zh',label=translate(zh, "workbench.addPanel"),searchLabel=translate(zh, "workbench.searchPanels");
 const undoLabel=translate(zh, "workbench.undoLayout"),redoLabel=translate(zh, "workbench.redoLayout"),arrangeLabel=translate(zh, "workbench.smartLayout"),clearLabel=translate(zh, "workbench.clearWorkbench");
 const editingBusy=busy||interacting;
 const chooseSource=(builtin:boolean)=>{setBundled(builtin);setDetail(null);};
 const plugins=shown?records.filter(row=>row.installed&&row.enabled&&row.registered&&row.bundled===bundled&&row.views.some(isVisualView)):[];
 const selected=plugins.find(row=>row.key===detail?.key);
 const searchValue=selected&&detail?detail.query:query;
 const search=searchValue.trim().toLocaleLowerCase();
 const matches=(text:string)=>text.toLocaleLowerCase().includes(search);
 const visiblePlugins=selected?[]:plugins.filter(row=>matches(row.name[locale])||row.views.some(view=>isVisualView(view)&&matches(view.title[locale])));
 const visibleViews=selected?.views.filter(view=>isVisualView(view)&&matches(view.title[locale]))??[];
 const browse=(key:string|null)=>{
  setDetail(key===null?null:{key,query:''});
  searchBox.current?.focus({preventScroll:true});
 };
 return <div ref={controls} data-rf-part="panel-picker">
  <div ref={anchor} data-rf-part="panel-picker-anchor">
   <button ref={trigger} type="button" data-rf-part="add-panel-launcher" data-rf-variant="primary" popoverTarget="panel-picker" aria-haspopup="dialog">
    <Icon name="reeflat-puzzle"/>{label}
   </button>
  </div>
  <section id="panel-picker" ref={palette} popover="manual" role="dialog" aria-label={label} data-rf-ui="popover" data-rf-part="panel-palette">
   {shown&&<div data-rf-ui="segmented" data-rf-part="panel-picker-source" role="group" aria-label={translate(zh, "workbench.pluginSource")}>
    <button type="button" data-rf-size="sm" aria-pressed={bundled} onClick={()=>chooseSource(true)}>{translate(zh, "workbench.builtIn")}</button>
    <button type="button" data-rf-size="sm" aria-pressed={!bundled} onClick={()=>chooseSource(false)}>{translate(zh, "workbench.thirdParty")}</button>
   </div>}
   <label data-rf-part="panel-picker-search">
    <Icon name="reeflat-search" size={16}/>
    <input ref={searchBox} type="search" aria-label={searchLabel} placeholder={searchLabel} value={searchValue}
     onChange={event=>{const value=event.target.value;if(selected)setDetail({key:selected.key,query:value});else setQuery(value);}}/>
   </label>
   {shown&&<>
    {selected&&<button type="button" data-rf-variant="ghost" data-rf-part="panel-picker-back" aria-label={translate(zh, "workbench.backToPlugins")} onClick={()=>browse(null)}>
     <Icon name="reeflat-chevron-left"/><strong>{selected.name[locale]}</strong>
    </button>}
    {error&&<p role="alert">{translate(zh, "workbench.additionUnconfirmedCheckWorkspaceState")}</p>}
    {selected?<ul key={'views:'+selected.key}>{visibleViews.map(view=>{
     const unavailable=selected.available===false||view.available===false;
     const addable=canAddPanel(selected,panels,view.key),disabled=busy||!addable;
     const status=unavailable?(translate(zh, "workbench.unavailableOnThisDevice2")):!addable?(translate(zh, "workbench.limitReached")):'';
     return <li key={view.key}><button type="button" data-rf-part="panel-picker-tile" draggable={!disabled} disabled={disabled}
      title={view.title[locale]} aria-label={(translate(zh, "workbench.add2"))+view.title[locale]} onClick={()=>void add(selected,view.key)}
      onDragStart={event=>{event.dataTransfer.effectAllowed='copy';event.dataTransfer.setData(panelTransfer,JSON.stringify({key:selected.key,viewKey:view.key}));}}>
      <Icon name={view.iconKey}/><span data-rf-part="panel-picker-caption">
       <strong>{view.title[locale]}</strong>{status&&<small>{status}</small>}
      </span>
     </button></li>;
    })}</ul>:<ul key="plugins">{visiblePlugins.map(row=><li key={row.key}>
     <button type="button" data-rf-part="panel-picker-tile" title={row.name[locale]} onClick={()=>browse(row.key)}>
      <Icon name={moduleIcon(row.key)}/><strong>{row.name[locale]}</strong>
     </button>
    </li>)}</ul>}
    {(selected?!visibleViews.length:!visiblePlugins.length)&&<p role="status">{search?(translate(zh, "workbench.noMatchingPanels")):(translate(zh, "workbench.noPanelsAvailable"))}</p>}
   </>}
  </section>
  <div data-rf-part="layout-edit-bar" role="group" aria-label={translate(zh, "workbench.workbenchEditingActions")}>
   <div data-rf-part="layout-edit-actions">
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={undoLabel} title={undoLabel} disabled={editingBusy||!canUndo} onClick={onUndo}><Icon name="reeflat-undo"/></button>
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={redoLabel} title={redoLabel} disabled={editingBusy||!canRedo} onClick={onRedo}><Icon name="reeflat-redo"/></button>
   </div>
   <button type="button" data-rf-part="layout-done" data-rf-size="lg" disabled={busy} onClick={onFinish}>
    {translate(zh, "workbench.finishEditing")}
   </button>
   <div data-rf-part="layout-edit-actions">
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={arrangeLabel} title={arrangeLabel} disabled={editingBusy||shown||!panels.length} onClick={onArrange}><Icon name="reeflat-grid-3x3"/></button>
    <button type="button" data-rf-part="snap-toggle" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "workbench.snap")} aria-pressed={snap} disabled={editingBusy} onClick={()=>setSnap(!snap)}
     title={translate(zh, "workbench.snapToCanvasAndPanelEdgesWhenMoving")}>
     <Icon name="reeflat-magnet"/>
    </button>
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={clearLabel} title={clearLabel} disabled={editingBusy||!panels.length} onClick={onClear}><Icon name="reeflat-delete"/></button>
   </div>
  </div>
 </div>;
}
