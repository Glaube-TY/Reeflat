import {Text,View} from "nsh";
import {Button as NativeButton} from "nsh/base";
import {DateNavigator} from "../../../apps/ui/DateControls";
import {blend,dayLabel,monthStart,monthWeeks,moveMonth,weekdays} from "../../../apps/ui/date-grid";
import {Button,Icon,ring} from "../../../apps/ui/ShellControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import type {Entry,Mood,DayCounts} from "./client";
import type {JournalContext} from "./Composer";
import {dominantMood,MoodDot} from "./MoodPicker";
import {entryPreview} from "./Attachments";

export function JournalCalendar(p:{ctx:JournalContext;overview?:boolean;today:number;day:number;rows:Map<number,Entry[]>;select:(day:number)=>void;change:(month:number)=>void;
 counts:Map<number,DayCounts[1]>;mood?:Mood|null;open:(entry:Entry)=>void;add?:(day:number)=>void;empty?:(day:number)=>boolean}){
 const {ctx}=p,{t}=ctx;
 function marks(day:number){
  const entries=p.rows.get(day);
  const counts=p.counts.get(day)?.filter(([mood])=>!p.mood||mood===p.mood);
  if(!counts?.length)return null;
  const winner=dominantMood(entries??[]);
  const ranked=counts.filter(([mood])=>!!mood).sort(([a,n],[b,m])=>m-n||Number(b===winner)-Number(a===winner));
  if(!p.overview)return <MoodDot mood={ranked[0]?.[0]??null} size={5}/>;
  return (ranked.length?ranked:counts).slice(0,3).map(([mood])=><MoodDot mood={mood} size={4}/>);
 }
 function previews(day:number){
  const entries=p.rows.get(day);
  if(!entries)return null;
  const total=p.counts.get(day)?.reduce((sum,[mood,n])=>sum+(!p.mood||p.mood===mood?n:0),0)??entries.length;
  return <View style={{gap:4,marginTop:4}}>
   {entries.slice(0,2).map(entry=>{
    const preview=entryPreview(entry.body);
    const label=preview.text.split("\n",1)[0]||t(preview.images.length||preview.attachments?"journal.attachment":"journal.journalEntry");
    return <NativeButton class="flex-row items-center" style={{gap:4,minHeight:ctx.touch?44:20,paddingHorizontal:4}} focusVisibleStyle={ring()} accessibilityLabel={label} onPress={()=>p.open(entry)}>
     <MoodDot mood={entry.mood} size={6}/><Text style={{color:day===p.today?theme().accent:theme().text,numberOfLines:1,textOverflow:"ellipsis",flex:1,fontSize:12}}>{label}</Text>
    </NativeButton>;
   })}
   {total>2&&<Text style={{paddingLeft:4,color:day===p.today?theme().accent:theme()["text-muted"],fontSize:12}}>{"+"+(total-2)}</Text>}
  </View>;
 }
 const wide=()=>p.overview&&!ctx.narrow;
 const month=()=>monthStart(p.day);
 const hit=()=>ctx.touch?48:36;
 function cell(day:number|null,column:number){
  const size=ctx.touch?44:wide()?28:36;
  const today=()=>day===p.today,selected=()=>day===p.day;
  return <View class="group" style={{flex:1,minWidth:0,padding:wide()?6:0,alignItems:wide()?"stretch":"center",borderRightWidth:wide()?1:0,borderBottomWidth:wide()?1:0,
   borderColor:theme()["border-soft"],backgroundColor:wide()&&column>=5?blend(theme().canvas,theme().surface,.65):theme().canvas}}>
   {day!==null&&monthStart(day)===month()&&<>
    <NativeButton accessibilityLabel={dayLabel(day,ctx.locale)} selected={selected()} focusVisibleStyle={ring()} onPress={()=>p.select(day)} class="items-center justify-center"
     style={{width:size,minHeight:size,borderRadius:size/2,borderWidth:today()?1:0,borderColor:theme().accent,backgroundColor:selected()?theme()["accent-soft"]:"transparent"}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}>
     <Text style={{fontSize:14,fontWeight:selected()?600:400,color:selected()||today()?theme().accent:theme().text}}>{String(day%100)}</Text>
     {!wide()&&<View class="absolute flex-row" style={{bottom:3,gap:2}}>{marks(day)}</View>}
    </NativeButton>
    {wide()&&previews(day)}
    {wide()&&p.add&&p.empty?.(day)&&<NativeButton accessibilityLabel={t("journal.writeOnDate",[dayLabel(day,ctx.locale)])} focusVisibleStyle={ring()} onPress={()=>p.add?.(day)}
     class="absolute items-center justify-center" style={{right:4,top:4,width:size,minHeight:size}}>
     <Icon name="reeflat-add" size={16} color={theme()["text-secondary"]}/>
    </NativeButton>}
   </>}
  </View>;
 }
 return <View>
  <View class="flex-row items-center" style={{marginBottom:ctx.narrow?0:wide()?14:8}}>
   <DateNavigator day={p.day} locale={ctx.locale} touch={ctx.touch} overview={p.overview} select={p.select}/>
   <View style={{flex:1}}/>
   {[-1,1].map(step=><Button variant="icon" icon={step===-1?"reeflat-chevron-left":"reeflat-chevron-right"} height={hit()} width={hit()}
    label={step===-1?(ctx.locale==="zh"?"上个月":"Previous month"):(ctx.locale==="zh"?"下个月":"Next month")} disabled={!moveMonth(month(),step)}
    press={()=>{const next=moveMonth(month(),step);if(next)p.change(monthStart(next));}}/>)}
  </View>
  <View class="flex-row" style={{borderLeftWidth:wide()?1:0,borderColor:theme()["border-soft"]}}>
   {weekdays.map((name,i)=><View class="items-center justify-center" style={{flex:1,paddingVertical:ctx.narrow?3:6,borderWidth:wide()?1:0,borderLeftWidth:0,borderColor:theme()["border-soft"]}}>
    <Text style={{color:theme()["text-muted"],fontSize:12}}>{ctx.locale==="zh"?"周"+"一二三四五六日"[i]:name.slice(0,3)}</Text>
   </View>)}
  </View>
  {monthWeeks(month()).map(row=><View class="flex-row" style={{borderLeftWidth:wide()?1:0,borderColor:theme()["border-soft"]}}>{row.map(cell)}</View>)}
 </View>;
}
