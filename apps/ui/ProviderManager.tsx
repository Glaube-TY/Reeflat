import {View,Text,Scroll,signal,windowSize,type ViewRef} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {assistant} from "./assistant";
import {Button,Icon,confirmAction,ring} from "./ShellControls";
import {AgentInput,AgentSelect,agentDialog,controlHeight,agentTouch} from "./AgentControls";
import {Label,message,type SettingsScope} from "./SettingsControls";
import {effortLabel,effortLevels} from "../../plugins/assistant/src/EffortSlider";
import {ModelPicker,selectAvailableModel} from "../../plugins/assistant/src/ModelPicker";
import type {Model,ModelOption,ModelSelection,ProviderProxyMode} from "../../plugins/assistant/src/types";

const newProvider:Model={id:'',revision:0,name:'',baseUrl:'',modelId:'',timeoutSeconds:45,keyMask:''};
type ModelChoice=Pick<ModelOption,'id'|'name'|'efforts'|'effortsConfigured'|'contextWindowOverride'>&{selected:boolean};
const proxyModes={inherit:'settings.proxyInherit',auto:'settings.proxyAuto',direct:'settings.proxyDirect',manual:'settings.proxyManual'} as const;
const effortPresets=[[],['low','medium','high'],['none','low','medium','high','xhigh'],['none','low','medium','high','xhigh','max']];
const contextWindowSourceLabels={override:'settings.contextWindowSourceOverride',remote:'settings.contextWindowSourceRemote','built-in':'settings.contextWindowSourceBuiltIn',default:'settings.contextWindowSourceDefault'} as const;
const maximumContextWindow=16777216;


function temperatureText(value?:number){
 if(value===undefined)return "";
 const tenth=Math.round(value*10)/10;
 return String(Math.fround(tenth)===value?tenth:value);
}
export function requiresNewKey(saved:Model,draft:Model){
 return !!saved.keyMask&&saved.baseUrl!==draft.baseUrl.trim();
}
export function validWindow(value:string){
 return value===""||/^\d+$/.test(value)&&Number(value)>=1&&Number(value)<=maximumContextWindow;
}
function confirmed(provider:Model,choice:ModelChoice){
 const model=provider.models?.find(row=>row.id===choice.id);
 return choice.selected?!!model&&(!choice.effortsConfigured||!!model.effortsConfigured&&JSON.stringify(model.efforts??[])===JSON.stringify(choice.efforts??[]))&&(choice.contextWindowOverride===undefined||(model.contextWindowOverride??0)===choice.contextWindowOverride):!model;
}

