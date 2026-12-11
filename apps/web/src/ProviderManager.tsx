import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useRef,useState,type RefObject} from 'react';
import {confirm} from '../../../sdk/plugin/ui';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import type {AssistantBridge} from '../../../sdk/plugin/assistant-react';
import {effortLabel,effortLevels} from '../../../plugins/assistant/src/EffortSlider';
import {ModelPicker,selectAvailableModel} from '../../../plugins/assistant/src/ModelPicker';
import type {AgentLocale,Model,ModelOption,ModelSelection,ProviderProxyMode} from '../../../plugins/assistant/src/types';

const newProvider:Model={id:'',revision:0,name:'',baseUrl:'',modelId:'',timeoutSeconds:45,keyMask:''};
type Request=AssistantBridge['request'];
type SaveOnClose=RefObject<(()=>Promise<void>)|null>;
type ModelChoice=Pick<ModelOption,'id'|'name'|'efforts'|'effortsConfigured'|'contextWindowOverride'>&{selected:boolean};
const proxyModes={inherit:'settings.proxyInherit',auto:'settings.proxyAuto',direct:'settings.proxyDirect',manual:'settings.proxyManual'} as const;
const effortPresets=[[],['low','medium','high'],['none','low','medium','high','xhigh'],['none','low','medium','high','xhigh','max']];
const contextWindowSourceLabels={override:'settings.contextWindowSourceOverride',remote:'settings.contextWindowSourceRemote','built-in':'settings.contextWindowSourceBuiltIn',default:'settings.contextWindowSourceDefault'} as const;
const maximumContextWindow=16777216;

function ModelContextWindow({model,automatic,locale,busy,input,save}:{model:ModelOption;automatic?:ModelOption;locale:AgentLocale;busy:boolean;input:RefObject<HTMLInputElement|null>;save:(value:number)=>Promise<boolean>}){
 const zh=locale==='zh';
 const override=model.contextWindowOverride??0;
 const [value,setValue]=useState(override?String(override):'');
 const [invalid,setInvalid]=useState(false);
 const effective=override?model:automatic??model;
 const source=effective.contextWindowSource??'default';
 const label=translate(zh,contextWindowSourceLabels[source]);
 const automaticWindow=automatic?.contextWindow??(override?undefined:model.contextWindow);
 useEffect(()=>{setValue(override?String(override):'');setInvalid(false);},[override]);
 async function commit(){
  const next=Number(value);
  if(value!==''&&(!/^[0-9]+$/.test(value)||next<1||next>maximumContextWindow)){
   setInvalid(true);return;
  }
  if(next!==override&&await save(next))setValue(next?String(next):'');
 }
 return <div>
  <label>{translate(zh,'settings.modelContextWindow')}<input ref={input} inputMode="numeric" value={value} placeholder={automaticWindow===undefined?undefined:translate(zh,'settings.modelContextWindowAutomatic',[automaticWindow.toLocaleString(locale)])} disabled={busy}
   aria-invalid={invalid||undefined} onChange={event=>{setValue(event.target.value);setInvalid(false);}} onBlur={()=>void commit()} onKeyDown={event=>{if(event.key==='Enter'){event.preventDefault();event.currentTarget.blur();}}}/></label>
  <small>{label}</small>
  {invalid&&<p role="alert">{translate(zh,'settings.invalidModelContextWindow',[maximumContextWindow.toLocaleString(locale)])}</p>}
 </div>;
}

