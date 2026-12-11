import {translate as translateUI, type MessageKey} from '../i18n/messages.mts';
import {useLayoutEffect,useRef,useState,type CSSProperties,type KeyboardEvent,type PointerEvent} from 'react';
import type {AgentLocale} from './types';
import './effort-slider.css';

export const effortLevels=['none','minimal','low','medium','high','xhigh','max'] as const;
const effortLabels:Record<string,readonly [MessageKey,MessageKey]>={
 '':["assistant.effort.default", "assistant.effort.defaultShort"],
 none:["assistant.effort.none", "assistant.effort.noneShort"],
 minimal:["assistant.effort.minimal", "assistant.effort.minimalShort"],
 low:["assistant.effort.low", "assistant.effort.lowShort"],
 medium:["assistant.effort.medium", "assistant.effort.mediumShort"],
 high:["assistant.effort.high", "assistant.effort.highShort"],
 xhigh:["assistant.effort.xhigh", "assistant.effort.xhighShort"],
 max:["assistant.effort.max", "assistant.effort.maxShort"],
};

export function effortLabel(effort:string|undefined,zh:boolean,compact=false){
 return translateUI(zh, (effortLabels[effort??'']??effortLabels[''])[compact?1:0]);
}

const trackHeight=30,thumbInset=16;
const clamp=(value:number,min:number,max:number)=>Math.min(max,Math.max(min,value));
const hue=(ratio:number)=>210+ratio*ratio*63;
const stars=Array.from({length:64},(_,index)=>({
 x:(index*.61803398875)%1,y:2+((index*.41421356237)%1)*26,
 radius:.32+(index%5)*.13,alpha:.23+(index%7)*.062,speed:.4+(index%9)*.14,
}));

function paintTrack(context:CanvasRenderingContext2D,width:number,ratio:number,phase:number,maximum:number,dark:boolean){
 const travel=Math.max(0,width-2*thumbInset);
 const fill=Math.min(width,2*thumbInset+ratio*travel);
 const color=hue(ratio),lightness=dark?37:44;
 context.clearRect(0,0,width,trackHeight);
 context.save();
 context.beginPath();context.roundRect(0,0,fill,trackHeight,trackHeight/2);context.clip();
 const gradient=context.createLinearGradient(0,0,fill,trackHeight);
 gradient.addColorStop(0,'hsl('+Math.max(210,color-15)+' 23% '+(lightness-10)+'%)');
 gradient.addColorStop(1,'hsl('+color+' 39% '+(lightness+11*ratio)+'%)');
 context.fillStyle=gradient;context.fillRect(0,0,fill,trackHeight);
 for(let band=0;band<7;band++){
  const bandWidth=Math.max(11,fill*.19),x=((band+1)*fill/8+(phase*.24)%11)-6;
  context.save();context.translate(x,trackHeight/2);context.rotate(-.56);
  const glow=context.createLinearGradient(-bandWidth/2,0,bandWidth/2,0);
  glow.addColorStop(0,'transparent');glow.addColorStop(.53,'hsla('+(color+13)+' 85% 87% / '+(.06+ratio*.05)+')');glow.addColorStop(1,'transparent');
  context.fillStyle=glow;context.fillRect(-bandWidth/2,-trackHeight,bandWidth,2*trackHeight);context.restore();
 }
 context.fillStyle='white';
 for(const star of stars){
  context.globalAlpha=star.alpha;
  context.beginPath();context.arc((star.x*fill+phase*star.speed)%fill,star.y,star.radius,0,Math.PI*2);context.fill();
 }
 context.restore();
 context.fillStyle=dark?'rgba(255,255,255,.23)':'rgba(34,48,67,.23)';
 for(let stop=1;stop<=maximum;stop++){
  const point=thumbInset+travel*stop/maximum;
  if(point<=fill+1)continue;
  context.beginPath();context.arc(point,trackHeight/2,.85,0,Math.PI*2);context.fill();
 }
}