function ProviderModelChoices(scope:SettingsScope,provider:()=>Model,busy:()=>boolean,change:(choice:ModelChoice)=>Promise<boolean>,trigger:ViewRef){
 const t=message(scope),zh=()=>scope.locale()==="zh";
 const catalog=signal<ModelOption[]|undefined>(undefined),failure=signal(""),query=signal(""),error=signal(""),manual=signal(false),manualId=signal("");
 const editing=signal(""),windowDraft=signal(""),invalid=signal(false);
 let search:ViewRef,windowField:ViewRef,flight:Promise<boolean>|undefined;
 async function refresh(){
  const {id,revision}=provider();
  failure.set("");catalog.set(undefined);
  try{catalog.set((await assistant.request<Model>("models.refresh",{id,revision})).models??[]);}
  catch(reason){failure.set(t((reason as {code?:string})?.code==="forbidden"?"settings.providerDeniedAccessCheckKeyPermissions":"settings.couldNotFetchModelsCheckTheEndpointAnd"));}
 }
 void refresh();
 const selected=(id:string)=>provider().models?.find(model=>model.id===id);
 const options=()=>{
  const terms=query().trim().toLowerCase().split(/\s+/),remote=catalog()??[],known=new Set(remote.map(row=>row.id));
  return [...(provider().models??[]).filter(row=>!known.has(row.id)),...remote].filter(row=>terms.every(term=>(row.id+" "+(row.name??"")).toLowerCase().includes(term)));
 };
 function choose(model:ModelOption,checked:boolean){
  if(flight||busy())return Promise.resolve(false);
  const {id,name,efforts,effortsConfigured,contextWindowOverride}=model;
  error.set("");
  flight=change({id,name,efforts,effortsConfigured,contextWindowOverride,selected:checked}).then(ok=>{
   if(!ok)error.set(t("settings.modelChoiceUnconfirmedTryAgain"));
   else if(!checked&&id===editing())editing.set("");
   return ok;
  }).finally(()=>flight=undefined);
  return flight;
 }
 async function commitWindow(){
  if(flight)return flight;
  const model=selected(editing());
  if(!model)return true;
  invalid.set(!validWindow(windowDraft()));
  if(invalid())return false;
  const next=Number(windowDraft());
  if(next===(model.contextWindowOverride??0))return true;
  return choose({...model,contextWindowOverride:next},true);
 }
 async function expand(model:ModelOption){
  if(!await commitWindow())return;
  windowDraft.set(String(model.contextWindowOverride||""));
  invalid.set(false);editing.set(editing()===model.id?"":model.id);
 }
 function editor(model:ModelOption){
  const remote=catalog()?.find(row=>row.id===model.id);
  const automatic=remote?.contextWindow??(model.contextWindowOverride?undefined:model.contextWindow);
  const source=(model.contextWindowOverride?model:remote??model).contextWindowSource??"default";
  const levels=model.efforts??[];
  const save=(next:string[])=>choose({...model,efforts:effortLevels.filter(level=>next.includes(level)),effortsConfigured:true},true);
  const h=()=>agentTouch(scope)?44:30;
  return <View style={{gap:4,padding:8,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
   <View class="flex-row items-center flex-wrap" style={{gap:4}}>
    <Label text={t("settings.modelContextWindow")}/>
    <View style={{width:184,flexShrink:1}}><AgentInput inline scope={scope} label={t("settings.modelContextWindow")} bind={node=>windowField=node} disabled={busy()} value={windowDraft()} placeholder={automatic?t("settings.modelContextWindowAutomatic",String(automatic).replace(/\B(?=(\d{3})+(?!\d))/g,",")):""} set={next=>{windowDraft.set(next);invalid.set(false);}} commit={commitWindow}/></View>
    <Label small text={t(contextWindowSourceLabels[source])}/>
   </View>
   {invalid()&&<Label danger text={t("settings.invalidModelContextWindow","16,777,216")}/>}
   <View role="group" accessibilityLabel={t("settings.enabledLevels")} class="flex-row flex-wrap" style={{gap:4}}>
    {effortLevels.map(level=><View role="button" accessibilityLabel={effortLabel(level,zh())} focusable focusVisibleStyle={ring()} disabled={busy()} class="items-center justify-center" style={{minWidth:h(),minHeight:h(),paddingHorizontal:8,borderRadius:6,backgroundColor:levels.includes(level)?theme()["accent-soft"]:"transparent"}} accessibilityState={{selected:levels.includes(level)}} onPress={()=>void save(levels.includes(level)?levels.filter(item=>item!==level):[...levels,level])}>
     <Label text={effortLabel(level,zh())} color={levels.includes(level)?theme().accent:theme()["text-secondary"]}/>
    </View>)}
   </View>
   <View role="group" accessibilityLabel={t("settings.effortPresets")} class="flex-row flex-wrap" style={{gap:4}}>
    {effortPresets.map(preset=><Button height={h()} width={preset.length?48:72} variant="text" label={preset.length?t("settings.levels",preset.length):t("settings.noReasoning")} disabled={busy()} press={()=>save(preset)}/>)}
   </View>
  </View>;
 }
 function option(row:ModelOption){
  const configured=selected(row.id),model=configured??row,expanded=()=>editing()===row.id;
  return <View>
   <View class="flex-row items-center" style={{minHeight:controlHeight(scope),borderRadius:6,backgroundColor:configured?theme()["row-selected-bg"]:"transparent"}}>
    <View role="checkbox" accessibilityState={{checked:!!configured}} accessibilityLabel={model.name||row.id} focusable focusVisibleStyle={ring()} disabled={busy()} onPress={()=>void choose(model,!configured)} class="flex-row items-center" style={{flex:1,gap:8,paddingHorizontal:8,minHeight:controlHeight(scope),paddingVertical:4}}>
     <View class="items-center justify-center" style={{width:18,height:18,borderRadius:3,borderWidth:1,borderColor:configured?theme().accent:theme()["text-secondary"],backgroundColor:configured?theme().accent:theme()["input-bg"]}}>
      {!!configured&&<Icon name="reeflat-check" size={14} color={theme()["button-primary-text"]}/>}
     </View>
     <View style={{flex:1}}><Label bold text={model.name||row.id} color={configured?theme().accent:theme().text}/>{!!model.name&&model.name!==row.id&&<Label small text={row.id}/>}</View>
    </View>
    {!!configured&&<View style={{paddingHorizontal:8}}><Button variant="text" label={t("settings.configureModel")} height={controlHeight(scope)} disabled={busy()} trailingIcon={expanded()?"reeflat-chevron-up":"reeflat-chevron-down"} size={14} press={()=>expand(model)}/></View>}
   </View>
   {!!configured&&expanded()&&editor(model)}
  </View>;
 }
 async function add(){
  const id=manualId().trim();
  if(id&&!selected(id)&&await choose({id},true))manualId.set("");
 }
 agentDialog("provider-models",t("settings.chooseModels"),420,()=> <>
  <AgentInput scope={scope} search inline label={t("settings.searchModels")} placeholder={t("settings.searchModels")} bind={node=>search=node} value={query()} set={query.set}/>
  {!catalog()&&!failure()&&<Label small text={t("settings.fetchingModels")}/>}
  {!!failure()&&<View class="flex-row items-center flex-wrap"><Label small text={failure()}/><Button variant="text" height={controlHeight(scope)} label={t("settings.retryFetch")} disabled={busy()} press={refresh}/></View>}
  {!!options().length&&<Scroll style={{maxHeight:Math.min(330,windowSize().height*.46)}}>{options().map(option)}</Scroll>}
  {!options().length&&!!catalog()&&<Label small text={t(query()?"settings.noMatchingModels":"settings.noModelsReturnedByTheProvider")}/>}
  <View style={{gap:4,paddingTop:8,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
   <Button alignStart variant="text" color={theme().text} height={controlHeight(scope)} icon={manual()?"reeflat-chevron-down":"reeflat-chevron-right"} size={14} label={t("settings.addAModelManually")} press={()=>manual.set(!manual())}/>
   {manual()&&<View class="flex-row items-center" style={{gap:8}}>
    <View style={{flex:1}}><AgentInput scope={scope} inline label={t("settings.modelId")} placeholder={t("settings.modelId")} limit={240} disabled={busy()} value={manualId()} set={manualId.set} submit={add}/></View>
    <Button variant="text" height={controlHeight(scope)} width={48} label={t("settings.add")} disabled={busy()||!manualId().trim()||!!selected(manualId().trim())} press={add}/>
   </View>}
  </View>
  {!!error()&&<Label danger text={error()}/>}
 </>,async()=>{windowField?.blur();return commitWindow();},trigger,()=>{if(!agentTouch(scope))search?.focus();});
}

export function ProviderManager(scope:SettingsScope,providers:()=>Model[],reload:()=>Promise<void>,trigger:ViewRef){
 const t=message(scope),saved=signal(providers()[0]??newProvider),draft=signal(saved());
 const secret=signal(""),status=signal(""),busy=signal(false),connection=signal(false),temperature=signal(temperatureText(saved().temperature));
 const selection=signal<ModelSelection|undefined>(undefined);
 const proxyKeys=Object.keys(proxyModes) as ProviderProxyMode[];
 const proxy=()=>draft().proxyMode??(draft().proxyUrl?"manual":"inherit");
 const chosen=()=>selectAvailableModel([draft()],selection());
 const changedAddress=()=>requiresNewKey(saved(),draft());
 const reset=(provider:Model)=>{
  saved.set(provider);draft.set(provider);temperature.set(temperatureText(provider.temperature));secret.set("");status.set("");
 };
 let first:ViewRef,choices:ViewRef,flight:Promise<boolean>|undefined;
 function perform(work:()=>Promise<boolean>){
  if(flight)return flight;
  busy.set(true);
  flight=work().finally(()=>{flight=undefined;busy.set(false);});
  return flight;
 }
 const failed=()=>{status.set(t("settings.settingsDidNotSaveCheckTheFields"));return false;};
 function persist(clear=false,choice?:ModelChoice,closing=false){
  if(flight)return flight;
  const current=draft();
  if(!clear&&!choice&&!secret()&&JSON.stringify(current)===JSON.stringify(saved())&&temperature()===temperatureText(saved().temperature))return Promise.resolve(true);
  if(!clear&&changedAddress()&&!secret().trim())return Promise.resolve(false);
  if(!current.name.trim()||!current.baseUrl.trim()||proxy()==="manual"&&!current.proxyUrl?.trim())return Promise.resolve(closing?failed():false);
  if(!Number.isInteger(current.timeoutSeconds)||current.timeoutSeconds<5||current.timeoutSeconds>600||temperature()!==""&&!/^(?:[01](?:\.\d)?|2(?:\.0)?)$/.test(temperature()))return Promise.resolve(failed());
  const {keyMask,models,...fields}=current;
  return perform(async()=>{
   try{
    const profile=await assistant.request<Model>("models.save",{...fields,temperature:temperature()===""?undefined:Number(temperature()),apiKey:clear?"":secret()||undefined,choice});
    reset(profile);status.set(t("settings.saved"));await reload();return true;
   }catch{
    if(choice&&!secret()&&current===saved()){
     const rows=await assistant.request<Model[]>("models.list").catch(()=>[]);
     const profile=rows.find(item=>item.id===current.id);
     if(profile){
      reset(profile);await reload();
      if(confirmed(profile,choice))return true;
     }
    }
    return failed();
   }
  });
 }
 function update(patch:Partial<Model>){draft.set({...draft(),...patch});status.set("");}
 const save=()=>persist();
 const close=()=>persist(false,undefined,true);
 async function select(id?:string){
  if(!await close())return;
  reset(providers().find(row=>row.id===id)??newProvider);
  selection.set(undefined);connection.set(false);
 }
 async function test(){
  if(!await close())return;
  const model=chosen();
  if(!model)return;
  await perform(async()=>{
   try{
    await assistant.request("models.test",{id:saved().id,modelId:model.modelId,reasoningEffort:model.reasoningEffort});
    status.set(t("settings.connected"));return true;
   }catch{status.set(t("settings.connectionFailedCheckTheProviderAndModel"));return false;}
  });
 }
 function remove(){
  const {id,revision,name}=saved();
  confirmAction(scope.locale(),name,t("settings.removeProvider"),()=>perform(async()=>{
   try{
    await assistant.request("models.delete",{id,revision});
    reset(newProvider);selection.set(undefined);connection.set(false);await reload();return true;
   }catch{status.set(t("settings.cannotRemoveProvider"));return false;}
  }));
 }
 const height=()=>controlHeight(scope);
 const actionHeight=()=>agentTouch(scope)?44:22;
 agentDialog("assistant-provider",t("settings.providerConfiguration"),500,()=> <>
  <View class="flex-row flex-wrap items-center" style={{gap:4}}>
   {providers().map(row=><View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={row.name} accessibilityState={{selected:saved().id===row.id}} class="justify-center" disabled={busy()} onPress={()=>void select(row.id)} style={{minHeight:height(),minWidth:44,maxWidth:"100%",paddingHorizontal:12,borderRadius:6}} hoverStyle={{backgroundColor:theme()["button-hover-bg"]}}><Text style={{numberOfLines:1,textOverflow:"ellipsis",fontSize:14,fontWeight:saved().id===row.id?600:400,color:saved().id===row.id?theme().text:theme()["text-secondary"]}}>{row.name}</Text></View>)}
   <Button variant="text" fontSize={13} color={theme()["text-secondary"]} height={height()} icon="reeflat-add" label={t("settings.addProvider")} disabled={busy()} press={()=>select()}/>
  </View>
  <AgentInput scope={scope} bind={node=>first=node} label={t("settings.providerName")} value={draft().name} limit={100} set={name=>update({name})} disabled={busy()} commit={save}/>
  <AgentInput scope={scope} label={t("settings.providerBaseUrl")} placeholder="https://api.openai.com/v1" value={draft().baseUrl} set={baseUrl=>update({baseUrl})} disabled={busy()} commit={save}/>
  <View style={{gap:4}}>
   <AgentInput scope={scope} label={t("settings.providerApiKey")} placeholder={saved().keyMask||t("settings.enterKey")} secret limit={4096} value={secret()} set={secret.set} disabled={busy()} commit={save}/>
   {changedAddress()&&<Label small danger text={scope.locale()==="zh"?"更换 Base URL 后请重新输入或清除密钥":"Re-enter or clear the key after changing the Base URL."}/>}
  </View>
  <View style={{gap:8}}>
   <Button alignStart variant="text" color={theme().text} height={actionHeight()} icon={connection()?"reeflat-chevron-down":"reeflat-chevron-right"} size={14} label={t("settings.connectionOptions")} press={()=>connection.set(!connection())}/>
   {connection()&&<>
    <AgentSelect scope={scope} title={t("settings.networkProxyMode")} options={proxyKeys.map(key=>t(proxyModes[key]))} selected={proxyKeys.indexOf(proxy())} disabled={busy()} change={index=>{update({proxyMode:proxyKeys[index]});return save();}}/>
    {proxy()==="manual"&&<AgentInput scope={scope} label={t("settings.proxyUrl")} limit={2048} value={draft().proxyUrl??""} set={proxyUrl=>update({proxyUrl})} disabled={busy()} commit={save}/>}
    <AgentInput scope={scope} label={t("settings.timeoutSeconds")} stepRange={[5,600,1]} value={String(draft().timeoutSeconds||"")} set={value=>update({timeoutSeconds:Number(value)})} disabled={busy()} commit={save}/>
    <AgentInput scope={scope} label={t("settings.temperature")} stepRange={[0,2,0.1]} value={temperature()} set={temperature.set} disabled={busy()} commit={save}/>
    {!!saved().keyMask&&<Button variant="text" alignStart fontSize={13} color={theme()["text-secondary"]} label={t("settings.clearKey")} height={actionHeight()} disabled={busy()} press={()=>persist(true)}/>}
   </>}
  </View>
  <View style={{gap:4,paddingTop:8,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
   <View class="flex-row items-center justify-between">
    <Label bold text={draft().models?.length?t("settings.modelsAdded",draft().models!.length):t("settings.models")}/>
    <Button bind={node=>choices=node} variant="text" fontSize={13} color={theme()["text-secondary"]} height={actionHeight()} disabled={busy()||!draft().id} label={t("settings.chooseModels")} press={async()=>{if(await close())ProviderModelChoices(scope,draft,busy,choice=>persist(false,choice),choices);}}/>
   </View>
   {!!chosen()&&<View class="flex-row items-center" style={{gap:4}}>
    <ModelPicker scope={scope} label={t("settings.chooseTestModel")} providers={[draft()]} selection={chosen()} onChange={selection.set} disabled={busy()}/>
    <Button variant="text" fontSize={13} color={theme()["text-secondary"]} height={actionHeight()} label={t("settings.testConnection")} disabled={busy()} press={test}/>
   </View>}
  </View>
  {!!status()&&<Label small text={status()}/>}
  {!!saved().id&&<Button alignStart variant="text" fontSize={13} color={theme()["text-secondary"]} height={actionHeight()} label={t("settings.removeProvider")} disabled={busy()} press={remove}/>}
 </>,close,trigger,()=>first?.focus());
}
