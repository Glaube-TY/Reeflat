/** One shared horizontal gesture recognizer; native scrolling, editing and system edges keep their input. */
export function bindHorizontalSwipe(element,onSwipe,available=()=>true,options={}) {
 let pending=null,skipUntil=0;
 const report=(own,cancelled)=>{if(!own?.dragged)return;skipUntil=Date.now()+200;if(options.onEnd)void options.onEnd({dx:own.dx,velocityX:own.velocity,cancelled});else if(!cancelled&&available()&&Math.abs(own.dx)>=58)onSwipe(own.dx>0?'right':'left');};
 const reset=()=>{const own=pending;pending=null;report(own,true);};
 const down=event=>{
  if(!available()||event.pointerType==='touch'||event.button!==0||!event.isPrimary)return;
  const target=event.target;if(!(target instanceof Element)||target.closest('input,textarea,select,a,[contenteditable],[role=slider]'))return;
  const region=target.closest('[data-rf-horizontal-gestures],[data-rf-ui=scroll-tabs]');if(region&&region!==element&&element.contains(region))return;
  const bounds=element.getBoundingClientRect();if(event.clientX-bounds.left<24||bounds.right-event.clientX<24)return;
  for(let parent=target;parent&&parent!==element;parent=parent.parentElement)if(parent.scrollWidth>parent.clientWidth+2&&['auto','scroll'].includes(getComputedStyle(parent).overflowX))return;
  pending={id:event.pointerId,x:event.clientX,y:event.clientY,lastX:event.clientX,time:event.timeStamp,dx:0,velocity:0,dragged:false,touch:!!event.touch};
 };
 const move=event=>{
  if(!pending||pending.id!==event.pointerId)return;const own=pending,dx=event.clientX-own.x,dy=event.clientY-own.y;
  if(!own.dragged){if(Math.abs(dy)>12&&Math.abs(dy)>Math.abs(dx)){pending=null;return;}if(Math.abs(dx)<=12||Math.abs(dx)<=Math.abs(dy)*1.4)return;if(options.onStart?.(dx>0?'right':'left')===false){pending=null;skipUntil=Date.now()+200;return;}own.dragged=true;}
  const elapsed=event.timeStamp-own.time;if(elapsed>0)own.velocity=(event.clientX-own.lastX)/elapsed;own.time=event.timeStamp;own.lastX=event.clientX;own.dx=dx;
  if(!own.touch&&!element.hasPointerCapture(event.pointerId))element.setPointerCapture(event.pointerId);if(event.cancelable)event.preventDefault();options.onMove?.(dx);
 };
 const up=event=>{const own=pending;if(!own||own.id!==event.pointerId)return;pending=null;if(element.hasPointerCapture(event.pointerId))element.releasePointerCapture(event.pointerId);own.dx=event.clientX-own.x;if(event.timeStamp-own.time>100)own.velocity=0;report(own,false);};
 const cancel=event=>{if(event.pointerType!=='touch')reset();};
 const point=(event,touch)=>({target:event.target,button:0,isPrimary:true,touch:true,pointerId:touch.identifier,clientX:touch.clientX,clientY:touch.clientY,timeStamp:event.timeStamp,cancelable:event.cancelable,preventDefault:()=>event.preventDefault()});
 const start=event=>{if(event.touches.length===1)down(point(event,event.touches[0]));else reset();};
 const touchMove=event=>{if(event.touches.length===1)move(point(event,event.touches[0]));else reset();};
 const end=event=>{if(event.changedTouches.length===1)up(point(event,event.changedTouches[0]));};
 const touchCancel=()=>reset();
 const click=event=>{if(Date.now()<skipUntil){event.preventDefault();event.stopImmediatePropagation();}};
 element.addEventListener('touchstart',start,{passive:true});element.addEventListener('touchmove',touchMove,{passive:false});element.addEventListener('touchend',end);element.addEventListener('touchcancel',touchCancel);
 element.addEventListener('pointerdown',down);element.addEventListener('pointermove',move,{passive:false});element.addEventListener('pointerup',up);element.addEventListener('pointercancel',cancel);element.addEventListener('click',click,true);
 return()=>{element.removeEventListener('touchstart',start);element.removeEventListener('touchmove',touchMove);element.removeEventListener('touchend',end);element.removeEventListener('touchcancel',touchCancel);element.removeEventListener('pointerdown',down);element.removeEventListener('pointermove',move);element.removeEventListener('pointerup',up);element.removeEventListener('pointercancel',cancel);element.removeEventListener('click',click,true);reset();};
}

const backBindings=new Set();
let returning=false;
const back=event=>{
 if(event.defaultPrevented)return;
 const eligible=[...backBindings].filter(item=>item.available()&&item.element.getClientRects().length&&!item.element.closest('[hidden],[inert]'));
 const item=eligible.find(candidate=>!eligible.some(child=>child!==candidate&&candidate.element.contains(child.element)));
 if(!item&&!returning)return;
 event.preventDefault();
 if(returning)return;
 returning=true;
 const result=Promise.resolve().then(item.handler).catch(()=>{}).finally(()=>{returning=false;});
 if(event instanceof CustomEvent&&typeof event.detail==='function')event.detail(result);
};
/** The deepest visible component handles Back before its containing page. */
export function bindBackNavigation(element, handler, available) {
 const item={element,handler,available};backBindings.add(item);
 if(backBindings.size===1)window.addEventListener('reeflat-navigate-back',back);
 return()=>{backBindings.delete(item);if(!backBindings.size)window.removeEventListener('reeflat-navigate-back',back);};
}
