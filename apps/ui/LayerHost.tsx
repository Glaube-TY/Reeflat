import {keyboardFrame,safeAreaInsets,Overlay, View, cleanup, effect, keymap, signal, windowSize, type GestureResponderEvent} from "nsh";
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
export const layers=createLayerRegistry(()=>{
  const current=layers.snapshot() as NativeEntry[];
  for(let index=0;index<Math.max(current.length,slots.length);index++){
    slots[index]??=signal<NativeEntry|undefined>(undefined);
    if(slots[index]()!==current[index])slots[index].set(current[index]);
  }
  if(visible()!==!!current.length)visible.set(!!current.length);
  revision.set(revision()+1);
});
export function presentLayer(entry:NativeEntry){layers.open(entry);}
export const layersVisible=()=>visible();
export function layerOpen(key:string){revision();return layers.snapshot().some(entry=>entry.key===key);}
export function LayerHost(props:{titlebar?:number}){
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
  const shade=()=>entries().find(entry=>entry.kind==="modal"||entry.kind==="confirm");
  const shadeTop=()=>props.titlebar||shade()?.titlebar||0;
  function inside(event:GestureResponderEvent){
    const top=layers.top() as NativeEntry|undefined;if(!top)return false;
    const at=placement(top),size=bounds(top);
    return event.pageX>=at.x&&event.pageX<=at.x+size.width&&event.pageY>=at.y&&event.pageY<=at.y+size.height;
  }
  let removeEscape:(()=>void)|undefined;
  let removeTab:(()=>void)|undefined;
  function step(reverse:boolean){
    const active=layers.top() as NativeEntry|undefined;
    const items=active?.focusables?.();
    if(!items?.length)return;
    const old=active?.focusedIndex?.()??-1;
    const next=old<0?(reverse?items.length-1:0):(old+(reverse?-1:1)+items.length)%items.length;
    items[next]?.focus();
  }
  effect(()=>{
    const active=entries().at(-1);
    removeEscape?.();removeTab?.();
    removeEscape=undefined;removeTab=undefined;
    if(!active){layers.composition(false);return;}
    removeEscape=keymap.bind("escape",()=>layers.escapeKey(false,false),{when:"always",repeat:false,overFocused:true});
    if((active.kind==="modal"||active.kind==="confirm")&&active.focusables)removeTab=keymap.bind({tab:()=>step(false),"shift+tab":()=>step(true)},{when:"always",repeat:false,overFocused:true});
  });
  cleanup(()=>{removeEscape?.();removeTab?.();layers.cancelPointer();layers.composition(false);recorded.clear();});


  function Frame(props:{entry:NativeEntry}){
    const entry=props.entry;
    const inert=()=>{revision();return layers.isInert(entry.key);};
    return <View testID={entry.key} importantForAccessibility={inert()?"no-hide-descendants":"auto"}
        style={{pointerEvents:inert()?"none":"auto",position:"absolute",left:placement(entry).x,top:placement(entry).y-shadeTop(),maxWidth:placement(entry).availableWidth,maxHeight:placement(entry).availableHeight,opacity:bounds(entry).width?1:0,borderRadius:10,boxShadow:appearanceTokens()[entry.kind==="modal"||entry.kind==="confirm"?"dialog-shadow":entry.kind==="popover"?"popover-shadow":"menu-shadow"]}}
        onLayout={event=>{
          const size=event.bounds.size,old=recorded.get(entry.key);
          if(size.width!==old?.width||size.height!==old.height){recorded.set(entry.key,size);layout.set(layout()+1);}
          if(!size.width||!size.height||layers.top()!==entry||initialized.has(entry))return;
          initialized.add(entry);
          requestAnimationFrame(()=>{
            if(layers.top()!==entry)return;
            if(entry.initialFocus)entry.initialFocus();
            else if(entry.kind==="modal"||entry.kind==="confirm")entry.focusables?.()[0]?.focus();
          });
        }}>
        {entry.content()}
      </View>;
  }
  function Branch(props:{index:number}):JSX.Element{
    const current=slots[props.index]??=signal<NativeEntry|undefined>(undefined);

    return <>{props.index>0&&(current()?.kind==="modal"||current()?.kind==="confirm")&&<View class="absolute inset-0" style={{pointerEvents:"none",backgroundColor:appearanceTokens()["dialog-backdrop"]}}/>}
     {!!current()&&<Frame entry={current()!}/>}{!!current()&&<Branch index={props.index+1}/>}</>;
  }
  function Backdrop(){
   return <View testID="layer-backdrop" class="absolute" style={{top:shadeTop(),bottom:0,left:0,right:0,backgroundColor:shade()?appearanceTokens()["dialog-backdrop"]:"transparent"}} captureKeys={["Escape"]} accessible={false}
      onTouchStartCapture={event=>{if(layers.press(event.identifier,{x:event.pageX,y:event.pageY},inside(event)))event.stopPropagation();}}
      onTouchEndCapture={event=>{if(layers.release(event.identifier,{x:event.pageX,y:event.pageY},inside(event)))event.stopPropagation();}}
      onTouchCancelCapture={()=>layers.cancelPointer()}
      onKeyDown={event=>{if(event.key==="Escape")layers.escapeKey(event.repeat,event.isComposing);}}>
      <Branch index={0}/>
    </View>;
  }
  return <>{visible()&&(props.titlebar?<Backdrop/>:<Overlay class="absolute inset-0"><Backdrop/></Overlay>)}</>;
}
