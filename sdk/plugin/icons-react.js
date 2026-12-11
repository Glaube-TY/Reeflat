import {createElement,useLayoutEffect,useRef} from 'react';
import {setIcon} from './icons.js';
export function Icon({name,size,label,defaultOnly=false}){
 const ref=useRef(null);
 useLayoutEffect(()=>{if(ref.current)setIcon(ref.current,name,{size,label,defaultOnly});},[name,size,label,defaultOnly]);
 return createElement('span',{'data-rf-part':'icon',ref,'aria-hidden':label?undefined:true,style:{width:size===undefined?'var(--rf-icon-size, 18px)':size,height:size===undefined?'var(--rf-icon-size, 18px)':size}});
}
