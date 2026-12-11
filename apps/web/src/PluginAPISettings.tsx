import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useId,useRef,useState} from 'react';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import {nativeInvoke} from './native';
import {SettingsGroup} from './SettingsGroup';

export interface PluginAPIInfo {enabled:boolean;state:string;context:string;disabledOperations:string[];platformOperations:string[];plugins:{key:string;name:{zh:string;en:string};installationId:string;installationRevision:number;enabled:boolean;external:boolean}[]}

export function pluginAPIAccessCount(info:PluginAPIInfo,zh:boolean){
 const opened=info.enabled?info.plugins.filter(plugin=>plugin.enabled).length:0;
 return translate(zh, "settings.open", [opened, info.plugins.length]);
}
type Plugin = PluginAPIInfo['plugins'][number];
interface Change {context:string;state:string;enabled:boolean;key?:string;operation?:string;installationId?:string;installationRevision?:number}
interface Operation {key:string;description:string;safety:'read'|'routine'|'high-impact'}

function OperationAccess({plugin,locale,info,draft,disabled,blocked,change}:{plugin?:Plugin;locale:'zh'|'en';info:PluginAPIInfo;draft?:Change;disabled:boolean;blocked:boolean;change:(enabled:boolean,plugin?:Plugin,operation?:string)=>Promise<void>}){
 const zh=locale==='zh';
 const [operations,setOperations]=useState<Operation[]>(),[query,setQuery]=useState(''),[failed,setFailed]=useState(false);
 const key=plugin?.key;
 useEffect(()=>{
  let current=true;
  void nativeInvoke<Operation[]>('platform.plugins.api-access.operations',key?{key}:{}).then(rows=>{if(current)setOperations(rows);}).catch(()=>{if(current)setFailed(true);});
  return ()=>{current=false;};
 },[key]);
 const search=query.trim().toLowerCase();
 const shown=operations?.filter(operation=>(operation.key+' '+operation.description).toLowerCase().includes(search));
 const labels={read:translate(zh, "settings.apiRead"),routine:translate(zh, "settings.apiRoutine"),'high-impact':translate(zh, "settings.apiHighImpact")};
 return <section data-rf-part="settings-operation-access">
  {operations&&<label data-rf-part="settings-search"><Icon name="reeflat-search" size={16}/><input type="search" aria-label={translate(zh, "settings.searchOperations")} placeholder={translate(zh, "settings.searchOperations")} value={query} onChange={event=>setQuery(event.target.value)}/></label>}
  {!operations&&<p role={failed?'alert':'status'}>{failed?translate(zh, "settings.cannotReadPluginApiSettings"):translate(zh, "settings.loadingPluginApis")}</p>}
  {blocked&&<p role="alert">{translate(zh, "settings.checkOperationAccess")}</p>}
  <div data-rf-part="settings-operation-list">
   {shown?.map(operation=>{
    const enabled=draft?.operation===operation.key&&draft?.key===plugin?.key?draft.enabled:
     plugin?!info.disabledOperations.includes(plugin.installationId+'/'+operation.key):info.platformOperations.includes(operation.key);
    return <label data-rf-part="setting-toggle" key={operation.key}>
     <span data-rf-part="setting-copy"><span>{operation.key}</span><small>{labels[operation.safety]}{operation.description?' · '+operation.description:''}</small></span>
     <input type="checkbox" role="switch" disabled={disabled||blocked||!info.enabled||plugin?.enabled===false} checked={enabled} onChange={event=>void change(event.target.checked,plugin,operation.key)}/>
    </label>;
   })}
  </div>
 </section>;
}
export function PluginAPISettings({locale,active,onManagePlugins,onManageAssistant}:{locale:'zh'|'en';active:boolean;onManagePlugins?:()=>void;onManageAssistant?:()=>void}){
 const [info,setInfo]=useState<PluginAPIInfo>(),[busy,setBusy]=useState(false),[draft,setDraft]=useState<Change>(),[blocked,setBlocked]=useState(false),[message,setMessage]=useState<'unavailable'|'unknown'|'checked'>();
 const current=useRef(true),working=useRef(false),zh=locale==='zh';
 const [query,setQuery]=useState(''),[closedOnly,setClosedOnly]=useState(false);
 const switchIdPrefix=useId();
 const search=query.trim().toLowerCase();
 const plugins=info?.plugins.filter(plugin=>(!closedOnly||!info.enabled||!plugin.enabled)&&[plugin.key,plugin.name.zh,plugin.name.en].some(name=>name.toLowerCase().includes(search)))??[];
 useEffect(()=>{current.current=true;return()=>{current.current=false;};},[]);
 const read=async()=>{if(working.current)return;working.current=true;setBusy(true);try{const value=await nativeInvoke<PluginAPIInfo>('platform.plugins.api-access.read',{});if(current.current){setInfo(value);setMessage(blocked?'checked':undefined);}}catch{if(current.current)setMessage('unavailable');}finally{working.current=false;if(current.current)setBusy(false);}};
 useEffect(()=>{if(active)void read();},[active]);
 const change=async(enabled:boolean,plugin?:Plugin,operation?:string)=>{
  if(!info||working.current||blocked)return;
  const input:Change={context:info.context,state:info.state,enabled,operation,...(plugin?{key:plugin.key,installationId:plugin.installationId,installationRevision:plugin.installationRevision}:{})};
  working.current=true;setBusy(true);setDraft(input);setMessage(undefined);
  try{const next=await nativeInvoke<PluginAPIInfo>('platform.plugins.api-access.configure',input);if(current.current){setInfo(next);setDraft(undefined);}}catch{if(current.current){setBlocked(true);setMessage('unknown');}}finally{working.current=false;if(current.current)setBusy(false);}
 };
 const feedback=<>  {!info&&!message&&<p role="status" data-rf-part="setting-detail">{translate(zh, "settings.loadingPluginApis")}</p>}
  {message&&<div data-rf-part="settings-feedback">
   <p role="alert">{message==='checked'?(translate(zh, "settings.theCurrentStateWasCheckedYourOriginalChoice")):message==='unknown'?(translate(zh, "settings.theChangeIsUnconfirmedYourOriginalChoiceIs")):(translate(zh, "settings.cannotReadPluginApiSettings"))}</p>
   <div data-rf-part="settings-actions">
    <button type="button" disabled={busy} onClick={()=>void read()}>{translate(zh, "settings.checkState")}</button>
    {blocked&&message==='checked'&&<button type="button" disabled={busy} onClick={()=>{setDraft(undefined);setBlocked(false);setMessage(undefined);}}>{translate(zh, "settings.useCurrentState")}</button>}
   </div>
  </div>}</>;
 if(onManagePlugins)return <>
  <div data-rf-part="setting-row" data-rf-layout="settings-link"><span data-rf-part="setting-title"><span>{translate(zh,"settings.pluginApiAccess")}</span>{info&&<small data-rf-part="setting-detail">{pluginAPIAccessCount(info,zh)}</small>}</span><button type="button" data-rf-variant="text" onClick={onManagePlugins}>{translate(zh,"settings.manageAccess")}<Icon name="reeflat-chevron-right" size={14}/></button></div>
  {info&&<div data-rf-part="setting-row" data-rf-layout="settings-link"><span>{translate(zh, "settings.softwareOperations")}</span>
   <DialogTrigger label={translate(zh, "settings.softwareOperations")} variant="text" options={{width:540}} content={()=> <OperationAccess locale={locale} info={info} draft={draft} disabled={busy} blocked={blocked} change={change}/>}>{translate(zh, "settings.manageAccess")}<Icon name="reeflat-chevron-right" size={14}/></DialogTrigger>
  </div>}
  {feedback}
 </>;
 return <SettingsGroup title={translate(zh, "settings.pluginApiAccess")}>
  {onManageAssistant&&<div data-rf-part="setting-row" data-rf-layout="settings-link"><span>{translate(zh,'settings.softwareOperations')}</span>
   <button type="button" data-rf-variant="text" onClick={onManageAssistant}>{translate(zh,'settings.openAssistantSettings')}<Icon name="reeflat-chevron-right" size={14}/></button>
  </div>}
  <label data-rf-part="setting-toggle"><span>{translate(zh, "settings.allowPluginApiCalls")}</span><input type="checkbox" role="switch" disabled={!info||busy||blocked} checked={draft&&!draft.key&&!draft.operation?draft.enabled:info?.enabled??false} onChange={event=>void change(event.target.checked)}/></label>
  {feedback}
  {info&&info.plugins.length>0&&<>
   <div data-rf-part="settings-plugin-api-tools">
    <label data-rf-part="settings-search"><Icon name="reeflat-search" size={16}/><input type="search" aria-label={translate(zh, "settings.searchPlugins")} placeholder={translate(zh, "settings.searchPlugins")} value={query} onChange={event=>setQuery(event.target.value)}/></label>
    <span data-rf-part="setting-detail">{pluginAPIAccessCount(info,zh)}</span>
    <div data-rf-ui="segmented" data-rf-part="settings-segmented" role="group" aria-label={translate(zh, "settings.filterAccess")}>
     <button type="button" aria-pressed={!closedOnly} onClick={()=>setClosedOnly(false)}>{translate(zh, "settings.all")}</button>
     <button type="button" aria-pressed={closedOnly} onClick={()=>setClosedOnly(true)}>{translate(zh, "settings.off2")}</button>
    </div>
   </div>
   {plugins.length?<div data-rf-part="settings-plugin-apis" data-disabled={!info.enabled||undefined} role="group" aria-label={translate(zh, "settings.perPluginApis")}>
    {plugins.map(plugin=>{
     const switchId=switchIdPrefix+'-'+plugin.installationId;
     return <div data-rf-part="setting-row" key={plugin.installationId}>
      <label data-rf-part="setting-copy" htmlFor={switchId}><span data-rf-part="setting-title">
       <span title={plugin.name[locale]}>{plugin.name[locale]}</span>{!plugin.external&&<small data-rf-ui="settings-pill">{translate(zh, "settings.builtInAssistantOnly")}</small>}
      </span></label>
      <DialogTrigger label={translate(zh, "settings.operationAccess")+' · '+plugin.name[locale]} variant="ghost" size="icon" options={{width:540}} content={()=> <OperationAccess plugin={plugin} locale={locale} info={info} draft={draft} disabled={busy} blocked={blocked} change={change}/>}>
       <Icon name="reeflat-settings" size={16}/>
      </DialogTrigger>
      <label data-rf-part="settings-plugin-api-switch">
       <input id={switchId} type="checkbox" role="switch" disabled={busy||blocked||!info.enabled} checked={draft?.installationId===plugin.installationId&&!draft.operation?draft.enabled:plugin.enabled} onChange={event=>void change(event.target.checked,plugin)}/>
      </label>
     </div>;
    })}
   </div>:<p role="status" data-rf-part="setting-detail">{translate(zh, "settings.noMatchingPlugins")}</p>}
  </>}
 </SettingsGroup>;
}
