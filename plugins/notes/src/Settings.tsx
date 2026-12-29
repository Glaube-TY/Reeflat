import {View,Text,Scroll,signal,windowSize,effect,untracked,type ViewRef} from "nsh";
import {translate} from "../i18n/messages.mts";
import {allocate} from "../../../apps/ui/workbench";
import {Group,SettingSelect,Toggle,closeDialog} from "../../../apps/ui/SettingsControls";
import {Button,shellTitlebar} from "../../../apps/ui/ShellControls";
import {presentLayer} from "../../../apps/ui/LayerHost";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {noteDefaults,noteFields,noteTypography,preferenceChanges,type NotesSettings} from "./preferences";
import type {NotesClient,NotesSettingsSnapshot} from "./client";

export function notePreferences(api:NotesClient,version:()=>string|undefined){
 const values=signal(noteDefaults),changes=preferenceChanges(api,allocate,values.set);
 effect(()=>{if(version()!==undefined)untracked(()=>void changes.refresh().catch(()=>{}));});
 const parent=(explicit:string|null|undefined,current:string|null)=>explicit===undefined&&values().new_in_folder?current:explicit??null;
 return {changes,values,parent,typography:()=>noteTypography(values())};
}
export type NotePreferences=ReturnType<typeof notePreferences>;

export function noteSettings(trigger:ViewRef,prefs:NotePreferences,locale:"zh"|"en",touch:boolean){
 const t=(name:string)=>translate(locale,"notes."+name),zh=locale==="zh";
 const {changes,values}=prefs;
 const failed=signal(changes.blocked()),checking=signal(false),ready=signal(changes.ready()),checked=signal<NotesSettingsSnapshot>();
 async function check(){
  if(checking()||changes.busy())return;
  checking.set(true);checked.set(undefined);
  try{
   if(changes.blocked())checked.set(await changes.reconcile());
   else await changes.refresh();
   ready.set(changes.ready());failed.set(changes.blocked());
  }catch{failed.set(true);}finally{checking.set(false);}
 }
 const change=(key:keyof NotesSettings,value:number|boolean)=>changes.change(key,value).catch(()=>failed.set(true));
 const group=(title:string,...keys:(keyof NotesSettings)[])=> <Group title={title}>
  {keys.map((key,index)=>{
   const field=noteFields.find(item=>item.key===key)!,options=field.options;
   return options?<SettingSelect title={field.label[locale]} locale={locale} first={!index} disabled={failed()}
     options={options.map(item=>item.label[locale])} selected={options.findIndex(item=>item.value===values()[key])} change={i=>change(key,options[i].value)}/>:
    <Toggle title={field.label[locale]} first={!index} disabled={failed()} checked={values()[key]===true} change={enabled=>change(key,enabled)}/>;
  })}
 </Group>;
 let close:ViewRef;
 const width=()=>Math.max(0,Math.min(520,windowSize().width-24)),size=touch?48:32;
 void check();
 presentLayer({key:"note-settings",kind:"modal",placement:"center",titlebar:shellTitlebar(),
  beforeClose:()=>!changes.busy()&&!changes.blocked(),initialFocus:()=>close?.focus(),returnFocus:()=>requestAnimationFrame(()=>trigger.focus()),
  content:()=><View role="dialog" accessibilityLabel={t("noteSettings")} style={{width:width(),maxHeight:Math.max(0,windowSize().height-shellTitlebar()-40),backgroundColor:theme().canvas,borderRadius:parseFloat(theme()["dialog-radius"]),overflow:"hidden"}}>
   <View class="flex-row items-center" style={{paddingLeft:20,paddingRight:12,minHeight:54}}>
    <Text role="header" style={{flex:1,fontSize:16,fontWeight:600,color:theme().text}}>{t("noteSettings")}</Text>
    <Button bind={node=>close=node} variant="icon" icon="reeflat-close" label={zh?"关闭":"Close"} height={size} width={size} color={theme()["text-secondary"]} press={closeDialog}/>
   </View>
   <Scroll style={{flexShrink:1}}><View style={{width:width(),gap:16,paddingHorizontal:16,paddingBottom:16}}>
    {failed()&&<View class="flex-row items-center flex-wrap" style={{gap:8}}>
     <Text role="alert" style={{color:theme().danger}}>{changes.blocked()?t("saveUnconfirmedYourInputIsKept"):zh?"无法读取设置":"Could not load settings"}</Text>
     <Button label={t("checkState")} disabled={checking()} press={check}/>
     {!!checked()&&<Button label={t("useSavedSettings")} press={()=>{changes.accept(checked()!);failed.set(false);}}/>}
    </View>}
    {ready()?<>
     {group(zh?"目录与导航":"Navigation","auto_reveal","show_tag_counts")}
     {group(zh?"正文排版":"Typography","font_size","line_spacing","reading_width")}
     {group(zh?"编辑与统计":"Editing and statistics","show_char_count")}
     {group(zh?"新建":"New notes","new_in_folder")}
    </>:!failed()&&<Text style={{color:theme().text}}>{t("loadingSettings")}</Text>}
   </View></Scroll>
  </View>});
}
