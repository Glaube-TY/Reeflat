import {useEffect,useState} from 'react';
import {translate,type MessageKey,type Language,type LanguagePreference} from '../../../packages/i18n/messages.mts';
import {confirm,copyText,notify} from '../../../sdk/plugin/ui.js';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import {copyMobileApplicationDiagnostics,mobileApplicationDiagnostics,mobileHost,openMobileLink,saveMobileAttachment} from './mobile';
import {tauriCall,tauriHost} from './tauri-host';
import type {ApplicationUpdate,NetworkDiagnostic,ReleaseChannel,UpdateChoice,UpdateRequest} from './native';
import {SettingSelect} from './SettingSelect';
import {UpdateDetails} from './UpdateDetails';
import {dismissPostUpdate,requestUpdate,updateLogs,useUpdate} from './updates';

type Row=[MessageKey,string];
const releasePage={target:'releases',label:'settings.releasePage',href:'https://github.com/Glaube-TY/Reeflat/releases'} as const;
const productLinks=[
 releasePage,
 {target:'repository',label:'settings.projectRepository',href:'https://github.com/Glaube-TY/Reeflat'},
 {target:'issues',label:'settings.issueTracker',href:'https://github.com/Glaube-TY/Reeflat/issues'},
] as const;

async function openProductLink(link:typeof productLinks[number]){
 if(mobileHost)await openMobileLink(link.href);
 else if(!(await tauriCall('application.open-product-link',{target:link.target})).ok)throw Error('link_unavailable');
}

const routeStages={ok:'settings.networkComplete',empty:'settings.networkEmpty',connect:'settings.networkConnect',trust:'settings.networkTrust',http:'settings.networkHttp',response:'settings.networkResponse',manifest:'settings.networkManifest',conflict:'settings.networkConflict',stale:'settings.networkStale','proxy-auth':'settings.networkProxyAuth','rate-limit':'settings.networkRateLimit','page-limit':'settings.networkResponse'} as const;
function describeRoute(route:NetworkDiagnostic|undefined,locale:Language){
 if(route?.purpose!=='update'||!Object.hasOwn(routeStages,route.stage)||!Number.isFinite(route.elapsedMs)||route.elapsedMs<0||route.elapsedMs>600000)return;
 const source=route.source==='r2'?'R2':route.source==='github'?'GitHub':undefined;
 const line=route.route==='proxy'?translate(locale,'settings.networkSystemProxy'):route.route==='direct'?translate(locale,'settings.proxyDirect'):undefined;
 const channel=route.channel==='stable'||route.channel==='preview'?route.channel:undefined;
 return [channel,source,line,translate(locale,routeStages[route.stage as keyof typeof routeStages]),Math.round(route.elapsedMs)+' ms'].filter(Boolean).join(' · ');
}
const editionLabels={development:'settings.editionDevelopment',installed:'settings.editionInstalled',portable:'settings.editionPortable'} as const;
const versionNumber=(value:unknown)=>typeof value==='string'&&/^\d{1,6}(?:\.\d{1,8}){0,3}$/.test(value)?value:undefined;
const releaseVersion=(value:unknown)=>typeof value==='string'&&/^(?:0|[1-9]\d{0,8})(?:\.(?:0|[1-9]\d{0,8})){2}(?:-rc\.[1-9]\d{0,8})?$/.test(value)?value:undefined;
const webViewPackage=(value:unknown)=>typeof value==='string'&&value.length<=96&&/^(?:[a-z][a-z0-9_]*\.)+[a-z][a-z0-9_]*$/i.test(value)?value:undefined;
function browserRuntime(){
 for(const [token,name] of [['Edg','Edge'],['Chrome','Chromium'],['Firefox','Firefox'],['Version','Safari']]){
  const version=versionNumber(navigator.userAgent.match(new RegExp(token+'/([\\d.]+)'))?.[1]);
  if(version)return name+' '+version;
 }
}
function browserSystem(){
 const userAgent=navigator.userAgent;
 if(/\bAndroid\b/.test(userAgent))return 'Android';
 if(/\b(?:iPad|iPhone)\b/.test(userAgent))return 'iOS';
 if(/\bWindows\b/.test(userAgent))return 'Windows';
 if(/\bMacintosh\b/.test(userAgent))return 'macOS';
 if(/\bLinux\b/.test(userAgent))return 'Linux';
}

