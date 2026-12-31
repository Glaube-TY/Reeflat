import {computed,inputModality,platform,signal,split,Text} from "nsh";
import {Checkbox as NativeCheckbox,Combobox as NativeCombobox,Input as NativeInput,Select as NativeSelect,Switch as NativeSwitch,
 type CheckboxProps,type ComboboxProps,type InputProps,type SelectProps,type SwitchProps} from "nsh/base";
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
 return <NativeInput {...native} value={value()} accessibilityState={{...props.accessibilityState,invalid:look.invalid??props.accessibilityState?.invalid}} spellCheck={props.masked?false:look.spellCheck} autoCorrect={props.masked?false:look.autoCorrect}
  style={[{fontSize:parseFloat(theme()["type-font-size"]),color:soft()?colors().softInput:colors().input},base(),props.style,{placeholderColor:soft()?colors().softPlaceholder:colors().placeholder},touch()&&{minHeight:48},invalid()]}
  hoverStyle={[framed()&&!props.disabled&&!props.readonly&&hover(),props.hoverStyle,invalid()]}
  activeStyle={[framed()&&!props.disabled&&active(),props.activeStyle,invalid()]}
  focusStyle={[framed()&&active(),props.focusStyle,invalid()]}
  focusVisibleStyle={[(look.variant==="borderless"||look.invalid)&&inputModality()==="keyboard"&&ring(2),props.focusVisibleStyle]}
  disabledStyle={[framed()&&disabled(),{color:colors().disabledInput,placeholderColor:colors().disabledInput},props.disabledStyle]}/>;
}

export function controlPopup(){
 return {padding:6,borderWidth:1,borderColor:theme()["menu-border"],backgroundColor:theme()["menu-bg"],borderRadius:parseFloat(theme()["menu-radius"]),borderCurve:"continuous" as const,boxShadow:theme()["menu-shadow"]};
}
const itemStyle=()=>({fontSize:parseFloat(theme()["type-font-size"]),color:colors().select,padding:8,borderRadius:6});
const itemClass="focus:bg-primary/20 selected:bg-primary/10 disabled:opacity-50";
export function Select(props:SelectProps){
 return <NativeSelect {...props} focusable={props.focusable??true}
  style={[controlSurface(),{minHeight:parseFloat(theme()["control-height"]),borderRadius:parseFloat(theme()["select-radius"])},props.style,touch()&&{minHeight:48}]}
  hoverStyle={[!props.disabled&&hover(),props.hoverStyle]} activeStyle={[!props.disabled&&active(),props.activeStyle]}
  focusVisibleStyle={[ring(),props.focusVisibleStyle]} disabledStyle={[disabled(),props.disabledStyle]}
  popupStyle={[controlPopup(),props.popupStyle]}
  itemClass={props.itemClass??itemClass} itemStyle={[itemStyle(),props.itemStyle,touch()&&{minHeight:48}]}/>;
}

export function Combobox(props:ComboboxProps){
 const [look,native]=split(props,["query"] as const);
 const query=computed(()=>look.query);
 return <NativeCombobox {...native} query={query()}
  style={[controlSurface(),{minHeight:parseFloat(theme()["control-height"])},props.style,touch()&&{minHeight:48}]}
  hoverStyle={[!props.disabled&&hover(),props.hoverStyle]} focusWithinStyle={[active(),props.focusWithinStyle]} disabledStyle={[disabled(),props.disabledStyle]}
  inputStyle={[{flex:1,minWidth:0,paddingHorizontal:10,fontSize:parseFloat(theme()["type-font-size"]),color:props.disabled?colors().disabledInput:colors().input,placeholderColor:colors().placeholder},props.inputStyle]}
  popupStyle={[controlPopup(),props.popupStyle]}
  itemClass={props.itemClass??itemClass} itemStyle={[itemStyle(),props.itemStyle,touch()&&{minHeight:48}]}/>;
}

export function Checkbox(props:CheckboxProps){
 const fill=()=>colors().accentFill;
 return <NativeCheckbox {...props} class="flex-row items-center" style={[{gap:8},props.style,touch()&&{minHeight:48}]}
  disabledStyle={[{opacity:parseFloat(theme()["disabled-opacity"])},props.disabledStyle]} focusVisibleStyle={[ring(),props.focusVisibleStyle]}
  indicatorClass="items-center justify-center"
  indicatorStyle={[{minWidth:16,minHeight:16,borderRadius:4,borderWidth:1,borderColor:props.checked?fill().background:theme()["text-muted"],backgroundColor:props.checked?fill().background:theme()["input-bg"]},props.indicatorStyle]}
  indicator={props.checked&&<Text style={{fontSize:12,fontWeight:600,color:fill().color}}>✓</Text>}/>;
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
