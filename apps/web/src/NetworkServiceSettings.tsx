import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useId,useRef,useState} from 'react';
import {confirm,copyText,notify} from '../../../sdk/plugin/ui.js';
import {Icon} from '../../../sdk/plugin/icons-react';
import {SettingsGroup} from './SettingsGroup';
import {ExternalAgentSettings} from './ExternalAgentSettings';
import {mobileHost} from './mobile';
import {nativeInvoke,type LocalAPIInfo} from './native';
import {ServicePortSetting} from './ServicePortSetting';
import {ServiceRemoteAddressSetting} from './ServiceRemoteAddressSetting';
import type {HubConnection} from './sync-client';
export default function NetworkServiceSettings({context,locale,active}:{context?:string;locale:'zh'|'en';active:boolean}){
 const [info,setInfo]=useState<LocalAPIInfo>(),[busy,setBusy]=useState(false),[blocked,setBlocked]=useState(false),[message,setMessage]=useState('');
 const [selectedHub,setSelectedHub]=useState<HubConnection['location']>(),[mobileStatus,setMobileStatus]=useState<'loading'|'ready'|'unavailable'>('loading');
 const current=useRef(true),working=useRef(false),zh=locale==='zh',id=useId();
 const read=async()=>{
  if(working.current||!window.reeflat?.localApi)return;
  try{
   const reply=await window.reeflat.localApi.state();
   if(!reply.ok||!reply.result)throw Error();
   if(current.current){setInfo(reply.result);setMessage(blocked?'checked':'');}
  }catch{if(current.current)setMessage('unavailable');}
 };
 useEffect(()=>{current.current=true;return()=>{current.current=false;};},[]);
 useEffect(()=>{if(active)void read();},[active]);
 useEffect(()=>{
  if(!active||!context||!mobileHost)return;
  let current=true;
  void nativeInvoke<HubConnection>('platform.sync.connection.read',{context}).then(value=>{
   if(current){setSelectedHub(value.location);setMobileStatus('ready');}
  }).catch(()=>{if(current)setMobileStatus('unavailable');});
  return()=>{current=false;};
 },[active,context]);
 const configure=async(changes:{enabled?:boolean;remoteEnabled?:boolean;rotate?:boolean})=>{
  if(working.current||blocked||!window.reeflat?.localApi)return;
  working.current=true;setBusy(true);setMessage('');
  try{
   const reply=await window.reeflat.localApi.configure(changes);
   if(!reply.ok||!reply.result){if(reply.code==='port_unavailable'){setMessage('port');return;}throw Error();}
   if(current.current)setInfo(reply.result);
  }catch{if(current.current){setBlocked(true);setMessage('unconfirmed');}}
  finally{working.current=false;if(current.current)setBusy(false);}
 };
 const rotate=async()=>{if(!info||busy||blocked||!await confirm({label:translate(zh, "settings.rotateAccessToken"),message:translate(zh, "settings.connectedApplicationsWillNeedTheNewToken"),confirmLabel:translate(zh, "settings.rotateToken"),cancelLabel:translate(zh, "settings.cancel"),tone:'danger'}))return;await configure({rotate:true});};
 async function copyAddress(address:string){
  try{await copyText(address);notify(translate(zh,'settings.serviceAddressCopied'),{tone:'success',key:'service-address-copy'});}
  catch{notify(translate(zh,'settings.serviceAddressCopyFailed'),{tone:'error',key:'service-address-copy'});}
 }
 const title=translate(zh,"settings.httpMcpService");
 if(!window.reeflat?.localApi){
  const address=mobileHost?selectedHub?.address:location.origin;
  const docs=address?new URL('/api/docs/?lang='+locale,address).href:undefined;
  return <div data-rf-part="settings-groups">
   <SettingsGroup title={translate(zh,mobileHost?'sync.currentHubDevice':'settings.serviceAddress')}>
    {mobileHost?<div data-rf-part="setting-row"><strong role="status">{selectedHub?.address??translate(zh,mobileStatus==='loading'?'settings.loading2':mobileStatus==='unavailable'?'settings.networkHubUnavailable':'sync.dataHubIsNotConfigured')}</strong></div>:
     <div data-rf-part="setting-row">
      <strong>{translate(zh,'settings.servicePort')}</strong>
      <span data-rf-part="setting-path">{location.port||(location.protocol==='https:'?'443':'80')}</span>
     </div>}
    {address&&<div data-rf-part="setting-row" data-rf-layout="service-address">
     <strong>{translate(zh,mobileHost?'settings.networkAddress':'settings.dockerServiceAddress')}</strong>
     <span data-rf-part="setting-path">{address}</span>
    </div>}
    {mobileHost&&selectedHub?.remoteAddress&&<div data-rf-part="setting-row" data-rf-layout="service-address">
     <strong>{translate(zh,'settings.serviceRemoteAddress')}</strong>
     <span data-rf-part="setting-path">{selectedHub.remoteAddress}</span>
    </div>}
    {!mobileHost&&context&&<ServiceRemoteAddressSetting key={context} context={context} active={active} locale={locale}/>}
    {docs&&<div data-rf-part="setting-row" data-rf-layout="settings-link"><strong>{translate(zh,'settings.apiDocumentation')}</strong>
     <a href={docs} target="_blank" rel="noopener noreferrer">{translate(zh,'settings.openApiDocs')}<Icon name="reeflat-external-link" size={14}/></a>
    </div>}
    {!mobileHost&&<ExternalAgentSettings locale={locale} origin={location.origin}/>}
   </SettingsGroup>
  </div>;
 }
 const ready=!!info?.url&&!info?.error;
 const status=!info?(translate(zh, "settings.loading2")):info.enabled?(ready?(translate(zh, "settings.running")):(translate(zh, "settings.listenerNotReady"))):(translate(zh, "settings.off"));
 const feedback=<div data-rf-part="settings-feedback">
  {message&&<p role={message==='copied'?'status':'alert'} data-rf-ui={message==='copied'?'settings-diagnostic':undefined} data-rf-tone={message==='copied'?'success':undefined}>
   {message==='docs'?translate(zh,'settings.couldNotOpenDocs'):message==='port'?translate(zh,'settings.servicePortUnavailable'):message==='copied'?(translate(zh, "settings.accessTokenCopied")):message==='copy-failed'?(translate(zh, "settings.couldNotCopyTheAccessTokenTryAgain")):message==='unconfirmed'?(translate(zh, "settings.theChangeIsUnconfirmedYourOriginalInputIs")):message==='checked'?(translate(zh, "settings.theCurrentApiStateWasCheckedYourOriginal")):(translate(zh, "settings.cannotReadApiStateYourOriginalInputIs"))}
  </p>}
  {(blocked||message==='unavailable')&&<div data-rf-part="settings-actions">
   <button type="button" disabled={busy} onClick={()=>void read()}>{translate(zh, "settings.checkApiState")}</button>
   {blocked&&info&&message==='checked'&&<button type="button" disabled={busy} onClick={()=>{setBlocked(false);setMessage('');}}>{translate(zh, "settings.useCurrentApiState")}</button>}
  </div>}
 </div>;
 return <div data-rf-part="settings-groups">
  <SettingsGroup title={translate(zh,'settings.serviceAddress')}>
   {info&&<ServicePortSetting port={info.port} locale={locale} unavailable={!!info.error} onApplied={()=>void read()}/>}
   {info?.remoteEnabled&&<div data-rf-part="setting-row" data-rf-layout="service-address">
    <strong>{translate(zh,'settings.networkAddress')}</strong><span data-rf-part="setting-path" role="status">{info.url||translate(zh,'settings.listenerNotReady')}</span>
   </div>}
   {context&&<ServiceRemoteAddressSetting key={context} context={context} active={active} locale={locale}/>}
  </SettingsGroup>
  <SettingsGroup title={title}>
   <label data-rf-part="setting-toggle">
    <span data-rf-part="setting-copy">
     <span data-rf-part="setting-title">
      <span id={id+'-label'}>{translate(zh, "settings.allowApplicationsOnThisDevice")}</span>
      <span role="status" data-rf-ui="settings-pill" data-dot={info?.enabled||undefined} data-rf-tone={info?.enabled?(ready?'success':'warning'):undefined}>{status}</span>
     </span>
    </span>
    <input type="checkbox" role="switch" aria-labelledby={id+'-label'} disabled={busy||blocked||!info} checked={info?.enabled??false} onChange={event=>void configure({enabled:event.target.checked})}/>
   </label>
   <label data-rf-part="setting-toggle">
    <strong>{translate(zh,'settings.remoteAgentAccess')}</strong>
    <input type="checkbox" role="switch" disabled={busy||blocked||!info} checked={info?.remoteEnabled??false} onChange={event=>void configure({remoteEnabled:event.target.checked})}/>
   </label>
   {feedback}
   <div data-rf-part="setting-row" data-rf-layout="settings-link"><strong>{translate(zh,'settings.apiDocumentation')}</strong>
    <button type="button" data-rf-variant="text" disabled={!info?.enabled||!ready} onClick={()=>void window.reeflat!.localApi!.docs().then(reply=>{if(!reply.ok)setMessage('docs');}).catch(()=>setMessage('docs'))}>{translate(zh,'settings.openApiDocs')}<Icon name="reeflat-external-link" size={14}/></button>
   </div>
   {info?.enabled&&info.url&&<>
    <div data-rf-part="setting-row" data-rf-layout="api-connect">
     <strong>{translate(zh, "settings.connectApplications")}</strong>
     <div data-rf-part="settings-actions">
      <button type="button" data-rf-variant="text" disabled={busy||blocked} onClick={()=>void rotate()}>{translate(zh,"settings.rotateToken")}</button>
      <button type="button" disabled={busy} onClick={()=>void window.reeflat!.clipboard!.copyLocalToken().then(reply=>setMessage(reply.ok?'copied':'copy-failed')).catch(()=>setMessage('copy-failed'))}>{translate(zh, "settings.copyAccessToken")}</button>
     </div>
    </div>
    <dl data-rf-part="settings-addresses" data-rf-layout="api-endpoints">
     {[['MCP','/mcp'],['HTTP','/api/broker']].map(([protocol,endpoint])=>{
      const address=info.url+endpoint,copyLabel=translate(zh,'settings.copyEndpointAddress',[protocol]);
      return <div key={protocol}><dt>{protocol}</dt><dd><span>{address}</span>
       <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={copyLabel} title={copyLabel} onClick={()=>void copyAddress(address)}><Icon name="reeflat-copy" size={16}/></button>
      </dd></div>;
     })}
    </dl>
   </>}
   {info?.enabled&&info.url&&<ExternalAgentSettings locale={locale} origin={info.url}/>}

  </SettingsGroup>
 </div>;
}
