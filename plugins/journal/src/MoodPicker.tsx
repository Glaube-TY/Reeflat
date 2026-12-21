import {Text,View} from "nsh";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {ring} from "../../../apps/ui/ShellControls";
import {blend} from "../../../apps/ui/date-grid";
import {moods, type Entry, type Mood, type Translate} from './client';

export const moodOptions = Object.keys(moods) as Mood[];

export const latestEntryFirst = (left: Entry, right: Entry) => right.minutes - left.minutes || right.entryId.localeCompare(left.entryId);

export function dominantMood(entries: readonly Entry[]) {
 const counts = new Map<Mood, number>();
 for (const {mood} of entries) if (mood) counts.set(mood, (counts.get(mood) ?? 0) + 1);
 let winner: Entry | undefined;
 let highest = 0;
 for (const entry of entries) {
  if (!entry.mood) continue;
  const count = counts.get(entry.mood)!;
  if (!winner || count > highest || count === highest && latestEntryFirst(entry, winner) < 0) {
   winner = entry;
   highest = count;
  }
 }
 return winner?.mood ?? null;
}

export function moodSequence(entries: readonly Entry[]) {
 const chronological = [...entries].sort((left, right) => latestEntryFirst(right, left)).flatMap(entry => entry.mood ? [entry.mood] : []);
 return chronological.filter((mood, index) => mood !== chronological[index - 1]);
}

export const moodLabel = (mood: Mood, t: Translate) => t(moods[mood]);


const dayColors={good:"#b97a1f",calm:"#317a6b",neutral:"#737780",low:"#4b6594",tired:"#7c6278"};
const nightColors={good:"#d99b38",calm:"#4ba896",neutral:"#9398a3",low:"#7894c8",tired:"#a689a2"};
export function moodColor(mood:Mood|null){
 return mood?(parseInt(theme().surface.slice(1,3),16)<128?nightColors:dayColors)[mood]:theme()["text-muted"];
}
export const tint=(mood:Mood|null)=>!mood||mood==="neutral"?"transparent":blend(moodColor(mood),theme().surface,.04);
export function MoodDot(p:{mood:Mood|null;size?:number}){
 return <View style={{width:p.size??8,height:p.size??8,borderRadius:5,backgroundColor:moodColor(p.mood)}}/>;
}
export function MoodButton(p:{value:Mood|null;label:string;count?:number;active:boolean;touch:boolean;disabled?:boolean;menu?:boolean;change:()=>void}){
 const color=()=>p.value?moodColor(p.value):theme().accent;
 return <View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={p.label} accessibilityState={{selected:p.active}} disabled={p.disabled} onPress={p.change}
  class="flex-row items-center" style={{width:p.menu?"100%":undefined,height:p.touch?44:p.menu?36:28,paddingHorizontal:p.menu?10:p.touch?6:8,gap:4,borderRadius:p.menu?6:16,backgroundColor:p.active?p.menu?theme()["accent-soft"]:blend(color(),theme().surface,.11):"transparent"}}
  hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}>
  {p.value&&<MoodDot mood={p.value}/>}<Text style={{fontSize:p.menu?14:13,color:p.active?p.menu?theme().accent:blend(color(),theme().text,.74):theme()["text-secondary"]}}>{p.label}</Text>
  {!!p.count&&<Text style={{fontWeight:500,fontSize:13,color:theme()["text-secondary"]}}>{p.count}</Text>}
 </View>;
}
export function MoodPicker(p:{value:Mood|null;t:Translate;touch:boolean;filter?:boolean;disabled?:boolean;change:(value:Mood|null)=>void}){
 return <View style={{flexDirection:p.filter?"column":"row",flexWrap:p.filter?"nowrap":"wrap",gap:p.filter?4:2}}>
  {p.filter&&<MoodButton menu value={null} label={p.t("journal.allMoods")} active={!p.value} touch={p.touch} change={()=>p.change(null)}/>}
  {moodOptions.map(mood=><MoodButton value={mood} label={moodLabel(mood,p.t)} active={p.value===mood} touch={p.touch} menu={p.filter} disabled={p.disabled} change={()=>p.change(p.value===mood?null:mood)}/>)}
 </View>;
}
