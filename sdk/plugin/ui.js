import {translate as translateUI} from './ui-text.js';
import {setIcon} from './icons.js';
export {createIcon,setIcon,listIcons,iconNames} from './icons.js';
export {bindSidebarResize} from './sidebar.js';

export async function copyText(text){
 const clipboard=window.reeflat?.clipboard;
 if(clipboard){
  const result=await clipboard.writeText(text);
  if(!result.ok)throw new Error(result.code??'clipboard_unavailable');
  return;
 }
 await navigator.clipboard.writeText(text);
}
// One registry per document, including independently bundled built-in components.
const key=Symbol.for('reeflat.ui.layers');
const live=element=>element?.isConnected&&element.getClientRects().length&&!element.matches(':disabled,[hidden]');
const anchored=options=>options.position==='anchor'||options.position==='anchor-side'||options.position==='cursor';
const swallow=event=>{event.preventDefault();event.stopImmediatePropagation();};
function registry(doc){
 if(doc[key])return doc[key];
 const win=doc.defaultView,stack=[],listeners=new Set();
 const state={stack,listeners,composing:false,gesture:null,click:null,notices:null};
 Object.defineProperty(doc,key,{value:state});
 const top=()=>stack.at(-1);
 const inside=(layer,event)=>{
  if(event.composedPath().some(node=>node?.hasAttribute?.('data-rf-notifications')||node?.dataset?.rfPart==='window-titlebar'))return true;
  const target=event.composedPath()[0];
  if(layer.options.contains?.(target,event))return true;
  if(!layer.element.contains(target))return false;
  if(layer.element.tagName!=='DIALOG'||target!==layer.element)return true;
  const rect=layer.element.getBoundingClientRect();
  return event.clientX>=rect.left&&event.clientX<=rect.right&&event.clientY>=rect.top&&event.clientY<=rect.bottom;
 };
 const dismiss=(layer,reason)=>{
  if(layer.closing||!stack.includes(layer))return;
  layer.closing=true;
  Promise.resolve().then(()=>layer.options.onDismiss?.(reason)).catch(()=>{
   notify(translateUI(doc.documentElement.lang, "sdk.unableToCloseYourInputIsKept"),{document:doc,tone:'error',key:'dismiss-error'});
  }).finally(()=>{layer.closing=false;});
 };
 state.changed=()=>{
  stack.forEach((layer,index)=>layer.element.style.zIndex=String(1000+index*2));
  state.notices?.place(true);
  for(const listener of listeners)listener();
  win.dispatchEvent(new win.Event('reeflat-layout'));
 };
 state.dismiss=dismiss;
 doc.addEventListener('compositionstart',()=>{state.composing=true;},true);
 doc.addEventListener('compositionend',()=>{state.composing=false;},true);
 win.addEventListener('pointerdown',event=>{
  state.click=null;state.gesture=null;
  const layer=top();
  if(!layer||inside(layer,event))return;
  state.gesture={layer,id:event.pointerId,x:event.clientX,y:event.clientY};
  swallow(event);
 },true);
 win.addEventListener('pointerup',event=>{
  const gesture=state.gesture;if(!gesture||gesture.id!==event.pointerId)return;
  state.gesture=null;state.click={time:Date.now(),id:event.pointerId};swallow(event);
  if(top()===gesture.layer&&gesture.layer.options.closeOnOutside!==false&&!inside(gesture.layer,event)&&Math.hypot(event.clientX-gesture.x,event.clientY-gesture.y)<8)dismiss(gesture.layer,'outside');
 },true);
 win.addEventListener('pointercancel',()=>{state.gesture=null;},true);
 for(const type of ['click','auxclick','contextmenu'])win.addEventListener(type,event=>{
  const fromPointer=typeof event.pointerId==='number'?event.pointerId===(state.gesture?.id??state.click?.id):event.detail>0;
  if(fromPointer&&(state.gesture||state.click&&Date.now()-state.click.time<1000))swallow(event);
 },true);
 win.addEventListener('keydown',event=>{
  const layer=top();if(event.key!=='Escape'||!layer)return;
  swallow(event);
  if(!event.repeat&&!state.composing&&!event.isComposing&&event.keyCode!==229&&layer.options.closeOnEscape!==false)dismiss(layer,'escape');
 },true);
 return state;
}
export function layerContainer(doc=document){return [...registry(doc).stack].reverse().find(layer=>layer.options.modal)?.element??doc.body;}
export function canAnchorLayer(anchor){
 const modal=registry(anchor.ownerDocument).stack.findLast(layer=>layer.options.modal&&!(layer.closing&&anchored(layer.options)));
 return !modal||modal.element.contains(anchor);
}
export function isTopLayer(element){return !!element&&registry(element.ownerDocument).stack.at(-1)?.element===element;}
export function layerState(doc=document){const stack=registry(doc).stack;return {count:stack.length,modal:stack.some(layer=>layer.options.modal)};}
export function observeLayers(listener,doc=document){const state=registry(doc);state.listeners.add(listener);return()=>state.listeners.delete(listener);}

