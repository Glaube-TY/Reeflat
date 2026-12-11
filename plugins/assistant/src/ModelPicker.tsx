import {translate} from '../i18n/messages.mts';
import {useMemo,useRef,useState,type KeyboardEvent} from 'react';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import {EffortSlider,effortLabel} from './EffortSlider';
import type {AgentLocale,Model,ModelSelection} from './types';
import './model-picker.css';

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

type PickerProps={providers:Model[];selection?:ModelSelection;locale:AgentLocale;onChange:(selection:ModelSelection)=>void;onManage?:()=>void;onOpen?:()=>void;disabled?:boolean;label?:string};

function ModelOptions({providers,selection,locale,onChange,onManage}:PickerProps){
 const zh=locale==='zh';
 const [query,setQuery]=useState('');
 const searchable=showModelSearch(providers);
 const list=useRef<HTMLDivElement>(null),search=useRef<HTMLInputElement>(null);
 const selectedModel=providers.find(provider=>provider.id===selection?.providerId)?.models?.find(model=>model.id===selection?.modelId);
 const matches=useMemo(()=>{
  const terms=searchable?query.trim().toLowerCase().split(/\s+/).filter(Boolean):[];
  return providers.map(provider=>({provider,models:(provider.models??[]).filter(model=>terms.every(term=>(provider.name+' '+model.id+' '+(model.name??'')).toLowerCase().includes(term)))})).filter(group=>group.models.length);
 },[providers,query,searchable]);
 function navigate(event:KeyboardEvent){
  if(event.nativeEvent.isComposing||event.keyCode===229)return;
  const items=Array.from(list.current?.querySelectorAll<HTMLButtonElement>('button')??[]);
  const target=event.target as HTMLElement;
  if(event.key==='Enter'&&target===search.current&&query.trim()&&items.length){event.preventDefault();items[0].click();return;}
  if(event.key!=='ArrowDown'&&event.key!=='ArrowUp')return;
  const index=items.indexOf(target as HTMLButtonElement);
  if(target!==search.current&&index===-1||!items.length)return;
  event.preventDefault();
  if(event.key==='ArrowUp'&&index===0){search.current?.focus();return;}
  const next=index===-1?(event.key==='ArrowDown'?0:items.length-1):Math.min(items.length-1,index+(event.key==='ArrowDown'?1:-1));
  items[next]?.focus();
 }
 return <section className="assistant-model-picker" onKeyDown={navigate}>
  {searchable&&<label className="assistant-model-search"><Icon name="reeflat-search" size={16}/><input ref={search} data-assistant-model-search type="search" aria-label={translate(zh, "assistant.searchModels")} placeholder={translate(zh, "assistant.searchModelsOrProviders")} value={query} onChange={event=>setQuery(event.target.value)}/></label>}
  <div className="assistant-model-list" data-assistant-model-list ref={list}>
   {!matches.length&&<p role="status" className="assistant-model-empty">{query?(translate(zh, "assistant.noMatchingModels")):(translate(zh, "assistant.addModelsInSettingsFirst"))}</p>}
   {matches.map(({provider,models})=><section key={provider.id} aria-label={provider.name} className="assistant-model-group">
    <h3>{provider.name}</h3>
    {models.map(model=>{
     const chosen=selection?.providerId===provider.id&&selection.modelId===model.id;
     return <button type="button" key={model.id} data-rf-variant="ghost" aria-pressed={chosen} title={model.id} aria-label={model.name&&model.name!==model.id?model.name+' '+model.id:model.id} onClick={()=>{if(!chosen)onChange({providerId:provider.id,modelId:model.id});}}>
      <span>{model.name??model.id}</span>
      {chosen&&<Icon name="reeflat-check" size={16}/>}
     </button>;
    })}
   </section>)}
  </div>
  {!!selectedModel?.efforts?.length&&selection&&<EffortSlider key={selection.providerId+'/'+selection.modelId} stops={['',...selectedModel.efforts]} value={selection.reasoningEffort??''} locale={locale} onChange={effort=>onChange({...selection,reasoningEffort:effort||undefined})}/>}
  {onManage&&<div className="assistant-model-footer"><button type="button" data-rf-variant="text" onClick={onManage}>{translate(zh, "assistant.manageProviders")}</button></div>}
 </section>;
}

export function ModelPicker(props:PickerProps){
 const {providers,selection,locale,onManage,onOpen,disabled,label}=props;
 const zh=locale==='zh';
 const control=useRef<DialogControl>(null);
 const provider=providers.find(item=>item.id===selection?.providerId);
 const chosen=provider?.models?.find(model=>model.id===selection?.modelId);
 const title=chosen?.name??chosen?.id??(translate(zh, "assistant.chooseModel"));
 const initialFocus=showModelSearch(providers)&&window.matchMedia('(pointer:fine)').matches?'[data-assistant-model-search]':'[data-assistant-model-list] button';
 return <div className="assistant-model-control">
  <DialogTrigger label={label??(translate(zh, "assistant.switchModel"))} variant="ghost" toggleOnClick disabled={disabled} control={control} onActivate={onOpen} options={{width:300,position:'anchor',initialFocus}} content={()=> <ModelOptions {...props} onManage={onManage?()=>{control.current?.close();onManage();}:undefined}/>}>
   <span className="assistant-selected-model" title={provider?provider.name+' · '+title:title}>{title}</span>
   {selection?.reasoningEffort&&<span className="assistant-selected-effort">· {effortLabel(selection.reasoningEffort,zh,true)}</span>}
   <Icon name="reeflat-chevron-down" size={14}/>
  </DialogTrigger>
 </div>;
}