async function readDiagnostics(){
 const application=window.reeflat?.application;
 const buildRequest=fetch(new URL('build-info.json',document.baseURI)).then(async response=>response.ok?await response.json() as {version?:unknown;commit?:unknown;kernel?:unknown;channel?:unknown}:undefined).catch(()=>undefined);
 const [build,desktop,mobile]=await Promise.all([
  buildRequest,
  application?.diagnostics(),
  mobileHost?mobileApplicationDiagnostics():undefined
 ]);
 if(application&&!desktop?.ok)throw Error('diagnostics_unavailable');
 const rows:Row[]=[];
 const add=(key:MessageKey,value:string|undefined)=>{if(value)rows.push([key,value]);};
 add('settings.diagnosticPlatform',application?'Windows':mobileHost?'Android':'NAS Docker');
 const version=releaseVersion(desktop?.result?.version??mobile?.version??build?.version);
 add('settings.softwareVersion',version);
 add('settings.releaseChannel',version?.includes('-rc.')?'preview':undefined);
 add('settings.hostEdition',desktop?.result?.edition&&Object.hasOwn(editionLabels,desktop.result.edition)?desktop.result.edition:undefined);
 add('settings.buildCommit',typeof build?.commit==='string'&&/^[a-f0-9]{12}$/.test(build.commit)?build.commit:undefined);
 const go=typeof build?.kernel==='string'&&/^go\d+\.\d+\.\d+$/.test(build.kernel)?build.kernel:undefined;
 const mobileKernel=versionNumber(mobile?.kernelVersion);
 add('settings.kernelVersion',mobileKernel?[mobileKernel,go].filter(Boolean).join(' · '):go);
 if(desktop?.result){
  const tauri=versionNumber(desktop.result.tauri),webview2=versionNumber(desktop.result.webview2);
  add('settings.systemVersion',versionNumber(desktop.result.system));
  add('settings.browserRuntime',[tauri&&'Tauri '+tauri,webview2&&'WebView2 '+webview2].filter(Boolean).join(' · '));
 }else if(mobile){
  const provider=webViewPackage(mobile.webViewPackage),version=versionNumber(mobile.webViewVersion);
  add('settings.systemVersion',versionNumber(mobile.system));
  add('settings.webViewVersion',provider&&version?provider+' '+version:undefined);
 }else{
  add('settings.systemVersion',browserSystem());
  add('settings.browserRuntime',browserRuntime());
 }
 return {rows,route:desktop?.result?.network??mobile?.network};
}

function LicenseIndex({locale}:{locale:Language}){
 const [files,setFiles]=useState<string[]>([]),[text,setText]=useState(''),[error,setError]=useState(false);
 const [selected,setSelected]=useState('');
 useEffect(()=>{
  const load=new AbortController();
  void fetch(new URL('licenses/index.json',document.baseURI),{signal:load.signal}).then(async reply=>{
   if(!reply.ok)throw Error('licenses_unavailable');
   const index:unknown=await reply.json();
   if(!Array.isArray(index)||!index.every(file=>typeof file==='string'&&/^[a-z\d._-]+$/i.test(file)))throw Error('licenses_unavailable');
   setFiles(index);
  }).catch(()=>{if(!load.signal.aborted)setError(true);});
  return()=>load.abort();
 },[]);
 useEffect(()=>{
  if(!selected)return;
  const load=new AbortController();
  setText('');setError(false);
  void fetch(new URL('licenses/'+selected,document.baseURI),{signal:load.signal}).then(reply=>{
   if(!reply.ok)throw Error('licenses_unavailable');
   return reply.text();
  }).then(value=>{if(!load.signal.aborted)setText(value);}).catch(()=>{if(!load.signal.aborted)setError(true);});
  return()=>load.abort();
 },[selected]);
 return <>
  {files.length>0&&<div data-rf-part="settings-actions">
   <label htmlFor="reeflat-license-file">{translate(locale,'settings.licenses')}</label>
   <select id="reeflat-license-file" value={selected} onChange={event=>setSelected(event.currentTarget.value)}>
    <option value="" disabled>{translate(locale,'settings.chooseLicense')}</option>
    {files.map(file=><option key={file} value={file}>{file==='LICENSE'?'Reeflat · AGPL-3.0-only':file==='sdk-plugin-LICENSE'?'Reeflat Plugin SDK · MIT':file==='sdk-theme-LICENSE'?'Reeflat Theme SDK · MIT':file}</option>)}
   </select>
  </div>}
  {text&&<textarea data-rf-part="diagnostic-preview" aria-label={translate(locale,'settings.licenses')} rows={14} value={text} readOnly/>}
  {error&&<p role="alert">{translate(locale,'settings.licensesUnavailable')}</p>}
 </>;
}

