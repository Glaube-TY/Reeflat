import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useRef,useState} from 'react';
import type {LoginItemState,Reply,StartupBehavior,UIZoomPreference,WindowPreferences} from './native';
import {SettingSelect} from './SettingSelect';

const zoomOptions=['80','90','100','110','125','150'].map(value=>({value,label:value+'%'}));

function DesktopSettings({locale,active}:{locale:'zh'|'en';active:boolean}){
 const controls=window.reeflat?.windowControls;
 const [zoom,setZoom]=useState<UIZoomPreference>(),[login,setLogin]=useState<LoginItemState>();
 const [busy,setBusy]=useState(false),[error,setError]=useState(false);
 const changing=useRef(false);
 const read=async()=>{
  if(!controls||changing.current)return;
  const [scale,startup]=await Promise.allSettled([controls.zoom(),controls.loginItem()]);
  if(scale.status==='fulfilled'&&scale.value.ok)setZoom(scale.value.result);
  if(startup.status==='fulfilled'&&startup.value.ok)setLogin(startup.value.result);
  setError(scale.status!=='fulfilled'||!scale.value.ok||startup.status!=='fulfilled'||!startup.value.ok);
 };
 useEffect(()=>controls?.onZoom(setZoom),[controls]);
 useEffect(()=>{
  if(!active)return;
  const refresh=()=>void read();
  refresh();
  window.addEventListener('focus',refresh);
  return()=>window.removeEventListener('focus',refresh);
 },[active,controls]);
 const save=async<T,>(write:()=>Promise<Reply<T>>,update:(value:T)=>void)=>{
  if(changing.current)return;
  changing.current=true;setBusy(true);setError(false);
  try{
   const reply=await write();
   if(!reply.ok||reply.result===undefined)throw Error('unconfirmed');
   update(reply.result);
  }catch{setError(true);}
  finally{changing.current=false;setBusy(false);}
 };
 if(!controls)return null;
 return <>
  <SettingSelect id="ui-zoom" label={translate(locale,'settings.uiZoom')} value={String(zoom?.value??100)}
   options={zoomOptions} disabled={!zoom||busy} onChange={value=>{
    if(zoom)void save(()=>controls.configureZoom({value:Number(value),state:zoom.state}),setZoom);
   }}/>
  {login?.supported&&<label data-rf-part="setting-toggle">
   <span data-rf-part="setting-copy"><span>{translate(locale,'settings.openAtLogin')}</span>
    {login.requested&&!login.enabled&&<small>{translate(locale,'settings.loginItemDisabled')}</small>}
   </span>
   <input type="checkbox" role="switch" aria-label={translate(locale,'settings.openAtLogin')} checked={login.requested} disabled={busy}
    onChange={event=>{const enabled=event.currentTarget.checked;void save(()=>controls.configureLoginItem(enabled),setLogin);}}/>
  </label>}
  {error&&<div data-rf-part="settings-feedback" role="alert">
   <p>{translate(locale,'settings.windowSettingsAreUnconfirmedCheckTheCurrentState')}</p>
   <button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void read()}>{translate(locale,'settings.checkState')}</button>
  </div>}
 </>;
}

export function WindowSettings({locale,active}:{locale:'zh'|'en';active:boolean}){
 const [value,setValue]=useState<WindowPreferences>(),[busy,setBusy]=useState(false),[draft,setDraft]=useState<Pick<WindowPreferences,'startupBehavior'|'minimizeToTray'>>(),[blocked,setBlocked]=useState(false),[error,setError]=useState(false);
 const alive=useRef(true),working=useRef(false),zh=locale==='zh',controls=window.reeflat?.windowControls;
 useEffect(()=>{alive.current=true;return()=>{alive.current=false;};},[]);
 const read=async()=>{if(!controls||working.current)return;working.current=true;setBusy(true);try{const reply=await controls.settings();if(!reply.ok||!reply.result)throw Error('unavailable');if(alive.current){setValue(reply.result);setError(false);}}catch{if(alive.current)setError(true);}finally{working.current=false;if(alive.current)setBusy(false);}};
 useEffect(()=>{if(active)void read();},[active]);
 const change=async(patch:Partial<Pick<WindowPreferences,'minimizeToTray'|'startupBehavior'>>)=>{if(!controls||!value||working.current||blocked)return;working.current=true;setBusy(true);const next={...value,...patch};setDraft(next);try{const reply=await controls.configure(next);if(!reply.ok||!reply.result)throw Error('unconfirmed');if(alive.current){setValue(reply.result);setDraft(undefined);setError(false);}}catch{if(alive.current){setBlocked(true);setError(true);}}finally{working.current=false;if(alive.current)setBusy(false);}};
 if(!controls)return null;
 return <><label data-rf-part="setting-toggle"><span>{translate(zh, "settings.minimizeToTray")}</span><input type="checkbox" role="switch" checked={draft?.minimizeToTray??value?.minimizeToTray??false} disabled={!value||busy||blocked} onChange={event=>void change({minimizeToTray:event.target.checked})}/></label>
  <SettingSelect<StartupBehavior> id="startup-behavior" label={translate(locale,'settings.startupBehavior')} value={draft?.startupBehavior??value?.startupBehavior??'restore-last'} disabled={!value||busy||blocked} options={[
   {value:'restore-last',label:translate(locale,'settings.startupRestore')},
   {value:'choose-space',label:translate(locale,'settings.startupChoose')}
  ]} onChange={startupBehavior=>void change({startupBehavior})}/>
  <DesktopSettings locale={locale} active={active}/>
  {(error||blocked)&&<div data-rf-part="settings-feedback">
   {error&&<p role="alert">{translate(zh, "settings.windowSettingsAreUnconfirmedCheckTheCurrentState")}</p>}
   <div data-rf-part="settings-actions">
    {error&&<button type="button" disabled={busy} onClick={()=>void read()}>{translate(zh, "settings.checkState")}</button>}
    {blocked&&!error&&<button type="button" onClick={()=>{setDraft(undefined);setBlocked(false);}}>{translate(zh, "settings.useCurrentState")}</button>}
   </div>
  </div>}
 </>;
}
