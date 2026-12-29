import {dark,light} from "./kestrel";

type Colors=typeof light;
type Variant="primary"|"danger"|"ghost"|"text"|"icon";
export function expandedHex(value:string){
 if(!/^#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/i.test(value))return;
 return value.length<6?"#"+value.slice(1).replace(/./g,"$&$&"):value;
}
const channel=(hex:string,index:number)=>parseInt(hex.slice(index,index+2),16);
function interpolate(front:string,back:string,portion:number){
 return "#"+[1,3,5].map(i=>Math.round(channel(front,i)*portion+channel(back,i)*(1-portion)).toString(16).padStart(2,"0")).join("");
}
export function opaqueCanvas(value:string,base:string){
 if(!/^#[\da-f]{6}$/i.test(base))return light.canvas;
 const hex=expandedHex(value);
 if(!hex)return base;
 return hex.length===7?hex:interpolate(hex,base,channel(hex,7)/255);
}
export function blend(front:string,back:string,portion:number){
 const base=opaqueCanvas(back,light.surface);
 return interpolate(opaqueCanvas(front,base),base,Math.max(0,Math.min(1,portion)));
}
function luminance(rgb:string){
 const linear=(index:number)=>{
  const srgb=channel(rgb,index)/255;
  return srgb<=0.04045?srgb/12.92:((srgb+0.055)/1.055)**2.4;
 };
 return 0.2126*linear(1)+0.7152*linear(3)+0.0722*linear(5);
}
export function contrast(foreground:string,background:string){
 const a=luminance(opaqueCanvas(foreground,background)),b=luminance(background);
 return (Math.max(a,b)+0.05)/(Math.min(a,b)+0.05);
}
export function readable(preferred:string,background:string,minimum=4.5){
 if(contrast(preferred,background)>=minimum)return preferred;
 return contrast("#ffffff",background)>=minimum?"#ffffff":"#000000";
}

const controls=new WeakMap<Colors,ReturnType<typeof resolveControls>>();
export function controlColors(tokens:Colors){
 let palette=controls.get(tokens);
 if(!palette){
  palette=resolveControls(tokens);
  controls.set(tokens,palette);
 }
 return palette;
}
function resolveControls(t:Colors){
 const base=t["color-scheme"]==="dark"?dark:light;
 const canvas=opaqueCanvas(t.canvas,base.canvas);
 const surface=opaqueCanvas(t.surface,canvas);
 const soft=opaqueCanvas(t["surface-soft"],surface);
 const input=opaqueCanvas(t["input-bg"],surface);
 const disabledInput=opaqueCanvas(t["input-disabled-bg"],surface);
 const menu=opaqueCanvas(t["menu-bg"],surface);
 const accent=opaqueCanvas(t.accent,surface);
 const selected=opaqueCanvas(t["accent-soft"],surface);
 const primary=opaqueCanvas(t["button-primary-bg"],surface);
 const danger=opaqueCanvas(t.danger,surface);
 const disabled=opaqueCanvas(t["button-disabled-bg"],surface);
 const button=opaqueCanvas(t["button-bg"],surface);
 function states(background:string,preferred:string,hover?:string,active?:string){
  const color=readable(preferred,background);
  const darken=contrast(color,"#000000")>contrast(color,"#ffffff");
  const toward=darken?"#000000":"#ffffff",opposite=darken?"#ffffff":"#000000";
  const alternative=interpolate(opposite,background,0.17);
  const shade=contrast(alternative,background)>contrast(interpolate(toward,background,0.17),background)&&contrast(color,alternative)>=4.5?opposite:toward;
  function feedback(value:string|undefined,amount:number){
   const candidate=value&&opaqueCanvas(value,background);
   if(candidate&&candidate!==background&&contrast(color,candidate)>=4.5)return candidate;
   return interpolate(shade,background,amount);
  }
  return {background,color,hover:feedback(hover,0.08),active:feedback(active,0.17)};
 }
 const custom=primary!==base["button-primary-bg"];
 const state=(key:"button-primary-hover-bg"|"button-primary-active-bg")=>custom&&t[key]===base[key]?undefined:t[key];
 return {
  surface,accent:readable(t.accent,surface),
  accentFill:{background:accent,color:readable(t["on-accent"],accent)},
  softInput:readable(t["input-text"],soft),softPlaceholder:readable(t["input-placeholder"],soft),
  disabledInput:readable(t["button-disabled-text"],disabledInput),
  focus:readable(t["focus-color"],surface,3),invalid:readable(t["input-invalid-border"],input,3),
  input:readable(t["input-text"],input),placeholder:readable(t["input-placeholder"],input),
  select:readable(t["select-text"],menu),soft:readable(t["select-text"],soft),
  menu:states(menu,t["menu-text"],t["menu-hover-bg"],t["button-active-bg"]),
  menuDanger:states(menu,t.danger,t["menu-hover-bg"],t["button-active-bg"]),
  checked:readable(t["switch-thumb-bg"],primary,3),
  unchecked:readable(t["switch-thumb-bg"],opaqueCanvas(t["switch-track-bg"],surface),3),
  primary:states(primary,t["button-primary-text"],state("button-primary-hover-bg"),state("button-primary-active-bg")),
  danger:states(danger,t["button-danger-text"]),
  selected:states(selected,t.accent),
  button:states(button,t["button-text"],t["button-hover-bg"],t["button-active-bg"]),
  text:states(surface,t.accent,t["button-hover-bg"],t["button-active-bg"]),
  ghost:states(surface,t["button-text"],t["button-hover-bg"],t["button-active-bg"]),
  disabled:{background:disabled,color:readable(t["button-disabled-text"],disabled)},
  bareDisabled:{background:"transparent",color:readable(t["button-disabled-text"],surface)}
 };
}

export function buttonPaint(t:Colors,props:{variant?:Variant;selected?:boolean;disabled?:boolean;busy?:boolean;color?:string;disabledColor?:string}){
 const palette=controlColors(t);
 const bare=props.variant==="icon"||props.variant==="ghost"||props.variant==="text";
 if(props.disabled||props.busy){
  const paint=bare?palette.bareDisabled:palette.disabled;
  return {...paint,color:props.disabledColor?readable(props.disabledColor,bare?palette.surface:paint.background):paint.color,border:"transparent",hover:undefined,active:undefined};
 }
 const key=props.selected?"selected":props.variant==="icon"?"ghost":props.variant??"button";
 const paint=palette[key];
 const color=props.color?readable(props.color,paint.background):paint.color;
 const fill=bare&&!props.selected?"transparent":paint.background;
 const border=key==="button"?t["button-border"]:"transparent";
 const feedback=(backgroundColor:string)=>({
  backgroundColor:props.color&&contrast(color,backgroundColor)<4.5?paint.background:backgroundColor,
  borderColor:key==="button"?t["button-hover-border"]:border
 });
 return {background:fill,color,border,hover:feedback(paint.hover),active:feedback(paint.active)};
}