function ProviderModelChoices({provider,request,locale,busy,contextWindowInput,change}:{provider:Model;request:Request;locale:AgentLocale;busy:boolean;contextWindowInput:RefObject<HTMLInputElement|null>;change:(model:ModelChoice)=>Promise<boolean>}){
 const zh=locale==='zh';
 const [catalogRequest,setCatalogRequest]=useState({id:provider.id,revision:provider.revision});
 const [catalog,setCatalog]=useState<{models?:ModelOption[];error?:string}>({});
 const [query,setQuery]=useState(''),[manualID,setManualID]=useState(''),[error,setError]=useState('');
 const [editingEffort,setEditingEffort]=useState('');
 useEffect(()=>{
  let active=true;
  void request<Model>('models.refresh',catalogRequest).then(result=>{
   if(active)setCatalog({models:result.models??[]});
  }).catch(failure=>{
   if(!active)return;
   const denied=typeof failure==='object'&&failure!==null&&'code' in failure&&failure.code==='forbidden';
   setCatalog({error:denied?translate(zh, "settings.providerDeniedAccessCheckKeyPermissions"):translate(zh, "settings.couldNotFetchModelsCheckTheEndpointAnd")});
  });
  return ()=>{active=false;};
 },[request,catalogRequest,zh]);
 const selected=new Map(provider.models?.map(model=>[model.id,model]));
 const terms=query.toLowerCase().trim().split(/\s+/);
 const discovered=new Set(catalog.models?.map(model=>model.id));
 const options=[...(provider.models??[]).filter(model=>!discovered.has(model.id)),...(catalog.models??[])]
  .filter(model=>terms.every(term=>(model.id+' '+(model.name??'')).toLowerCase().includes(term)));
 const loading=catalog.models===undefined&&!catalog.error;
 async function choose(model:ModelOption,checked:boolean){
  setError('');
  const {id,name,efforts,effortsConfigured,contextWindowOverride}=model;
  if(await change({id,name,efforts,effortsConfigured,contextWindowOverride,selected:checked}))return true;
  setError(translate(zh, "settings.modelChoiceUnconfirmedTryAgain"));
  return false;
 }
 const manualModel=manualID.trim();
 async function addManualModel(){
  if(manualModel&&!selected.has(manualModel)&&await choose({id:manualModel},true))setManualID('');
 }
 return <section className="assistant-model-picker agent-model-choices" tabIndex={-1}>
  <label className="assistant-model-search"><Icon name="reeflat-search" size={16}/><input data-agent-model-search type="search" aria-label={translate(zh, "settings.searchModels")} placeholder={translate(zh, "settings.searchModels")} value={query} onChange={event=>setQuery(event.target.value)}/></label>
  {loading&&<p role="status" className="assistant-model-empty">{translate(zh, "settings.fetchingModels")}</p>}
  {catalog.error&&<div className="agent-settings-actions"><p role="status" className="assistant-model-empty">{catalog.error}</p><button type="button" data-rf-variant="text" disabled={busy} onClick={()=>{setCatalog({});setCatalogRequest({id:provider.id,revision:provider.revision});}}>{translate(zh, "settings.retryFetch")}</button></div>}
  {!!options.length&&<div className="assistant-model-list" aria-busy={busy}>
   {options.map(option=>{
    const configured=selected.get(option.id),model=configured??option,levels=model.efforts??[],expanded=!!configured&&editingEffort===model.id;
    const saveEfforts=(next:readonly string[])=>void choose({...model,efforts:effortLevels.filter(effort=>next.includes(effort)),effortsConfigured:true},true);
    return <div className="agent-model-result" key={model.id}>
     <div className="agent-model-choice" data-selected={!!configured||undefined}>
      <label>
       <input type="checkbox" checked={!!configured} disabled={busy} onChange={event=>void choose(model,event.target.checked)}/>
       <span><strong>{model.name??model.id}</strong>{model.name&&model.name!==model.id&&<small>{model.id}</small>}</span>
      </label>
      {configured&&<button type="button" data-rf-variant="text" className="agent-model-effort-toggle" aria-expanded={expanded} aria-label={translate(zh, "settings.configureModel")+' · '+(model.name??model.id)} onClick={()=>setEditingEffort(expanded?'':model.id)}>
       {translate(zh,"settings.configureModel")}<Icon name={expanded?'reeflat-chevron-up':'reeflat-chevron-down'} size={13}/>
      </button>}
     </div>
     {expanded&&<section className="agent-model-effort-editor" aria-label={translate(zh, "settings.configureModel")}>
      <ModelContextWindow model={model} automatic={discovered.has(option.id)?option:undefined} locale={locale} busy={busy} input={contextWindowInput} save={contextWindowOverride=>choose({...model,contextWindowOverride},true)}/>
      <div data-rf-ui="segmented" role="group" aria-label={translate(zh, "settings.enabledLevels")}>
       {effortLevels.map(effort=><button type="button" key={effort} aria-pressed={levels.includes(effort)} disabled={busy} onClick={()=>saveEfforts(levels.includes(effort)?levels.filter(level=>level!==effort):[...levels,effort])}>{effortLabel(effort,zh)}</button>)}
      </div>
      <div className="agent-model-presets" role="group" aria-label={translate(zh, "settings.effortPresets")}>
       {effortPresets.map(preset=><button type="button" key={preset.length} data-rf-variant="text" disabled={busy} onClick={()=>saveEfforts(preset)}>{preset.length?(translate(zh, "settings.levels", [preset.length])):translate(zh, "settings.noReasoning")}</button>)}
      </div>
     </section>}
    </div>;
   })}
  </div>}
  {!options.length&&catalog.models&&<p role="status" className="assistant-model-empty">{query?translate(zh, "settings.noMatchingModels"):translate(zh, "settings.noModelsReturnedByTheProvider")}</p>}
  <details className="agent-manual-model">
   <summary>{translate(zh, "settings.addAModelManually")}</summary>
   <div className="agent-settings-actions">
    <input aria-label={translate(zh, "settings.modelId")} placeholder={translate(zh, "settings.modelId")} value={manualID} maxLength={240} disabled={busy} onChange={event=>setManualID(event.target.value)}/>
    <button type="button" data-rf-variant="text" disabled={busy||!manualModel||selected.has(manualModel)} onClick={()=>void addManualModel()}>{translate(zh, "settings.add")}</button>
   </div>
  </details>
  {error&&<p role="alert" className="assistant-model-empty">{error}</p>}
 </section>;
}

