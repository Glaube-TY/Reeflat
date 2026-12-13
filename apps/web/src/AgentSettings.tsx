import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useRef,useState,type RefObject} from 'react';
import {notify} from '../../../sdk/plugin/ui.js';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import {useAssistantNavigation,type AssistantBridge} from '../../../sdk/plugin/assistant-react';
import {ProviderManager} from './ProviderManager';
import {ModelPicker,selectAvailableModel} from '../../../plugins/assistant/src/ModelPicker';
import type {AgentLocale,Memory,Model,Settings} from '../../../plugins/assistant/src/types';
import {PluginAPISettings} from './PluginAPISettings';
import {SettingsGroup} from './SettingsGroup';

type Request=AssistantBridge['request'];

function MemoryEditor({value,request,reload,zh}:{value:Memory;request:Request;reload:()=>Promise<void>;zh:boolean}){
 const [text,setText]=useState(value.text),[error,setError]=useState('');
 const [busy,setBusy]=useState(false),working=useRef(false),saved=useRef(value);
 useEffect(()=>{
  if(!value.id)return;
  const previous=saved.current;
  saved.current=value;
  setText(current=>current===previous.text?value.text:current);
 },[value]);
 const save=async(enabled:boolean,shared=!!saved.current.shared)=>{
  if(working.current||error||!text.trim()||text===saved.current.text&&enabled===saved.current.enabled&&shared===!!saved.current.shared)return;
  working.current=true;setBusy(true);
  try{
   saved.current=await request<Memory>('memory.save',{...saved.current,text,enabled,shared});
   if(!value.id){setText('');saved.current=value;}
   setError('');await reload();
  }catch{await reload();setError(translate(zh, "settings.preferenceUnconfirmedCheckTheCurrentState"));}
  finally{working.current=false;setBusy(false);}
 };
 return <div className="agent-memory-row" data-rf-settings-pending={busy||text!==saved.current.text||undefined}>
  <input aria-label={value.id?translate(zh, "settings.preference"):translate(zh, "settings.newPreference")} placeholder={translate(zh, "settings.enterAPreference")} value={text} maxLength={350} disabled={busy} onChange={event=>{setText(event.target.value);setError('');}} onBlur={event=>{if(!(event.relatedTarget instanceof Node&&event.currentTarget.parentElement?.contains(event.relatedTarget)))void save(saved.current.enabled);}} onKeyDown={event=>{if(event.key==='Enter'&&!event.nativeEvent.isComposing)event.currentTarget.blur();}}/>
  {value.id&&<><input type="checkbox" role="switch" aria-label={translate(zh, "settings.enablePreference")} checked={value.enabled} disabled={busy} onChange={event=>void save(event.target.checked)}/><button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "settings.removePreference")} disabled={busy} onClick={()=>void request('memory.delete',{id:value.id,revision:saved.current.revision,sharedState:saved.current.sharedState}).then(reload).catch(()=>setError(translate(zh, "settings.couldNotRemovePreference")))}><Icon name="reeflat-delete"/></button></>}
  {value.id&&<label className="agent-memory-sync" data-rf-part="setting-toggle"><span>{translate(zh, "settings.syncAcrossDevices")}</span><input type="checkbox" role="switch" checked={!!value.shared} disabled={busy} onChange={event=>void save(saved.current.enabled,event.target.checked)}/></label>}
  {error&&<p role="alert">{error}</p>}
 </div>;
}

