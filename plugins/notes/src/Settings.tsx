import {View,Text,signal,windowSize,type ViewRef} from "nsh";
import {translate} from "../i18n/messages.mts";
import {allocate} from "../../../apps/ui/workbench";
import {SettingSwitch} from "../../../apps/ui/SettingsControls";
import {Button,shellTitlebar} from "../../../apps/ui/ShellControls";
import {presentLayer} from "../../../apps/ui/LayerHost";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import type {NotesClient,NotesSettings,NotesSettingsSnapshot} from "./client";

export async function noteSettings(trigger:ViewRef,api:NotesClient,locale:"zh"|"en",saved:(value:NotesSettingsSnapshot)=>void){
 const t=(name:string)=>translate(locale,"notes."+name),bounds=await trigger.measure();
 if(!bounds)return;
 const draft=signal<NotesSettings>(),busy=signal(false),failed=signal(false),checked=signal<NotesSettingsSnapshot>();
 let base:NotesSettingsSnapshot|undefined,pending:NotesSettingsSnapshot|undefined;
 function accept(value:NotesSettingsSnapshot){
  saved(value);base=value;pending=undefined;draft.set(value.values);failed.set(false);checked.set(undefined);
 }
 async function check(){
  if(busy())return;
  busy.set(true);
  try{
   const result=await api.readSettings();
   if(!pending||result.requestId===pending.requestId&&result.revision===pending.revision+1&&result.values.auto_reveal===pending.values.auto_reveal&&result.values.show_tag_counts===pending.values.show_tag_counts)accept(result);
   else checked.set(result);
  }catch{failed.set(true);}finally{busy.set(false);}
 }
 async function change(key:keyof NotesSettings,enabled:boolean){
  if(!base||busy()||failed())return;
  busy.set(true);
  const values={...base.values,[key]:enabled};
  let requestId:string;
  try{requestId=await allocate();}catch{busy.set(false);failed.set(true);return;}
  pending={...base,values,requestId};draft.set(values);
  try{accept(await api.writeSettings(requestId,base.revision,values));}
  catch{failed.set(true);}finally{busy.set(false);}
 }
 void check();
 presentLayer({key:"note-settings",kind:"modal",placement:"center",titlebar:shellTitlebar(),
  beforeClose:()=>!busy()&&!pending,returnFocus:()=>trigger.focus(),content:()=><View role="dialog" accessibilityLabel={t("noteSettings")} style={{width:Math.min(480,windowSize().width-32),padding:16,backgroundColor:theme()["dialog-bg"],borderRadius:10}}>
   {draft()?([["auto_reveal","automaticallyRevealTheCurrentNote"],["show_tag_counts","showNoteCountsBesideTags"]] as const).map(([key,label])=>
    <View class="flex-row items-center" style={{minHeight:46,borderTopWidth:key==="auto_reveal"?0:1,borderColor:theme().border}}><Text style={{flex:1,color:theme().text,fontSize:14}}>{t(label)}</Text><SettingSwitch checked={draft()![key]} disabled={busy()||failed()} title={t(label)} change={enabled=>change(key,enabled)}/></View>
   ):<Text style={{color:theme().text}}>{t("loadingSettings")}</Text>}
   {failed()&&<><Text role="alert" style={{color:theme().danger}}>{t("saveUnconfirmedYourInputIsKept")}</Text><Button label={t("checkState")} disabled={busy()} press={check}/></>}
   {checked()&&<Button label={t("useSavedSettings")} press={()=>accept(checked()!)}/>}
  </View>});
}
