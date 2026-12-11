import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useRef,useState} from 'react';
import {SettingsGroup} from './SettingsGroup';
import {Icon} from '../../../sdk/plugin/icons-react';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {nativeInvoke,type PluginRow} from './native';
interface Grant {id:string;write:boolean;directory:{path:string}}
export default function ExternalFileAccess({records,locale,active}:{records:PluginRow[];locale:'zh'|'en';active:boolean}){
 const eligible=records.filter(row=>row.installed&&row.enabled&&row.registered&&row.requiredCapabilities?.includes('files.own.read'));
 const [plugin,setPlugin]=useState(''),[grants,setGrants]=useState<Grant[]>([]),[write,setWrite]=useState(false),[busy,setBusy]=useState(false),[loading,setLoading]=useState(false),[error,setError]=useState(false);
 const generation=useRef(0),selection=useRef(''),current=useRef(true),zh=locale==='zh';
 useEffect(()=>{current.current=true;return()=>{current.current=false;generation.current++;};},[]);
 const reload=async(key=selection.current)=>{if(!key||key!==selection.current)return;const own=++generation.current;setLoading(true);setError(false);try{const next=await nativeInvoke<Grant[]>('platform.storage.invoke',{pluginKey:key,operationId:'files.grants.list',input:{}});if(current.current&&own===generation.current&&key===selection.current)setGrants(next);}catch{if(current.current&&own===generation.current&&key===selection.current)setError(true);}finally{if(current.current&&own===generation.current&&key===selection.current)setLoading(false);}};
 useEffect(()=>{if(active&&window.reeflat?.fileAccess){const selected=eligible.find(row=>row.key===plugin)?.key||eligible[0]?.key;if(selected){if(selected!==plugin)setGrants([]);selection.current=selected;setPlugin(selected);void reload(selected);}else{generation.current++;selection.current='';setPlugin('');setGrants([]);setLoading(false);}}},[active,records]);
 const canWrite=!!eligible.find(row=>row.key===plugin)?.requiredCapabilities.includes('files.own.write');
 const title=translate(zh, "workbench.fileAccess");
 if(!window.reeflat?.fileAccess)return <SettingsGroup title={title}>
  <div data-rf-part="setting-row">
   <span data-rf-part="setting-icon"><Icon name="reeflat-folder-open"/></span>
   <div data-rf-part="setting-copy"><strong>{translate(zh, "workbench.externalFolderPermissions")}</strong><p>{translate(zh, "workbench.thisClientDoesNotSupportExternalFolderPermissions")}</p></div>
  </div>
 </SettingsGroup>;
 const feedback=error&&<div data-rf-part="settings-feedback">
  <p role="alert">{translate(zh, "workbench.accessCouldNotBeConfirmedTheExistingList")}</p>
  <div data-rf-part="settings-actions"><button type="button" disabled={busy||loading} onClick={()=>void reload()}>{translate(zh, "workbench.checkPermissions")}</button></div>
 </div>;
 const grant=async()=>{if(busy)return;setBusy(true);setError(false);try{const reply=await window.reeflat!.fileAccess!.grant(plugin,write&&canWrite);if(!reply.ok)throw Error('Access unconfirmed');await reload();}catch{if(current.current)setError(true);}finally{if(current.current)setBusy(false);}};
 return <SettingsGroup title={title}>
  <div data-rf-part="setting-row">
   <label htmlFor="file-access-plugin">{translate(zh, "workbench.plugin")}</label>
   <select id="file-access-plugin" value={plugin} disabled={busy||!eligible.length} onChange={event=>{selection.current=event.target.value;setPlugin(event.target.value);setGrants([]);void reload(event.target.value);}}>
    {eligible.map(row=><option key={row.key} value={row.key}>{row.name[locale]}</option>)}
   </select>
  </div>
  <div data-rf-part="setting-row">
   <strong>{translate(zh, "workbench.authorizedFolders")}</strong>
   <DialogTrigger label={translate(zh, "workbench.authorizeExternalFolder")} disabled={busy||!plugin} options={{width:520}} content={<section data-rf-part="settings-editor" data-rf-settings-editor>
    <h3>{translate(zh, "workbench.authorizeExternalFolder")}</h3>
    <p data-rf-ui="help">{eligible.find(row=>row.key===plugin)?.name[locale]}</p>
    {feedback}
    <label data-rf-part="setting-toggle">
     <span data-rf-part="setting-copy">
      <span id="file-access-write-label">{translate(zh, "workbench.allowWritingAndDeleting")}</span>
      <small id="file-access-write-help">{translate(zh, "workbench.readOnlyByDefaultThisOptionAppliesTo")}</small>
     </span>
     <input type="checkbox" role="switch" aria-labelledby="file-access-write-label" aria-describedby="file-access-write-help" checked={write&&canWrite} disabled={busy||!canWrite} onChange={event=>setWrite(event.target.checked)}/>
    </label>
    <div data-rf-part="settings-actions"><button type="button" data-rf-variant="primary" disabled={busy||!plugin} onClick={()=>void grant()}>{translate(zh, "workbench.chooseFolder")}</button></div>
   </section>}><Icon name="reeflat-add"/>{translate(zh, "workbench.authorizeFolder")}</DialogTrigger>
  </div>
  {feedback}
  {loading&&<p role="status" data-rf-part="setting-detail">{translate(zh, "workbench.loadingPermissions")}</p>}
  {!loading&&!grants.length&&!error&&<p data-rf-part="setting-detail">{eligible.length?(translate(zh, "workbench.thisPluginHasNoExternalFolderPermissions")):(translate(zh, "workbench.enableAPluginWithFileAccessToAuthorize"))}</p>}
  {grants.length>0&&<ul data-rf-part="settings-records">{grants.map(item=><li key={item.id}>
   <div data-rf-part="setting-copy">
    <strong data-rf-part="setting-path">{item.directory.path}</strong>
    <small>{item.write?(translate(zh, "workbench.readAndWrite")):(translate(zh, "workbench.readOnly"))}</small>
   </div>
   <button type="button" data-rf-variant="ghost" data-rf-tone="danger" disabled={busy} onClick={()=>{setBusy(true);void nativeInvoke('platform.storage.revoke',{pluginKey:plugin,id:item.id}).then(()=>reload()).catch(()=>setError(true)).finally(()=>setBusy(false));}}>{translate(zh, "workbench.revokeAccess")}</button>
  </li>)}</ul>}
 </SettingsGroup>;
}
