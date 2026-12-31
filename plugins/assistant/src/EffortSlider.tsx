import {View,Text,signal} from "nsh";
import {Button,Slider} from "nsh/base";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {translate as translateUI, type MessageKey} from '../i18n/messages.mts';
export const effortLevels=['none','minimal','low','medium','high','xhigh','max'] as const;
const effortLabels:Record<string,readonly [MessageKey,MessageKey]>={
 '':["assistant.effort.default", "assistant.effort.defaultShort"],
 none:["assistant.effort.none", "assistant.effort.noneShort"],
 minimal:["assistant.effort.minimal", "assistant.effort.minimalShort"],
 low:["assistant.effort.low", "assistant.effort.lowShort"],
 medium:["assistant.effort.medium", "assistant.effort.mediumShort"],
 high:["assistant.effort.high", "assistant.effort.highShort"],
 xhigh:["assistant.effort.xhigh", "assistant.effort.xhighShort"],
 max:["assistant.effort.max", "assistant.effort.maxShort"],
};

export function effortLabel(effort:string|undefined,zh:boolean,compact=false){
 return translateUI(zh, (effortLabels[effort??'']??effortLabels[''])[compact?1:0]);
}

export function EffortSlider(p:{stops:string[];value:string;zh:boolean;touch:boolean;onChange:(value:string)=>void}){
 const preview=signal<number|undefined>(undefined);
 const selected=()=>Math.max(0,p.stops.indexOf(p.value));
 const current=()=>preview()??selected();
 const title=()=>translateUI(p.zh,"assistant.reasoningEffort");
 const thumb=()=>parseFloat(theme()["range-thumb-size"]);
 function commit(index:number){
  preview.set(undefined);
  if(index!==selected()&&p.stops[index]!==undefined)p.onChange(p.stops[index]);
 }
 return <View style={{gap:4,paddingTop:8,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
  <Text style={{fontSize:12,color:theme()["text-muted"]}}>{title()}</Text>
  <Slider accessibilityLabel={title()} value={current()} min={0} max={p.stops.length-1} step={1} disabled={p.stops.length<2}
   trackClass="justify-center" trackStyle={{height:p.touch?48:32,paddingHorizontal:thumb()/2+4}}
   indicatorStyle={{height:parseFloat(theme()["range-track-height"]),backgroundColor:theme()["range-track-bg"],borderRadius:99}}
   rangeStyle={{backgroundColor:theme()["range-thumb-bg"],borderRadius:99}}
   thumbClass="focus-visible:outline-1" thumbStyle={{height:thumb(),width:thumb(),borderRadius:99,backgroundColor:theme()["range-thumb-bg"],outlineColor:theme()["focus-color"],outlineOffset:2}}
   onChange={event=>preview.set(Number(event.value))} onChangeEnd={event=>commit(Number(event.value))}/>
  <View class="flex-row flex-wrap justify-between">
   {p.stops.map((stop,index)=><Button accessibilityLabel={effortLabel(stop,p.zh)} selected={index===current()} onPress={()=>commit(index)} class="items-center justify-center"
    focusVisibleStyle={{outlineWidth:1,outlineColor:theme()["focus-color"],outlineOffset:2}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}
    style={{minWidth:p.touch?44:30,minHeight:p.touch?44:26,borderRadius:parseFloat(theme()["button-radius"])}}>
    <Text style={{fontSize:12,color:index===current()?theme().accent:theme()["text-secondary"]}}>{effortLabel(stop,p.zh,true)}</Text>
   </Button>)}
  </View>
 </View>;
}
