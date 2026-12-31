import {View,Text,signal} from "nsh";
import {Button,ColorField,ColorPicker,ColorSwatch,Popover} from "nsh/base";
import {controlPopup,controlSurface,ring} from "./FormControls";
import {appearanceTokens as theme} from "./native-appearance";
import {translate,type Language} from "./language";
import {paletteColors} from "./shared-controls";

export const splitterClass="opacity-20 group-hover:opacity-60 group-focus-visible:opacity-100 group-active:opacity-100";
export const splitterStyle=()=>({backgroundColor:ring().outlineColor});

export function ColorChoice(props:{label:string;value:string;locale:Language;disabled?:boolean;touch?:boolean;onChange:(value:string)=>void}){
 const open=signal(false),size=()=>props.touch?48:32;
 const t=(key:string)=>translate(props.locale,"sdk."+key);
 const colors=()=>paletteColors(theme()["color-palette"]);
 const fieldStyle=()=>({...controlSurface(),flex:1,height:size(),paddingHorizontal:8,color:theme()["input-text"]});
 function choose(color:string){
  if(props.disabled||!open())return;
  open.set(false);
  if(color!==props.value.toLowerCase())props.onChange(color);
 }
 return <Popover open={open()&&!props.disabled} onOpenChange={event=>open.set(event.open)}
  popupStyle={{...controlPopup(),width:props.touch?244:224,padding:12}}
  trigger={<Button accessibilityLabel={props.label} disabled={props.disabled} class="items-center justify-center" focusVisibleStyle={ring()}
   style={{width:size(),height:size()}} disabledStyle={{opacity:.5}}>
   <View style={{width:16,height:16,borderRadius:8,borderWidth:props.value?0:1,borderColor:theme()["text-secondary"],backgroundColor:props.value||"transparent"}}/>
  </Button>}>
  <ColorPicker value={props.value||"#00000000"} format="hex" disabled={props.disabled} style={{gap:8}}
   onChangeEnd={({formatted})=>{if(/^#[a-f0-9]{6}(ff)?$/i.test(formatted))choose(formatted.slice(0,7).toLowerCase());}}>
   <View role="group" accessibilityLabel={t("color")} class="flex-row flex-wrap justify-between">
    {colors().map(color=><ColorSwatch color={color} accessibilityLabel={t("color2")+color} focusVisibleStyle={ring(-2)}
     style={{width:"25%",height:size(),borderRadius:14,borderWidth:6,borderColor:theme().surface}}
     selectedStyle={{outlineWidth:2,outlineColor:theme().accent,outlineOffset:-4}}/>)}
   </View>
   <View class="flex-row items-center" style={{gap:10}}>
    <Text style={{color:theme().text}}>{t("customColor")}</Text>
    <ColorField accessibilityLabel={t("customColor")} format="hex" style={fieldStyle()} focusStyle={{borderColor:theme()["input-focus-border"]}}/>
   </View>
   <Button class="items-center justify-center" style={{height:size()}} disabled={!props.value||props.disabled} disabledStyle={{opacity:.5}}
    accessibilityLabel={t("noColor")} focusVisibleStyle={ring()} onPress={()=>choose("")}><Text style={{color:theme().accent}}>{t("noColor")}</Text></Button>
  </ColorPicker>
 </Popover>;
}
