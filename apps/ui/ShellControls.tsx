import {Image,Text,View,signal,windowSize,type ViewRef} from "nsh";
import {appearanceTokens as theme,semanticIcons} from "./native-appearance";
import {icons} from "./icons";
import {feedback} from "./Notifications";
import {layers,presentLayer,focusRing} from "./LayerHost";
import {menuGroups,type Locale} from "./workbench";
import type {Point,Anchor} from "./layers";
export const shellTitlebar=signal(0);
export type SymbolName=keyof typeof icons;
export type Action=()=>unknown;
export const ring=()=>({outlineWidth:1,outlineOffset:-1,outlineColor:theme().accent});
export function run(action:Action|Promise<unknown>){
 (typeof action==="function"?Promise.resolve().then(action):action).catch(reason=>{
  const code=reason instanceof Error?reason.message:"operation_failed";
  if(code==="cancelled")return;
  const safe=["view_unavailable","plugin_outcome_unknown","unknown","main_view_required","created_not_selected","saved_refresh_failed","conflict","protected_input"].includes(code)?code:"operation_failed";
  feedback.show(safe,{tone:"error",key:"action-"+safe,duration:5000});
 });
}
export function Icon(props:{name:string;size?:number;color?:string;builtin?:boolean}){
 const source=()=>props.builtin?icons:semanticIcons();
 return <Image src={source()[props.name as SymbolName]??icons["reeflat-component"]} style={{width:props.size??18,height:props.size??18,tintColor:props.color??theme().text}}/>;
}
type ButtonProps={label:string;testID?:string;alignStart?:boolean;disabledColor?:string;press:Action;icon?:SymbolName;trailingIcon?:SymbolName;variant?:"primary"|"danger"|"ghost"|"text"|"icon";selected?:boolean;disabled?:boolean;size?:number;fontSize?:number;medium?:boolean;color?:string;height?:number;width?:number;bind?:(node:ViewRef)=>void;focus?:()=>void};
export function Button(props:ButtonProps){
 const small=()=>props.variant==="icon";
 const bare=()=>small()||props.variant==="ghost"||props.variant==="text";
 const color=()=>props.disabled?props.disabledColor??theme()["button-disabled-text"]:props.color??(props.selected||props.variant==="text"?theme().accent:props.variant==="primary"?theme()["button-primary-text"]:props.variant==="danger"?theme()["button-danger-text"]:theme()["button-text"]);
 const background=()=>props.disabled&&!bare()?theme()["button-disabled-bg"]:props.selected?theme()["accent-soft"]:props.variant==="primary"?theme()["button-primary-bg"]:props.variant==="danger"?theme().danger:bare()?"transparent":theme()["button-bg"];
 return <View class={props.alignStart?"flex-row items-center":"flex-row items-center justify-center"} focusable role="button" testID={props.testID??props.label} accessibilityLabel={props.label} disabled={props.disabled}
  ref={node=>props.bind?.(node)} onFocus={props.focus} onPress={()=>run(props.press)} focusVisibleStyle={ring()}
  style={{width:props.width??(small()?32:undefined),height:props.height??(small()?32:36),paddingHorizontal:small()?0:props.variant==="text"?6:12,borderRadius:6,gap:8,flexShrink:0,backgroundColor:background(),borderWidth:bare()?0:1,borderColor:props.variant?"transparent":theme()["button-border"]}}
  hoverStyle={{backgroundColor:props.variant==="primary"?theme()["button-primary-hover-bg"]:props.variant==="danger"?theme().danger:theme()["button-hover-bg"]}}
  activeStyle={{backgroundColor:theme()["button-active-bg"]}}>
   {props.icon&&<Icon name={props.icon} size={props.size} color={color()}/>}
   {!small()&&<Text style={{fontSize:props.fontSize??14,fontWeight:props.variant==="primary"||props.medium||props.selected?500:400,color:color()}}>{props.label}</Text>}
   {props.trailingIcon&&<Icon name={props.trailingIcon} size={props.size} color={color()}/>}
 </View>;
}
export function confirmAction(locale:Locale,message:string,label:string,submit:Action,origin?:ViewRef,decline?:()=>void){
 let accepted=false;
 const focus=focusRing(),cancel=()=>layers.dismiss("programmatic");
 presentLayer({key:"confirmation",kind:"confirm",placement:"center",titlebar:shellTitlebar(),focusables:focus.items,focusedIndex:focus.index,returnFocus:()=>{origin?.focus();if(!accepted)decline?.();},
 content:()=><View style={{width:Math.min(420,windowSize().width-48),borderRadius:10,borderWidth:1,borderColor:theme().border,backgroundColor:theme()["dialog-bg"],padding:20,gap:20}}>
  <Text style={{fontSize:14,lineHeight:20,color:theme().text}}>{message}</Text>
  <View class="flex-row justify-end" style={{gap:8}}>
   <Button bind={node=>focus.register("cancel",node)} focus={()=>focus.focus("cancel")} label={locale==="zh"?"取消":"Cancel"} press={cancel}/>
   <Button bind={node=>focus.register("ok",node)} focus={()=>focus.focus("ok")} variant="danger" label={label} press={async()=>{accepted=true;if(await cancel())await submit();else accepted=false;}}/>
  </View>
 </View>});
}
export interface Item {label:string;icon?:string;press?:Action;disabled?:boolean;danger?:boolean;children?:Item[];divider?:boolean;checked?:boolean}
export function contextMenu(source:"button"|"panel"|"sidebar"|"canvas",point:Point,items:Item[],global:Item[],locale:Locale,origin?:ViewRef,onCancel?:()=>void,touch=false){
 let selected=false;
 const policy=menuGroups(source,items.length);
 const rows=policy.more?[...items,{label:locale==="zh"?"更多":"More",children:global,divider:true}]:policy.workbench?global:items;
 function show(options:Item[],position:Point,anchor?:Anchor,parent?:ViewRef){
  const child=!!anchor;
  const refs:ViewRef[]=[],current=signal(-1);
  const move=(step:number)=>{
   for(let i=0;i<options.length;i++){const index=(current()+step+options.length)%options.length;current.set(index);if(!options[index].disabled){refs[index]?.focus();break;}}
  };
  const activate=async(item:Item,index:number)=>{
   if(item.disabled)return;
   if(item.children){
    if(layers.top()?.kind==="submenu")return;
    const box=await refs[index]?.measure();if(!box)return;
    show(item.children,position,{x:box.pagePosition.x-7,y:box.pagePosition.y,width:box.bounds.size.width+14,height:box.bounds.size.height},refs[index]);return;
   }
   selected=true;
   if(await layers.dismiss("programmatic")){
    if(child)await layers.dismiss("programmatic");
    if(item.press)run(item.press);
   }
  };
  presentLayer({key:child?"workbench-submenu":"workbench-menu",group:"commands",kind:child?"submenu":"menu",placement:child?"anchor-side":"cursor",point:child?undefined:position,anchor,
   returnFocus:()=>{if(!child&&!selected)onCancel?.();(parent??origin)?.focus();},initialFocus:()=>move(1),
   content:()=><View role="menu" style={{minWidth:180,padding:6,borderWidth:1,borderColor:theme()["menu-border"],backgroundColor:theme()["menu-bg"],borderRadius:10}}>
    {options.map((item,index)=><>
    {item.divider&&<View style={{height:1,backgroundColor:theme().border,marginVertical:5,marginHorizontal:2}}/>}
    <View role="menuitem" focusable disabled={item.disabled} accessibilityLabel={item.label} ref={node=>refs[index]=node} onFocus={()=>current.set(index)}
     class="flex-row items-center justify-between" style={{height:touch?44:36.3,paddingHorizontal:12,borderRadius:6,opacity:item.disabled?.5:1}}
     hoverStyle={{backgroundColor:theme()["menu-hover-bg"]}} focusVisibleStyle={ring()} onPress={()=>run(()=>activate(item,index))}
     onMouseEnter={()=>{if(item.children)run(()=>activate(item,index));}}
     captureKeys={["ArrowUp","ArrowDown","ArrowLeft","ArrowRight","Enter"]} onKeyDown={event=>{
      if(event.key==="ArrowDown"||event.key==="ArrowUp")move(event.key==="ArrowDown"?1:-1);
      if(event.key==="Enter"||event.key==="ArrowRight"&&item.children)run(()=>activate(item,index));
      if(event.key==="ArrowLeft"&&child)void layers.dismiss("programmatic");
     }}>
     <View class="flex-row items-center" style={{gap:8}}>{item.icon&&<Icon name={item.icon} size={16} color={item.danger?theme().danger:theme()["text-secondary"]}/>}<Text style={{fontSize:14,color:item.danger?theme().danger:theme().text}}>{item.label}</Text></View>
     {item.checked!==undefined&&<View style={{width:16,marginLeft:12}}>{item.checked&&<Icon name="reeflat-check" size={16} color={theme().text}/>}</View>}
     {item.children&&<Icon name="reeflat-chevron-right" size={10}/>}
    </View></>)}
   </View>});
 }
 show(rows,point);
}
