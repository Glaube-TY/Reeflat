import {View,Text,signal} from "nsh";
import {Button,ring} from "../../../apps/ui/ShellControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {type Translate} from './client';

const prompts = [
 "journal.whatMadeYouPauseToday",
 "journal.whatSmallThingDidYouDoToday",
 "journal.whatDidYouLearnToday",
 "journal.whichConversationWouldYouKeep",
 "journal.whatSurprisedYouToday",
 "journal.whatHelpedYouUnwindToday",
 "journal.whatWouldYouMakeTimeForTomorrow",
] as const;


export function Templates(p:{t:Translate;touch:boolean;expanded?:boolean;insert:(text:string)=>void}){
 const {t}=p,question=signal(Math.floor(Math.random()*prompts.length));
 function options(){
 const prompt=t(prompts[question()]);
 const options = [
  [t("journal.freeWriting"), ''],
  [t("journal.threeSmallThings"), t("journal.threeSmallThingsToday") + '\n1. \n2. \n3. \n'],
  [t("journal.dailyReview"), t("journal.whatWentWellWhatCouldImproveTomorrowS")],
  [t("journal.oneQuestion"), '> ' + prompt + '\n\n'],
 ];

 return options.map(([label,text])=><View role="button" accessibilityLabel={label} focusable focusVisibleStyle={ring()} onPress={()=>p.insert(text)} class="items-center justify-center" style={{height:p.touch?44:32,minWidth:p.touch?44:32}}>
  <View class="justify-center" style={{height:p.touch?36:28,paddingHorizontal:9,borderRadius:18,backgroundColor:theme()["surface-soft"]}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}>
   <Text style={{fontSize:13,color:theme()["text-secondary"]}}>{label}</Text>
  </View>
 </View>);
 }
 return <View style={{gap:8,paddingTop:p.expanded?0:8}}>
  {p.expanded&&<View class="flex-row items-center"><Text style={{flex:1,color:theme().text}}>{t(prompts[question()])}</Text>
   <Button label={t("journal.nextQuestion")} variant="text" height={p.touch?44:32} press={()=>question.set((question()+1)%prompts.length)}/></View>}
  <View class="flex-row" style={{gap:4,flexWrap:"wrap"}}>{options()}</View>
 </View>;
}
