export function bindSidebarResize(handle,{name,min=120,max=600,edge='end'}){
 if(!handle?.parentElement||!/^[a-z][a-z0-9-]{0,40}-(sidebar|nav)$/.test(name)||!Number.isFinite(min)||!Number.isFinite(max)||min<48||max<min||max>960||(edge!=='start'&&edge!=='end'))throw Error('invalid_sidebar');
 const sidebar=handle.parentElement,container=sidebar.parentElement,doc=handle.ownerDocument,root=doc.documentElement,property='--rf-'+name+'-width';
 const direction=edge==='start'?-1:1;
 let drag=null;
 const limits=()=>{const upper=Math.max(48,Math.min(max,container.getBoundingClientRect().width*.55));return [Math.min(min,upper),upper];};
 const clamp=value=>{const [a,b]=limits();return Math.round(Math.max(a,Math.min(b,value)));};
 const measure=()=>{const [a,b]=limits();handle.setAttribute('aria-valuemin',String(Math.round(a)));handle.setAttribute('aria-valuemax',String(Math.round(b)));handle.setAttribute('aria-valuenow',String(Math.round(sidebar.getBoundingClientRect().width)));};
 const apply=width=>{root.style.setProperty(property,width+'px');measure();doc.defaultView.dispatchEvent(new Event('reeflat-layout'));};
 const commit=width=>root.dispatchEvent(new CustomEvent('reeflat-sidebar-width',{bubbles:true,detail:{key:name,width}}));
 const finish=(save=true)=>{if(!drag)return;const previous=drag;drag=null;handle.removeAttribute('data-dragging');doc.body.style.cursor=previous.cursor;doc.body.style.userSelect=previous.select;if(!save){if(previous.value)root.style.setProperty(property,previous.value);else root.style.removeProperty(property);}else commit(clamp(sidebar.getBoundingClientRect().width));if(handle.hasPointerCapture(previous.id))handle.releasePointerCapture(previous.id);measure();doc.defaultView.dispatchEvent(new Event('reeflat-layout'));};
 const down=event=>{if(event.button!==0||drag)return;event.preventDefault();event.stopPropagation();handle.focus({preventScroll:true});drag={id:event.pointerId,x:event.clientX,width:sidebar.getBoundingClientRect().width,value:root.style.getPropertyValue(property),cursor:doc.body.style.cursor,select:doc.body.style.userSelect};handle.setPointerCapture(event.pointerId);handle.setAttribute('data-dragging','');doc.body.style.cursor='col-resize';doc.body.style.userSelect='none';};
 const move=event=>{if(drag&&event.pointerId===drag.id)apply(clamp(drag.width+(event.clientX-drag.x)*direction));};
 const up=event=>{if(drag&&event.pointerId===drag.id)finish();};
 const cancel=()=>finish(false);
 const keys=event=>{if(event.key==='Escape'&&drag){event.preventDefault();event.stopPropagation();finish(false);return;}const [a,b]=limits(),current=sidebar.getBoundingClientRect().width,step=event.shiftKey?40:10;const width=event.key==='ArrowLeft'?current-step*direction:event.key==='ArrowRight'?current+step*direction:event.key==='Home'?a:event.key==='End'?b:null;if(width===null)return;event.preventDefault();event.stopPropagation();const value=clamp(width);apply(value);commit(value);};
 handle.addEventListener('pointerdown',down);handle.addEventListener('pointermove',move);handle.addEventListener('pointerup',up);handle.addEventListener('pointercancel',cancel);handle.addEventListener('lostpointercapture',cancel);handle.addEventListener('keydown',keys);
 const observer=new ResizeObserver(measure);observer.observe(sidebar);observer.observe(container);measure();
 return()=>{finish(false);observer.disconnect();handle.removeEventListener('pointerdown',down);handle.removeEventListener('pointermove',move);handle.removeEventListener('pointerup',up);handle.removeEventListener('pointercancel',cancel);handle.removeEventListener('lostpointercapture',cancel);handle.removeEventListener('keydown',keys);};
}
