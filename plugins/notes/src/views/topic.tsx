import {View,Text,signal,type ViewRef} from "nsh";
import {Input} from "nsh/base";
import {translate} from "../../i18n/messages.mts";
import {Icon,ring,shellTitlebar} from "../../../../apps/ui/ShellControls";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {layers,presentLayer} from "../../../../apps/ui/LayerHost";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {DatedNotes} from "./recent";

export function TopicNotes(p:ViewProps){return DatedNotes(p,"topic");}
export type Filters={folder:string;keyword:string;tag:string};
export function cleanFilters({folder="",keyword="",tag=""}:Partial<Filters>={}){
 return {folder:folder.trim().replaceAll("\\","/").replace(/\/$/,""),keyword:keyword.trim(),tag:tag.trim().replace(/^#/,"").trim()};
}
export function TopicFilters(p:{locale:"zh"|"en";settings:()=>Filters;disabled:boolean;bind:(open:()=>void)=>void;save:(value:Filters)=>Promise<boolean>}){
 const t=(key:string)=>translate(p.locale,"notes."+key);
 const fields=[["folder","folderIncludingSubfolders","projectsResearch",507],["tag","tag","example",64],["keyword","titleKeyword","weeklyReport",160]] as const;
 const summary=()=>{const {folder,keyword,tag}=p.settings();return [folder,tag&&"#"+tag,keyword].filter(Boolean).join(" · ")||t("filters");};
 let trigger:ViewRef,firstField:ViewRef;
 async function open(){
  const bounds=await trigger.measure();if(!bounds||p.disabled)return;
  const input=signal(cleanFilters(p.settings())),failed=signal(false);
  let dirty=false,composing=false,flight:Promise<boolean>|undefined;
  async function save():Promise<boolean>{
   if(composing)return false;
   if(flight)await flight;
   if(!dirty)return true;
   const draft=input();
   flight=p.save(cleanFilters(draft));
   const ok=await flight;
   flight=undefined;
   if(input()===draft){dirty=!ok;failed.set(!ok);}
   return ok&&!dirty;
  }
  presentLayer({key:"note-filters",kind:"popover",placement:"anchor",titlebar:shellTitlebar(),anchor:{...bounds.pagePosition,...bounds.bounds.size},initialFocus:()=>firstField?.focus(),returnFocus:()=>trigger.focus(),beforeClose:save,
   content:()=><View style={{width:320,padding:12,gap:12,borderRadius:10,borderWidth:1,borderColor:theme().border,backgroundColor:theme().surface}}>
    {fields.map(([key,caption,hint,limit])=><View style={{gap:4}}>
     <Text style={{color:theme().text,fontSize:14}}>{t(caption)}</Text>
     <Input ref={node=>{if(key==="folder")firstField=node;}} accessibilityLabel={t(caption)} value={input()[key]} maxLength={limit} placeholder={t(hint)} onChange={event=>{dirty=true;failed.set(false);input.set({...input(),[key]:event.value});}}
      onCompositionChange={event=>{composing=event.composing;layers.composition(composing);}} onBlur={()=>void save()} onSubmit={()=>void save()}
      focusStyle={{borderColor:theme().accent}} style={{height:36,paddingHorizontal:10,color:theme().text,backgroundColor:theme()["input-bg"],placeholderColor:theme()["text-secondary"],borderColor:theme()["input-border"],borderWidth:1,borderRadius:6}}/>
    </View>)}
    {failed()&&<Text role="alert" style={{color:theme().danger}}>{t("filtersWereNotSavedCheckTheValues")}</Text>}
   </View>});
 }
 p.bind(()=>void open());
 return <View class="flex-row items-center" role="button" focusable focusVisibleStyle={ring()} ref={node=>trigger=node} accessibilityLabel={t("filters")} disabled={p.disabled} onPress={()=>void open()} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}} style={{alignSelf:"flex-start",maxWidth:"100%",height:36,gap:8,marginBottom:4,paddingHorizontal:8,borderRadius:6,borderWidth:1,borderColor:theme()["button-border"],backgroundColor:theme()["surface-soft"]}}>
  <Icon name="reeflat-filter" size={16}/><Text style={{color:theme().text,fontSize:14,flexShrink:1,numberOfLines:1,textOverflow:"ellipsis"}}>{summary()}</Text>
 </View>;
}
