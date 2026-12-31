import {Image,Text,View,signal,computed,cleanup,type ViewRef} from "nsh";
import {appearanceTokens as theme,semanticIcons} from "./native-appearance";
import {icons} from "./icons";
import {feedback} from "./Notifications";
import {AlertDialog,Button as NativeButton,ContextMenu,Menu,MenuItem,MenuSeparator,Submenu,Tooltip} from "nsh/base";
import type {JSX} from "nsh/jsx-runtime";
import {menuGroups,type Locale} from "./workbench";
import {buttonPaint,controlColors} from "./control-colors";
import {ring,touch} from "./FormControls";
export const shellTitlebar=signal(0);
export type SymbolName=keyof typeof icons;
export type Action=()=>unknown;
export {ring};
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
type ButtonProps={label:string;testID?:string;alignStart?:boolean;disabledColor?:string;press:Action;icon?:SymbolName;trailingIcon?:SymbolName;variant?:"primary"|"danger"|"ghost"|"text"|"icon";busy?:boolean;selected?:boolean;disabled?:boolean;size?:number;fontSize?:number;medium?:boolean;color?:string;height?:number;width?:number;bind?:(node:ViewRef)=>void;focus?:()=>void};
const iconTooltipStyle=()=>({paddingHorizontal:8,paddingVertical:5,backgroundColor:theme()["menu-bg"],borderRadius:6,borderWidth:1,borderColor:theme()["border-strong"],boxShadow:theme()["menu-shadow"]});
export function Button(props:ButtonProps){
 const small=()=>props.variant==="icon";
 const paint=computed(()=>buttonPaint(theme(),props));
 const disabled=()=>props.busy||props.disabled;
 return <NativeButton tooltip={small()&&!touch()?<Tooltip style={iconTooltipStyle()}><Text style={{fontSize:12,color:theme().text}}>{props.label}</Text></Tooltip>:undefined} class={props.alignStart?"flex-row items-center":"flex-row items-center justify-center"} selected={props.selected} busy={props.busy} testID={props.testID??props.label} accessibilityLabel={props.label} disabled={disabled()}
  ref={node=>props.bind?.(node)} onFocusIn={props.focus} onPress={()=>{if(!disabled())run(props.press);}} focusVisibleStyle={ring(2)}
  style={{minWidth:touch()?48:undefined,minHeight:touch()?48:undefined,width:props.width??(small()?parseFloat(theme()["icon-button-size"]):undefined),height:props.height??(parseFloat(theme()[small()?"icon-button-size":"control-height"])),paddingHorizontal:small()?0:props.variant==="text"?6:12,borderRadius:parseFloat(theme()["button-radius"]),borderCurve:"continuous",gap:8,flexShrink:0,backgroundColor:paint().background,borderWidth:props.variant?0:1,borderColor:paint().border}}
  hoverStyle={paint().hover}
  activeStyle={paint().active}>
   {props.icon&&<Icon name={props.icon} size={props.size} color={paint().color}/>}
   {!small()&&<Text style={{fontSize:props.fontSize??parseFloat(theme()["type-font-size"]),fontWeight:props.variant==="primary"||props.medium||props.selected?500:400,color:paint().color}}>{props.label}</Text>}
   {props.trailingIcon&&<Icon name={props.trailingIcon} size={props.size} color={paint().color}/>}
 </NativeButton>;
}
export function confirmAction(locale:Locale,message:string,label:string,submit:Action,origin?:ViewRef,decline?:()=>void){
 run(async()=>{
  const result=await AlertDialog.show({title:message,actions:[
   {id:"cancel",label:locale==="zh"?"取消":"Cancel",role:"cancel"},
   {id:"accept",label,role:"destructive"}
  ]});
  origin?.focus();
  if(result.action==="accept")await submit();
  else decline?.();
 });
}
export interface Item {label:string;closeOnSelect?:boolean;icon?:string;press?:Action;disabled?:boolean;danger?:boolean;children?:Item[];divider?:boolean;checked?:boolean}
type CommandsProps={
 source:"button"|"panel"|"sidebar"|"canvas";
 children:JSX.Element;
 items:()=>Item[];
 workspace?:()=>Item[];
 locale:Locale;
 fill?:boolean;
 disabled?:boolean;
 header?:JSX.Element;
 opened?:()=>void;
 closed?:()=>void;
};
export function Commands(props:CommandsProps){
 let alive=true;
 cleanup(()=>{alive=false;});
 function rows(){
  const items=props.items(),policy=menuGroups(props.source,items.length);
  const global=props.workspace?.()??[];
  if(policy.more&&global.length)return [...items,{label:props.locale==="zh"?"更多":"More",children:global,divider:true}];
  return policy.workbench&&!policy.more?global:items;
 }
 function entries(items:Item[]):JSX.Element{
  return items.map(item=>{
   const paint=()=>item.danger?controlColors(theme()).menuDanger:controlColors(theme()).menu;
   const row=<MenuItem closeOnSelect={item.closeOnSelect} disabled={item.disabled} accessibilityLabel={item.label} destructive={item.danger} checked={item.checked}
    class="flex-row items-center" style={{minHeight:touch()?48:parseFloat(theme()["menu-item-height"]),paddingHorizontal:12,gap:8,borderRadius:parseFloat(theme().radius),opacity:item.disabled?parseFloat(theme()["disabled-opacity"]):1}}
    hoverStyle={{backgroundColor:paint().hover}} activeStyle={{backgroundColor:paint().active}} focusStyle={{backgroundColor:paint().hover}} focusVisibleStyle={ring(1)}
    onSelect={()=>{if(alive&&!props.disabled&&!item.disabled&&item.press)run(item.press);}}>
    {item.icon&&<Icon name={item.icon} size={16} color={paint().color}/>}
    <Text style={{flexGrow:1,fontSize:parseFloat(theme()["type-font-size"]),color:paint().color}}>{item.label}</Text>
    {item.checked&&<Icon name="reeflat-check" size={16} color={paint().color}/>}
    {item.children&&<Icon name="reeflat-chevron-right" size={10} color={paint().color}/>}
   </MenuItem>;
   return <>{item.divider&&<MenuSeparator style={{height:1,backgroundColor:theme().border,marginVertical:5,marginHorizontal:2}}/>}
    {item.children?<Submenu trigger={row} back={<Text style={{padding:12,color:theme().text}}>{item.label}</Text>}>{entries(item.children)}</Submenu>:row}</>;
  });
 }
 const popup=()=>({minWidth:180,padding:6,borderWidth:1,borderColor:theme()["menu-border"],backgroundColor:theme()["menu-bg"],borderRadius:parseFloat(theme()["menu-radius"]),boxShadow:theme()["menu-shadow"]});
 return props.source==="button"?
  <Menu trigger={props.children} header={props.header} popupStyle={popup()} onOpen={props.opened} onClose={props.closed}>{entries(rows())}</Menu>:
  <ContextMenu class={props.fill?"flex-1":undefined} disabled={props.disabled} trigger={props.children} onOpen={props.opened} onClose={props.closed} header={props.header} popupStyle={popup()}>{entries(rows())}</ContextMenu>;
}
export function CommandButton(props:{items:()=>Item[];locale:Locale;label:string;icon?:SymbolName;disabled?:boolean;size?:number}){
 return <Commands source="button" items={props.items} locale={props.locale} disabled={props.disabled}>
  <View role="button" testID={props.label} accessibilityLabel={props.label} focusable disabled={props.disabled} focusVisibleStyle={ring(1)}
   tooltip={touch()?undefined:<Tooltip style={iconTooltipStyle()}><Text style={{color:theme().text,fontSize:12}}>{props.label}</Text></Tooltip>}
   class="items-center justify-center" hoverStyle={{backgroundColor:theme()["row-hover-bg"]}} activeStyle={{backgroundColor:theme()["button-active-bg"]}}
   style={{height:touch()?48:props.size??32,width:touch()?48:props.size??32,borderRadius:6}}>
   <Icon name={props.icon??"reeflat-more"} color={theme()["text-secondary"]}/>
  </View>
 </Commands>;
}
