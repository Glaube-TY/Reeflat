import {cleanup,View,windowSize,type ViewRef} from "nsh";
import type {JSX} from "nsh/jsx-runtime";
import {layers,presentLayer} from "./LayerHost";
import {appearanceTokens as theme} from "./native-appearance";
import {shellTitlebar} from "./ShellControls";
import type {ViewSession} from "./view-host";

export type PreviewProtection=(guard:()=>Promise<boolean>)=>void;
let sequence=0;
export function hoverPreview<T>(session:ViewSession,render:(target:T,protect:PreviewProtection)=>JSX.Element){
 const key="note-preview-"+ ++sequence;
 let timer:ReturnType<typeof setTimeout>,generation=0,alive=true,over=false,focused=false;
 let guard:(()=>Promise<boolean>)|undefined;
 function cancel(){clearTimeout(timer);generation++;}
 async function dismiss(){
  cancel();
  if(!layers.snapshot().some(entry=>entry.key===key))return true;
  return layers.top()?.key===key&&await layers.dismiss("programmatic");
 }
 const unregister=session.protect(dismiss,()=>{if(layers.snapshot().some(entry=>entry.key===key))return false;cancel();return true;});
 cleanup(()=>{alive=false;unregister();void dismiss();});
 function leave(){
  cancel();
  timer=setTimeout(()=>{if(!over&&!focused)void dismiss();},240);
 }
 function enter(target:T,anchor:ViewRef,keyboard=false){
  cancel();
  const ticket=generation;
  async function open(){
   if(!alive||ticket!==generation||layers.top()&&layers.top()?.key!==key)return;
   if(layers.top()?.key===key&&!await layers.dismiss("programmatic"))return;
   const bounds=await anchor.measure();
   if(!bounds||!alive||ticket!==generation||layers.top())return;
   let frame:ViewRef;
   guard=undefined;over=focused=false;
   presentLayer({key,kind:"popover",placement:"anchor-side",titlebar:shellTitlebar(),anchor:{...bounds.pagePosition,...bounds.bounds.size},
    beforeClose:async()=>!guard||await guard(),returnFocus:()=>{if(alive&&keyboard)anchor.focus();},initialFocus:()=>{if(keyboard)frame?.focus();},
    content:()=><View ref={node=>frame=node} focusable onMouseEnter={()=>{over=true;cancel();}} onMouseLeave={()=>{over=false;leave();}}
     onFocus={()=>{focused=true;}} onBlur={()=>{focused=false;leave();}}
     style={{width:Math.min(448,windowSize().width-16),height:Math.min(416,windowSize().height*.7),backgroundColor:theme().surface,borderRadius:10,borderWidth:1,borderColor:theme()["border-soft"],overflow:"hidden"}}>
      {render(target,protect=>guard=protect)}
    </View>});
  }
  if(keyboard)void open();else timer=setTimeout(()=>void open(),300);
 }
 return {enter,leave,dismiss};
}
