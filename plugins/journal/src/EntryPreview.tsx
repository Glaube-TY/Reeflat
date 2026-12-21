import {Text,View,signal,type ViewRef} from "nsh";
import type {JSX} from "nsh/jsx-runtime";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {Button,ring} from "../../../apps/ui/ShellControls";
import {blend,months,weekdays} from "../../../apps/ui/date-grid";
import {AttachmentIcon,entryPreview,JournalImage} from "./Attachments";
import {calendarDate,dateInput,timeLabel} from "./dates.js";
import {dominantMood,MoodDot,moodColor,moodLabel,moodSequence,tint} from "./MoodPicker";
import type {Entry,Mood} from "./client";
import type {JournalContext} from "./Composer";
export const secondary=()=>({fontSize:12,color:theme()["text-muted"]});
export function calendarLabel(day:number,zh:boolean){
 const year=Math.floor(day/10000),month=Math.floor(day/100)%100,date=day%100,week=(calendarDate(day).getDay()+6)%7;
 const weekday=zh?"周"+"一二三四五六日"[week]:weekdays[week].slice(0,3);
 const title=zh?month+"月"+date+"日":months[month-1]+" "+date;
 return {title,weekday,period:(year===new Date().getFullYear()?"":year+(zh?"年":" "))+(zh?month+"月":months[month-1].slice(0,3))+" "+weekday};
}
type EntryProps={ctx:JournalContext;entry:Entry;showDate?:boolean;group?:Mood|null;open:(entry:Entry)=>void;restore?:()=>void;pending?:boolean;disabled?:boolean};
export function EntryCard(p:EntryProps){
 const {entry,ctx}=p,{t}=ctx,preview=entryPreview(entry.body);
 const contents=()=> <View class={p.group!==undefined?"flex-row":""} style={{gap:8,flex:1,paddingHorizontal:p.group===undefined||ctx.narrow?8:16,paddingVertical:p.group===undefined?14:12,minHeight:ctx.touch?44:0}}>
  <View style={{width:p.group!==undefined?46:undefined,flexDirection:p.group!==undefined?"column":"row",gap:p.group!==undefined?4:12}}>
   {p.showDate&&<Text style={secondary()}>{dateInput(entry.day)}</Text>}<Text style={secondary()}>{timeLabel(entry.minutes)}</Text>
   {entry.mood&&entry.mood!==p.group&&<View class="flex-row items-center" style={{gap:4}}><MoodDot mood={entry.mood}/><Text style={secondary()}>{moodLabel(entry.mood!,t)}</Text></View>}
  </View>
  <View style={{flex:p.group!==undefined?1:undefined,gap:8}}>
   {!!preview.text&&<Text style={{color:theme().text,fontSize:14,lineHeight:24,numberOfLines:6,textOverflow:"ellipsis"}}>{preview.text}</Text>}
   {!!preview.images.length&&!p.restore&&<View class="flex-row" style={{gap:8,flexWrap:"wrap"}}>{preview.images.map(([id,label])=><JournalImage thumb client={ctx.client} id={id} label={label}/>)}</View>}
   {!!preview.attachments&&<View class="flex-row items-center" style={{gap:4}}><AttachmentIcon size={14}/><Text style={secondary()}>{String(preview.attachments)}</Text></View>}
  </View>
 </View>;
 return p.restore?<View class="flex-row items-center">{contents()}<Button height={ctx.touch?44:32} width={ctx.touch?78:undefined} color={theme()["text-secondary"]} variant="text" disabled={p.disabled} label={t(p.pending?"journal.checkRestore":"journal.restore")} press={p.restore}/></View>:
  <View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={preview.text||t("journal.journalEntry")} onPress={()=>p.open(entry)} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}>{contents()}</View>;
}
export function DayCard(p:{ctx:JournalContext;day:number;today:number;items:Entry[];all:Entry[];first?:boolean;last?:boolean;timeline?:boolean;jot?:()=>JSX.Element;jotMood?:Mood|null;
 open:(entry:Entry)=>void;write?:()=>void;bind?:(node:ViewRef)=>void}){
 const {ctx,day}=p,{t}=ctx,expanded=signal(false),today=day===p.today;
 const mood=()=>p.jotMood??dominantMood(p.all),sequence=()=>moodSequence(p.all),size=ctx.touch?44:28;
 const label=()=>calendarLabel(day,ctx.locale==="zh"),clipped=()=>p.timeline&&p.items.length>3;
 return <View ref={node=>p.bind?.(node)} class="flex-row" style={{marginBottom:p.timeline&&!p.last?22:0,gap:ctx.narrow?4:0}}>
  {p.timeline&&<>
   {!ctx.narrow&&<View style={{width:74,paddingTop:6,gap:4}}>
    <Text style={{fontSize:20,fontWeight:600,color:theme().text}}>{String(day%100).padStart(2,"0")}</Text>
    <Text style={secondary()}>{label().period}</Text>{today&&<Text style={{fontSize:12,color:theme().accent}}>{t("journal.today2")}</Text>}
   </View>}
   <View class="items-center" style={{width:ctx.narrow?16:22}}>
    {!p.first&&<View style={{width:1,height:22,backgroundColor:theme().border}}/>}
    {!p.last&&<View class="absolute" style={{width:1,top:22,bottom:-22,backgroundColor:theme().border}}/>}
    <View class="absolute items-center justify-center" style={{width:16,height:16,borderRadius:8,top:14,backgroundColor:theme().canvas}}>
     <View style={{width:today?10:9,height:today?10:9,borderRadius:5,borderWidth:today?2.5:0,borderColor:mood()?moodColor(mood()):theme().accent,backgroundColor:today?theme().canvas:moodColor(mood())}}/>
    </View>
   </View>
  </>}
  <View style={{flex:1,borderWidth:1,borderRadius:10,borderColor:theme()["border-soft"],backgroundColor:theme().surface,overflow:"hidden"}}>
   <View class="flex-row items-center" style={{gap:8,paddingVertical:8,paddingHorizontal:ctx.narrow?8:16,backgroundColor:tint(mood()),flexWrap:"wrap"}}>
    {p.timeline&&ctx.narrow&&<Text style={{fontSize:13,fontWeight:600,color:theme().text}}>{label().title+" "+label().weekday}</Text>}
    {p.timeline&&ctx.narrow&&today&&<Text style={{fontSize:13,color:theme().accent}}>{t("journal.today2")}</Text>}
    {mood()&&<View class="flex-row items-center" style={{gap:4,paddingHorizontal:8,height:24,borderRadius:12,backgroundColor:blend(moodColor(mood()),theme().surface,.11)}}>
     <MoodDot mood={mood()}/><Text style={{fontSize:12,color:blend(moodColor(mood()),theme().text,.74)}}>{moodLabel(mood()!,t)}</Text></View>}
    {sequence().length>1&&<Text style={secondary()}>{sequence().map(value=>moodLabel(value,t)).join(" → ")}</Text>}
    <View style={{flex:1}}/>
    {!!p.items.length&&<Text style={secondary()}>{t(p.items.length===1?"journal.entryCountOne":"journal.entryCountMany",[p.items.length])}</Text>}
    {p.write&&<Button variant="text" color={theme()["text-muted"]} fontSize={13} height={size} width={ctx.touch?48:36} label={t("journal.addPastEntry")} press={()=>p.write?.()}/>}
   </View>
   {p.jot?.()}
   {(clipped()&&!expanded()?p.items.slice(0,3):p.items).map(entry=><View style={{borderTopWidth:1,borderColor:theme()["border-soft"]}}><EntryCard ctx={ctx} entry={entry} group={mood()} open={p.open}/></View>)}
   {clipped()&&<View class="flex-row" style={{borderTopWidth:1,borderColor:theme()["border-soft"],paddingHorizontal:ctx.narrow?8:16,paddingVertical:4}}><Button color={theme()["text-muted"]} variant="text" height={size} fontSize={13} label={expanded()?t("journal.collapseDay"):t("journal.expandDay",[p.items.length-3])} press={()=>expanded.set(!expanded())}/></View>}
  </View>
 </View>;
}