export default function AgentSettings({locale,active,onManageAPIs}:{locale:AgentLocale;active:boolean;onManageAPIs:()=>void}){
 const bridge=useAssistantNavigation(),zh=locale==='zh';
 const [settings,setSettings]=useState<Settings>(),[models,setModels]=useState<Model[]>([]),[memories,setMemories]=useState<Memory[]>([]);
 const [error,setError]=useState(''),[busy,setBusy]=useState(false);
 const working=useRef(false);
 const request=bridge?.request;
 const [modelManagerOpened,setModelManagerOpened]=useState(false);
 const manager=useRef<HTMLElement>(null);
 const protectPreferences=()=>{
  const section=manager.current;
  if(!section)return true;
  if(document.activeElement instanceof HTMLInputElement&&section.contains(document.activeElement))document.activeElement.blur();
  if(!section.querySelector('[data-rf-settings-pending]'))return true;
  notify(translate(locale,'workbench.resolveUnsavedPanelInputFirst'),{key:'memory-pending'});
  return false;
 };
 const saveModelOnClose=useRef<(()=>Promise<void>)|null>(null);
 async function reload(){
  if(!request)return;
  try{
   const [configuration,profiles,preferences]=await Promise.all([request<Settings>('settings.read'),request<Model[]>('models.list'),request<Memory[]>('memory.list')]);
   setSettings(configuration);setModels(profiles);setMemories(preferences);setError('');bridge?.configurationChanged();
  }catch{setError(translate(zh, "settings.cannotReadAssistantSettings"));}
 }
 useEffect(()=>{if(active)void reload();},[active,request]);
 async function change(patch:Record<string,unknown>){
  if(!settings||!request||working.current)return;
  working.current=true;setBusy(true);
  try{
   setSettings(await request<Settings>('settings.write',{context:settings.context,state:settings.state,...patch}));
   setError('');bridge?.configurationChanged();bridge?.changed();
  }catch{await reload();setError(translate(zh, "settings.changeUnconfirmedCurrentSettingsHaveBeenReadAgain"));}
  finally{working.current=false;setBusy(false);}
 }
 const chosen=selectAvailableModel(models,settings?.selection,settings?.modelId?{providerId:settings.modelId,modelId:''}:undefined);
 return <div data-rf-part="settings-groups" data-rf-settings-pending={busy||undefined}>
  <SettingsGroup title={translate(zh, "settings.modelsAndConnection")}>
   <label data-rf-part="setting-toggle"><span>{translate(zh, "settings.enableAiAssistant")}</span><input type="checkbox" role="switch" checked={settings?.enabled??false} disabled={busy||!settings} onChange={event=>void change({enabled:event.target.checked})}/></label>
     <div data-rf-part="setting-row"><span>{translate(zh, "settings.defaultModel")}</span><ModelPicker label={translate(zh, "settings.defaultModel")} providers={models} selection={chosen} locale={locale} disabled={busy||!chosen} onChange={selection=>void change({selection})}/></div>
   <div data-rf-part="setting-row" data-rf-layout="settings-link"><span>{translate(zh, "settings.modelProviders")}</span>{request&&<DialogTrigger label={translate(zh, "settings.manageProviders")} variant="text" onActivate={()=>setModelManagerOpened(true)} options={{width:500,beforeClose:()=>saveModelOnClose.current?.()}} content={modelManagerOpened&&<ProviderManager providers={models} request={request} locale={locale} reload={reload} saveOnClose={saveModelOnClose}/>}>{models.length?translate(zh, "settings.manageProviders"):translate(zh, "settings.configureProvider")}<Icon name="reeflat-chevron-right" size={14}/></DialogTrigger>}</div>
   <PluginAPISettings locale={locale} active={active} onManagePlugins={onManageAPIs}/>
  </SettingsGroup>
  <SettingsGroup title={translate(zh, "settings.assistantPreferencesAndMemory")}>
   <div data-rf-part="setting-row" data-rf-layout="settings-link"><span>{translate(zh, "settings.preferencesSaved", [memories.length])}</span>{request&&<DialogTrigger label={translate(zh, "settings.managePreferences")} variant="text" options={{width:440,beforeClose:protectPreferences}} content={()=> <section ref={manager} className="agent-settings-manager">{memories.map(memory=><MemoryEditor key={memory.id} value={memory} request={request} reload={reload} zh={zh}/>)}<MemoryEditor value={{id:'',revision:0,text:'',enabled:true}} request={request} reload={reload} zh={zh}/></section>}>{translate(zh, "settings.managePreferences")}<Icon name="reeflat-chevron-right" size={14}/></DialogTrigger>}</div>
  </SettingsGroup>
  {error&&<p role="alert">{error}</p>}
 </div>;
}
