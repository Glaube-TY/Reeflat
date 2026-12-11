import {translate} from '../../../packages/i18n/messages.mts';
import {useLayoutEffect,useRef,useState,type PointerEvent as ReactPointerEvent,type KeyboardEvent as ReactKeyboardEvent} from 'react';
import {resizeDirections,type ResizeDirection} from './layout';
import {resizePoints,resizeSpring} from './resize-motion';
interface Props {space:Record<'left'|'right'|'top'|'bottom',number>;active:ResizeDirection|null;disabled:boolean;locale:'zh'|'en';label:string;onBegin:(event:ReactPointerEvent<HTMLElement>,direction:ResizeDirection)=>void;onMove:(event:ReactPointerEvent<HTMLElement>)=>void;onEnd:(event:ReactPointerEvent<HTMLElement>)=>void;onCancel:(event:ReactPointerEvent<HTMLElement>)=>void;onKey:(event:ReactKeyboardEvent<HTMLElement>,direction:ResizeDirection)=>void}
export function ResizeHandles({space,active,disabled,locale,label,onBegin,onMove,onEnd,onCancel,onKey}:Props){
 const [hover,setHover]=useState<ResizeDirection|null>(null),[focus,setFocus]=useState<ResizeDirection|null>(null),nodes=useRef(new Map<ResizeDirection,SVGPolygonElement>()),keyboard=useRef(false);
 const target=useRef({direction:active??hover??focus,active});target.current={direction:active??hover??focus,active};
 const drive=useRef<(immediate?:boolean)=>void>(()=>{});
 useLayoutEffect(()=>{
  const preference=matchMedia('(prefers-reduced-motion: reduce)'),states=new Map(resizeDirections.map(direction=>[direction,{value:0,velocity:0,fill:0,fillVelocity:0}]));let frame=0,last=0;
  const draw=(time:number,immediate=false)=>{
   frame=0;const dt=last?(time-last)/1000:1/60;last=time;let moving=false;
   for(const direction of resizeDirections){const state=states.get(direction)!,shape=target.current.direction===direction?1:0,fill=target.current.active===direction?1:0;
    const a=immediate?{value:shape,velocity:0,resting:true}:resizeSpring(state.value,state.velocity,shape,dt),b=immediate?{value:fill,velocity:0,resting:true}:resizeSpring(state.fill,state.fillVelocity,fill,dt);
    Object.assign(state,{value:a.value,velocity:a.velocity,fill:b.value,fillVelocity:b.velocity});const node=nodes.current.get(direction);
    if(node){node.setAttribute('points',resizePoints(direction,a.value));node.style.fill='color-mix(in srgb,var(--rf-layout-accent) '+Math.max(0,Math.min(100,b.value*100))+'%,var(--rf-layout-handle-bg))';}
    moving ||= !a.resting||!b.resting;
   }
   if(moving)frame=requestAnimationFrame(time=>draw(time));else last=0;
  };
  drive.current=(immediate=false)=>{if(frame)cancelAnimationFrame(frame);frame=0;if(immediate||preference.matches)draw(performance.now(),true);else frame=requestAnimationFrame(time=>draw(time));};
  const changed=()=>drive.current(preference.matches);preference.addEventListener('change',changed);drive.current(true);
  return()=>{cancelAnimationFrame(frame);preference.removeEventListener('change',changed);drive.current=()=>{};};
 },[]);
 useLayoutEffect(()=>drive.current(!!focus&&!active&&keyboard.current),[active,hover,focus]);
 const names={left:"workbench.resizeDirection.left",right:"workbench.resizeDirection.right",top:"workbench.resizeDirection.top",bottom:"workbench.resizeDirection.bottom",topLeft:"workbench.resizeDirection.topLeft",topRight:"workbench.resizeDirection.topRight",bottomLeft:"workbench.resizeDirection.bottomLeft",bottomRight:"workbench.resizeDirection.bottomRight"} as const;
 const offset=(side:keyof Props['space'])=>'max(calc(var(--rf-layout-handle-hit-size) / -2), '+(-space[side])+'px)';
 return <>{resizeDirections.map(direction=><button type="button" key={direction} data-rf-part="resize-handle" data-direction={direction} data-dragging={active===direction||undefined} aria-label={translate(locale, "workbench.resizePanelHandle", [translate(locale, names[direction]), label])} disabled={disabled} style={{left:direction.toLowerCase().includes('left')?offset('left'):undefined,right:direction.toLowerCase().includes('right')?offset('right'):undefined,top:direction.toLowerCase().includes('top')?offset('top'):undefined,bottom:direction.toLowerCase().includes('bottom')?offset('bottom'):undefined}}
  onPointerEnter={event=>{if(event.pointerType==='mouse'){keyboard.current=false;setHover(direction);}}} onPointerLeave={()=>setHover(old=>old===direction?null:old)}
  onFocus={event=>{if(event.currentTarget.matches(':focus-visible')){keyboard.current=true;setFocus(direction);}}} onBlur={()=>setFocus(null)}
  onPointerDown={event=>{keyboard.current=false;onBegin(event,direction);setFocus(null);}}
  onPointerMove={onMove} onPointerUp={event=>{const rect=event.currentTarget.getBoundingClientRect();setHover(event.pointerType==='mouse'&&event.clientX>=rect.left&&event.clientX<=rect.right&&event.clientY>=rect.top&&event.clientY<=rect.bottom?direction:null);onEnd(event);}}
  onPointerCancel={onCancel} onLostPointerCapture={onCancel} onKeyDown={event=>{keyboard.current=true;setFocus(direction);onKey(event,direction);}}>
  <svg aria-hidden="true" viewBox="-15 -15 30 30"><polygon ref={node=>{if(node)nodes.current.set(direction,node);else nodes.current.delete(direction);}} points={resizePoints(direction,0)} vectorEffect="non-scaling-stroke"/></svg>
 </button>)}</>;
}
