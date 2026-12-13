import {bindHorizontalSwipe,bindBackNavigation} from './gestures.js';
import {layerState} from './ui.js';

/** A full-page navigation surface. Dialogs keep their existing, separate layer stack. */
export function bindPage(element,options) {
 let open=false,present=false,disposed=false,drag=null,animation=null,checking=false,progress=0,returnFocus=null;
 const sign=options.side==='left'?-1:1,reduce=matchMedia('(prefers-reduced-motion:reduce)');
 const base=element.parentElement?.querySelector(':scope > [data-rf-part=mobile-page-base]');
 const shade=base?.querySelector(':scope > [data-rf-part=mobile-page-shade]');
 const edge=element.querySelector(':scope > [data-rf-part=mobile-page-edge]');
 let frame=0,startProgress=0;
 const clamp=value=>Math.max(0,Math.min(1,value));
 const tracks=value=>[
  [element,'transform',reduce.matches?'none':'translateX('+(sign*(1-value)*100)+'%)'],
  [shade,'opacity',String(reduce.matches?0:clamp(value)*.14)],
  [edge,'opacity',String(reduce.matches?0:clamp(value))],
 ];
 const paint=value=>{
  progress=value;
  for(const [node,property,state] of tracks(value))if(node&&(present||node===element||node===edge))node.style[property]=state;
 };
 const cancel=()=>{
  animation?.forEach(motion=>{
   if(motion.playState!=='finished')motion.cancel();
   motion.effect=null;
  });
  animation=null;
 };
 const stop=()=>{
  if(!animation)return;
  const motion=animation[0];
  const fraction=motion?.effect?.getComputedTiming().progress??(!motion||motion.playState==='finished'?1:0);
  cancel();
  paint(startProgress+(progress-startProgress)*fraction);
 };
 const clearMotion=()=>{
  element.style.transform='';
  if(shade)shade.style.opacity='';
  if(edge)edge.style.opacity='';
 };
 const show=()=>{element.hidden=false;element.inert=false;if(!present){returnFocus=document.activeElement instanceof HTMLElement?document.activeElement:null;returnFocus?.blur();present=true;element.dataset.rfPagePresent='true';options.onPresenceChange?.(true);requestAnimationFrame(()=>{if(!disposed&&present&&!element.closest('[inert]')&&!layerState().count)element.querySelector('button')?.focus({preventScroll:true});});}};
 const settle=(next,instant=false,velocity,width)=>{
  const style=getComputedStyle(element);
  const raw=style.getPropertyValue('--rf-mobile-page-duration').trim();
  const easing=style.getPropertyValue('--rf-mobile-page-easing').trim();
  const baseDuration=Math.max(0,parseFloat(raw)*(raw.endsWith('ms')?1:1000))||0;
  stop();show();open=next;
  let duration=instant||reduce.matches||document.hidden?0:baseDuration;
  const end=next?1:0;
  if(duration&&width&&velocity!==undefined){
   const travel=Math.abs(end-progress)*width;
   duration=Math.min(baseDuration,Math.max(baseDuration*.4,travel/Math.max(Math.abs(velocity),width/baseDuration)));
  }
  startProgress=progress;
  const from=tracks(progress);
  paint(end);
  const motion=tracks(end).flatMap(([node,property,to],index)=>{
   if(!duration||!node||to===from[index][2])return [];
   return [node.animate([{[property]:from[index][2]},{[property]:to}],{duration,easing:CSS.supports('transition-timing-function',easing)?easing:'linear'})];
  });
  animation=motion;
  return Promise.allSettled(motion.map(item=>item.finished)).then(()=>{
   if(disposed||animation!==motion)return;
   cancel();clearMotion();
   if(!next){
    if(element.contains(document.activeElement))document.activeElement.blur();
    element.hidden=true;element.inert=true;present=false;element.dataset.rfPagePresent='false';
    options.onPresenceChange?.(false);
    const target=returnFocus;returnFocus=null;
    if(target)requestAnimationFrame(()=>{if(!disposed&&!present&&target.isConnected&&!target.closest('[hidden],[inert]')&&!layerState().count)target.focus({preventScroll:true});});
   }
  });
 };
 const setOpen=(next,instant=false)=>{if(disposed||open===next)return Promise.resolve();if(!next)return close(instant).then(closed=>{if(!closed&&!checking&&!disposed&&open)options.onOpenChange(true);});if(drag)return Promise.resolve();return settle(true,instant);};
 const cancelFrame=()=>{
  if(frame)cancelAnimationFrame(frame);
  frame=0;
 };
 const close=async(instant=false,velocity,width)=>{
  if(disposed||checking||!open||!present||layerState().count||element.querySelector('[data-rf-page-present=true]'))return false;checking=true;cancelFrame();drag=null;
  try{const allowed=await options.beforeClose?.();if(disposed)return false;if(allowed===false||layerState().count){await settle(true,instant);return false;}const closing=settle(false,instant,velocity,width);options.onOpenChange(false);await closing;return true;}catch{if(!disposed)await settle(true,instant);return false;}finally{checking=false;}
 };
 const begin=()=>{
  if(disposed||checking||drag)return false;
  const width=present?element.offsetWidth:0;
  stop();show();
  drag={start:progress,wasOpen:open,width:width||element.offsetWidth||1,value:progress};
  if(!open){open=true;options.onOpenChange(true);}
  return true;
 };
 const position=dx=>{
  const value=drag.start-sign*dx/drag.width;
  if(value<0)return value/(1-value*8);
  if(value>1)return 1+(value-1)/(1+(value-1)*8);
  return value;
 };
 const move=dx=>{
  if(!drag||disposed)return;
  drag.value=position(dx);
  if(!frame&&!reduce.matches)frame=requestAnimationFrame(()=>{
   frame=0;
   if(drag)paint(drag.value);
  });
 };
 const end=async({dx,velocityX=0,cancelled=false})=>{
  if(!drag||disposed)return;
  cancelFrame();
  const {wasOpen,width,value}=drag;
  paint(dx===undefined?value:position(dx));
  drag=null;
  const inward=-sign*velocityX,next=cancelled?wasOpen:Math.abs(inward)>.11?inward>0:progress>=.5;
  if(!next){await close(false,velocityX,width);return;}
  options.onOpenChange(true);await settle(true,false,velocityX,width);
 };
 element.hidden=true;element.inert=true;element.dataset.rfPagePresent='false';
 const top=()=>present&&!element.closest('[inert]')&&!element.querySelector('[data-rf-page-present=true]');
 const unbind=bindHorizontalSwipe(element,()=>{},()=>top()&&!checking&&layerState().count===0,{onStart:direction=>direction===(sign===-1?'left':'right')&&begin(),onMove:move,onEnd:end});
 const back=bindBackNavigation(element,()=>close(document.activeElement?.matches(':focus-visible')),top);
 const escape=event=>{if(event.key==='Escape'&&!event.repeat&&!event.isComposing&&!event.defaultPrevented&&top()&&layerState().count===0){event.preventDefault();event.stopImmediatePropagation();void close(true);}};
 window.addEventListener('keydown',escape);
 const changed=()=>{
  if(drag)void end({cancelled:true});
  animation?.forEach(motion=>motion.finish());
 };
 reduce.addEventListener('change',changed);
 window.addEventListener('resize',changed);
 window.addEventListener('pagehide',changed);
 document.addEventListener('visibilitychange',changed);
 return {setOpen,begin,move,end,close,destroy(){
  disposed=true;cancelFrame();drag=null;cancel();clearMotion();unbind();back();
  window.removeEventListener('keydown',escape);
  window.removeEventListener('resize',changed);
  window.removeEventListener('pagehide',changed);
  document.removeEventListener('visibilitychange',changed);
  reduce.removeEventListener('change',changed);
 }};
}
