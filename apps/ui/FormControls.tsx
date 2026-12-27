import {inputModality,platform,split} from "nsh";
import {Input as NativeInput,Select as NativeSelect,Switch as NativeSwitch,type InputProps,type SelectProps,type SwitchProps} from "nsh/base";
import {appearanceTokens as theme} from "./native-appearance";

const touch=platform.os==="android"||platform.os==="ios";
export const ring=(offset=-1)=>({outlineWidth:1,outlineOffset:offset,outlineColor:theme()["focus-color"]});
const hover=()=>({borderColor:theme()["input-hover-border"]});
const active=()=>({borderColor:theme()["input-focus-border"]});
const disabled=()=>({backgroundColor:theme()["input-disabled-bg"]});
export function controlSurface(search=false){
 return {borderWidth:1,borderRadius:6,backgroundColor:theme()[search?"surface-soft":"input-bg"],borderColor:theme()[search?"border-soft":"input-border"]};
}

type FieldProps=InputProps & {variant?:"compact"|"borderless"|"joined"|"search";invalid?:boolean};
export function Input(props:FieldProps){
 const [look,native]=split(props,["variant","invalid"] as const);
 const framed=()=>look.variant!=="borderless"&&look.variant!=="joined";
 const invalid=()=>look.invalid?{borderColor:theme()["input-invalid-border"]}:undefined;
 const base=()=>framed()?{
  ...controlSurface(look.variant==="search"),height:look.variant==="compact"?32:36,paddingHorizontal:10,
  ...(look.variant==="search"?{paddingLeft:36}:{}),
  ...(props.readonly?{backgroundColor:theme()["surface-soft"]}:{})
 }:{padding:0,borderWidth:0,backgroundColor:"transparent"};
 return <NativeInput {...native}
  style={[{fontSize:14,color:theme()["input-text"]},base(),props.style,{placeholderColor:theme()["input-placeholder"]},touch&&{minHeight:44},invalid()]}
  hoverStyle={[framed()&&!props.readonly&&hover(),props.hoverStyle,invalid()]}
  activeStyle={[framed()&&active(),props.activeStyle,invalid()]}
  focusStyle={[framed()&&active(),props.focusStyle,invalid()]}
  focusVisibleStyle={[look.variant==="borderless"&&inputModality()==="keyboard"&&ring(),props.focusVisibleStyle]}
  disabledStyle={[framed()&&disabled(),{color:theme()["text-muted"]},props.disabledStyle]}/>;
}

export function Select(props:SelectProps){
 return <NativeSelect {...props} focusable={props.focusable??true}
  style={[controlSurface(),{height:36},props.style,touch&&{minHeight:44}]}
  hoverStyle={[hover(),props.hoverStyle]} activeStyle={[active(),props.activeStyle]}
  focusVisibleStyle={[ring(),props.focusVisibleStyle]} disabledStyle={[disabled(),props.disabledStyle]}
  popupStyle={[{padding:6,borderWidth:1,borderColor:theme()["menu-border"],backgroundColor:theme()["menu-bg"],borderRadius:10,boxShadow:theme()["menu-shadow"]},props.popupStyle]}
  itemStyle={[{color:theme()["select-text"],padding:8},props.itemStyle,touch&&{minHeight:44}]}/>;
}

export function Switch(props:SwitchProps & {touch?:boolean}){
 const [size,native]=split(props,["touch"] as const);
 return <NativeSwitch {...native}
  style={[{alignItems:"center",justifyContent:"center",borderRadius:6},props.style,(touch||size.touch)&&{minWidth:44,minHeight:44}]}
  focusVisibleStyle={[ring(touch||size.touch?-1:2),props.focusVisibleStyle]}
  hoverStyle={[{backgroundColor:theme()["button-hover-bg"]},props.hoverStyle]}
  activeStyle={[{backgroundColor:theme()["button-active-bg"]},props.activeStyle]}
  disabledStyle={[{opacity:0.55},props.disabledStyle]}
  trackStyle={[{width:36,height:20,padding:3,borderRadius:10,backgroundColor:props.checked?theme()["button-primary-bg"]:theme()["switch-track-bg"]},props.trackStyle]}
  thumbStyle={[{width:14,height:14,borderRadius:7,transform:[{translateX:props.checked?16:0}],backgroundColor:theme()["switch-thumb-bg"]},props.thumbStyle]}/>;
}
