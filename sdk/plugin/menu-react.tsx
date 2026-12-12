import {createContext,useContext,useEffect,useLayoutEffect,useRef,useState,type KeyboardEvent} from 'react';
import {createPortal} from 'react-dom';
import {useLayer} from './layers-react';
import {layerContainer} from './ui.js';
import {Icon} from './icons-react.js';
export interface MenuAction {key?:string;label:string;run?:()=>void;children?:MenuAction[];disabled?:boolean;group?:string;icon?:string;checked?:boolean;keywords?:string}
export interface MenuState {x:number;y:number;label:string;actions:MenuAction[];returnFocus:HTMLElement|null;onDismiss?:()=>void;sourceSurfaceId?:string;sourceMenuId?:string;anchor?:HTMLElement;search?:string;workbenchActions?:boolean}
const contextMenuHost=createContext<{open:(menu:MenuState)=>MenuState;close:(menu:MenuState)=>void}|null>(null);
export const ContextMenuProvider=contextMenuHost.Provider;
/** Components contribute actions; the workbench owns the menu and its lifetime. */
export function useContextMenu(){
 const host=useContext(contextMenuHost),owned=useRef<MenuState|null>(null),close=host?.close;
 useEffect(()=>()=>{if(owned.current)close?.(owned.current);},[close]);
 return Object.assign((menu:MenuState)=>{if(!host)throw Error('context_menu_host_unavailable');owned.current=host.open(menu);},{close:()=>{if(owned.current)close?.(owned.current);}});
}
export function ContextMenu({menu,onClose}:{menu:MenuState;onClose:(dismissed?:boolean)=>void}){
 const root=useRef<HTMLDivElement>(null),submenu=useRef<HTMLDivElement>(null),parent=useRef<HTMLButtonElement>(null),[expanded,setExpanded]=useState<number>(),[query,setQuery]=useState('');
 const leaveTimer=useRef<ReturnType<typeof setTimeout>>(undefined),focusChild=useRef(false);
 useLayer(root,true,{topLayer:true,position:menu.anchor?'anchor':'cursor',anchor:menu.anchor,point:{x:menu.x,y:menu.y},returnFocus:menu.returnFocus,initialFocus:menu.search?'input':'button:not(:disabled)',onDismiss:()=>onClose()});
 useLayoutEffect(()=>{
  const anchor=menu.anchor;
  if(!anchor||anchor.getAttribute('aria-haspopup')!=='menu')return;
  const expanded=anchor.getAttribute('aria-expanded');
  anchor.setAttribute('aria-expanded','true');
  return()=>{if(expanded===null)anchor.removeAttribute('aria-expanded');else anchor.setAttribute('aria-expanded',expanded);};
 },[menu.anchor]);
 const keep=()=>clearTimeout(leaveTimer.current);
 const back=()=>{keep();setExpanded(undefined);parent.current?.focus({preventScroll:true});};
 const leave=()=>{keep();leaveTimer.current=setTimeout(()=>{if(submenu.current?.contains(document.activeElement))parent.current?.focus({preventScroll:true});setExpanded(undefined);},140);};
 const branch=(index:number,button:HTMLButtonElement,focus=false)=>{keep();parent.current=button;focusChild.current=focus;if(expanded===index&&focus)submenu.current?.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus({preventScroll:true});setExpanded(index);};
 useLayoutEffect(()=>{keep();setExpanded(undefined);setQuery('');},[menu]);
 useLayoutEffect(()=>{keep();setExpanded(undefined);},[query]);
 useLayoutEffect(()=>{
  const node=submenu.current,anchor=parent.current;if(!node||!anchor)return;
  // A submenu shares its root's interaction layer, including outside click and Escape.
  node.showPopover?.();const rect=node.getBoundingClientRect(),at=anchor.getBoundingClientRect();let x=at.right+6;if(x+rect.width>innerWidth-4)x=at.left-rect.width-6;
  node.style.left=Math.max(4,Math.min(x,innerWidth-rect.width-4))+'px';node.style.top=Math.max(4,Math.min(at.top,innerHeight-rect.height-4))+'px';
  if(focusChild.current)node.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus({preventScroll:true});
  return()=>{if('hidePopover' in node&&node.matches(':popover-open'))node.hidePopover();};
 },[expanded]);
 useEffect(()=>{
  const dismiss=()=>onClose(),scroll=(event:Event)=>{if(!root.current?.contains(event.target as Node))onClose();};
  window.addEventListener('resize',dismiss);window.addEventListener('scroll',scroll,true);
  return()=>{keep();window.removeEventListener('resize',dismiss);window.removeEventListener('scroll',scroll,true);};
 },[menu,onClose]);
 const key=(event:KeyboardEvent<HTMLDivElement>,nested=false)=>{
  if(event.nativeEvent.isComposing)return;event.stopPropagation();
  if(nested&&event.key==='ArrowLeft'){event.preventDefault();back();return;}
  if(event.key==='Escape'||event.key==='Tab'){event.preventDefault();onClose();return;}
  if(event.key==='ArrowRight'&&!nested){const node=document.activeElement as HTMLButtonElement,index=Number(node.dataset.submenu);if(node.hasAttribute('data-submenu')){event.preventDefault();branch(index,node,true);}return;}
  const buttons=Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')).filter(node=>node.closest('[role=menu]')===event.currentTarget),index=buttons.indexOf(document.activeElement as HTMLButtonElement);
  if(!buttons.length)return;
  const next=event.key==='ArrowDown'?(index+1)%buttons.length:event.key==='ArrowUp'?(index+buttons.length-1)%buttons.length:event.key==='Home'?0:event.key==='End'?buttons.length-1:-1;
  if(next>=0){event.preventDefault();buttons[next].focus({preventScroll:true});}
 };
 // shortcut: one submenu level; extend when a caller supplies deeper actions.
 const actions=(items:MenuAction[],nested=false)=>items.map((action,index)=><div key={action.key??action.label} style={{position:'relative'}}>
  {index>0&&action.group!==items[index-1].group&&<div role="separator"/>}
  <button role={action.checked===undefined?"menuitem":"menuitemradio"} aria-checked={action.checked} type="button" disabled={action.disabled} aria-haspopup={action.children?'menu':undefined} aria-expanded={action.children?expanded===index:undefined} data-submenu={action.children?index:undefined} onPointerEnter={event=>{if(event.pointerType==='touch')return;if(action.children&&!action.disabled)branch(index,event.currentTarget);else if(!nested){keep();setExpanded(undefined);}}} onClick={event=>{if(action.children){branch(index,event.currentTarget,true);}else{onClose(false);requestAnimationFrame(()=>action.run?.());}}}><span className="rf-menu-label">{action.icon&&<Icon name={action.icon} size={16}/>}{action.label}</span>{action.checked&&<Icon name="reeflat-check" size={14}/>} {action.children&&<span aria-hidden="true">›</span>}</button>
  {!nested&&action.children&&expanded===index&&<div ref={submenu} role="menu" aria-label={action.label} popover="manual" data-rf-part="context-menu" style={{position:'fixed',inset:'auto',margin:0,left:menu.x,top:menu.y}} onPointerEnter={keep} onPointerLeave={leave} onKeyDown={event=>key(event,true)}>{actions(action.children,true)}</div>}
 </div>);
 return createPortal(<div ref={root} role="menu" aria-label={menu.label} data-rf-part="context-menu" style={{left:menu.x,top:menu.y}} onPointerEnter={keep} onPointerLeave={leave} onKeyDown={event=>key(event)} onContextMenu={event=>{event.preventDefault();event.stopPropagation();}}>{menu.search&&<input type="search" aria-label={menu.search} placeholder={menu.search} value={query} onChange={event=>setQuery(event.target.value)} onKeyDown={event=>{if(event.nativeEvent.isComposing)return;if(event.key===' '||event.key==='ArrowLeft'||event.key==='ArrowRight'||event.key==='Home'||event.key==='End')event.stopPropagation();if(event.key==='Enter'){event.preventDefault();root.current?.querySelector<HTMLButtonElement>('button:not(:disabled)')?.click();}}}/>}{actions(menu.actions.filter(action=>!menu.search||(action.label+' '+(action.keywords??'')).toLowerCase().includes(query.trim().toLowerCase())))}</div>,layerContainer());
}