function ProviderEditor({current,request,locale,changed,saveOnClose}:{current:Model;request:Request;locale:AgentLocale;changed:(provider:Model)=>void;saveOnClose:SaveOnClose}){
 const zh=locale==='zh';
 const [draft,setDraft]=useState(current),[status,setStatus]=useState(''),[selection,setSelection]=useState<ModelSelection>();
 const secret=useRef<HTMLInputElement>(null),saved=useRef(current),saving=useRef<Promise<void>|null>(null);
 const contextWindowInput=useRef<HTMLInputElement>(null);
 const [busy,setBusy]=useState(false);
 const chosen=selectAvailableModel([draft],selection);
 const modelCount=draft.models?.length??0;
 const proxyMode=draft.proxyMode??(draft.proxyUrl?'manual':'inherit');
 const update=(key:'name'|'baseUrl'|'proxyUrl'|'timeoutSeconds'|'temperature',value:string|number|undefined)=>setDraft(old=>({...old,[key]:value}));
 const saveFailed=()=>setStatus(translate(zh, "settings.settingsDidNotSaveCheckTheFields"));

 function accept(provider:Model){saved.current=provider;setDraft(provider);changed(provider);}
 async function saveDraft(clear=false,choice?:ModelChoice,configured=draft){
  const apiKey=clear?'':secret.current?.value||undefined;
  const {keyMask,models,...fields}={...configured,id:saved.current.id,revision:saved.current.revision};
  if(!fields.name.trim()||!fields.baseUrl.trim())return;
  if(apiKey===undefined&&!choice&&JSON.stringify(configured)===JSON.stringify(saved.current))return saved.current;
  const provider=await request<Model>('models.save',{...fields,...(apiKey===undefined?{}:{apiKey}),...(choice?{choice}:{})});
  accept(provider);
  if(secret.current)secret.current.value='';
  setStatus(translate(zh, "settings.saved"));
  return provider;
 }
 function perform(work:()=>Promise<void>){
  if(saving.current)return saving.current;
  setBusy(true);
  const pending=work().finally(()=>{saving.current=null;setBusy(false);});
  saving.current=pending;
  return pending;
 }
 const persist=(clear=false,configured=draft)=>{
  if(!configured.name.trim()||!configured.baseUrl.trim()||configured.proxyMode==='manual'&&!configured.proxyUrl?.trim()||!clear&&!secret.current?.value&&JSON.stringify(configured)===JSON.stringify(saved.current))return saving.current??Promise.resolve();
  return perform(async()=>{
   try{await saveDraft(clear,undefined,configured);}
   catch{saveFailed();}
  });
 };
 async function changeModel(choice:ModelChoice){
  if(saving.current)return false;
  let savedChoice=false;
  await perform(async()=>{
   try{savedChoice=!!await saveDraft(false,choice);}
   catch{
    const latest=await request<Model[]>('models.list').then(providers=>providers.find(provider=>provider.id===saved.current.id)).catch(()=>undefined);
    if(latest){
     accept(latest);
     const configured=latest.models?.find(model=>model.id===choice.id);
     savedChoice=choice.selected?!!configured&&(!choice.effortsConfigured||!!configured.effortsConfigured&&JSON.stringify(configured.efforts??[])===JSON.stringify(choice.efforts??[]))&&(choice.contextWindowOverride===undefined||(configured.contextWindowOverride??0)===choice.contextWindowOverride):!configured;
    }
    if(!savedChoice)saveFailed();
   }
  });
  return savedChoice;
 }
 useEffect(()=>{saveOnClose.current=persist;return()=>{saveOnClose.current=null;};});
 const closeModels=()=>{
  contextWindowInput.current?.blur();
  return saving.current??undefined;
 };
 const test=()=>perform(async()=>{
  try{
   const provider=await saveDraft();
   const testSelection=provider&&selectAvailableModel([provider],chosen);
   if(!provider||!testSelection)return;
   await request('models.test',{id:provider.id,modelId:testSelection.modelId,reasoningEffort:testSelection.reasoningEffort});
   setStatus(translate(zh, "settings.connected"));
  }catch{setStatus(translate(zh, "settings.connectionFailedCheckTheProviderAndModel"));}
 });
 return <form data-rf-part="settings-editor" data-rf-settings-editor className="agent-settings-editor" onSubmit={event=>{event.preventDefault();void persist();}} aria-busy={busy}>
  <label>{translate(zh, "settings.providerName")}<input value={draft.name} disabled={busy} maxLength={100} onChange={event=>update('name',event.target.value)} onBlur={()=>void persist()}/></label>
  <label>{translate(zh, 'settings.providerBaseUrl')}<input type="url" value={draft.baseUrl} disabled={busy} placeholder="https://api.openai.com/v1" onChange={event=>update('baseUrl',event.target.value)} onBlur={()=>void persist()}/></label>
  <label>{translate(zh, 'settings.providerApiKey')}<input type="password" autoComplete="new-password" disabled={busy} ref={secret} placeholder={draft.keyMask||translate(zh, "settings.enterKey")} onBlur={()=>void persist()} maxLength={4096}/></label>
  <details><summary>{translate(zh, "settings.connectionOptions")}</summary>
   <label>{translate(zh,'settings.networkProxyMode')}<select value={proxyMode} disabled={busy} onChange={event=>{
    const next={...draft,proxyMode:event.target.value as ProviderProxyMode};
    setDraft(next);
    void persist(false,next);
   }}>{Object.entries(proxyModes).map(([mode,label])=><option key={mode} value={mode}>{translate(zh,label)}</option>)}</select></label>
   {proxyMode==='manual'&&<label>{translate(zh,'settings.proxyUrl')}<input type="url" maxLength={2048} disabled={busy} value={draft.proxyUrl??''} onChange={event=>update('proxyUrl',event.target.value)} onBlur={()=>void persist()}/></label>}
   <label>{translate(zh, "settings.timeoutSeconds")}<input type="number" min={5} max={600} disabled={busy} value={draft.timeoutSeconds||''} onChange={event=>update('timeoutSeconds',event.target.valueAsNumber||0)} onBlur={()=>void persist()}/></label>
   <label>{translate(zh, "settings.temperature")}<input type="number" min={0} max={2} step={0.1} disabled={busy} value={draft.temperature??''} onChange={event=>update('temperature',Number.isFinite(event.target.valueAsNumber)?event.target.valueAsNumber:undefined)} onBlur={()=>void persist()}/></label>
   {draft.keyMask&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void persist(true)}>{translate(zh, "settings.clearKey")}</button>}
  </details>
  <section className="agent-provider-models">
   <div className="agent-settings-actions">
    <strong>{modelCount?(translate(zh, "settings.modelsAdded", [modelCount])):translate(zh, "settings.models")}</strong>
    <DialogTrigger label={translate(zh, "settings.chooseModels")} variant="text" disabled={busy||!draft.id} options={{width:420,beforeClose:closeModels,initialFocus:window.matchMedia('(pointer:fine)').matches?'[data-agent-model-search]':'.agent-model-choices'}} content={()=> <ProviderModelChoices provider={draft} request={request} locale={locale} busy={busy} contextWindowInput={contextWindowInput} change={changeModel}/>}>{translate(zh, "settings.chooseModels")}</DialogTrigger>
   </div>
   {chosen&&<div className="agent-settings-actions"><ModelPicker label={translate(zh, "settings.chooseTestModel")} providers={[draft]} selection={chosen} locale={locale} onChange={setSelection} disabled={busy}/><button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void test()}>{translate(zh, "settings.testConnection")}</button></div>}
  </section>
  {status&&<p role="status">{status}</p>}
 </form>;
}

