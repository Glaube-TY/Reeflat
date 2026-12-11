import {useLayoutEffect,useRef,useState,type RefObject,type ReactNode} from 'react';
import {createPortal} from 'react-dom';
import {canAnchorLayer,isTopLayer,openDialog,type DialogOptions} from './ui.js';

export interface DialogControl {open():void;close():void}

/** Business components provide the trigger and content; the platform owns the dialog. */
export function DialogTrigger({label,children,content,disabled=false,command,onActivate,variant,size,options,control,anchorRef,toggleOnClick=false,trigger='click'}:{label:string;children?:ReactNode;content:ReactNode|(()=>ReactNode);disabled?:boolean;command?:string;onActivate?:()=>void;variant?:'primary'|'ghost'|'text';size?:'sm'|'icon';options?:Pick<DialogOptions,'position'|'width'|'height'|'beforeClose'|'returnFocus'|'initialFocus'|'presentation'>;control?:RefObject<DialogControl|null>;anchorRef?:RefObject<HTMLElement|null>;toggleOnClick?:boolean;trigger?:'click'|'hover'}){
 const triggerButton=useRef<HTMLButtonElement>(null),dialog=useRef<ReturnType<typeof openDialog>|null>(null);
 const [active,setActive]=useState(false);
 const [container]=useState(()=>{const element=document.createElement('div');element.dataset.rfUi='dialog-body';return element;});
 const hover=trigger==='hover',focusOnMount=useRef(false);
 const title=useRef(label),activateContent=useRef(onActivate),settings=useRef(options),toggle=useRef(toggleOnClick),unavailable=useRef(disabled);title.current=label;activateContent.current=onActivate;settings.current=options;toggle.current=toggleOnClick;unavailable.current=disabled;
 const focusContent=()=>{
  const surface=dialog.current?.element;
  if(!surface||!isTopLayer(surface))return false;
  const initial=settings.current?.initialFocus??'input:not(:disabled)';
  const preferred=typeof initial==='string'?surface.querySelector<HTMLElement>(initial):initial;
  const target=preferred&&!preferred.matches(':disabled')?preferred:hover?surface.querySelector<HTMLElement>('button:not(:disabled),a[href],select:not(:disabled),textarea:not(:disabled),[tabindex="0"]'):null;
  if(!target)return false;
  target.focus({preventScroll:true});return true;
 };
 useLayoutEffect(()=>{
  const button=triggerButton.current,hoverAnchor=hover?(anchorRef?.current??button):null;
  let timer:ReturnType<typeof setTimeout>|undefined,passive=false,restoringFocus=false;
  const cancel=()=>clearTimeout(timer);
  const idle=()=>{
   const surface=dialog.current?.element;
   return !!surface&&isTopLayer(surface)&&!hoverAnchor?.matches(':hover,:focus-visible')&&!surface.matches(':hover')&&!surface.querySelector(':focus-visible');
  };
  const activate=(focus=true)=>{
   const anchor=anchorRef?.current??button;
   if(unavailable.current||!anchor||dialog.current)return;
   const position=settings.current?.position??(hover?'anchor':undefined);
   if((position==='anchor'||position==='anchor-side'||position==='cursor')&&!canAnchorLayer(anchor))return;
   let restoreFocus=false;
   passive=hover&&!focus;focusOnMount.current=focus;
   dialog.current=openDialog(container,{...settings.current,position,anchor,label:title.current,
    contains:target=>(toggle.current||hover)&&target instanceof Node&&anchor.contains(target),
    initialFocus:focus?settings.current?.initialFocus??'input:not(:disabled)':undefined,
    beforeClose:async reason=>{
     if(await settings.current?.beforeClose?.(reason)===false||(reason==='leave'&&!idle()))return false;
     restoreFocus=!!dialog.current?.element.contains(anchor.ownerDocument.activeElement);
    },
    returnFocus:settings.current?.returnFocus??(hover?()=>{
     if(!restoreFocus)return false;
     restoringFocus=true;queueMicrotask(()=>{restoringFocus=false;});return anchor;
    }:anchor),
    onClose:()=>{cancel();dialog.current=null;setActive(false);}});
   if(hover){
    const surface=dialog.current.element;
    surface.addEventListener('pointerenter',cancel);surface.addEventListener('pointerleave',leave);
    surface.addEventListener('focusin',cancel);surface.addEventListener('focusout',scheduleClose);
   }
   setActive(true);activateContent.current?.();
  };
  const click=(event:MouseEvent)=>{
   cancel();
   if(hover&&event.detail===0&&dialog.current){focusContent();return;}
   if((toggle.current||hover)&&dialog.current)dialog.current.close();else activate();
  };
  const enter=(event:PointerEvent)=>{
   if(event.pointerType!=='mouse'||event.buttons)return;
   cancel();if(!dialog.current)timer=setTimeout(()=>activate(false),160);
  };
  const scheduleClose=()=>{cancel();if(passive&&dialog.current)timer=setTimeout(()=>{if(idle())dialog.current?.close('leave');},220);};
  const leave=(event:PointerEvent)=>{if(event.pointerType==='mouse')scheduleClose();};
  const focus=()=>{cancel();if(!restoringFocus&&hoverAnchor?.matches(':focus-visible'))activate(false);};
  const tab=(event:KeyboardEvent)=>{if(event.key==='Tab'&&!event.shiftKey&&focusContent())event.preventDefault();};
  button?.addEventListener('click',click);if(control)control.current={open:activate,close:()=>dialog.current?.close()};
  hoverAnchor?.addEventListener('pointerenter',enter);hoverAnchor?.addEventListener('pointerleave',leave);
  hoverAnchor?.addEventListener('focusin',focus);hoverAnchor?.addEventListener('focusout',scheduleClose);hoverAnchor?.addEventListener('keydown',tab);
  return()=>{
   cancel();if(control)control.current=null;button?.removeEventListener('click',click);
   hoverAnchor?.removeEventListener('pointerenter',enter);hoverAnchor?.removeEventListener('pointerleave',leave);
   hoverAnchor?.removeEventListener('focusin',focus);hoverAnchor?.removeEventListener('focusout',scheduleClose);hoverAnchor?.removeEventListener('keydown',tab);
   dialog.current?.close();
  };
 },[container,anchorRef,control,hover]);
 useLayoutEffect(()=>{
  if(active&&focusOnMount.current)focusContent();
 },[active]);
 useLayoutEffect(()=>{dialog.current?.element.setAttribute('aria-label',label);},[label]);
 return <>{!anchorRef&&<button ref={triggerButton} data-rf-command={command} data-rf-variant={variant} data-rf-size={size} type="button" title={hover?undefined:label} aria-label={label} aria-haspopup="dialog" aria-expanded={active} disabled={disabled}>{children}</button>}{createPortal(typeof content==='function'?(active?content():null):content,container)}</>;
}