/** Registers existing DOM without owning its contents or discarding controlled inputs. */
export function registerLayer(element,options={}){
 const doc=element.ownerDocument,win=doc.defaultView,state=registry(doc),previous=options.returnFocus===false?null:options.returnFocus??doc.activeElement;
 if(state.stack.some(layer=>layer.element===element))throw new Error('layer_already_registered');
 const layer={element,options,closing:false},oldZ=element.style.zIndex;
 if(options.modal){element.setAttribute('aria-modal','true');element.setAttribute('closedby','none');element.showModal();}
 else if(options.topLayer&&element.showPopover){element.setAttribute('popover','manual');element.showPopover();}
 if(options.modal&&options.dismissAnchoredLayers){
  for(const previousLayer of [...state.stack].reverse()){
   if(!anchored(previousLayer.options)||previousLayer.element.contains(options.anchor??null))break;
   state.dismiss(previousLayer,'programmatic');
  }
 }
 state.stack.push(layer);element.setAttribute('data-rf-layer','');
 let removed=false;
 const drawer=element.matches('[data-rf-ui=drawer]'),at=options.position??(options.modal&&!drawer?'center':undefined);
 const bottom=at==='bottom',adjacent=at==='anchor-side';
 const viewport=options.modal||bottom?win.visualViewport:null;
 const titlebar=doc.querySelector('[data-rf-part=window-titlebar]');
 const originalPosition=at?['position','top','right','bottom','left','margin-top','margin-right','margin-bottom','margin-left']
  .map(name=>[name,element.style.getPropertyValue(name),element.style.getPropertyPriority(name)]):[];
 const reposition=()=>{
  const offsetLeft=viewport?.offsetLeft??0,offsetTop=viewport?.offsetTop??0;
  const vw=viewport?.width??(doc.documentElement.clientWidth||win.innerWidth),vh=viewport?.height??(doc.documentElement.clientHeight||win.innerHeight);
  const chrome=titlebar?.getBoundingClientRect();
  const topChrome=chrome?.height>0&&win.getComputedStyle(titlebar).visibility==='visible'?Math.max(0,chrome.bottom-offsetTop):0;
  const pad=bottom||drawer?0:at==='center'?Math.min(24,Math.max(12,Math.round(Math.min(vw,Math.max(0,vh-topChrome))*.04))):8;
  const minY=topChrome+pad,maxY=vh-pad;
  element.style.setProperty('--rf-layer-available-width',Math.max(0,vw-2*pad)+'px');
  element.style.setProperty('--rf-layer-available-height',Math.max(0,maxY-minY)+'px');
  if(bottom){
   element.style.setProperty('--rf-layer-viewport-width',vw+'px');
   element.style.setProperty('--rf-layer-viewport-height',vh+'px');
  }
  if(!at)return;
  const point=adjacent?options.point:undefined;
  let beside=0,above=false;
  if(point){
   const width=element.getBoundingClientRect().width;
   if(point.x+pad+width<=vw-pad)beside=1;
   else if(point.x-pad-width>=pad)beside=-1;
   else{
    const up=point.y-pad-minY,down=maxY-point.y-pad;
    above=up>down;
    element.style.setProperty('--rf-layer-available-height',Math.max(0,Math.min(maxY-minY,Math.max(up,down)))+'px');
   }
  }
  const rect=element.getBoundingClientRect();
  let x=(vw-rect.width)/2,y=bottom?vh-rect.height:minY+(maxY-minY-rect.height)/2;
  if(point){
   x=beside>0?point.x+pad:beside<0?point.x-pad-rect.width:point.x;
   y=beside?point.y:above?point.y-pad-rect.height:point.y+pad;
  }
  else if(at==='cursor'){x=options.point?.x??x;y=options.point?.y??y;}
  else if((at==='anchor'||at==='anchor-side')&&options.anchor){
   const box=options.anchor.getBoundingClientRect(),gap=4;
   if(at==='anchor-side'&&box.right+gap+rect.width<=vw-pad){x=box.right+gap;y=box.top;}
   else if(at==='anchor-side'&&box.left-gap-rect.width>=pad){x=box.left-gap-rect.width;y=box.top;}
   else{x=box.left;y=box.bottom+gap;if(y+rect.height>vh-pad)y=box.top-rect.height-gap;}
  }
  else if(at.includes('left')||at.includes('right')){x=at.includes('right')?vw-rect.width-pad:pad;y=at.includes('bottom')?vh-rect.height-pad:pad;}
  element.style.position='fixed';element.style.inset='auto';element.style.margin='0';element.style.left=(offsetLeft+Math.max(pad,Math.min(x,vw-rect.width-pad)))+'px';element.style.top=(offsetTop+Math.max(minY,Math.min(y,maxY-rect.height)))+'px';
 };
 const cancel=event=>{event.preventDefault();if(!state.composing&&options.closeOnEscape!==false&&state.stack.at(-1)===layer)state.dismiss(layer,'escape');};
 element.addEventListener('cancel',cancel);
 const resize=new win.ResizeObserver(()=>{reposition();win.dispatchEvent(new win.Event('reeflat-layout'));});resize.observe(element);if(options.anchor)resize.observe(options.anchor);if(titlebar)resize.observe(titlebar);
 win.addEventListener('resize',reposition);win.addEventListener('scroll',reposition,true);
 viewport?.addEventListener('resize',reposition);viewport?.addEventListener('scroll',reposition);
 reposition();state.changed();
 if(options.initialFocus){const target=typeof options.initialFocus==='string'?element.querySelector(options.initialFocus):options.initialFocus;target?.focus({preventScroll:true});}
 return {element,reposition,dismiss:(reason='programmatic')=>state.dismiss(layer,reason),dispose(){
  if(removed)return;removed=true;const wasTop=state.stack.at(-1)===layer;state.stack.splice(state.stack.indexOf(layer),1);
  resize.disconnect();win.removeEventListener('resize',reposition);win.removeEventListener('scroll',reposition,true);
  viewport?.removeEventListener('resize',reposition);viewport?.removeEventListener('scroll',reposition);element.removeEventListener('cancel',cancel);element.removeAttribute('data-rf-layer');element.style.zIndex=oldZ;
  for(const name of ['--rf-layer-available-width','--rf-layer-available-height'])element.style.removeProperty(name);
  if(bottom)for(const name of ['--rf-layer-viewport-width','--rf-layer-viewport-height'])element.style.removeProperty(name);
  for(const [name,value,priority] of originalPosition){
   if(value)element.style.setProperty(name,value,priority);else element.style.removeProperty(name);
  }
  if(options.modal&&element.open)element.close();else if(options.topLayer&&element.hidePopover&&element.matches(':popover-open'))element.hidePopover();
  state.changed();
  const nextTop=state.stack.at(-1);
  if(wasTop&&options.returnFocus!==false)queueMicrotask(()=>{
   if(state.stack.at(-1)!==nextTop)return;
   const modal=[...state.stack].reverse().find(item=>item.options.modal)?.element;
   const candidate=typeof previous==='function'?previous():previous;
   if(candidate===false)return;
   const target=live(candidate)&&(!modal||modal.contains(candidate))?candidate:modal?.querySelector('[autofocus],input:not(:disabled),textarea,select,button:not(:disabled),[tabindex="0"]');
   if(live(target))target.focus({preventScroll:true});
  });
 }};
}

