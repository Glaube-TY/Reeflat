import {View,signal,cleanup,type ViewRef} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {feedback} from "./Notifications";
import {Button} from "./ShellControls";
import {Group,Row,SettingSwitch,Label,message,type Page,type SettingsScope} from "./SettingsControls";
import {PluginAPI} from "./ExtensionSettings";
import {assistant} from "./assistant";
import {AgentInput,agentDialog,controlHeight,agentTouch} from "./AgentControls";
import {ProviderManager} from "./ProviderManager";
import {ModelPicker,selectAvailableModel} from "../../plugins/assistant/src/ModelPicker";
import type {Memory,Model,Settings} from "../../plugins/assistant/src/types";

type MemoryPage={items:Memory[];total:number;nextCursor?:string};
const memoryPage=(cursor="")=>assistant.request<MemoryPage>("memory.list",{window:true,cursor});
function MemoryEditor(scope:SettingsScope,initial:MemoryPage,reload:()=>Promise<void>,trigger:ViewRef){
 const t=message(scope),busy=signal(false);
 const drafts=new Map<string,string>(),errors=signal<Record<string,string>>({});
 const empty:Memory={id:"",revision:0,text:"",enabled:true};
 const page=signal(initial),trail=signal<string[]>([""]);
 async function navigate(path:string[]){
  if(busy()||drafts.size)return;
  busy.set(true);
  try{page.set(await memoryPage(path.at(-1)));trail.set(path);}
  catch{feedback.show(t("settings.cannotReadAssistantSettings"),{duration:2200});}
  finally{busy.set(false);}
 }
 let first:ViewRef,focused:ViewRef|undefined;
 function row(value:Memory,index:number){
  const {id}=value;
  const text=signal(drafts.get(id)??value.text),abbreviated=signal(!!value.hasOriginal&&!drafts.has(id));
  const locked=()=>!!value.summaryOnly||abbreviated();
  async function expand(){
   if(busy())return;
   busy.set(true);
   try{
    const original=await assistant.request<Memory>("memory.list",{id,revision:value.revision,sharedState:value.sharedState});
    if(original.id!==id||original.revision!==value.revision||original.summaryOnly)throw Error("conflict");
    value=original;text.set(original.text);abbreviated.set(false);
   }catch{errors.set({...errors(),[id]:t("settings.cannotReadAssistantSettings")});}
   finally{busy.set(false);}
  }
  const label=t(id?"settings.preference":"settings.newPreference");
  function edit(next:string){
   text.set(next);
   if(next===value.text)drafts.delete(id);else drafts.set(id,next);
   errors.set({...errors(),[id]:""});
  }
  async function save(enabled=value.enabled,shared=!!value.shared,remove=false){
   if(busy()||!remove&&(!text().trim()||errors()[id]||!drafts.has(id)&&enabled===value.enabled&&shared===!!value.shared))return;
   busy.set(true);
   try{
    if(remove)await assistant.request("memory.delete",{id,revision:value.revision,sharedState:value.sharedState});
    else await assistant.request("memory.save",{id,revision:value.revision,sharedState:value.sharedState,text:text(),enabled,shared});
    drafts.delete(id);
    errors.set({...errors(),[id]:""});
    if(!id){text.set("");trail.set([""]);}
    const current=trail();
    const path=remove&&page().items.length===1&&current.length>1?current.slice(0,-1):current;
    page.set(await memoryPage(path.at(-1)));trail.set(path);
   }catch{errors.set({...errors(),[id]:t(remove?"settings.couldNotRemovePreference":"settings.preferenceUnconfirmedCheckTheCurrentState")});}
   finally{await reload();busy.set(false);}
  }
  let input:ViewRef;
  return <View onFocusOut={()=>{focused=undefined;void save();}} style={{gap:4}}>
   <View class="flex-row items-center" style={{gap:4}}>
    <View style={{flex:1}}><AgentInput scope={scope} inline label={label} placeholder={t("settings.enterAPreference")} readonly={locked()} value={text()} set={edit} disabled={busy()} bind={node=>{input=node;if(!index)first=node;}} focus={()=>focused=input} submit={()=>save()}/></View>
    {!!id&&<SettingSwitch touch={agentTouch(scope)} title={t("settings.enablePreference")} checked={value.enabled} disabled={busy()||locked()} change={enabled=>save(enabled)}/>}
    {!!id&&<Button variant="icon" icon="reeflat-delete" height={controlHeight(scope)} width={controlHeight(scope)} label={t("settings.removePreference")} disabled={busy()} press={()=>save(value.enabled,!!value.shared,true)}/>}
   </View>
   {!!id&&<View class="flex-row items-center justify-between" style={{minHeight:44,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
    <Label text={t("settings.syncAcrossDevices")}/><SettingSwitch touch={agentTouch(scope)} title={t("settings.syncAcrossDevices")} checked={!!value.shared} disabled={busy()||locked()} change={shared=>save(value.enabled,shared)}/>
   </View>}
   {abbreviated()&&<Button variant="text" label={t("settings.preferenceExpand")} disabled={busy()} press={expand}/>}
   {(value.hasOriginal||value.summaryOnly||new TextEncoder().encode(text()).length>1024)&&<Label text={t(value.summaryOnly?"settings.preferenceSummaryOnly":"settings.preferenceLong")}/>}
   {!!errors()[id]&&<Label danger text={errors()[id]}/>}
  </View>;
 }
 agentDialog("assistant-memory",t("settings.managePreferences"),440,()=> <>
  {(trail().length>1||!!page().nextCursor)&&<View class="flex-row justify-between">
   <Button variant="text" label={t("settings.previousPreferences")} disabled={busy()||trail().length<=1} press={()=>navigate(trail().slice(0,-1))}/>
   <Button variant="text" label={t("settings.nextPreferences")} disabled={busy()||!page().nextCursor} press={()=>navigate([...trail(),page().nextCursor!])}/>
  </View>}
  {[...page().items,empty].map(row)}
 </>,()=>{
  focused?.blur();
  if(!busy()&&!drafts.size)return true;
  feedback.show(t("workbench.resolveUnsavedPanelInputFirst"),{duration:2200});
  return false;
 },trigger,()=>first?.focus());
}

export function AgentSettings(props:Page){
 const scope=props.scope,t=message(scope);
 const settings=signal<Settings|undefined>(undefined),models=signal<Model[]>([]),memories=signal<MemoryPage>({items:[],total:0}),error=signal(""),busy=signal(false);
 let providers:ViewRef,preferences:ViewRef,generation=0;
 cleanup(()=>generation++);
 async function reload(){
  const current=++generation;
  try{
   const [configuration,profiles,rows]=await Promise.all([assistant.request<Settings>("settings.read"),assistant.request<Model[]>("models.list"),memoryPage()]);
   if(generation!==current)return;
   const prior=settings();
   const changed=prior&&(prior.context!==configuration.context||prior.state!==configuration.state||models().length!==profiles.length||profiles.some((model,index)=>model.id!==models()[index]?.id||model.revision!==models()[index]?.revision));
   settings.set(configuration);models.set(profiles);memories.set(rows);error.set("");
   if(changed)assistant.configurationChanged();
  }catch{if(current===generation)error.set(t("settings.cannotReadAssistantSettings"));}
 }
 void reload();
 async function change(patch:object){
  const current=settings();
  if(!current||busy())return;
  generation++;busy.set(true);scope.writing.add("agent");
  try{
   settings.set(await assistant.request<Settings>("settings.write",{context:current.context,state:current.state,...patch}));
   error.set("");assistant.configurationChanged();assistant.changed();
  }catch{await reload();error.set(t("settings.changeUnconfirmedCurrentSettingsHaveBeenReadAgain"));}
  finally{busy.set(false);scope.writing.delete("agent");}
 }
 const chosen=()=>selectAvailableModel(models(),settings()?.selection,settings()?.modelId?{providerId:settings()!.modelId,modelId:""}:undefined);
 return <>
  <Group title={t("settings.modelsAndConnection")}>
   <Row agent first title={t("settings.enableAiAssistant")}><SettingSwitch touch={agentTouch(scope)} title={t("settings.enableAiAssistant")} disabled={busy()||!settings()} checked={!!settings()?.enabled} change={enabled=>change({enabled})}/></Row>
   <Row agent title={t("settings.defaultModel")}><ModelPicker scope={scope} label={t("settings.defaultModel")} providers={models()} selection={chosen()} disabled={busy()||!chosen()} onChange={selection=>change({selection})}/></Row>
   <Row agent title={t("settings.modelProviders")}><Button bind={node=>providers=node} height={controlHeight(scope)} variant="text" label={t(models().length?"settings.manageProviders":"settings.configureProvider")} size={14} trailingIcon="reeflat-chevron-right" press={()=>ProviderManager(scope,models,reload,providers)}/></Row>
   <PluginAPI scope={scope} summary/>
  </Group>
  <Group title={t("settings.assistantPreferencesAndMemory")}>
   <Row agent first title={t("settings.preferencesSaved",memories().total)}><Button bind={node=>preferences=node} height={controlHeight(scope)} variant="text" label={t("settings.managePreferences")} size={14} trailingIcon="reeflat-chevron-right" press={()=>MemoryEditor(scope,memories(),reload,preferences)}/></Row>
  </Group>
  {!!error()&&<Label danger text={error()}/>}
 </>;
}
