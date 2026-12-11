import {useLayoutEffect,useRef,type RefObject} from 'react';
import {registerLayer,type LayerOptions} from './ui.js';

export function useLayer(root:RefObject<HTMLElement|null>,open:boolean,options:LayerOptions){
 const latest=useRef(options);latest.current=options;
 useLayoutEffect(()=>{
  if(!open||!root.current)return;
  const layer=registerLayer(root.current,{...latest.current,onDismiss:reason=>latest.current.onDismiss?.(reason)});
  return()=>layer.dispose();
 },[root,open,options.position,options.point?.x,options.point?.y,options.anchor]);
}
