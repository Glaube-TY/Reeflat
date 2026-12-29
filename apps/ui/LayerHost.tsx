import {keyboardFrame,safeAreaInsets,Overlay, View, cleanup, effect, keymap, signal, windowSize, type ViewRef,type GestureResponderEvent} from "nsh";
import {Dialog} from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import {appearanceTokens} from "./native-appearance";
import {createLayerRegistry, placeLayer, type Anchor, type LayerEntry, type Placement, type Point} from "./layers";

export type FocusTarget={focus:()=>void};
export function focusRing(){
  const targets=new Map<string,FocusTarget>();let focused="";
  return {register(key:string,node?:FocusTarget){if(node)targets.set(key,node);else targets.delete(key);},
    target:(key:string)=>targets.get(key),focus(key:string){focused=key;},items:()=>[...targets.values()],index:()=>[...targets.keys()].indexOf(focused)};
}
interface NativeEntry extends LayerEntry {
  keyboard?:boolean;
  content:()=>JSX.Element;
  placement:Placement;
  titlebar?:number;
  anchor?:Anchor;
  point?:Point;
  focusables?:()=>readonly FocusTarget[];
  focusedIndex?:()=>number;
}
const revision=signal(0);
const slots:ReturnType<typeof signal<NativeEntry|undefined>>[]=[];
const visible=signal(false);
export const modalActive=signal(false);
const modal=(entry:LayerEntry)=>entry.kind==="modal"||entry.kind==="confirm";
export const layers=createLayerRegistry(()=>{
  const current=layers.snapshot() as NativeEntry[];
  for(let index=0;index<Math.max(current.length,slots.length);index++){
    slots[index]??=signal<NativeEntry|undefined>(undefined);
    if(slots[index]()!==current[index])slots[index].set(current[index]);
  }
  if(visible()!==!!current.length)visible.set(!!current.length);
  modalActive.set(current.some(modal));
  revision.set(revision()+1);
});
export function presentLayer(entry:NativeEntry){layers.open(entry);}
export const layersVisible=()=>visible();
export function layerOpen(key:string){revision();return layers.snapshot().some(entry=>entry.key===key);}
export function LayerHost(props:{titlebar?:number;browser?:boolean}){
  const entries=()=>{revision();return layers.snapshot() as NativeEntry[];};
  const recorded=new Map<string,{width:number;height:number}>();
  const initialized=new WeakSet<NativeEntry>();
  const layout=signal(0);
  const bounds=(entry:NativeEntry)=>{layout();return recorded.get(entry.key)??{width:0,height:0};};
  const safe=safeAreaInsets();
  const placement=(entry:NativeEntry)=>{
    const size=windowSize();
    const viewport=entry.keyboard?{...size,height:size.height-Math.max(safe().bottom,keyboardFrame().height)}:size;
    return placeLayer(entry.placement,viewport,bounds(entry),Math.max(entry.titlebar??0,entry.keyboard?safe().top:0),entry.anchor,entry.point);
  };
  const shade=()=>entries().find(modal);
  const shadeTop=()=>props.titlebar||shade()?.titlebar||0;
  function inside(event:GestureResponderEvent){
    const top=layers.top() as NativeEntry|undefined;if(!top)return false;
    const at=placement(top),size=bounds(top);
    return event.pageX>=at.x&&event.pageX<=at.x+size.width&&event.pageY>=at.y&&event.pageY<=at.y+size.height;
  }
  let removeEscape:(()=>void)|undefined;
  const browserDialog=()=>!!props.browser&&modalActive();
  effect(()=>{
    const active=entries().at(-1);
    removeEscape?.();
    removeEscape=undefined;
    if(!active){layers.composition(false);return;}
    removeEscape=keymap.bind("escape",()=>layers.escapeKey(false,false),{when:"always",repeat:false,overFocused:true});
  });
  cleanup(()=>{removeEscape?.();layers.cancelPointer();layers.composition(false);recorded.clear();});


  function Frame(props:{entry:NativeEntry}){
    const entry=props.entry;
    const inert=()=>{revision();return layers.isInert(entry.key)||modalActive()&&layers.top()!==entry;};
    const fallback=signal(false);
    let frame:ViewRef,within=false,disposed=false;
    cleanup(()=>{disposed=true;});
    function ensureFocus(){
      if(disposed||within||layers.top()!==entry||!modalActive())return;
      if(entry.initialFocus)entry.initialFocus();
      else {
        const targets=entry.focusables?.();
        (targets?.[entry.focusedIndex?.()??-1]??targets?.[0])?.focus();
      }
      requestAnimationFrame(()=>{
        if(disposed||within||layers.top()!==entry)return;
        fallback.set(true);
        frame.focus();
      });
    }
    effect(()=>{
      if(!inert()&&initialized.has(entry)&&modalActive())requestAnimationFrame(ensureFocus);
    });
    return <View ref={node=>frame=node} focusable={fallback()} accessibilityState={{disabled:inert()}}
        onFocusIn={()=>{within=true;}} onBlur={()=>fallback.set(false)}
        onFocusOut={()=>{within=false;requestAnimationFrame(ensureFocus);}}
        testID={entry.key} importantForAccessibility={inert()?"no-hide-descendants":"auto"}
        style={{pointerEvents:inert()?"none":"auto",position:"absolute",left:placement(entry).x,top:placement(entry).y-shadeTop(),maxWidth:placement(entry).availableWidth,maxHeight:placement(entry).availableHeight,opacity:bounds(entry).width?1:0,borderRadius:entry.placement==="page"?0:parseFloat(appearanceTokens()[modal(entry)?"dialog-radius":entry.kind==="popover"?"popover-radius":"menu-radius"]),boxShadow:entry.placement==="page"?undefined:appearanceTokens()[modal(entry)?"dialog-shadow":entry.kind==="popover"?"popover-shadow":"menu-shadow"]}}
        onLayout={event=>{
          const size=event.bounds.size,old=recorded.get(entry.key);
          if(size.width!==old?.width||size.height!==old.height){recorded.set(entry.key,size);layout.set(layout()+1);}
          if(!size.width||!size.height||layers.top()!==entry||initialized.has(entry))return;
          initialized.add(entry);
          requestAnimationFrame(()=>{
            if(layers.top()!==entry)return;
            if(modalActive())ensureFocus();
            else entry.initialFocus?.();
          });
        }}>
        {entry.content()}
      </View>;
  }
  function Branch(props:{index:number;root?:boolean}):JSX.Element{
    const current=slots[props.index]??=signal<NativeEntry|undefined>(undefined);

    const portal=()=>web()&&!props.root&&!!current()&&current()===shade();
    return <>{portal()?<WebModal start={props.index}/>:<>{!props.root&&(current()?.kind==="modal"||current()?.kind==="confirm")&&<View class="absolute inset-0" style={{pointerEvents:"none",backgroundColor:appearanceTokens()["dialog-backdrop"]}}/>}
     {!!current()&&<Frame entry={current()!}/>}{!!current()&&<Branch index={props.index+1}/>}</>}</>;
  }
  const web=()=>!!props.browser;
  function WebModal(p:{start:number}){
    return <Dialog animation="none" class="absolute inset-0" autoFocus={false} closeOnEscape={false} closeOnBackdropPress={false} closeOnSwipe={false} onCancel={()=>layers.escapeKey(false,false)}><Backdrop start={p.start}/></Dialog>;
  }
  function Backdrop(p:{start?:number}){
   return <View testID="layer-backdrop" class="absolute" style={{top:shadeTop(),bottom:0,left:0,right:0,backgroundColor:shade()&&(!web()||p.start!==undefined)?appearanceTokens()["dialog-backdrop"]:"transparent"}} captureKeys={browserDialog()?"none":["Escape"]} accessible={false}
      onTouchStartCapture={event=>{if(layers.press(event.identifier,{x:event.pageX,y:event.pageY},inside(event)))event.stopPropagation();}}
      onTouchEndCapture={event=>{if(layers.release(event.identifier,{x:event.pageX,y:event.pageY},inside(event)))event.stopPropagation();}}
      onTouchCancelCapture={()=>layers.cancelPointer()}
      onKeyDown={event=>{if(!browserDialog()&&event.key==="Escape")layers.escapeKey(event.repeat,event.isComposing);}}>
      <Branch index={p.start??0} root/>
    </View>;
  }
  return <>{visible()&&(props.titlebar?<Backdrop/>:web()&&slots[0]?.()&&modal(slots[0]()!)?
    <WebModal start={0}/>:
    <Overlay class="absolute inset-0"><Backdrop/></Overlay>)}</>;
}