type Spring={value:number;velocity:number};
function advanceSpring(spring:Spring,target:number,seconds:number,limit=false){
 const distance=target-spring.value;
 spring.velocity+=(400*distance-23*spring.velocity)*seconds;
 const value=spring.value+spring.velocity*seconds;
 if((limit&&distance*(target-value)<=0)||Math.abs(target-value)<.0003&&Math.abs(spring.velocity)<.01){
  spring.value=target;spring.velocity=0;
 }else spring.value=value;
}

type Gesture={id:number;x:number;at:number;speed:number};

export function EffortSlider({stops,value,locale,onChange}:{stops:readonly string[];value:string;locale:AgentLocale;onChange:(effort:string)=>void}){
 const zh=locale==='zh',maximum=Math.max(1,stops.length-1),selected=Math.max(0,stops.indexOf(value));
 const [preview,setPreview]=useState<number>();
 const track=useRef<HTMLDivElement>(null),control=useRef<HTMLDivElement>(null),canvas=useRef<HTMLCanvasElement>(null),thumb=useRef<HTMLSpanElement>(null);
 const gesture=useRef<Gesture|undefined>(undefined),target=useRef(selected/maximum),wakeAnimation=useRef<(()=>void)|undefined>(undefined);
 const position=useRef<Spring>({value:target.current,velocity:0});
 const current=preview??selected;

 useLayoutEffect(()=>{
  if(!gesture.current){target.current=selected/maximum;wakeAnimation.current?.();}
 },[selected,maximum]);

 useLayoutEffect(()=>{
  const surface=canvas.current!,knob=thumb.current!,rail=track.current!,context=surface.getContext('2d');
  const reduced=window.matchMedia('(prefers-reduced-motion: reduce)');
  const scale:Spring={value:1,velocity:0},stretch:Spring={value:0,velocity:0},tilt:Spring={value:0,velocity:0};
  let frame=0,lastTime=0,width=0,phase=0;
  function draw(timestamp:number){
   frame=0;
   if(document.hidden)return;
   const seconds=lastTime?Math.min(.032,Math.max(0,(timestamp-lastTime)/1000)):1/60;
   const active=gesture.current,dragSpeed=active&&timestamp-active.at<75?active.speed:0;
   if(reduced.matches){
    position.current={value:target.current,velocity:0};scale.value=1;stretch.value=0;tilt.value=0;
   }else{
    advanceSpring(position.current,target.current,seconds,true);
    advanceSpring(scale,active ? .96 : 1,seconds);
    advanceSpring(stretch,clamp(Math.abs(dragSpeed)*.07,0,.12),seconds);
    advanceSpring(tilt,clamp(dragSpeed*4,-7,7),seconds);
    phase+=seconds*(8+18*position.current.value+Math.abs(dragSpeed)*8);
   }
   lastTime=timestamp;
   const ratio=clamp(position.current.value,0,1);
   knob.style.transform='translate3d('+ratio*Math.max(0,width-2*thumbInset)+'px,0,0) skewX('+tilt.value+'deg) scale('+scale.value*(1+stretch.value)+','+scale.value*(1-stretch.value*.35)+')';
   if(context&&width>0)paintTrack(context,width,ratio,reduced.matches?0:phase,maximum,document.documentElement.dataset.rfMode==='dark');
   if(!reduced.matches)frame=requestAnimationFrame(draw);
  }
  function updateAnimation(){
   if(document.hidden||reduced.matches){
    if(frame)cancelAnimationFrame(frame);
    frame=0;lastTime=0;
    if(!document.hidden)draw(performance.now());
   }else if(!frame)frame=requestAnimationFrame(draw);
  }
  function resize(){
   width=rail.getBoundingClientRect().width;
   const density=window.devicePixelRatio;
   surface.width=Math.round(width*density);
   surface.height=Math.round(trackHeight*density);
   if(context&&width>0)context.setTransform(surface.width/width,0,0,surface.height/trackHeight,0,0);
   updateAnimation();
  }
  wakeAnimation.current=updateAnimation;
  const observer=new ResizeObserver(resize);
  observer.observe(rail);resize();
  reduced.addEventListener('change',updateAnimation);
  window.addEventListener('resize',resize);
  document.addEventListener('visibilitychange',updateAnimation);
  return()=>{
   wakeAnimation.current=undefined;
   if(frame)cancelAnimationFrame(frame);
   observer.disconnect();
   reduced.removeEventListener('change',updateAnimation);
   window.removeEventListener('resize',resize);
   document.removeEventListener('visibilitychange',updateAnimation);
  };
 },[maximum]);

 function movePointer(event:PointerEvent<HTMLDivElement>){
  const active=gesture.current,rectangle=track.current?.getBoundingClientRect();
  if(active?.id!==event.pointerId||!rectangle)return;
  const time=performance.now();
  active.speed=clamp((event.clientX-active.x)/Math.max(8,time-active.at),-3,3);
  active.x=event.clientX;active.at=time;
  target.current=clamp((event.clientX-rectangle.left-thumbInset)/Math.max(1,rectangle.width-2*thumbInset),0,1);
  setPreview(Math.round(target.current*maximum));
  wakeAnimation.current?.();
 }
 function commit(index:number){
  const next=clamp(index,0,maximum);
  target.current=next/maximum;
  wakeAnimation.current?.();
  if(next!==selected)onChange(stops[next]);
 }
 function endPointer(event:PointerEvent<HTMLDivElement>,accept:boolean){
  if(gesture.current?.id!==event.pointerId)return;
  if(accept)movePointer(event);
  const next=accept?Math.round(target.current*maximum):selected;
  gesture.current=undefined;setPreview(undefined);
  commit(next);
 }
 function keyDown(event:KeyboardEvent<HTMLDivElement>){
  const movement:Record<string,number>={ArrowUp:1,ArrowRight:1,ArrowDown:-1,ArrowLeft:-1};
  if(gesture.current||!(event.key in movement||event.key==='Home'||event.key==='End'))return;
  event.preventDefault();
  commit(event.key==='Home'?0:event.key==='End'?maximum:selected+movement[event.key]);
 }

 const title=translateUI(zh, "assistant.reasoningEffort");
 return <section className="assistant-effort">
  <span className="assistant-effort-title">{title}</span>
  <div className="assistant-effort-control" ref={control} tabIndex={0} role="slider" aria-label={title} aria-valuemin={0} aria-valuemax={maximum} aria-valuenow={current} aria-valuetext={effortLabel(stops[current],zh)}
   onKeyDown={keyDown}
   onPointerDown={event=>{
    if(event.button!==0||gesture.current)return;
    event.preventDefault();event.currentTarget.focus({preventScroll:true});event.currentTarget.setPointerCapture(event.pointerId);
    gesture.current={id:event.pointerId,x:event.clientX,at:performance.now(),speed:0};movePointer(event);
   }}
   onPointerMove={movePointer} onPointerUp={event=>endPointer(event,true)} onPointerCancel={event=>endPointer(event,false)} onLostPointerCapture={event=>endPointer(event,false)}>
   <div className="assistant-effort-track" ref={track} aria-hidden="true"><canvas ref={canvas}/><span className="assistant-effort-thumb" ref={thumb}/></div>
  </div>
  <div className="assistant-effort-labels">
   {stops.map((effort,index)=><button type="button" key={effort} tabIndex={-1} aria-label={effortLabel(effort,zh)} aria-pressed={current===index} style={{left:'calc(16px + (100% - 32px) * '+index/maximum+')',width:'min(32px, '+100/stops.length+'%)','--effort-active-hue':hue(index/maximum)} as CSSProperties} onClick={()=>{control.current?.focus({preventScroll:true});commit(index);}}>{effortLabel(effort,zh,true)}</button>)}
  </div>
 </section>;
}
