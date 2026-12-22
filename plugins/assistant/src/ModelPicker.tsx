import {colorScheme,View,Scroll,Text,signal,windowSize,type ViewRef} from "nsh";
import {translate} from "../i18n/messages.mts";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {presentLayer,layers} from "../../../apps/ui/LayerHost";
import {Button,Icon,ring,run,shellTitlebar} from "../../../apps/ui/ShellControls";
import {AgentInput,agentTouch,controlHeight} from "../../../apps/ui/AgentControls";
import {Label,type SettingsScope} from "../../../apps/ui/SettingsControls";
import {EffortSlider,effortLabel} from "./EffortSlider";
import type {Model,ModelSelection} from "./types";

function showModelSearch(providers:Model[]){return providers.reduce((count,provider)=>count+(provider.models?.length??0),0)>6;}

export function selectAvailableModel(providers:Model[],...choices:(ModelSelection|undefined)[]):ModelSelection|undefined{
 for(const choice of choices){
  if(!choice)continue;
  const provider=providers.find(item=>item.id===choice.providerId);
  const model=provider?.models?.find(item=>item.id===choice.modelId||!choice.modelId&&item.id===provider.modelId)??(!choice.modelId?provider?.models?.[0]:undefined);
  if(model)return {providerId:choice.providerId,modelId:model.id,reasoningEffort:choice.reasoningEffort&&model.efforts?.includes(choice.reasoningEffort)?choice.reasoningEffort:undefined};
 }
 const provider=providers.find(item=>item.models?.length);
 const model=provider?.models?.find(item=>item.id===provider.modelId)??provider?.models?.[0];
 return provider&&model?{providerId:provider.id,modelId:model.id}:undefined;
}

type PickerProps={providers:Model[];selection?:ModelSelection;scope:Pick<SettingsScope,"seed"|"appearance"|"locale">;onChange:(selection:ModelSelection)=>void;onManage?:()=>void;onOpen?:()=>void;disabled?:boolean;label?:string};