/** Adapts an existing popover without changing its content or trigger semantics. */
export function bindPopover(element,options={}){
 let layer;
 element.setAttribute('popover','manual');
 const detach=()=>{layer?.dispose();layer=undefined;};
 const toggle=()=>{
  if(element.matches(':popover-open'))layer??=registerLayer(element,{...options,onDismiss:options.onDismiss??(()=>element.hidePopover())});
  else detach();
 };
 // Opening focus and focus restoration run after the native visibility change.
 element.addEventListener('toggle',toggle);toggle();
 return()=>{
  element.removeEventListener('toggle',toggle);
  if(element.matches(':popover-open'))element.hidePopover();
  detach();
 };
}

/** Custom content stays owned by the caller. Titles and actions are opt-in. */
export function openDialog(content,options={}){
 const doc=content.ownerDocument,parent=content.parentNode,next=content.nextSibling;
 const drawer=options.presentation==='drawer',popover=!drawer&&anchored(options),element=doc.createElement(popover?'section':'dialog');
 element.dataset.rfUi=popover?'popover':drawer?'drawer':'dialog';element.dataset.rfPart='custom-dialog';
 if(popover)element.setAttribute('role','dialog');
 if(options.position==='bottom')element.dataset.rfPosition='bottom';
 const mobile=!popover&&(options.position==='bottom'||doc.querySelector('[data-rf-ui=mobile-shell]'));
 if(mobile)element.dataset.rfDialogMotion=options.position==='bottom'?'sheet':'fade';
 if(options.label)element.setAttribute('aria-label',options.label);
 if(options.width!==undefined)element.style.width=typeof options.width==='number'?options.width+'px':options.width;
 if(options.height!==undefined)element.style.height=typeof options.height==='number'?options.height+'px':options.height;
 element.append(content);(popover?layerContainer(doc):doc.body).append(element);if(drawer)element.show();
 let handle;try{handle=registerLayer(element,{...options,modal:!drawer&&!popover,topLayer:popover,position:drawer?undefined:options.position,onDismiss:async reason=>{if(await options.beforeClose?.(reason)===false)return;
  if(mobile){
   element.dataset.rfDialogClosing='';
   const wasInert=content.inert;
   content.inert=true;
   // Keep the native top layer active through the exit so dismissal cannot click through.
   void doc.defaultView.getComputedStyle(element).opacity;
   const transitions=element.getAnimations().filter(animation=>animation.transitionProperty==='translate'||animation.transitionProperty==='opacity');
   await Promise.allSettled(transitions.map(animation=>animation.finished));
   content.inert=wasInert;
  }
  handle.dispose();element.remove();options.onClose?.(reason);}});}catch(error){if(parent)parent.insertBefore(content,next);element.remove();throw error;}
 return {...handle,close:(reason='programmatic')=>handle.dismiss(reason)};
}
export function confirm(options){
 const doc=options.document??document,content=doc.createElement('form'),text=doc.createElement('p'),footer=doc.createElement('footer');
 content.dataset.rfPart='confirmation';text.textContent=options.message;content.append(text,footer);
 return new Promise(resolve=>{
  const dialog=openDialog(content,{...options,label:options.label??options.message,width:options.width??420,onClose:reason=>{resolve(reason==='confirm');options.onClose?.(reason);}});
  const cancel=doc.createElement('button'),accept=doc.createElement('button');cancel.type='button';accept.type='submit';
  cancel.textContent=options.cancelLabel??(translateUI(doc.documentElement.lang, "sdk.cancel"));accept.textContent=options.confirmLabel??(translateUI(doc.documentElement.lang, "sdk.ok"));
  if(options.tone==='danger')accept.dataset.rfVariant='danger';
  cancel.onclick=()=>dialog.close('cancel');content.onsubmit=event=>{event.preventDefault();dialog.close('confirm');};footer.append(cancel,accept);cancel.focus();
 });
}

