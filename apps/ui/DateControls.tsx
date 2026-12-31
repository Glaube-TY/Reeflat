import {View,Text,Scroll,signal,untracked,effect,windowSize} from "nsh";
import {Calendar,DatePicker,Popover,TimeField,type CalendarEntry} from "nsh/base";
import {Input,controlPopup,controlSurface,ring} from "./FormControls";
import {Icon} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {months,weekdays,parseDay,parseTime,dateInput} from "./date-grid";

type Format={locale:"zh"|"en";touch:boolean};
function calendarStyle(p:Format){
 const zh=p.locale==="zh";
 return {
  firstDayOfWeek:1,yearRange:[1,10000] as [number,number],
  previousAccessibilityLabel:zh?"上个月":"Previous month",nextAccessibilityLabel:zh?"下个月":"Next month",
  headerStyle:{gap:4,paddingBottom:4},
  itemClass:"items-center justify-center rounded-md hover:bg-primary/10 focus-visible:bg-primary/20 selected:bg-primary/15 disabled:opacity-50 data-outside:text-muted-foreground data-today:text-primary",
  itemStyle:{minHeight:p.touch?48:36,color:theme().text,fontSize:14,paddingHorizontal:2},
  renderItem:(item:CalendarEntry)=>{
   switch(item.kind){
    case "previous":case "next":return <Icon name={item.kind==="previous"?"reeflat-chevron-left":"reeflat-chevron-right"} size={16}/>;
    case "weekday":return <Text style={{fontSize:12,color:theme()["text-secondary"]}}>{zh?"日一二三四五六"[item.value]:weekdays[(item.value+6)%7].slice(0,3)}</Text>;
    case "monthToggle":case "month":return zh?item.value+"月":months[item.value-1].slice(0,3);
    case "yearToggle":return zh?item.year+"年":String(item.year);
    default:return String(item.value);
   }
  }
 };
}
export function DateNavigator(p:Format&{day:number;select:(day:number)=>void;overview?:boolean}){
 const open=signal(false);
 const month=()=>Math.floor(p.day/100)%100;
 const year=()=>Math.floor(p.day/10000);
 const title=()=>p.locale==="zh"?year()+"年"+month()+"月":months[month()-1]+" "+year();
 return <Popover open={open()} onOpenChange={event=>open.set(event.open)} align="start" offset={4} margin={8}
  popupStyle={{...controlPopup(),width:Math.min(p.touch?350:288,Math.max(1,windowSize().width-16))}}
  trigger={<View role="button" focusable accessibilityLabel={title()} focusVisibleStyle={ring()} class="flex-row items-center" style={{gap:4,minHeight:p.touch?48:36,paddingHorizontal:6}}>
   <Text style={{color:theme().text,fontSize:p.overview?18:14,fontWeight:600}}>{title()}</Text><Icon name="reeflat-chevron-down" size={14} color={theme()["text-muted"]}/>
  </View>}>
  <Scroll smoothWheel style={{flexShrink:1}}>
   <Calendar {...calendarStyle(p)} value={dateInput(p.day)} disabledMatcher={{before:"0001-01-01",after:"9999-12-31"}}
    onChange={({value})=>{const day=typeof value==="string"&&parseDay(value);if(day){open.set(false);p.select(day);}}}/>
  </Scroll>
 </Popover>;
}
type Limits={min?:string;max?:string;allowEmpty?:boolean};
export const validMonth=(value:string)=>/^[1-9]\d{3}-(0[1-9]|1[0-2])$/.test(value)&&value<"9999-12";
export function allowedDate(value:string,limits:Limits){
 return value===""?!!limits.allowEmpty:parseDay(value)!==null&&(!limits.min||value>=limits.min)&&(!limits.max||value<=limits.max);
}
type InputProps=Format&Limits&{soft?:boolean;value:string;label:string;change:(value:string)=>void;disabled?:boolean;validity?:(ok:boolean)=>void};
export function pickerValue(value:string,monthly:boolean,limits:Limits){
 if(monthly)return validMonth(value)?value+"-01":null;
 return value&&allowedDate(value,limits)?value:null;
}
function DateField(p:InputProps,monthly:boolean){
 const accepts=(value:string)=>monthly?validMonth(value):allowedDate(value,p);
 const raw=signal(untracked(()=>p.value)),focused=signal(false);
 const narrow=()=>p.allowEmpty;
 let compositionStart:string|undefined;
 effect(()=>{const value=p.value;if(compositionStart===undefined&&value!==untracked(raw))raw.set(value);});
 function edit(text:string){
  raw.set(text);
  if(compositionStart!==undefined)return;
  const valid=accepts(text);
  p.validity?.(valid);
  if(valid)p.change(text);
 }
 return <View class="flex-row items-center" style={{...controlSurface(p.soft),minWidth:monthly?108:narrow()?110:132,minHeight:p.touch?48:36,
  borderColor:!accepts(raw())?theme().danger:focused()&&!p.disabled?theme()["input-focus-border"]:p.soft?theme()["border-soft"]:theme().border,
  backgroundColor:p.disabled?theme()["input-disabled-bg"]:p.soft&&!focused()?theme()["surface-soft"]:theme()["input-bg"]}}>
  <Input variant="joined" invalid={!accepts(raw())} accessibilityLabel={p.label} value={raw()} disabled={p.disabled}
   onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)} onChange={event=>edit(event.value)}
   onCompositionChange={event=>{
    if(event.composing){compositionStart??=raw();return;}
    const start=compositionStart;
    compositionStart=undefined;
    if(start!==undefined&&start!==raw())edit(raw());
   }}
   style={{flex:1,minWidth:0,minHeight:p.touch?48:36,fontSize:narrow()?12.13:14,paddingLeft:narrow()?4:7,color:p.disabled?theme()["text-muted"]:theme().text}}/>
  <DatePicker {...calendarStyle(p)} accessibilityLabel={p.label} disabled={p.disabled} value={pickerValue(raw(),monthly,p)}
   dateFormat={monthly?"%Y-%m":"%Y-%m-%d"} disabledMatcher={monthly?{before:"1000-01-01",after:"9999-11-30"}:{before:p.min||"0001-01-01",after:p.max||"9999-12-31"}}
   popupStyle={controlPopup()} calendarStyle={{width:p.touch?"100%":272}} offset={4} focusVisibleStyle={ring()}
   trigger={<View class="items-center justify-center" style={{width:p.touch?44:narrow()?28:36,minHeight:p.touch?48:36}}>
    <Icon name="reeflat-calendar" size={16} color={theme()["text-secondary"]}/>
   </View>} onChange={({value})=>{if(typeof value==="string")edit(monthly?value.slice(0,7):value);}}/>
 </View>;
}
export function MonthInput(p:InputProps){return DateField(p,true);}
export function DateInput(p:InputProps){return DateField(p,false);}
export function TimeInput(p:InputProps){
 const time=()=>parseTime(p.value)!==null?p.value:null;
 return <TimeField accessibilityLabel={p.label} value={time()} disabled={p.disabled} class="flex-row items-center"
  style={[controlSurface(),{minHeight:p.touch?48:36,paddingHorizontal:6},!time()&&{borderColor:theme().danger}]}
  focusWithinStyle={{borderColor:theme()["input-focus-border"]}} segmentClass="focus:bg-primary/15"
  segmentStyle={{fontSize:14,color:theme().text,borderRadius:4,minWidth:p.touch?44:36,minHeight:p.touch?44:30,textAlign:"center",justifyContent:"center"}}
  separatorStyle={{color:theme()["text-secondary"]}} onChange={({value})=>{if(parseTime(value)!==null){p.validity?.(true);p.change(value);}}}/>;
}