export function ModelPicker(p:PickerProps){
 const scope=p.scope,zh=()=>scope.locale()==="zh";
 const chosen=()=>p.providers.find(row=>row.id===p.selection?.providerId)?.models?.find(row=>row.id===p.selection?.modelId);
 const title=()=>chosen()?.name??chosen()?.id??translate(zh(),"assistant.chooseModel");
 let trigger:ViewRef;
 async function open(){
  const opener=trigger,parent=layers.top();
  const rect=await opener.measure();
  if(!rect||trigger!==opener||layers.top()!==parent)return;
  p.onOpen?.();
  const query=signal(""),searchable=showModelSearch(p.providers),nodes=new Map<string,ViewRef>();
  let search:ViewRef;
  const groups=()=>p.providers.map(provider=>({provider,models:(provider.models??[]).filter(model=>query().toLowerCase().trim().split(/\s+/).every(term=>(provider.name+" "+model.id+" "+(model.name??"")).toLowerCase().includes(term)))})).filter(group=>group.models.length);
  const keys=()=>groups().flatMap(({provider,models})=>models.map(row=>provider.id+"/"+row.id));
  function move(current:string,step:number){
   const order=keys(),index=order.indexOf(current);
   if(index===0&&step<0&&searchable){search?.focus();return;}
   nodes.get(order[index<0&&step<0?order.length-1:Math.max(0,Math.min(order.length-1,index+step))])?.focus();
  }
  function select(providerId:string,modelId:string){
   if(p.selection?.providerId!==providerId||p.selection.modelId!==modelId)p.onChange({providerId,modelId});
  }
  presentLayer({key:"assistant-model",kind:"popover",placement:"anchor",keyboard:true,titlebar:shellTitlebar(),anchor:{...rect.pagePosition,...rect.bounds.size},returnFocus:()=>requestAnimationFrame(()=>{if(trigger===opener&&layers.top()===parent)opener.focus();}),initialFocus:()=>searchable&&!agentTouch(scope)?search?.focus():move("",1),content:()=>
   <View style={{width:Math.min(300,windowSize().width-24),padding:8,borderRadius:10,backgroundColor:theme()["dialog-bg"],borderWidth:1,borderColor:theme().border}}>
    {searchable&&<View captureKeys={["ArrowUp","ArrowDown"]} onKeyDown={event=>{if(!event.isComposing)move("",event.key==="ArrowUp"?-1:1);}}>
     <AgentInput search inline scope={scope} bind={node=>search=node} value={query()} set={query.set} label={translate(zh(),"assistant.searchModels")} placeholder={translate(zh(),"assistant.searchModelsOrProviders")} submit={()=>{const first=groups()[0];if(query().trim()&&first)select(first.provider.id,first.models[0].id);}}/>
    </View>}
    <Scroll style={{maxHeight:Math.min(windowSize().height*.46,330),paddingVertical:4}}>
     {!groups().length&&<Label small text={translate(zh(),query()?"assistant.noMatchingModels":"assistant.addModelsInSettingsFirst")}/>}
     {groups().map(({provider,models})=><View style={{gap:2}}>
      <Label small bold text={provider.name}/>
      {models.map(model=>{
       const key=provider.id+"/"+model.id,active=()=>p.selection?.providerId===provider.id&&p.selection?.modelId===model.id;
       return <View ref={node=>nodes.set(key,node)} focusable role="button" accessibilityLabel={model.name&&model.name!==model.id?model.name+" "+model.id:model.id} accessibilityState={{selected:active()}} accessibilityHint={model.id} focusVisibleStyle={ring()} captureKeys={["ArrowDown","ArrowUp"]} onKeyDown={event=>move(key,event.key==="ArrowUp"?-1:1)} onPress={()=>select(provider.id,model.id)} class="flex-row items-center" style={{paddingHorizontal:8,minHeight:controlHeight(scope),borderRadius:6,backgroundColor:active()?theme()["row-selected-bg"]:"transparent"}} hoverStyle={{backgroundColor:theme()["button-hover-bg"]}}>
        <Text style={{flex:1,fontSize:14,color:active()?theme().accent:theme().text}}>{model.name??model.id}</Text>
        {active()&&<Icon name="reeflat-check" color={theme().accent} size={16}/>}
       </View>;
      })}
     </View>)}
    </Scroll>
    {!!chosen()?.efforts?.length&&<EffortSlider dark={scope.appearance.mode()==="dark"||scope.appearance.mode()==="system"&&colorScheme()==="dark"} stops={["",...chosen()!.efforts!]} value={p.selection?.reasoningEffort??""} zh={zh()} touch={agentTouch(scope)} onChange={effort=>p.onChange({...p.selection!,reasoningEffort:effort||undefined})}/>}
    {!!p.onManage&&<View style={{alignItems:"flex-end",borderTopWidth:1,borderColor:theme()["border-soft"],paddingTop:4}}>
     <Button variant="text" height={controlHeight(scope)} color={theme()["text-secondary"]} label={translate(zh(),"assistant.manageProviders")} press={async()=>{if(await layers.dismiss("programmatic"))p.onManage?.();}}/>
    </View>}
   </View>});
 }
 return <View ref={node=>trigger=node} role="button" accessibilityLabel={p.label??translate(zh(),"assistant.switchModel")} focusVisibleStyle={ring()} focusable disabled={p.disabled} class="flex-row items-center" onPress={()=>run(open)} style={{minHeight:agentTouch(scope)?44:32,minWidth:44,flexShrink:1,borderRadius:22,gap:4,paddingHorizontal:8,backgroundColor:theme()["surface-soft"],opacity:p.disabled?.55:1}}>
  <Text style={{numberOfLines:1,textOverflow:"ellipsis",fontSize:14,flexShrink:1,fontWeight:500,color:theme().text}}>{title()}</Text>
  {!!p.selection?.reasoningEffort&&<Label small text={"· "+effortLabel(p.selection?.reasoningEffort,zh(),true)}/>}
  <Icon name="reeflat-chevron-down" size={14}/>
 </View>;
}
