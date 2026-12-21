import {Text,View} from "nsh";
import {MonthGrid} from "../../../apps/ui/DateControls";
import {dayLabel,monthStart} from "../../../apps/ui/date-grid";
import {ring} from "../../../apps/ui/ShellControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import type {Entry} from "./client";
import type {JournalContext} from "./Composer";
import {dominantMood,MoodDot} from "./MoodPicker";
import {entryPreview} from "./Attachments";

export function JournalCalendar(p:{ctx:JournalContext;overview?:boolean;today:number;day:number;rows:Map<number,Entry[]>;select:(day:number)=>void;change:(month:number)=>void;
 open:(entry:Entry)=>void;add?:(day:number)=>void;empty?:(day:number)=>boolean}){
 const {ctx}=p,{t}=ctx;
 function marks(day:number){
  const entries=p.rows.get(day);
  if(!entries?.length)return null;
  if(!p.overview)return <MoodDot mood={dominantMood(entries)} size={5}/>;
  return [...new Set(entries.map(entry=>entry.mood))].slice(0,3).map(mood=><MoodDot mood={mood} size={4}/>);
 }
 function previews(day:number){
  const entries=p.rows.get(day);
  if(!entries)return null;
  return <View style={{gap:4,marginTop:4}}>
   {entries.slice(0,2).map(entry=>{
    const preview=entryPreview(entry.body);
    const label=preview.text.split("\n",1)[0]||t(preview.images.length||preview.attachments?"journal.attachment":"journal.journalEntry");
    return <View class="flex-row items-center" style={{gap:4,minHeight:ctx.touch?44:20,paddingHorizontal:4}} focusable focusVisibleStyle={ring()} role="button" accessibilityLabel={label} onPress={()=>p.open(entry)}>
     <MoodDot mood={entry.mood} size={6}/><Text style={{color:day===p.today?theme().accent:theme().text,numberOfLines:1,textOverflow:"ellipsis",flex:1,fontSize:12}}>{label}</Text>
    </View>;
   })}
   {entries.length>2&&<Text style={{paddingLeft:4,color:day===p.today?theme().accent:theme()["text-muted"],fontSize:12}}>{"+"+(entries.length-2)}</Text>}
  </View>;
 }
 return <MonthGrid month={monthStart(p.day)} day={p.day} today={p.today} overview={p.overview} narrow={ctx.narrow} select={p.select} change={p.change}
  locale={ctx.locale} touch={ctx.touch} marks={marks} previews={previews} empty={p.empty} add={p.add} writeLabel={day=>t("journal.writeOnDate",[dayLabel(day,ctx.locale)])}/>;
}
