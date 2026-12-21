import {View,Text,Scroll,signal,untracked,effect,windowSize,keyboardFrame,type ViewRef} from "nsh";
import {Input} from "nsh/base";
import type {JSX} from "nsh/jsx-runtime";
import {Button,Icon,ring,shellTitlebar} from "./ShellControls";
import {layers,presentLayer} from "./LayerHost";
import {appearanceTokens as theme} from "./native-appearance";
import {dayLabel,dayNumber,monthStart,monthWeeks,months,moveMonth,weekdays,parseDay,parseTime,dateInput,timeLabel,blend} from "./date-grid";

type Format={locale:"zh"|"en";touch:boolean};
type Grid=Format&{allowed?:(day:number)=>boolean;month:number;day:number;today:number;overview?:boolean;narrow?:boolean;select:(day:number)=>void;change:(month:number)=>void;
 marks?:(day:number)=>JSX.Element;previews?:(day:number)=>JSX.Element;add?:(day:number)=>void;empty?:(day:number)=>boolean;writeLabel?:(day:number)=>string};
export async function anchored(origin:ViewRef,key:string,width:number|"anchor",render:(close:()=>void)=>JSX.Element,anchor=origin){
 const measured=await anchor.measure();
 if(!measured)return;
 const close=()=>{if(layers.top()?.key===key)void layers.dismiss("programmatic");};
 presentLayer({key,kind:"popover",keyboard:true,titlebar:shellTitlebar(),placement:"anchor",anchor:{...measured.pagePosition,...measured.bounds.size},returnFocus:()=>origin.focus(),
 content:()=><View role="dialog" style={{backgroundColor:theme()["dialog-bg"],borderWidth:1,borderColor:theme().border,borderRadius:10,width:Math.min(width==="anchor"?measured.bounds.size.width:width,windowSize().width-16),maxHeight:Math.max(96,windowSize().height-keyboardFrame().height-shellTitlebar()-32)}}>
  <Scroll style={{flexShrink:1}}><View style={{padding:key==="month-jump"?8:10,gap:key==="month-jump"?2:4}}>{render(close)}</View></Scroll>
 </View>});
}
function MonthJump(p:Pick<Grid,"month"|"locale"|"touch"|"change"|"allowed">,close:()=>void){
 const year=signal(String(Math.floor(p.month/10000))),valid=()=>/^\d{1,4}$/.test(year())&&+year()>0;
 const zh=p.locale==="zh",height=p.touch?44:36,focused=signal(false);
 return <>
  <View class="flex-row items-center" style={{gap:8,paddingHorizontal:4}}>
   <Text style={{fontSize:14,color:theme()["text-secondary"]}}>{zh?"年份":"Year"}</Text>
   <Input ref={node=>requestAnimationFrame(()=>node?.focus())} onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)} accessibilityLabel={zh?"年份":"Year"} value={year()} onChange={e=>year.set(e.value)} onCompositionChange={e=>layers.composition(e.composing)}
   style={{width:96,color:theme().text,fontSize:14,height,borderWidth:1,borderColor:!valid()?theme().danger:focused()?theme().accent:theme().border,borderRadius:6,paddingHorizontal:10}}/>
  </View>
  {[0,1,2,3].map(row=><View class="flex-row" style={{gap:4}}>
   {[1,2,3].map(col=>{const month=row*3+col,day=()=>+year()*10000+month*100+1,enabled=()=>valid()&&p.allowed?.(day())!==false;return <View style={{flex:1}}>
    <Button label={zh?month+"月":months[month-1].slice(0,3)} height={height} variant="ghost" disabled={!enabled()} selected={+year()*100+month===Math.floor(p.month/100)}
     press={()=>{if(enabled()){p.change(day());close();}}}/>
   </View>;})}
  </View>)}
 </>;
}
function DayCell(p:{grid:Grid;day:number|null;weekend:boolean}){
 const g=p.grid,day=p.day,wide=!!g.overview&&!g.narrow,inside=day!==null&&monthStart(day)===monthStart(g.month);
 const size=g.touch?44:wide?28:36,hover=signal(false),focus=signal(false);
 const disabled=()=>day!==null&&g.allowed?.(day)===false;
 const selected=()=>inside&&day===g.day,today=()=>inside&&day===g.today;
 return <View onMouseEnter={()=>hover.set(true)} onMouseLeave={()=>hover.set(false)}
  style={{flex:1,minHeight:wide?84:size,padding:wide?6:0,alignItems:wide?"stretch":"center",borderRightWidth:wide?1:0,borderBottomWidth:wide?1:0,borderColor:theme()["border-soft"],backgroundColor:!wide?"transparent":inside&&p.weekend?blend(theme().canvas,theme().surface,.65):theme().canvas}}>
  {inside&&day!==null&&<>
   <View role="button" focusable disabled={disabled()} accessibilityLabel={dayLabel(day,g.locale)} accessibilityState={{selected:selected()}} focusVisibleStyle={ring()} onFocus={()=>focus.set(true)} onBlur={()=>focus.set(false)}
    onPress={()=>g.select(day)} class="items-center justify-center" style={{width:size,height:size,borderRadius:size/2,borderWidth:today()||wide&&(selected()||!g.touch&&hover())?1:0,borderColor:theme().accent,backgroundColor:selected()||wide&&today()?theme()["accent-soft"]:"transparent"}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}>
    <Text style={{fontSize:14,fontWeight:selected()?600:400,color:disabled()?theme()["button-disabled-text"]:selected()||today()?theme().accent:theme().text}}>{String(day%100)}</Text>
    {!wide&&<View class="absolute flex-row" style={{bottom:3,gap:2}}>{g.marks?.(day)}</View>}
   </View>
   {wide&&g.previews?.(day)}
   {wide&&g.add&&g.empty?.(day)&&<View class="absolute" style={{right:4,top:4,opacity:g.touch||hover()||focus()?1:0}}>
    <View focusable role="button" accessibilityLabel={g.writeLabel?.(day)} onFocus={()=>focus.set(true)} onBlur={()=>focus.set(false)} focusVisibleStyle={ring()} onPress={()=>g.add?.(day)} class="items-center justify-center" style={{width:size,height:size}}>
     <Icon name="reeflat-add" size={16} color={theme()["text-secondary"]}/>
    </View>
   </View>}
  </>}
 </View>;
}
export function MonthGrid(p:Grid){
 const zh=()=>p.locale==="zh",large=()=>p.overview&&!p.narrow,height=()=>p.touch?44:36;
 const title=()=>zh()?Math.floor(p.month/10000)+"年"+Math.floor(p.month/100)%100+"月":months[Math.floor(p.month/100)%100-1]+" "+Math.floor(p.month/10000);
 let origin:ViewRef;
 function weeks(month:number,wide:boolean){
  return monthWeeks(month,!p.overview).map(row=><View class="flex-row" style={{borderLeftWidth:wide?1:0,borderColor:theme()["border-soft"]}}>
   {row.map((day,i)=><DayCell grid={p} day={day} weekend={i>=5}/>)}
  </View>);
 }
 return <View>
  <View class="flex-row items-center" style={{marginBottom:p.narrow?0:large()?14:8}}>
   <View role="button" focusable ref={node=>origin=node} accessibilityLabel={zh()?"选择年月":"Choose month"} focusVisibleStyle={ring()} class="flex-row items-center" style={{gap:4,minHeight:height(),paddingHorizontal:6}} onPress={()=>void anchored(origin,"month-jump",264,close=>MonthJump(p,close))}>
    <Text style={{color:theme().text,fontSize:p.overview?18:14,fontWeight:600}}>{title()}</Text><Icon name="reeflat-chevron-down" size={14} color={theme()["text-muted"]}/>
   </View><View style={{flex:1}}/>
   {[-1,1].map(step=><Button variant="icon" icon={step===-1?"reeflat-chevron-left":"reeflat-chevron-right"} height={height()} width={height()}
    label={step===-1?(zh()?"上个月":"Previous month"):(zh()?"下个月":"Next month")} disabled={!moveMonth(p.month,step)}
    press={()=>{const target=moveMonth(p.month,step);if(target)p.change(monthStart(target));}}/>)}
  </View>
  <View class="flex-row" style={{borderLeftWidth:large()?1:0,borderColor:theme()["border-soft"]}}>
   {weekdays.map((name,i)=><View class="items-center justify-center" style={{flex:1,height:p.narrow?24:large()?36:32,borderWidth:large()?1:0,borderLeftWidth:0,borderColor:theme()["border-soft"]}}>
    <Text style={{color:theme()["text-muted"],fontSize:12}}>{zh()?"周"+"一二三四五六日"[i]:name.slice(0,3)}</Text>
   </View>)}
  </View>
  {weeks(monthStart(p.month),!!large())}
 </View>;
}
type Limits={min?:string;max?:string;allowEmpty?:boolean};
export const validMonth=(value:string)=>/^[1-9]\d{3}-(0[1-9]|1[0-2])$/.test(value)&&value<"9999-12";
export function allowedDate(value:string,limits:Limits){
 return value===""?!!limits.allowEmpty:parseDay(value)!==null&&(!limits.min||value>=limits.min)&&(!limits.max||value<=limits.max);
}
type InputProps=Format&Limits&{soft?:boolean;value:string;label:string;change:(value:string)=>void;disabled?:boolean;validity?:(ok:boolean)=>void};
function TemporalInput(p:InputProps,date:boolean,monthly=false){
 const accepts=(value:string)=>monthly?validMonth(value):date?allowedDate(value,p):parseTime(value)!==null;
 const raw=signal(untracked(()=>p.value)),height=()=>p.touch?44:36;
 const narrow=()=>p.allowEmpty,focused=signal(false);
 let composing=false,origin:ViewRef,group:ViewRef;
 effect(()=>{const value=p.value;if(!composing&&value!==untracked(raw))raw.set(value);});
 function edit(text:string){
  raw.set(text);
  if(composing)return;
  const valid=accepts(text);
  p.validity?.(valid);
  if(valid)p.change(text);
 }
 function open(){
  if(monthly){
   const label=(day:number)=>dateInput(day).slice(0,7);
   void anchored(origin,"month-jump",264,close=>MonthJump({locale:p.locale,touch:p.touch,
    month:parseDay(raw()+"-01")??dayNumber(new Date()),allowed:day=>validMonth(label(day)),change:day=>edit(label(day))},close),group);
   return;
  }
  void anchored(origin,date?"choose-day":"choose-time",date?(p.touch?334:284):228,close=>{
   const today=dayNumber(new Date()),month=signal(monthStart(parseDay(raw())??today));
   if(date)return <MonthGrid allowed={day=>accepts(dateInput(day))} month={month()} day={parseDay(raw())??today} today={today} locale={p.locale} touch={p.touch} select={day=>{edit(dateInput(day));close();}} change={month.set}/>;
   const minutes=parseTime(raw())??0,hour=signal(Math.floor(minutes/60)),rowHeight=height();
   return <View class="flex-row" style={{height:rowHeight*5+24,gap:8}}>
    {[24,60].map(limit=>{
     const index=limit===24?Math.floor(minutes/60):minutes%60;
     return <View style={{flex:1}}>
      <Text style={{height:24,textAlign:"center",fontSize:12,color:theme()["text-secondary"]}}>{limit===24?(p.locale==="zh"?"时":"Hour"):(p.locale==="zh"?"分":"Minute")}</Text>
      <Scroll ref={node=>requestAnimationFrame(()=>node?.scrollTo({y:Math.max(0,index-2)*rowHeight,animated:false}))} style={{flex:1}}>
     {Array.from({length:limit},(_,i)=><Button variant="ghost" height={height()} label={String(i).padStart(2,"0")} selected={limit===24?hour()===i:(parseTime(raw())??0)%60===i}
      press={()=>{if(limit===24)hour.set(i);else{edit(timeLabel(hour()*60+i));close();}}}/>)}
      </Scroll>
     </View>;
    })}
   </View>;
  },date?origin:group);
 }
 return <View ref={node=>group=node} class="flex-row items-center" style={{minWidth:monthly?108:narrow()?p.touch?114:110:date?132:92,height:height(),borderRadius:6,borderWidth:1,borderColor:!accepts(raw())?theme().danger:focused()&&!p.disabled?theme()["input-focus-border"]:p.soft?theme()["border-soft"]:theme().border,backgroundColor:p.disabled?theme()["input-disabled-bg"]:p.soft&&!focused()?theme()["surface-soft"]:theme()["input-bg"]}}>
  <Input accessibilityLabel={p.label} value={raw()} disabled={p.disabled} onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)} onChange={event=>edit(event.value)} onCompositionChange={event=>{composing=event.composing;layers.composition(composing);if(!composing)edit(raw());}} style={{flex:1,height:height(),fontSize:narrow()?12.13:14,paddingLeft:narrow()?4:7,color:p.disabled?theme()["text-muted"]:theme().text}}/>
  <View style={{opacity:p.disabled?Number(theme()["disabled-opacity"]):1}}><Button bind={node=>origin=node} variant="icon" icon={date?"reeflat-calendar":"reeflat-chevron-down"} label={p.label} disabled={p.disabled} press={open} width={narrow()&&!p.touch?28:height()} height={height()} disabledColor={theme()["text-muted"]}/></View>
 </View>;
}
export function MonthInput(p:InputProps){return TemporalInput(p,true,true);}
export function DateInput(p:InputProps){return TemporalInput(p,true);}
export function TimeInput(p:InputProps){return TemporalInput(p,false);}
