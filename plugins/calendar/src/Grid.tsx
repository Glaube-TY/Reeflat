import {View,Scroll,Text,cleanup,signal,computed,effect,type ScrollRef,type ViewRef} from "nsh";
import {ViewOwner} from "../../../apps/ui/view-host";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {controlColors} from "../../../apps/ui/control-colors";
import {ring} from "../../../apps/ui/ShellControls";
import {blend,dayLabel,dayNumber,dateInput,monthStart,monthWeeks,months,weekdays} from "../../../apps/ui/date-grid";
import {dayKey,addDays} from "./dates.js";
import {dateValue,entryText,hour,initialTimelineOffset,slots,type Period,type RecordItem} from "./calendar";

type Grid={width:number;height:number;touch:boolean;locale:"zh"|"en";span:Period;days:Map<string,RecordItem[]>;counts:Map<string,number>;more:Set<string>;show:(day:Date,node:ViewRef)=>void};
const muted=()=>theme()["text-muted"];
function surface(color:string,ratio:number){
 return blend(color,theme().surface,ratio);
}
const border=()=>surface(theme()["border-soft"],.7);
const small=12.13;
const weekday=(index:number,zh:boolean)=>zh?"周"+"一二三四五六日"[index]:weekdays[index].slice(0,3);
const tint=(current:boolean,index:number)=>current?surface(theme()["accent-soft"],.42):index>=5?blend(theme().canvas,theme().surface,.78):theme().surface;
function NumberBadge(p:{value:number;today:boolean;size:number;large?:boolean;suffix?:boolean}){
 return <View class="items-center justify-center" style={{width:p.suffix?Math.max(p.size,p.value<10?26:34):p.size,height:p.size,borderRadius:p.size/2,backgroundColor:p.today?controlColors(theme()).primary.background:"transparent"}}>
  <Text style={{color:p.today?controlColors(theme()).primary.color:theme().text,fontSize:p.large?16.38:small,fontWeight:p.large||p.today?600:400}}>{p.value}{p.suffix?"日":""}</Text>
 </View>;
}
function Card(p:{item:RecordItem;source:boolean;height:number}){
 return <View class="flex-row items-center" style={{height:p.height,overflow:"hidden",borderRadius:6,borderWidth:1,borderColor:blend(theme().accent,theme().surface,.22),paddingHorizontal:6,gap:4,backgroundColor:surface(theme()["accent-soft"],.78)}}>
  <View style={{width:6,height:6,borderRadius:3,backgroundColor:theme().accent}}/>
  <Text style={{numberOfLines:1,textOverflow:"ellipsis",flex:1,fontSize:small,fontWeight:500,color:blend(theme().accent,theme().text,.32)}}>{p.item.title}</Text>
  {p.source&&<Text style={{numberOfLines:1,textOverflow:"ellipsis",maxWidth:"38%",fontSize:small,color:muted()}}>{[p.item.sourceName,p.item.start.length===10?"":entryText(p.item)].filter(Boolean).join(" · ")}</Text>}
 </View>;
}
const indexes=(size:number)=>Array.from({length:size},(_,index)=>index);
function segments(lists:RecordItem[][]){
 const lanes:RecordItem[][]=lists.map(()=>[]);
 const bars:{index:number;line:number;item:RecordItem;span:number}[]=[];
 lists.forEach((items,index)=>{
  for(const item of items){
   if(lanes[index].includes(item))continue;
   const line=lanes[index][0]?1:0;
   if(lanes[index][line])break;
   let span=1;
   lanes[index][line]=item;
   while(index+span<lists.length&&lists[index+span].includes(item)){
    lanes[index+span][line]=item;
    span++;
   }
   bars.push({index,line,item,span});
  }
 });
 return bars;
}
function Month(p:{grid:Grid;month:number;width:number;mini:boolean;multi:boolean}){
 const g=p.grid,today=dayNumber(new Date()),weeks=computed(()=>monthWeeks(p.month,p.multi));
 const size=()=>p.width/7;
 const extra=computed(()=>weeks().map(days=>{
  if(p.mini)return 0;
  return Math.max(0,...days.map(day=>{
   if(!day)return 0;
   const key=dateInput(day),count=g.counts.get(key)??0,visible=Math.min(2,g.days.get(key)?.length??0);
   return count||g.more.has(key)?visible*23+(count>visible||g.more.has(key)?19:0)+10:0;
  }));
 }));
 const miniHeight=()=>p.multi?(g.touch?46:42):Math.max(44,Math.floor(p.width/8.7));
 const monthHeight=()=>p.mini?undefined:g.height;
 function week(days:(number|null)[],index:number){
  const cells=days.map(day=>day&&monthStart(day)===p.month?day:null);
  const lists=cells.map(day=>day?g.days.get(dateInput(day))??[]:[]);
  const bars=p.mini?[]:segments(lists);
  return <View class="flex-row" style={{minHeight:p.mini?miniHeight():(g.touch?44:40)+extra()[index],flexGrow:p.mini?0:1}}>
   {cells.map((day,i)=>{
    let node:ViewRef;
    const key=day?dateInput(day):"",count=g.counts.get(key)??0,visible=Math.min(2,lists[i].length),more=g.more.has(key);
    return <View role={day?"button":undefined} focusable={!!day} focusVisibleStyle={ring()} ref={value=>node=value}
     accessibilityLabel={day?[dayLabel(day,g.locale),...lists[i].map(row=>row.title)].join(" · "):undefined}
     onPress={()=>{if(day)g.show(dateValue(key),node);}}
     style={{width:size(),borderBottomWidth:1,borderRightWidth:1,borderColor:border(),alignItems:"flex-end",backgroundColor:day?tint(day===today,i):theme().surface,overflow:"hidden"}}>
      {!!day&&<View style={{marginTop:day===today?4:0,marginRight:day===today?4:2}}><NumberBadge suffix={g.locale==="zh"} value={day%100} today={day===today} size={p.mini?22:26}/></View>}
      {p.mini&&(count>0||more)&&<Text style={{alignSelf:"center",fontSize:small,color:theme()["text-secondary"]}}>{String(count)+(more?"+":"")}</Text>}
      {!p.mini&&(count>visible||more)&&<Text style={{marginTop:visible*23+1,marginLeft:5,alignSelf:"flex-start",fontSize:small,color:theme().text}}>{(count>visible?"+"+(count-visible):"")+(more?"…":"")}</Text>}
    </View>;
   })}
   {bars.map(bar=><View style={{pointerEvents:"none",position:"absolute",top:(cells[bar.index]===today?37:29)+bar.line*23,left:size()*bar.index+2,width:size()*bar.span-4}}>
    <Card item={bar.item} height={19} source={g.width>1440}/>
   </View>)}
  </View>;
 }
 return <View style={{width:p.width,minHeight:monthHeight()}}>
  {p.mini&&<Text style={{fontSize:14,fontWeight:600,textAlign:"center",lineHeight:40,color:theme().text}}>{g.locale==="zh"?"一 二 三 四 五 六 七 八 九 十 十一 十二".split(" ")[Math.floor(p.month/100)%100-1]+"月":months[Math.floor(p.month/100)%100-1]}</Text>}
  <View class="flex-row">{indexes(7).map(i=><View class="items-center justify-center" style={{width:size(),height:p.mini&&p.multi?20:26,borderBottomWidth:1,borderRightWidth:1,borderColor:border()}}>
   <Text style={{fontSize:small,fontWeight:600,color:theme().text}}>{weekday(i,g.locale==="zh")}</Text>
  </View>)}</View>
  {weeks().map(week)}
 </View>;
}
export function MonthView(p:Grid&{year:boolean}){
 const columns=()=>p.year?Math.min(3,Math.max(1,Math.floor(p.width/(p.touch?340:290)))):1;
 const width=()=>Math.max(p.touch?308:224,p.width/columns()-(columns()>1?30:0));
 let scroll:ScrollRef;
 effect(()=>{
  const date=p.span.start,count=columns(),today=new Date(),size=width();
  const offset=p.year&&date.getFullYear()===today.getFullYear()?today.getMonth():0;
  const top=count>1?Math.floor(offset/count)*(74+6*(p.touch?46:42)):
   indexes(offset).reduce((total,i)=>total+66+monthWeeks(dayNumber(date)+i*100).length*Math.max(44,Math.floor(size/8.7)),0);
  requestAnimationFrame(()=>scroll?.scrollTo({y:top,animated:false}));
 });
 return <Scroll smoothWheel ref={node=>scroll=node} style={{flex:1}}><View class="flex-row" style={{flexWrap:"wrap"}}>
  {indexes(p.year?12:1).map(index=><View style={{paddingHorizontal:columns()>1?15:0,paddingBottom:columns()>1?14:0}}>
   <Month grid={p} month={dayNumber(p.span.start)+index*100} width={width()} mini={p.year} multi={columns()>1}/>
  </View>)}
 </View></Scroll>;
}
export function Timeline(p:Grid&{week:boolean}){
 const now=signal(new Date()),owner=ViewOwner();
 effect(()=>{
  if(owner&&!owner.foreground())return;
  now.set(new Date());
  const timer=setInterval(()=>now.set(new Date()),60000);
  cleanup(()=>clearInterval(timer));
 });
 const axis=52,minimum=p.touch?56:46;
 const days=computed(()=>indexes(p.week?7:1).map(index=>{
  const date=addDays(p.span.start,index),items=p.days.get(dayKey(date))??[];
  const missing=(p.counts.get(dayKey(date))??0)-items.length;
  const suffix=missing>0?" +"+missing:p.more.has(dayKey(date))?" …":"";
  return {date,suffix,all:items.filter(item=>item.start.length===10),blocks:slots(items,date,p.touch)};
 }));
 const lines=()=>Math.min(2,Math.max(...days().map(day=>day.all.length)));
 const width=()=>Math.max((p.width-axis)/days().length,p.week?58:0,...days().map(day=>Math.max(1,...day.blocks.map(block=>block.count))*minimum+6));
 const full=()=>axis+width()*days().length;
 const showSource=()=>!p.week||p.width>1440;
 const headingHeight=58,headingBorder=1,allDayBorder=3;
 const allDayHeight=()=>Math.max(p.touch?44:0,lines()*21+16);
 const viewport=p.height-headingHeight-headingBorder-(lines()?allDayHeight()+allDayBorder:0);
 const initialOffset=initialTimelineOffset(viewport);
 let horizontal:ScrollRef,vertical:ScrollRef,x=0,y=owner?.offset(initialOffset)??initialOffset;
 function reveal(index:number,top?:number){
  const left=axis+width()*index;
  if(left<x||left+width()>x+p.width)horizontal?.scrollTo({x:Math.max(0,left-axis),animated:false});
  if(top!==undefined&&(top<y||top+minimum>y+viewport))vertical?.scrollTo({y:Math.max(0,top-60),animated:false});
 }
 function column(day:ReturnType<typeof days>[number],index:number,part:"heading"|"all"|"backdrop"|"time"){
  const date=day.date,weekdayIndex=(date.getDay()+6)%7,current=()=>dayKey(date)===dayKey(now());
  const label=()=>dayLabel(dayNumber(date),p.locale);
  let origin:ViewRef;
  const style=()=>({width:width(),borderRightWidth:1,borderColor:border(),backgroundColor:tint(current(),weekdayIndex)});
  if(part==="heading")return <View ref={node=>origin=node} focusable role="button" accessibilityLabel={label()} focusVisibleStyle={ring()} onFocus={()=>reveal(index)} onPress={()=>p.show(date,origin)}
   class="items-center justify-center" style={{...style(),height:headingHeight,gap:4,backgroundColor:theme().surface}}>
   <Text style={{color:muted(),fontSize:small,fontWeight:600,numberOfLines:1,textOverflow:"ellipsis"}}>{weekday(weekdayIndex,p.locale==="zh")+day.suffix}</Text>
   <NumberBadge size={28} large value={date.getDate()} today={current()}/>
  </View>;
  if(part==="all")return <View ref={node=>origin=node} focusable role="button" accessibilityLabel={[label(),...day.all.map(item=>item.title)].join(" · ")}
   focusVisibleStyle={ring()} onFocus={()=>reveal(index)} onPress={()=>p.show(date,origin)} style={{...style(),minHeight:allDayHeight(),paddingTop:day.all.length>2?44:0}}>

   {day.all.length>2&&<Text style={{color:theme().text,fontSize:small}}>+{day.all.length-2}</Text>}
  </View>;
  if(part==="backdrop")return <View style={{width:width(),height:24*hour,backgroundColor:tint(current(),weekdayIndex)}}/>;
  return <View ref={node=>origin=node} focusable={false} onPress={()=>p.show(date,origin)} style={{width:width(),height:24*hour,borderRightWidth:1,borderColor:border()}}>
   {day.blocks.map(block=>{
    let trigger:ViewRef;
    const slot=()=>(width()-6)/block.count;
    return <View ref={node=>trigger=node} focusable role="button" accessibilityLabel={[dayLabel(dayNumber(date),p.locale),block.item.sourceName,entryText(block.item),block.item.title].join(" · ")}
     focusVisibleStyle={ring()} onFocus={()=>reveal(index,block.top)} onPress={()=>p.show(date,trigger)}
     style={{position:"absolute",left:2+slot()*block.column,top:block.top,width:slot(),height:block.height}}>
     <Card item={block.item} height={block.height} source={showSource()}/>
    </View>;
   })}
   {current()&&<View style={{position:"absolute",pointerEvents:"none",top:(now().getHours()+now().getMinutes()/60)*hour,left:0,right:0,height:1,backgroundColor:theme().accent}}>
    <View style={{marginTop:-4,borderRadius:4,width:8,height:8,backgroundColor:theme().accent}}/>
   </View>}
  </View>;
 }
 return <Scroll smoothWheel horizontal ref={node=>horizontal=node} onScroll={event=>x=event.offset.x} style={{flex:1}}>
  <View style={{width:full(),height:p.height}}>
   <View class="flex-row" style={{borderBottomWidth:headingBorder,borderColor:border()}}><View style={{width:axis}}/>{days().map((day,i)=>column(day,i,"heading"))}</View>
   {lines()>0&&<View class="flex-row" style={{borderBottomWidth:allDayBorder,borderColor:border()}}>
    <View class="justify-center items-center" style={{width:axis}}><Text style={{color:theme().text,fontSize:small}}>{p.locale==="zh"?"全天":"all-day"}</Text></View>
    {days().map((day,i)=>column(day,i,"all"))}
    {segments(days().map(day=>day.all)).map(bar=><View style={{position:"absolute",pointerEvents:"none",left:axis+width()*bar.index+4,width:width()*bar.span-8,top:bar.line*22+4}}>
     <Card item={bar.item} height={19} source={showSource()}/>
    </View>)}
   </View>}
   <Scroll smoothWheel ref={node=>vertical=node} contentOffset={{y}} onScroll={event=>{y=event.offset.y;owner?.scrolled(y);}} style={{flex:1}}>
    <View class="flex-row" style={{width:full()}}>
     <View style={{width:axis}}>{indexes(24).map(i=><Text style={{fontSize:small,color:muted(),height:hour,paddingLeft:12,borderTopWidth:1,borderColor:border()}}>{String(i).padStart(2,"0")}:00</Text>)}</View>
     <View style={{position:"absolute",pointerEvents:"none",left:axis,top:0,right:0}}>
      <View class="flex-row">{days().map((day,i)=>column(day,i,"backdrop"))}</View>
      <View style={{position:"absolute",left:0,top:0,right:0}}>
       {indexes(48).map(row=><View style={{height:hour/2,borderTopWidth:1,borderColor:row%2?blend(border(),theme().surface,.54):border()}}/>)}
      </View>
     </View>
     {days().map((day,i)=>column(day,i,"time"))}
    </View>
   </Scroll>
  </View>
 </Scroll>;
}
