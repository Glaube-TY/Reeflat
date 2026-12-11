import {useCallback,useEffect,useId,useLayoutEffect,useRef,useState,type HTMLAttributes,type ReactNode,type RefObject} from 'react';
import {isTopLayer,registerLayer} from './ui.js';

export type PreviewProtection=(handler:()=>Promise<boolean>)=>()=>void;
type Point={x:number;y:number};
interface PreviewTarget<T> { value:T; anchor:HTMLElement; point?:Point; release:()=>void }
const activePreviews=new WeakMap<Document,(stillRequested:()=>boolean)=>Promise<boolean>>();

export function useHoverPreview<T extends {id:string;title:string}>({visible,selector,identify,render,contextMenuScope}:{
 visible:boolean;
 selector:string;
 identify:(anchor:HTMLElement)=>T|undefined;
 render?:(value:T,protect:PreviewProtection)=>ReactNode;
 contextMenuScope?:RefObject<HTMLElement|null>;
}){
 const id=useId(),scope=useRef<HTMLElement>(null),popup=useRef<HTMLElement>(null);
 const [preview,setPreview]=useState<PreviewTarget<T>|null>(null);
 const current=useRef(preview),shown=useRef(visible),restore=useRef<HTMLElement|null>(null);
 const guard=useRef<(()=>Promise<boolean>)|undefined>(undefined),checking=useRef<Promise<boolean>|undefined>(undefined);
 const openTimer=useRef<ReturnType<typeof setTimeout>|undefined>(undefined),leaveTimer=useRef<ReturnType<typeof setTimeout>|undefined>(undefined);
 const generation=useRef(0),pointer=useRef<Point|undefined>(undefined);
 const enabled=visible&&!!render;
 shown.current=enabled;
 const findAnchor=useCallback((target:EventTarget|null)=>{
  const anchor=target instanceof Element?target.closest<HTMLElement>(selector):null;
  return anchor&&scope.current?.contains(anchor)&&!anchor.matches(':disabled,[aria-disabled=true]')?anchor:null;
 },[selector]);
 const protect=useCallback<PreviewProtection>(handler=>{
  guard.current=handler;
  return()=>{if(guard.current===handler)guard.current=undefined;};
 },[]);
 const cancelOpen=useCallback(()=>{generation.current++;clearTimeout(openTimer.current);pointer.current=undefined;},[]);
 const close=useCallback(async(returnFocus=true,stillNeeded?:()=>boolean)=>{
  clearTimeout(leaveTimer.current);
  const target=current.current;
  if(!target)return true;
  const task=checking.current??(async()=>(await guard.current?.())!==false)().catch(()=>false);
  checking.current=task;
  const ready=await task;
  if(checking.current===task)checking.current=undefined;
  if(!ready||stillNeeded?.()===false)return false;
  if(current.current!==target)return current.current===null;
  const node=popup.current;
  restore.current=returnFocus&&node?.contains(node.ownerDocument.activeElement)?target.anchor:null;
  target.release();
  current.current=null;
  setPreview(null);
  return true;
 },[]);
 const dismiss=useCallback(()=>{cancelOpen();return close();},[cancelOpen,close]);
 const scheduleClose=(pointerLeaving:boolean)=>{
  clearTimeout(leaveTimer.current);
  const canClose=()=>{
   const node=popup.current,anchor=current.current?.anchor;
   return !!node&&isTopLayer(node)&&!node.matches(':hover')&&!anchor?.matches(':hover')&&
    (pointerLeaving||!node.contains(node.ownerDocument.activeElement));
  };
  leaveTimer.current=setTimeout(()=>{if(canClose())void close(false,canClose);},240);
 };
 const leave=()=>{cancelOpen();scheduleClose(true);};
 const move=(x:number,y:number)=>{
  const currentPoint=pointer.current;
  if(currentPoint){currentPoint.x=x;currentPoint.y=y;}
 };
 const show=(anchor:HTMLElement,point?:Point)=>{
  if(!shown.current)return;
  const value=identify(anchor);
  if(!value)return;
  cancelOpen();clearTimeout(leaveTimer.current);
  const keyboard=point===undefined,request=generation.current;
  pointer.current=point;
  const stillRequested=()=>shown.current&&anchor.isConnected&&request===generation.current;
  const open=async()=>{
   if(!stillRequested())return;
   if(current.current?.anchor===anchor&&current.current.value.id===value.id){
    pointer.current=undefined;
    if(keyboard)popup.current?.focus({preventScroll:true});
    return;
   }
   const doc=anchor.ownerDocument,previous=activePreviews.get(doc);
   if(previous&&!await previous(stillRequested))return;
   if(!stillRequested()||activePreviews.has(doc))return;
   const canYield=()=>!popup.current||isTopLayer(popup.current);
   const yieldPreview=async(needed:()=>boolean)=>canYield()&&await close(false,()=>needed()&&canYield());
   const release=()=>{if(activePreviews.get(doc)===yieldPreview)activePreviews.delete(doc);};
   const target={value,anchor,point:pointer.current,release};
   pointer.current=undefined;
   activePreviews.set(doc,yieldPreview);
   current.current=target;setPreview(target);
  };
  if(keyboard)void open();else openTimer.current=setTimeout(()=>void open(),300);
 };
 useLayoutEffect(()=>{
  const element=popup.current;
  if(!enabled||!preview||!element)return;
  const handle=registerLayer(element,{
   topLayer:true,position:'anchor-side',anchor:preview.anchor,point:preview.point,
   initialFocus:preview.point?undefined:element,
   returnFocus:()=>{const target=restore.current;restore.current=null;return target;},
   contains:(target,event)=>!!findAnchor(target)||!!(event.button===2&&target instanceof Node&&contextMenuScope?.current?.contains(target)),
   onDismiss:async()=>{await dismiss();},
  });
  return()=>handle.dispose();
 },[preview,enabled,dismiss,findAnchor,contextMenuScope]);
 useEffect(()=>{if(!enabled)void dismiss();},[enabled,dismiss]);
 useEffect(()=>()=>{cancelOpen();clearTimeout(leaveTimer.current);current.current?.release();},[cancelOpen]);

 const triggers:HTMLAttributes<HTMLElement>=render?{
  onPointerOverCapture:event=>{
   if(event.pointerType!=='mouse'||event.buttons)return;
   const anchor=findAnchor(event.target);
   if(anchor&&anchor!==findAnchor(event.relatedTarget))show(anchor,{x:event.clientX,y:event.clientY});
  },
  onPointerMoveCapture:event=>{if(event.pointerType==='mouse')move(event.clientX,event.clientY);},
  onPointerDownCapture:event=>{if(findAnchor(event.target))cancelOpen();},
  onPointerOutCapture:event=>{
   if(event.pointerType!=='mouse')return;
   const anchor=findAnchor(event.target);
   if(anchor&&anchor!==findAnchor(event.relatedTarget))leave();
  },
  onKeyDownCapture:event=>{
   if(!shown.current||!event.altKey||event.key!=='ArrowDown'||event.nativeEvent.isComposing)return;
   const anchor=findAnchor(event.target);
   if(anchor){event.preventDefault();event.stopPropagation();show(anchor);}
  },
 }:{};

 const layer=preview&&render?<section key={preview.value.id} ref={popup} id={id} popover="manual" role="dialog" aria-label={preview.value.title}
  tabIndex={-1} data-rf-ui="popover" data-rf-part="summary-preview" onPointerEnter={()=>clearTimeout(leaveTimer.current)} onPointerLeave={leave}
  onBlur={event=>{if(!event.currentTarget.contains(event.relatedTarget))scheduleClose(false);}}>
  {render(preview.value,protect)}
 </section>:null;
 return {id,scope,active:preview?.value.id,triggers,dismiss,layer};
}