function BootNotice({locale,notice}:{locale:Language;notice:NonNullable<ApplicationUpdate['postUpdate']>}){
 const keys={incomplete:'settings.bootIncomplete',verified:'settings.bootVerified',safe_mode_manual:'settings.bootManual',safe_mode_automatic:'settings.bootAutomatic'} as const;
 return <div data-rf-part="setting-row" data-post-update={notice.outcome}>
  <span role="status">{translate(locale,keys[notice.outcome],[notice.targetVersion,notice.fromVersion])}</span>
  <button type="button" data-rf-variant="text" onClick={dismissPostUpdate}>{translate(locale,'settings.dismissBoot')}</button>
 </div>;
}

function UpdateControls({locale,snapshot}:{locale:Language;snapshot:ApplicationUpdate}){
 const [working,setWorking]=useState(false),[error,setError]=useState<MessageKey>();
 const {offer,phase,preferences,channel,taskId,code}=snapshot;
 const {frequency,state,skippedVersion}=preferences;
 const disabled=working||['checking','downloading','verifying','installing','restart_required'].includes(phase);
 const t=(key:MessageKey)=>translate(locale,key);
 const run=async(request:UpdateRequest)=>{
  const cancel=request.action==='cancel';
  if(disabled&&!cancel)return;
  if(!cancel)setWorking(true);
  setError(undefined);
  try{await requestUpdate(request);}
  catch(reason){
   if(!cancel)setError(reason instanceof Error&&reason.message==='update_drafts_pending'?'settings.updateDraftsPending':'settings.updateUnavailable');
   void requestUpdate({action:'snapshot'}).catch(()=>{});
  }finally{if(!cancel)setWorking(false);}
 };
 const change=(choice:Partial<UpdateChoice>)=>void run({action:'configure',preferences:{channel,frequency,skippedVersion,state,...choice}});
 const chooseChannel=async(value:ReleaseChannel)=>{
  if(value==='preview'&&!await confirm({label:t('settings.updateChoosePreview'),message:t('settings.updatePreviewRisk'),confirmLabel:t('settings.updateChoosePreview'),cancelLabel:t('settings.updateCancel')}))return;
  change({channel:value});
 };
 const skipped=offer&&offer.version===skippedVersion;
 const ready=phase==='ready',downloading=phase==='downloading',retry=phase==='failed'||phase==='cancelled';
 const status:Partial<Record<ApplicationUpdate['phase'],MessageKey>>={
  checking:'settings.updateChecking',current:'settings.updateCurrent',ahead:'settings.updateNoNewerStable',
  empty:channel==='preview'?'settings.updateNoPreview':'settings.updateNoStable',unavailable:'settings.updateUnavailable',
  downloading:'settings.updateDownloading',verifying:'settings.updateVerifying',cancelled:'settings.updateCancelled',installing:'settings.updateSaving',
  handoff:'settings.updateHandoff',ready:code==='permission'?'settings.updateAllowInstall':'settings.updateReady',
  failed:code==='update_download_failed'?'settings.updateDownloadFailed':'settings.updateUnavailable'
 };
 if(phase==='restart_required')return <p role="alert" data-rf-part="setting-detail">{t('settings.updateRestartRequired')}</p>;
 const guidance:Partial<Record<string,MessageKey>>={
  update_snapshot_failed:'settings.updateSnapshotFailed',update_drain_timeout:'settings.updateDrainTimeout',
  insufficient_storage:'settings.updateStorage',update_drafts_pending:'settings.updateDraftsPending',upgrade_required:'settings.updateUpgradeRequired',update_unavailable:'settings.updateUnavailable'
 };
 const message=error??guidance[code??'']??status[phase];
 const frequencies={manual:'settings.updateManual',startup:'settings.updateStartup',daily:'settings.updateDaily',weekly:'settings.updateWeekly'} as const;
 const actionable=offer&&phase!=='handoff';
 return <>
  <div data-rf-part="update-options">
   <SettingSelect id="update-frequency" label={t('settings.updateFrequency')} value={frequency} disabled={disabled}
    options={(Object.keys(frequencies) as (keyof typeof frequencies)[]).map(value=>({value,label:t(frequencies[value])}))}
    onChange={value=>change({frequency:value})}/>
   <SettingSelect<ReleaseChannel> id="update-channel" label={t('settings.updateChannel')} value={channel} disabled={disabled}
    options={[{value:'stable',label:t('settings.releaseStable')},{value:'preview',label:t('settings.releasePreview')}]}
    onChange={value=>void chooseChannel(value)}/>
  </div>
  <UpdateDetails locale={locale} snapshot={snapshot}/>
  <div data-rf-part="settings-actions" data-rf-layout="about-update">
   {actionable&&<button type="button" data-rf-variant="primary" disabled={!downloading&&disabled} onClick={()=>downloading
    ?void run({action:'cancel',taskId})
    :offer.installable
    ?void run({action:ready?'install':'download',taskId,channel,version:offer.version})
    :void openProductLink(releasePage).catch(()=>setError('settings.productLinkUnavailable'))}>
    {t(downloading?'settings.cancelDownload':!offer.installable?'settings.openReleases':ready?'settings.saveAndUpdate':retry?'settings.retryDownload':'settings.downloadUpdate')}
   </button>}
   {!ready&&<button type="button" data-rf-variant={actionable?'ghost':'primary'} disabled={disabled} onClick={()=>void run({action:'check'})}>{t('settings.checkUpdates')}</button>}
   {actionable&&!ready&&<button type="button" data-rf-variant="ghost" disabled={disabled} onClick={()=>change({skippedVersion:skipped?'':offer.version})}>{t(skipped?'settings.updateUnskip':'settings.updateSkip')}</button>}
  </div>
  {message&&<p role="status">{t(message)}</p>}
 </>;
}

