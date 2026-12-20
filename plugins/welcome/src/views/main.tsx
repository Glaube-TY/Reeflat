import {View} from "nsh";
import {Button} from "../../../../apps/ui/ShellControls";
import {feedback} from "../../../../apps/ui/Notifications";
import zh from "../../i18n/zh.json";
import en from "../../i18n/en.json";

export function Welcome(props:{locale:"zh"|"en";components:()=>void}){
 const labels=()=>props.locale==="zh"?zh:en;
 const unavailable=()=>feedback.show(labels()["welcome.unavailable"],{tone:"error",key:"welcome-action"});
 return <View class="flex-row" style={{padding:16,gap:8,flexWrap:"wrap",justifyContent:"flex-start"}}>
  <Button label={labels()["welcome.notes"]} press={unavailable}/>
  <Button label={labels()["welcome.tasks"]} press={unavailable}/>
  <Button label={labels()["welcome.components"]} press={props.components}/>
 </View>;
}