function notices(doc){
 const state=registry(doc);if(state.notices)return state.notices;
 const region=doc.createElement('section');region.dataset.rfUi='toasts';region.setAttribute('data-rf-notifications','');region.setAttribute('aria-label',translateUI(doc.documentElement.lang, "sdk.notifications"));region.setAttribute('popover','manual');
 const entries=[];
 const manager={entries,place(raise=false){
  const container=layerContainer(doc);
  if(!region.showPopover){
   if(!entries.length)region.remove();
   else if(region.parentElement!==container)container.append(region);
   return;
  }
  if(region.matches(':popover-open')&&(raise||!entries.length||region.parentElement!==container))region.hidePopover();
  if(region.parentElement!==container)container.append(region);
  if(entries.length&&!region.matches(':popover-open'))region.showPopover();
 },render(){entries.forEach((entry,index)=>{entry.element.hidden=index>=3;if(index<3)entry.resume();else entry.pause();});manager.place();doc.defaultView.dispatchEvent(new doc.defaultView.Event('reeflat-layout'));}};
 state.notices=manager;manager.region=region;return manager;
}
export function notify(message,options={}){
 const doc=options.document??document,manager=notices(doc);
 if(typeof message!=='string'||!message.trim()||message.length>1024)throw new TypeError('invalid_notification');
 const duplicate=options.key&&manager.entries.find(entry=>entry.key===options.key);if(duplicate){duplicate.handle.update(message,options);return duplicate.handle;}
 if(manager.entries.length>=32)throw new Error('notification_limit');
 const element=doc.createElement('div'),text=doc.createElement('span'),close=doc.createElement('button');element.dataset.rfUi='toast';element.setAttribute('data-rf-toast','');close.type='button';close.dataset.rfSize='icon';close.dataset.rfVariant='ghost';close.setAttribute('aria-label',translateUI(doc.documentElement.lang, "sdk.dismissNotification"));
 setIcon(close,'reeflat-close',{size:16});
 element.append(text,close);manager.region.append(element);
 let timer,remaining=0,started=0,hover=false,focused=false,removed=false;
 const entry={element,key:options.key,handle:null,pause(){if(timer){clearTimeout(timer);timer=undefined;remaining=Math.max(0,remaining-(Date.now()-started));}},resume(){if(!timer&&remaining>0&&!element.hidden&&!hover&&!focused){started=Date.now();timer=setTimeout(()=>handle.close(),remaining);}}};
 const handle={element,update(next,changes={}){
  if(removed)return;if(typeof next!=='string'||!next.trim()||next.length>1024)throw new TypeError('invalid_notification');
  entry.pause();options={...options,...changes};text.textContent=next;element.dataset.rfTone=options.tone??'info';element.setAttribute('role',options.tone==='error'?'alert':'status');
  const duration=options.duration??(options.tone==='error'||options.tone==='progress'?0:4000);remaining=Number.isFinite(duration)?Math.max(0,Math.min(duration,600000)):4000;entry.resume();
 },close(){if(removed)return;removed=true;entry.pause();manager.entries.splice(manager.entries.indexOf(entry),1);element.remove();manager.render();}};
 entry.handle=handle;close.onclick=()=>handle.close();
 element.addEventListener('pointerenter',()=>{hover=true;entry.pause();});element.addEventListener('pointerleave',()=>{hover=false;entry.resume();});element.addEventListener('focusin',()=>{focused=true;entry.pause();});element.addEventListener('focusout',event=>{if(!element.contains(event.relatedTarget)){focused=false;entry.resume();}});
 manager.entries.push(entry);handle.update(message,options);manager.render();return handle;
}