export default function AboutDiagnostics({locale,preference}:{locale:Language;preference:LanguagePreference}){
 const [rows,setRows]=useState<Row[]>(),[failed,setFailed]=useState(false),[route,setRoute]=useState<NetworkDiagnostic>();
 useEffect(()=>{
  let current=true;
  void readDiagnostics().then(value=>{if(current){setRows(value.rows);setRoute(previous=>previous??value.route);}}).catch(()=>{if(current)setFailed(true);});
  return()=>{current=false;};
 },[]);
 const displayValue=(key:MessageKey,value:string)=>key==='settings.releaseChannel'&&value==='preview'?translate(locale,'settings.releasePreview'):
  key==='settings.hostEdition'&&Object.hasOwn(editionLabels,value)?translate(locale,editionLabels[value as keyof typeof editionLabels]):value;
 const snapshot=useUpdate();
 const [logs,setLogs]=useState('');
 useEffect(()=>{
  let active=true;
  if(snapshot&&!['checking','downloading','installing'].includes(snapshot.phase)){
   void updateLogs().then(value=>{if(active)setLogs(value);}).catch(()=>{if(active)setLogs('');});
  }
  return()=>{active=false;};
 },[snapshot]);
 const routeText=describeRoute(snapshot?.diagnostic??route,locale);
 const summary=rows?[...rows,...(routeText?[['settings.updateRoute',routeText] as Row]:[]),['workbench.language',preference+' / '+locale] as Row].map(([key,value])=>translate(locale,key)+' — '+displayValue(key,value)).join('\n')+(logs?'\n\n'+translate(locale,'settings.updateLog')+'\n'+logs:''):'';
 const version=rows?.find(([key])=>key==='settings.softwareVersion')?.[1];
 const preview=rows?.some(([key,value])=>key==='settings.releaseChannel'&&value==='preview');
 const copy=async()=>{
  if(!summary)return;
  try{
   if(mobileHost)await copyMobileApplicationDiagnostics(summary);
   else await copyText(summary);
   notify(translate(locale,'settings.diagnosticsCopied'),{tone:'success',key:'diagnostics-copy'});
  }catch{notify(translate(locale,'settings.diagnosticsCopyFailed'),{tone:'error',key:'diagnostics-copy'});}
 };
 const exportSummary=async()=>{
  if(!summary)return;
  const name='reeflat-diagnostics.txt',bytes=new TextEncoder().encode(summary+'\n');
  if(mobileHost){
   try{await saveMobileAttachment(name,bytes);}catch{notify(translate(locale,'settings.diagnosticsExportFailed'),{tone:'error',key:'diagnostics-export'});}
   return;
  }
  const url=URL.createObjectURL(new Blob([bytes],{type:'text/plain;charset=utf-8'}));
  const link=Object.assign(document.createElement('a'),{href:url,download:name});
  document.body.appendChild(link);link.click();link.remove();
  window.setTimeout(()=>URL.revokeObjectURL(url),1000);
 };
 const openLogs=window.reeflat?.application?.openLogs;
 return <div data-rf-part="about-content">
  <section aria-labelledby="about-product-name">
   <header data-rf-part="about-brand">
    <Icon name="reeflat-logo" size={36} defaultOnly/>
    <div><h2 id="about-product-name">Reeflat</h2><p>{translate(locale,'settings.aboutDescription')}</p></div>
   </header>
   {version&&<p data-rf-part="about-version"><span>{translate(locale,'settings.softwareVersion')} {version}</span>{preview&&<span data-rf-ui="badge" data-rf-size="sm">{translate(locale,'settings.releasePreview')}</span>}</p>}
   {snapshot?.postUpdate&&<BootNotice locale={locale} notice={snapshot.postUpdate}/>}
   {tauriHost||mobileHost?snapshot?<UpdateControls locale={locale} snapshot={snapshot}/>:<p role="status">{translate(locale,'settings.updateUnavailable')}</p>:<>
    {rows?.filter(([key])=>key==='settings.buildCommit'||key==='settings.kernelVersion').map(([key,value])=><p key={key} data-rf-part="about-version">{translate(locale,key)} {value}</p>)}
    <UpdateDetails locale={locale}/>
   </>}
  </section>
  <section aria-labelledby="about-resources">
   <h3 id="about-resources">{translate(locale,'settings.aboutResources')}</h3>
   <ul data-rf-part="about-links">
    {productLinks.map(link=>{
     const contents=<><span>{translate(locale,link.label)}</span><Icon name="reeflat-external-link"/></>;
     return <li key={link.target}>{tauriHost||mobileHost
      ?<button type="button" data-rf-variant="ghost" onClick={()=>void openProductLink(link).catch(()=>notify(translate(locale,'settings.productLinkUnavailable'),{tone:'error',key:'product-link'}))}>{contents}</button>
      :<a href={link.href} target="_blank" rel="noopener noreferrer">{contents}</a>}
     </li>;
    })}
    <li><DialogTrigger variant="ghost" label={translate(locale,'settings.licenses')} content={()=> <LicenseIndex locale={locale}/>}>
     <span>{translate(locale,'settings.licenses')}</span><Icon name="reeflat-chevron-right"/>
    </DialogTrigger></li>
   </ul>
  </section>
  <section aria-labelledby="about-support">
   <h3 id="about-support">{translate(locale,'settings.aboutSupport')}</h3>
   {failed&&<p role="alert">{translate(locale,'settings.diagnosticsUnavailable')}</p>}
   <div data-rf-part="settings-actions">
    <button type="button" disabled={!rows} onClick={()=>void copy()}>{translate(locale,'settings.copyDiagnostics')}</button>
    <DialogTrigger disabled={!rows} label={translate(locale,'settings.previewDiagnostics')} options={{initialFocus:'h3'}} content={()=> <>
     <h3 tabIndex={-1}>{translate(locale,'settings.previewDiagnostics')}</h3>
     <pre data-rf-part="diagnostic-preview" tabIndex={0} aria-label={translate(locale,'settings.previewDiagnostics')}>{summary}</pre>
     <div data-rf-part="settings-actions">
      <button type="button" onClick={()=>void copy()}>{translate(locale,'settings.copyDiagnostics')}</button>
      <button type="button" onClick={()=>void exportSummary()}>{translate(locale,'settings.exportDiagnostics')}</button>
     </div>
    </>}>{translate(locale,'settings.previewDiagnostics')}</DialogTrigger>
    {openLogs&&<button type="button" onClick={()=>void openLogs().then(reply=>{if(!reply.ok)throw Error('logs_unavailable');}).catch(()=>notify(translate(locale,'settings.openLogsFailed'),{tone:'error',key:'open-logs'}))}>{translate(locale,'settings.openLogsFolder')}</button>}
   </div>
  </section>
 </div>;
}
