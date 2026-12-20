import {View} from "nsh";
import {Button} from "../../../../apps/ui/ShellControls";
import {feedback} from "../../../../apps/ui/Notifications";
import zh from "../../i18n/zh.json";
import en from "../../i18n/en.json";

export function Welcome(props:{locale:"zh"|"en";components:()=>void;create?:(moduleKey:"notes"|"tasks")=>Promise<void>}){
 const labels=()=>props.locale==="zh"?zh:en;
 const unavailable=()=>feedback.show(labels()["welcome.unavailable"],{tone:"error",key:"welcome-action"});
 let opening=false;
 async function create(key:"notes"|"tasks"){
  if(opening)return;
  if(!props.create){unavailable();return;}
  opening=true;
  try{await props.create(key);}catch{unavailable();}finally{opening=false;}
 }
 return <View class="flex-row" style={{padding:16,gap:8,flexWrap:"wrap",justifyContent:"flex-start"}}>
  <Button label={labels()["welcome.notes"]} press={()=>create("notes")}/>
  <Button label={labels()["welcome.tasks"]} press={()=>create("tasks")}/>
  <Button label={labels()["welcome.components"]} press={props.components}/>
 </View>;
}
