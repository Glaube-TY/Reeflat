import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useState} from 'react';
import {nativeInvoke,type PluginRow} from './native';

interface Location {id:string;write:boolean;directory:{path:string}}
type Purpose='import'|'export';

export default function ExternalFileAccess({row,locale}:{row:PluginRow;locale:'zh'|'en'}){
 const {key:pluginKey,installationId,revision}=row;
 const [locations,setLocations]=useState<Location[]>([]),[busy,setBusy]=useState(true),[error,setError]=useState(false);
 const [refresh,setRefresh]=useState(0);
 useEffect(()=>{
  let current=true;
  setBusy(true);
  void nativeInvoke<Location[]>('platform.storage.invoke',{pluginKey,operationId:'files.grants.list',input:{}})
   .then(list=>{if(current)setLocations(list);})
   .catch(()=>{if(current)setError(true);})
   .finally(()=>{if(current)setBusy(false);});
  return()=>{current=false;};
 },[pluginKey,installationId,revision,refresh]);
 const update=async(purpose:Purpose|'disconnect',replace?:string)=>{
  if(busy)return;
  setBusy(true);setError(false);
  try{
   if(purpose==='disconnect')await nativeInvoke('platform.storage.revoke',{pluginKey,id:replace});
   else await nativeInvoke('platform.storage.choose',{pluginKey,installationId,revision,purpose,replace});
  }catch{setError(true);}
  finally{setRefresh(value=>value+1);}
 };
 return <section aria-busy={busy}>
  <h3>{translate(locale,'workbench.fileLocations')}</h3>
  <div data-rf-part="settings-actions">
   <button type="button" disabled={busy} onClick={()=>void update('import')}>{translate(locale,'workbench.chooseImportSource')}</button>
   <button type="button" disabled={busy} onClick={()=>void update('export')}>{translate(locale,'workbench.chooseExportTarget')}</button>
  </div>
  {error&&<p role="alert">{translate(locale,'workbench.folderChangeFailed')} <button type="button" disabled={busy} onClick={()=>{setError(false);setRefresh(value=>value+1);}}>{translate(locale,'workbench.retry')}</button></p>}
  {!!locations.length&&<ul data-rf-part="settings-records">{locations.map(item=><li key={item.id}>
   <div data-rf-part="setting-copy">
    <strong data-rf-part="setting-path">{item.directory.path}</strong>
    <small>{translate(locale,item.write?'workbench.exportTarget':'workbench.importSource')}</small>
   </div>
   <button type="button" disabled={busy} onClick={()=>void update(item.write?'export':'import',item.id)}>{translate(locale,'workbench.changeFolder')}</button>
   <button type="button" disabled={busy} onClick={()=>void update('disconnect',item.id)}>{translate(locale,'workbench.disconnectFolder')}</button>
  </li>)}</ul>}
 </section>;
}
