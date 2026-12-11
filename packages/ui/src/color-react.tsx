import {translate} from '../../i18n/messages.mts';
import {useId,useLayoutEffect,useRef,useState,type CSSProperties} from 'react';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';

type Props={label:string;value:string;onChange:(color:string)=>void;disabled?:boolean;locale?:'zh'|'en'};
function Palette({value,onChange,disabled,locale}:Props){
 const root=useRef<HTMLDivElement>(null),name=useId(),[colors,setColors]=useState<string[]>([]),zh=locale==='zh';
 useLayoutEffect(()=>{
  const element=root.current!,document=element.ownerDocument,window=document.defaultView!;
  const read=()=>{const next=[...new Set(window.getComputedStyle(element).getPropertyValue('--rf-color-palette').trim().split(/\s+/).filter(color=>/^#[\da-f]{6}$/i.test(color)).map(color=>color.toLowerCase()).slice(0,16))];setColors(old=>old.join(' ')===next.join(' ')?old:next);};
  const observer=new MutationObserver(read);observer.observe(document.documentElement,{attributes:true,attributeFilter:['class','style'],subtree:true});observer.observe(document.head,{childList:true,characterData:true,subtree:true});document.addEventListener('load',read,true);read();
  return()=>{observer.disconnect();document.removeEventListener('load',read,true);};
 },[]);
 const custom=/^#[\da-f]{6}$/i.test(value)?value:colors[0];
 return <div ref={root} data-rf-part="color-picker">
  <div data-rf-ui="color-palette" role="radiogroup" aria-label={translate(zh, "sdk.color")}>{colors.map(color=><input key={color} type="radio" name={name} data-rf-ui="color-swatch" aria-label={(translate(zh, "sdk.color2"))+color} title={color} checked={value.toLowerCase()===color} disabled={disabled} style={{'--rf-swatch-color':color} as CSSProperties} onChange={()=>onChange(color)}/>)}</div>
  {custom&&<label data-rf-ui="check-label">{translate(zh, "sdk.customColor")}<input type="color" aria-label={translate(zh, "sdk.customColor")} value={custom} disabled={disabled} onChange={event=>onChange(event.target.value)}/></label>}
  <button type="button" data-rf-variant="text" disabled={disabled||!value} onClick={()=>onChange('')}>{translate(zh, "sdk.noColor")}</button>
 </div>;
}
/** Theme-backed colors; the platform owns the popup and the caller owns persistence. */
export function ColorPicker(props:Props){
 return <DialogTrigger label={props.label} variant="ghost" size="sm" disabled={props.disabled} options={{position:'anchor',width:280}} content={<Palette {...props}/>}><span data-rf-ui="color-swatch" aria-hidden="true" style={{'--rf-swatch-color':props.value||'var(--rf-input-border)'} as CSSProperties}/></DialogTrigger>;
}
