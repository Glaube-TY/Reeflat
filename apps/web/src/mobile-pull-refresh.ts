export function pullDistance(start:number,current:number){
 return 96*(1-Math.exp(-Math.max(0,current-start-8)/88));
}

export type PullPhase='idle'|'detecting'|'pulling'|'armed'|'refreshing'|'settling';

export function bindHomePull(page:HTMLElement,ready:()=>boolean,notify:(phase:PullPhase)=>void,start:()=>boolean){
 const content=page.querySelector<HTMLElement>('[data-rf-part=mobile-home-content]')!;
 const indicator=page.querySelector<HTMLElement>('[data-rf-part=mobile-home-pull]')!;
 const reduced=matchMedia('(prefers-reduced-motion:reduce)');
 const events=new AbortController(),{signal}=events;
 let phase:PullPhase='idle',touch:{id:number;x:number;y:number;target:Element}|undefined;
 let frame=0,display=0,pending=0,animation:Animation|undefined,ignore:Element|undefined;
 const change=(next:PullPhase)=>{
  if(next===phase)return;
  phase=next;
  if(next!=='detecting')notify(next);
 };
 const stop=()=>{
  cancelAnimationFrame(frame);frame=0;
  if(animation){
   const active=animation;animation=undefined;
   if(active.playState!=='finished')active.cancel();
   active.effect=null;
  }
 };
 const paint=(value:number)=>{
  display=value;
  content.style.transform=value&&!reduced.matches?'translateY('+value+'px)':'';
  indicator.style.opacity=value&&!reduced.matches&&value<36?String(Math.max(0,(value-12)/24)):'';
 };
 const settle=(target=0)=>{
  stop();
  const from=display;
  change(target?'refreshing':'settling');
  paint(target);
  const finish=()=>{if(!target)change('idle');};
  if(reduced.matches||from===target){finish();return;}
  const slide=content.animate([{transform:'translateY('+from+'px)'},{transform:'translateY('+target+'px)'}],
   {duration:200,easing:'cubic-bezier(.2,.75,.25,1)'});
  animation=slide;
  const release=()=>{
   if(animation!==slide)return;
   animation=undefined;slide.effect=null;finish();
  };
  slide.finished.then(release,release);
 };
 const clearPress=()=>page.querySelector('[data-rf-pressed]')?.removeAttribute('data-rf-pressed');
 const cancel=()=>{
  if(touch)clearPress();
  touch=undefined;ignore=undefined;
  stop();paint(0);change('idle');
 };
 const eligible=()=>!document.hidden&&page.scrollTop<=1&&!page.closest('[hidden],[inert]')&&ready();
 const begin=(event:TouchEvent)=>{
  ignore=undefined;
  if(event.touches.length!==1){if(touch)cancel();return;}
  const finger=event.touches[0],target=event.target;
  if(phase!=='idle'||!(target instanceof Element)||!page.contains(target)||!eligible()||
   finger.clientX<24||finger.clientX>innerWidth-24||window.getSelection()?.isCollapsed===false||
   target.closest('input,textarea,select,a,[contenteditable],[role=slider],iframe,[data-rf-part=home-refresh]'))return;
  const list=target.closest<HTMLElement>('[data-rf-part=summary-content]');
  if(list&&(list.scrollTop>0||list.scrollHeight>list.clientHeight))return;
  touch={id:finger.identifier,x:finger.clientX,y:finger.clientY,target};
  change('detecting');
 };
 const move=(event:TouchEvent)=>{
  if(!touch)return;
  const finger=event.touches[0];
  if(!event.cancelable||event.touches.length!==1||finger.identifier!==touch.id||!eligible()){cancel();return;}
  if(phase==='detecting'){
   const dy=finger.clientY-touch.y,dx=Math.abs(finger.clientX-touch.x);
   if(dy < -8||dx>8&&dy<=dx*1.4){cancel();return;}
   if(dy<=8||dy<=dx*1.4)return;
   clearPress();
  }
  event.preventDefault();
  pending=pullDistance(touch.y,finger.clientY);
  change(pending>=56?'armed':'pulling');
  if(!frame)frame=requestAnimationFrame(()=>{frame=0;paint(pending);});
 };
 const end=(event:TouchEvent)=>{
  if(!touch)return;
  const origin=touch;
  const finger=Array.from(event.changedTouches).find(point=>point.identifier===origin.id);
  if(!finger||event.touches.length||!eligible()||phase==='detecting'){cancel();return;}
  if(event.cancelable)event.preventDefault();
  touch=undefined;ignore=origin.target;clearPress();
  const finalPull=pullDistance(origin.y,finger.clientY);
  settle(finalPull>=56&&start()?38:0);
 };
 const interrupt=()=>{if(touch||phase!=='idle')cancel();};
 const back=(event:Event)=>{
  if(!touch)return;
  event.preventDefault();cancel();
 };
 document.addEventListener('touchstart',begin,{signal,capture:true,passive:true});
 page.addEventListener('touchmove',move,{signal,passive:false});
 page.addEventListener('touchend',end,{signal,passive:false});
 page.addEventListener('touchcancel',interrupt,{signal});
 let released:number|undefined;
 page.addEventListener('pointerup',event=>{released=event.pointerId;},{signal,capture:true});
 page.addEventListener('lostpointercapture',event=>{
  if(touch&&released!==event.pointerId)cancel();
 },{signal});
 page.addEventListener('pointerdown',()=>{ignore=undefined;released=undefined;},{signal,capture:true});
 page.addEventListener('click',event=>{
  const previous=ignore;ignore=undefined;
  if(event.detail&&previous&&event.target instanceof Element&&(previous.contains(event.target)||event.target.contains(previous))){
   event.preventDefault();event.stopImmediatePropagation();
  }
 },{capture:true,signal});
 window.addEventListener('reeflat-navigate-back',back,{signal,capture:true});
 for(const name of ['blur','pagehide','resize','orientationchange'])window.addEventListener(name,interrupt,{signal});
 document.addEventListener('visibilitychange',interrupt,{signal});
 reduced.addEventListener('change',interrupt,{signal});
 return {cancel,finish:()=>{if(phase==='refreshing')settle();},close:()=>{events.abort();cancel();}};
}
