import {useLayoutEffect,useRef,useState,type PointerEvent,type ReactNode,type RefObject} from 'react';
import {bindPage,type PageControl} from './page.js';
import {Icon} from './icons-react';

function clearPress(event:PointerEvent<HTMLElement>){
 if(event.isPrimary)event.currentTarget.querySelector('[data-rf-pressed]')?.removeAttribute('data-rf-pressed');
}

export const mobilePressFeedback={
 onPointerDown(event:PointerEvent<HTMLElement>){
  if(!event.isPrimary||event.button!==0||!(event.target instanceof Element))return;
  const control=event.target.closest('button:not(:disabled),summary,label[data-rf-part=setting-toggle]:has(input:enabled)');
  if(!control||!event.currentTarget.contains(control))return;
  clearPress(event);
  control.setAttribute('data-rf-pressed','');
 },
 onPointerUp:clearPress,
 onPointerCancel:clearPress,
 onLostPointerCapture:clearPress,
 onPointerLeave:clearPress,
};

export function MobilePage({open,onOpenChange,onPresenceChange,beforeClose,side='right',compact=false,title,headingId,backLabel,control,children,subpage,underlayInert}:{open:boolean;onOpenChange:(open:boolean)=>void;onPresenceChange?:(present:boolean)=>void;beforeClose?:()=>boolean|Promise<boolean>;side?:'left'|'right';compact?:boolean;title:string;headingId?:string;backLabel:string;control?:RefObject<PageControl|null>;children:ReactNode;subpage?:ReactNode;underlayInert?:boolean}){
 const root=useRef<HTMLElement>(null),motion=useRef<PageControl|null>(null),[seen,setSeen]=useState(open);
 const props=useRef({onOpenChange,onPresenceChange,beforeClose});props.current={onOpenChange,onPresenceChange,beforeClose};
 useLayoutEffect(()=>{const page=bindPage(root.current!,{side,onOpenChange:next=>props.current.onOpenChange(next),onPresenceChange:next=>{if(next)setSeen(true);props.current.onPresenceChange?.(next);},beforeClose:()=>props.current.beforeClose?.()??true});motion.current=page;if(control)control.current=page;return()=>{page.destroy();motion.current=null;if(control)control.current=null;};},[side,control]);
 useLayoutEffect(()=>{void motion.current?.setOpen(open,document.activeElement?.matches(':focus-visible'));},[open]);
 return <section {...mobilePressFeedback} ref={root} hidden data-rf-ui="mobile-page" data-compact={compact||undefined} data-rf-side={side} data-rf-horizontal-gestures="" role="region" aria-label={title}>
  <div data-rf-part="mobile-page-edge" aria-hidden="true"/>
  {(open||seen)&&<><div data-rf-part="mobile-page-base" inert={underlayInert||undefined}>
   <header data-rf-ui="mobile-page-header"><button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={backLabel} onClick={event=>void motion.current?.close(event.detail===0)}><Icon name={side==='left'?'reeflat-chevron-right':'reeflat-chevron-left'}/></button><h2 id={headingId}>{title}</h2></header>
   <div data-rf-part="mobile-page-body">{children}</div><div data-rf-part="mobile-page-shade" aria-hidden="true"/>
  </div>{subpage}</>}
 </section>;
}
