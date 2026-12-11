import {useEffect,useState} from 'react';
import {translate,type Language} from '../../../packages/i18n/messages.mts';
import {mobileHost,mobileNetworkProxyMode} from './mobile';
import {tauriCall} from './tauri-host';
import {SettingsGroup} from './SettingsGroup';
import type {NetworkProxyMode} from './native';

async function networkMode(mode?:NetworkProxyMode){
 const result=mobileHost?(await mobileNetworkProxyMode(mode)).mode:
  (await tauriCall<NetworkProxyMode>(mode?'network.proxy.write':'network.proxy.read',mode?{mode}:{})).result;
 if(result!=='auto'&&result!=='direct')throw Error('network_mode_unavailable');
 return result;
}

export default function NetworkProxySettings({locale}:{locale:Language}){
 const [mode,setMode]=useState<NetworkProxyMode>(),[busy,setBusy]=useState(false),[failed,setFailed]=useState(false);
 useEffect(()=>{
  let current=true;
  void networkMode().then(value=>{if(current)setMode(value);}).catch(()=>{if(current)setFailed(true);});
  return()=>{current=false;};
 },[]);
 const choose=async(value:NetworkProxyMode)=>{
  setBusy(true);
  setFailed(false);
  try{setMode(await networkMode(value));}
  catch{setFailed(true);}
  finally{setBusy(false);}
 };
 return <SettingsGroup title={translate(locale,'settings.outboundNetwork')}>
  <label data-rf-part="setting-row"><span>{translate(locale,'settings.networkProxyMode')}</span>
   <select value={mode??''} disabled={!mode||busy} onChange={event=>void choose(event.target.value as NetworkProxyMode)}>
    {!mode&&<option value="">{translate(locale,'settings.loading2')}</option>}
    <option value="auto">{translate(locale,'settings.proxyAuto')}</option>
    <option value="direct">{translate(locale,'settings.proxyDirect')}</option>
   </select>
  </label>
  {failed&&<p role="alert">{translate(locale,'settings.networkModeUnavailable')}</p>}
 </SettingsGroup>;
}
