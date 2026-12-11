import {createElement,useLayoutEffect,useRef} from 'react';
import {bindSidebarResize} from './sidebar.js';
export function SidebarResizeHandle({name,label,min=120,max=600,edge='end'}){const ref=useRef(null);useLayoutEffect(()=>bindSidebarResize(ref.current,{name,min,max,edge}),[name,min,max,edge]);return createElement('div',{ref,role:'separator',tabIndex:0,'aria-label':label,'aria-orientation':'vertical','data-rf-ui':'sidebar-resize','data-rf-edge':edge==='start'?edge:undefined});}