export function ProviderManager({providers,request,locale,reload,saveOnClose}:{providers:Model[];request:Request;locale:AgentLocale;reload:()=>Promise<void>;saveOnClose:SaveOnClose}){
 const zh=locale==='zh';
 const [id,setID]=useState<string|null>(providers[0]?.id??null),[newlySaved,setNewlySaved]=useState<Model>();
 const [version,setVersion]=useState(0),[error,setError]=useState('');
 const selected=newlySaved?.id===id?newlySaved:providers.find(provider=>provider.id===id)??newProvider;
 const select=async(id:string|null)=>{
  await saveOnClose.current?.();
  setID(id);setNewlySaved(undefined);setVersion(old=>old+1);setError('');
 };
 const remove=async()=>{
  if(!selected.id||!await confirm({label:translate(zh, "settings.removeProvider"),message:selected.name,confirmLabel:translate(zh, "settings.remove"),cancelLabel:translate(zh, "settings.keep"),tone:'danger'}))return;
  try{await request('models.delete',{id:selected.id,revision:selected.revision});setID(null);setNewlySaved(undefined);setVersion(old=>old+1);await reload();}
  catch{setError(translate(zh, "settings.cannotRemoveProvider"));}
 };
 return <section className="agent-settings-manager" aria-label={translate(zh, "settings.providerConfiguration")}>
  <div className="agent-settings-actions">
   {providers.map(provider=><button key={provider.id} type="button" data-rf-variant="ghost" aria-pressed={id===provider.id} onClick={()=>void select(provider.id)}>{provider.name}</button>)}
   <button type="button" data-rf-variant="text" onClick={()=>void select(null)}><Icon name="reeflat-add"/>{translate(zh, "settings.addProvider")}</button>
  </div>
  <ProviderEditor key={version} current={selected} request={request} locale={locale} saveOnClose={saveOnClose} changed={provider=>{setNewlySaved(provider);setID(provider.id);void reload();}}/>
  {selected.id&&<button type="button" data-rf-variant="text" onClick={()=>void remove()}>{translate(zh, "settings.removeProvider")}</button>}
  {error&&<p role="alert">{error}</p>}
 </section>;
}
