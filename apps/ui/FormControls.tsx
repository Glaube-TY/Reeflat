import {computed,inputModality,platform,signal,split} from "nsh";
import {Input as NativeInput,Select as NativeSelect,Switch as NativeSwitch,type InputProps,type SelectProps,type SwitchProps} from "nsh/base";
import {appearanceTokens as theme} from "./native-appearance";

import {controlColors} from "./control-colors";

export const touch=signal(platform.os==="android"||platform.os==="ios");
const colors=()=>controlColors(theme());
export const ring=(offset=1)=>({outlineWidth:1,outlineOffset:offset,outlineColor:colors().focus});
const hover=()=>({borderColor:theme()["input-hover-border"]});
const active=()=>({borderColor:colors().focus});
const disabled=()=>({backgroundColor:theme()["input-disabled-bg"]});
export function controlSurface(search=false){
 return {borderWidth:1,borderRadius:parseFloat(theme()["input-radius"]),borderCurve:"continuous" as const,backgroundColor:theme()[search?"surface-soft":"input-bg"],borderColor:theme()[search?"border-soft":"input-border"]};
}

type FieldProps=InputProps & {variant?:"compact"|"borderless"|"joined"|"search";invalid?:boolean};
export function Input(props:FieldProps){
 const [look,native]=split(props,["variant","invalid","value","spellCheck","autoCorrect"] as const);
 const value=computed(()=>look.value);
 const framed=()=>look.variant!=="borderless"&&look.variant!=="joined";
 const soft=()=>framed()&&(look.variant==="search"||props.readonly);
 const invalid=()=>look.invalid?{borderColor:colors().invalid}:undefined;
 const base=()=>framed()?{
  ...controlSurface(look.variant==="search"),height:parseFloat(theme()[look.variant==="compact"?"control-height-sm":"control-height"]),paddingHorizontal:10,
  ...(look.variant==="search"?{paddingLeft:36}:{}),
  ...(props.readonly?{backgroundColor:theme()["surface-soft"]}:{})
 }:{padding:0,borderWidth:0,backgroundColor:"transparent"};
 return <NativeInput {...native} value={value()} spellCheck={props.masked?false:look.spellCheck} autoCorrect={props.masked?false:look.autoCorrect}
  style={[{fontSize:parseFloat(theme()["type-font-size"]),color:soft()?colors().softInput:colors().input},base(),props.style,{placeholderColor:soft()?colors().softPlaceholder:colors().placeholder},touch()&&{minHeight:48},invalid()]}
  hoverStyle={[framed()&&!props.disabled&&!props.readonly&&hover(),props.hoverStyle,invalid()]}
  activeStyle={[framed()&&!props.disabled&&active(),props.activeStyle,invalid()]}
  focusStyle={[framed()&&active(),props.focusStyle,invalid()]}
  focusVisibleStyle={[(look.variant==="borderless"||look.invalid)&&inputModality()==="keyboard"&&ring(2),props.focusVisibleStyle]}
  disabledStyle={[framed()&&disabled(),{color:colors().disabledInput,placeholderColor:colors().disabledInput},props.disabledStyle]}/>;
}

export function Select(props:SelectProps){
 return <NativeSelect {...props} focusable={props.focusable??true}
  style={[controlSurface(),{height:parseFloat(theme()["control-height"]),borderRadius:parseFloat(theme()["select-radius"])},props.style,touch()&&{minHeight:48}]}
  hoverStyle={[!props.disabled&&hover(),props.hoverStyle]} activeStyle={[!props.disabled&&active(),props.activeStyle]}
  focusVisibleStyle={[ring(),props.focusVisibleStyle]} disabledStyle={[disabled(),props.disabledStyle]}
  popupStyle={[{padding:6,borderWidth:1,borderColor:theme()["menu-border"],backgroundColor:theme()["menu-bg"],borderRadius:parseFloat(theme()["menu-radius"]),borderCurve:"continuous",boxShadow:theme()["menu-shadow"]},props.popupStyle]}
  itemStyle={[{fontSize:parseFloat(theme()["type-font-size"]),color:colors().select,padding:8},props.itemStyle,touch()&&{minHeight:48}]}/>;
}

export function Switch(props:SwitchProps & {touch?:boolean}){
 const [size,native]=split(props,["touch"] as const);
 const diameter=()=>parseFloat(theme()["switch-height"]),length=()=>parseFloat(theme()["switch-width"]);
 const thumb=()=>diameter()-6;
 return <NativeSwitch {...native}
  style={[{alignItems:"center",justifyContent:"center",borderRadius:parseFloat(theme()["button-radius"])},props.style,(touch()||size.touch)&&{minWidth:48,minHeight:48}]}
  focusVisibleStyle={[ring(2),props.focusVisibleStyle]}
  hoverStyle={[!props.disabled&&{backgroundColor:theme()["button-hover-bg"]},props.hoverStyle]}
  activeStyle={[!props.disabled&&{backgroundColor:theme()["button-active-bg"]},props.activeStyle]}
  disabledStyle={[{opacity:parseFloat(theme()["disabled-opacity"])},props.disabledStyle]}
  trackStyle={[{width:length(),height:diameter(),padding:3,borderRadius:diameter()/2,backgroundColor:props.checked?theme()["button-primary-bg"]:theme()["switch-track-bg"]},props.trackStyle]}
  thumbStyle={[{width:thumb(),height:thumb(),borderRadius:thumb()/2,transform:[{translateX:props.checked?length()-diameter():0}],backgroundColor:props.checked?colors().checked:colors().unchecked},props.thumbStyle]}/>;
}
