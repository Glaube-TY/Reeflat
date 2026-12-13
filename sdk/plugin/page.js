import {bindHorizontalSwipe,bindBackNavigation} from './gestures.js';
import {layerState} from './ui.js';

/** A full-page navigation surface. Dialogs keep their existing, separate layer stack. */
export function bindPage(element,options) {
 let open=false,present=false,disposed=false,drag=null,animation=null,checking=false,progress=0,returnFocus=null;
 const sign=options.side==='left'?-1:1,reduce=matchMedia('(prefers-reduced-motion:reduce)');
 const base=element.parentElement?.querySelector(':scope > [data-rf-part=mobile-page-base]');
 const shade=base?.querySelector(':scope > [data-rf-part=mobile-page-shade]');
 const edge=element.querySelector(':scope > [data-rf-part=mobile-page-edge]');
 const clamp=value=>Math.max(0,Math.min(1,value));
 const tracks=value=>[
  [element,'transform',reduce.matches?'none':'translateX('+(sign*(1-value)*100)+'%)'],
  [element,'opacity',String(reduce.matches?clamp(value):1)],
  [base,'transform',reduce.matches?'none':'translateX('+(-sign*18*clamp(value))+'%)'],
  [shade,'opacity',String(reduce.matches?0:clamp(value)*.14)],
  [edge,'opacity',String(reduce.matches?0:clamp(value))],
 ];
 const paint=value=>{
  progress=value;
  for(const [node,property,state] of tracks(value))if(node&&(present||node===element||node===edge))node.style[property]=state;
 };
 const current=()=>{
  const style=getComputedStyle(element);
  return reduce.matches?Number(style.opacity):1-new DOMMatrixReadOnly(style.transform).m41/(sign*(element.offsetWidth||1));
 };
 const cancel=()=>{animation?.forEach(motion=>motion.cancel());animation=null;};
 const stop=()=>{const value=animation?current():progress;cancel();paint(value);};
 const clearDepth=()=>{base?.style.removeProperty('transform');shade?.style.removeProperty('opacity');};
 const show=()=>{element.hidden=false;element.inert=false;if(!present){returnFocus=document.activeElement instanceof HTMLElement?document.activeElement:null;returnFocus?.blur();present=true;element.dataset.rfPagePresent='true';options.onPresenceChange?.(true);requestAnimationFrame(()=>{if(!disposed&&present&&!element.closest('[inert]')&&!layerState().count)element.querySelector('button')?.focus({preventScroll:true});});}};
 const settle=(next,instant=false,velocity)=>{
  stop();show();open=next;
  const style=getComputedStyle(element);
  const raw=style.getPropertyValue(reduce.matches?'--rf-motion-fast':'--rf-mobile-page-duration').trim();
  const baseDuration=Math.max(0,parseFloat(raw)*(raw.endsWith('ms')?1:1000))||0;
  let duration=instant?0:baseDuration;
  const end=next?1:0;
  if(duration&&velocity!==undefined&&!reduce.matches){
   const width=element.offsetWidth||1;
   const travel=Math.abs(end-progress)*width;
   duration=Math.min(baseDuration,Math.max(baseDuration*.4,travel/Math.max(Math.abs(velocity),width/baseDuration)));
  }
  const from=tracks(progress),easing=style.getPropertyValue('--rf-mobile-page-easing').trim();
  paint(end);
  const motion=tracks(end).flatMap(([node,property,to],index)=>{
   if(!node||to===from[index][2])return [];
   return [node.animate([{[property]:from[index][2]},{[property]:to}],{duration,easing:CSS.supports('transition-timing-function',easing)?easing:'linear'})];
  });
  animation=motion;
  return Promise.allSettled(motion.map(item=>item.finished)).then(()=>{
   if(disposed||animation!==motion)return;
   cancel();
   if(!next){
    if(element.contains(document.activeElement))document.activeElement.blur();
    element.hidden=true;element.inert=true;present=false;element.dataset.rfPagePresent='false';
    clearDepth();options.onPresenceChange?.(false);
    const target=returnFocus;returnFocus=null;
    if(target)requestAnimationFrame(()=>{if(!disposed&&!present&&target.isConnected&&!target.closest('[hidden],[inert]')&&!layerState().count)target.focus({preventScroll:true});});
   }
  });
 };
 const setOpen=(next,instant=false)=>{if(disposed||open===next)return Promise.resolve();if(!next)return close(instant).then(closed=>{if(!closed&&!checking&&!disposed&&open)options.onOpenChange(true);});if(drag)return Promise.resolve();return settle(true,instant);};
 const close=async(instant=false,velocity)=>{
  if(disposed||checking||!open||!present||layerState().count||element.querySelector('[data-rf-page-present=true]'))return false;checking=true;drag=null;
  try{const allowed=await options.beforeClose?.();if(disposed)return false;if(allowed===false||layerState().count){await settle(true,instant);return false;}const animation=settle(false,instant,velocity);options.onOpenChange(false);await animation;return true;}catch{if(!disposed)await settle(true,instant);return false;}finally{checking=false;}
 };
 const begin=()=>{if(disposed||checking)return false;stop();show();drag={start:progress,wasOpen:open,width:element.offsetWidth||1};if(!open){open=true;options.onOpenChange(true);}return true;};
 const move=dx=>{if(!drag||disposed)return;let value=drag.start-sign*dx/drag.width;if(value<0)value=value/(1-value*8);if(value>1)value=1+(value-1)/(1+(value-1)*8);paint(value);};
 const end=async({velocityX=0,cancelled=false})=>{
  if(!drag||disposed)return;const original=drag.wasOpen;drag=null;
  const inward=-sign*velocityX,next=cancelled?original:Math.abs(inward)>.11?inward>0:progress>=.5;
  if(!next){await close(false,velocityX);return;}options.onOpenChange(true);await settle(true,false,velocityX);
 };
 element.hidden=true;element.inert=true;element.dataset.rfPagePresent='false';paint(0);
 const top=()=>present&&!element.closest('[inert]')&&!element.querySelector('[data-rf-page-present=true]');
 const unbind=bindHorizontalSwipe(element,()=>{},()=>top()&&!checking&&layerState().count===0,{onStart:direction=>direction===(sign===-1?'left':'right')&&begin(),onMove:move,onEnd:end});
 const back=bindBackNavigation(element,()=>close(document.activeElement?.matches(':focus-visible')),top);
 const escape=event=>{if(event.key==='Escape'&&!event.repeat&&!event.isComposing&&!event.defaultPrevented&&top()&&layerState().count===0){event.preventDefault();event.stopImmediatePropagation();void close(true);}};
 window.addEventListener('keydown',escape);
 const changed=()=>{if(animation)void settle(open,true);else paint(progress);};reduce.addEventListener('change',changed);
 return {setOpen,begin,move,end,close,destroy(){disposed=true;cancel();if(present)clearDepth();unbind();back();window.removeEventListener('keydown',escape);reduce.removeEventListener('change',changed);}};
}
