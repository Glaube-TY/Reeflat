import {subscribeEntityChanges,type EntityChange} from '../../../sdk/plugin/sync.js';
import {translate} from '../../../packages/i18n/messages.mts';
import {Component,createContext,useCallback,useContext,useEffect,useLayoutEffect,useMemo,useRef,useState,type ComponentType,type ReactNode} from 'react';
import {OperationError,type Invoke,type ViewLifecycle} from '@reeflat/contracts';
import type {PanelDetailHandler} from '../../../sdk/plugin/browser.js';
import {confirm,notify} from '../../../sdk/plugin/ui.js';
import {nativeInvoke,isolateExtension,type NativeView,type PluginRow} from './native';
import {extensionIssueMessage} from './extension-compatibility';
import {reserveCardOpen} from './mobile-home';
import {trackExtensionLoad} from './extension-loading';
import {setInlineViewActivity} from './browser-host';
import {mobileHost,saveMobileAttachment} from './mobile';
import {BrowserPluginView} from './BrowserPluginView';
import {useViewPresentation} from './view-presentation';
import {PluginConfiguration} from './PluginConfiguration';
import {stopExtension} from './extension-trust';
import ExternalFileAccess from './ExternalFileAccess';
import {tauriHost} from './tauri-host';
import {PackageInstaller,type PackagePicker} from './PackageInstaller';
import {ExtensionCard} from './ExtensionCard';
import {PluginAppIcon} from './PluginAppIcon';
import {Icon} from '../../../sdk/plugin/icons-react.js';
type BuiltinProps=import('../../../packages/ui/src/summary-react').SummaryViewProps & {
 returnFromDetail?:()=>Promise<void>;
 active:boolean; mobile:boolean; lifecycle:ViewLifecycle; contentRevision:number; entityChanges?:readonly EntityChange[];
 saveAttachment?:typeof saveMobileAttachment;
 gettingStarted?:(action:GettingStartedAction)=>Promise<void>;
};
const builtinViews=new Map(Object.entries(import.meta.glob<ComponentType<BuiltinProps>>(
 '../../../plugins/*/src/views/*.tsx',{import:'default'},
)).map(([path,load])=>[path.split('/plugins/')[1].replace('/src/views/','/').replace(/\.tsx$/,''),load]));
const panelDetails=new WeakMap<HTMLElement,PanelDetailHandler>();
const panelCreation=new WeakMap<HTMLElement,()=>Promise<void>>();
export const readPanelCreation=(element:HTMLElement)=>panelCreation.get(element);
export type GettingStartedAction='notes'|'tasks'|'components';
export const GettingStartedNavigation=createContext<(action:GettingStartedAction)=>Promise<void>>(async()=>{throw Error('navigation_unavailable');});
export const readPanelDetail=(element:HTMLElement)=>panelDetails.get(element);
export const PanelDetailNavigation=createContext<(entry:ViewEntry,viewKey:string,operation:string,input:{id:string},focus?:boolean)=>Promise<unknown>>(
 async()=>{throw Error('navigation_unavailable');},
);
const bundledIcons=new Map([
 ['welcome','logo'],['notes','notes'],['tasks','tasks'],['launcher','launcher'],['files','files'],
 ['calendar','calendar'],['journal','sticky-note'],['accounting','table'],['capsules','bookmark'],['assistant','messages'],
]);
export const moduleIcon=(key:string)=>'reeflat-'+(bundledIcons.get(key)??'component');
export interface PanelEntry {moduleKey:string;viewKey:string;workspaceId:string;panelId:string;conflicted?:boolean}
export type MobileEntry={moduleKey:string;viewKey:string}&({mount:'mobilePrimary'}|{mount:'mobileBento';cardId:string});
export type ViewEntry=PanelEntry|MobileEntry;
export const BeforePluginStop=createContext<((key:string)=>Promise<boolean>)|null>(null);
export const viewIdentity=(entry:ViewEntry)=>'panelId' in entry?entry.panelId:entry.moduleKey+'/'+entry.viewKey+(entry.mount==='mobileBento'?'/'+entry.cardId:'');
export const viewSelector=(entry:ViewEntry)=>'[data-rf-part=panel]['+('panelId' in entry?'data-panel-id':'data-mobile-view')+'="'+CSS.escape(viewIdentity(entry))+'"]';
export function PluginManager({active,locale,rows,safeMode,refreshCatalog}:{active:boolean;locale:'zh'|'en';rows:PluginRow[];safeMode:boolean;refreshCatalog:()=>Promise<void>}){
 const beforeStop=useContext(BeforePluginStop);
 const [error,setError]=useState(''),[busy,setBusy]=useState(false),[retained,setRetained]=useState<PluginRow[]>([]),[query,setQuery]=useState('');
 const configurationID=(row:PluginRow)=>row.context+'/'+row.key+'/'+row.installationId+'/'+row.revision;
 const protection=useCallback((row:PluginRow,keep:boolean)=>setRetained(old=>{const id=configurationID(row),exists=old.some(item=>configurationID(item)===id);return keep?(exists?old:[...old,row]):exists?old.filter(item=>configurationID(item)!==id):old;}),[]);
 const installer=useRef<PackagePicker>(null),working=useRef(false),zh=locale==='zh';
 const refresh=async()=>{const [,sync]=await Promise.all([refreshCatalog(),nativeInvoke<{pendingRequests:string[];issues:Record<string,string>}>('platform.plugins.sync-status',{})]);if(sync.pendingRequests.length||Object.keys(sync.issues).length)setError(translate(zh, "workbench.extensionSyncOrAnOriginalInstallRequestNeeds"));};
 useEffect(()=>{if(active)void refresh().catch(()=>setError(translate(zh, "workbench.cannotReadPluginsReopenSettings")));},[active]);
 const blocked=(row:PluginRow)=>!row.enabled&&(safeMode&&!row.bundled||!!row.issue||!!row.syncError||row.available===false);
 const enable=async(row:PluginRow)=>{
  if(working.current||blocked(row))return;working.current=true;setBusy(true);setError('');
  try{
   if((!safeMode||row.bundled)&&row.enabled&&beforeStop&&!await beforeStop(row.key))return;
   if(row.enabled)await stopExtension(row,false);
   else await nativeInvoke('platform.plugins.enable',{key:row.key,revision:row.revision,enabled:true});
   await refresh();
  }
  catch{setError(translate(zh, "workbench.theChangeIsUnconfirmedCheckPluginStateFirst"));}
  finally{working.current=false;setBusy(false);}
 };
 const uninstall=async(row:PluginRow)=>{
  if(working.current||!await confirm({label:(translate(zh, "workbench.uninstall"))+row.name[locale],message:translate(zh, "workbench.viewsAndBackgroundWorkWillStopFilesSettings"),confirmLabel:translate(zh, "workbench.uninstallAndKeepData"),cancelLabel:translate(zh, "workbench.cancel"),tone:'danger'}))return;
  if(working.current)return;working.current=true;setBusy(true);setError('');
  try{
   if(!safeMode&&beforeStop&&!await beforeStop(row.key))return;
   await stopExtension(row,true);await refresh();
  }
  catch{setError(translate(zh, "workbench.uninstallIsUnconfirmedCheckPluginStateFirst"));}
  finally{working.current=false;setBusy(false);}
 };
 const installed=rows.filter(row=>row.installed&&row.kind==='plugin').sort((a,b)=>Number(!!b.issue)-Number(!!a.issue)),listed=[...installed,...retained.filter(row=>!installed.some(item=>configurationID(item)===configurationID(row)))];
 const matches=(row:PluginRow)=>retained.some(item=>configurationID(item)===configurationID(row))||(row.key+' '+row.name[locale]+' '+(row.description?.[locale]??'')).toLocaleLowerCase().includes(query.toLocaleLowerCase());
 return <section data-rf-part="plugin-manager" aria-label={translate(zh, "workbench.plugins")}>
  <div data-rf-part="extension-toolbar">
   <label data-rf-part="extension-search"><Icon name="reeflat-search" size={16}/><input type="search" value={query} onChange={event=>setQuery(event.target.value)} aria-label={translate(zh, "workbench.searchPlugins")} placeholder={translate(zh, "workbench.searchPlugins")}/></label>
   <button type="button" disabled={busy||safeMode} onClick={()=>installer.current?.choose()}><Icon name="reeflat-upload" size={16}/>{translate(zh, "workbench.installFromFile")}</button>
  </div>
  <PackageInstaller ref={installer} locale={locale} onInstalled={refresh} beforeReplace={beforeStop} busy={busy} setBusy={setBusy}/>
  {error&&<div data-rf-part="settings-feedback">
   <p role="alert">{error}</p>
   <div data-rf-part="settings-actions"><button type="button" disabled={busy} onClick={()=>void refresh().then(()=>setError('')).catch(()=>{})}>{translate(zh, "workbench.checkState")}</button></div>
  </div>}
  {retained.length>=8&&<p role="status">{translate(zh, "workbench.resolveARetainedSettingsDraftBeforeEditingAnother")}</p>}
  <ul data-rf-part="extension-grid" aria-label={translate(zh, "workbench.installedPlugins")}>{listed.map(row=>{
   const id=configurationID(row),kept=retained.some(item=>configurationID(item)===id),available=installed.some(item=>configurationID(item)===id);
   const issue=row.pendingTrust?undefined:row.syncError?(translate(zh, "workbench.extensionSyncNeedsAttention")):!safeMode&&row.available===false?(translate(zh, "workbench.unavailableOnThisDevice3")):undefined;
   const status=!available?(translate(zh, "workbench.inputKeptForTheOriginalVersion")):(row.bundled?(translate(zh, "workbench.builtIn2")):row.version??'')+(safeMode&&!row.bundled&&row.enabled?' · '+translate(zh,'extension.paused'):row.enabled?(row.registered||row.available===false?'':(translate(zh, "workbench.inactive"))):(translate(zh, "workbench.disabled")));
   const symbol=row.views.find(view=>view.key===row.defaultViewKey)?.iconKey??moduleIcon(row.key);
   return <ExtensionCard key={id} hidden={!matches(row)} row={row} name={row.name[locale]} description={row.description?.[locale]} icon={<PluginAppIcon row={row} iconKey={symbol}/>} locale={locale} status={status} issue={issue} controls={<>
    {(row.configurable||kept)&&<PluginConfiguration row={row} locale={locale} disabled={busy||safeMode&&!row.bundled||row.available===false||!!row.syncError||!row.enabled&&!kept||retained.length>=8&&!kept} available={available&&(!safeMode||row.bundled)&&!row.issue&&row.enabled} onProtectionChange={protection}/>}
    {available&&!row.bundled&&<><button type="button" data-rf-variant="ghost" data-rf-size="icon" disabled={busy||kept||safeMode} aria-label={(translate(zh, "workbench.update2"))+row.name[locale]} title={translate(zh, "workbench.updatePackage")} onClick={()=>installer.current?.choose(row.key)}><Icon name="reeflat-refresh"/></button><button type="button" data-rf-variant="ghost" data-rf-size="icon" disabled={busy||kept} aria-label={(translate(zh, "workbench.uninstall"))+row.name[locale]} title={translate(zh, "workbench.uninstall2")} onClick={()=>void uninstall(row)}><Icon name="reeflat-delete"/></button></>}
    {available&&<input type="checkbox" role="switch" disabled={busy||kept||blocked(row)} aria-label={(translate(zh, "workbench.enable"))+row.name[locale]} checked={row.enabled} onChange={()=>void enable(row)}/>}
   </>}>
    {tauriHost&&available&&row.enabled&&row.registered&&(!safeMode||row.bundled)&&<ExternalFileAccess row={row} locale={locale}/>}
   </ExtensionCard>;
  })}</ul>
  {!listed.some(matches)&&<p data-rf-ui="empty">{translate(zh, "workbench.noMatchingPlugins")}</p>}
 </section>;
}
const panelRetirements=new Map<string,Promise<void>>();
export class PanelErrorBoundary extends Component<{children:ReactNode;row?:PluginRow;label:string;retry:string;id:string},{failed:boolean}>{
 state={failed:false};
 static getDerivedStateFromError(){return {failed:true};}
 componentDidCatch(){if(!this.props.row)return;isolateExtension(this.props.row,'runtime_failed');notify(this.props.label,{tone:'error',duration:4500,key:'panel-render-'+this.props.id});}
 render(){return this.state.failed
  ? <div data-rf-ui="empty" role="status">{this.props.label}<button type="button" data-rf-variant="text" onClick={()=>this.setState({failed:false})}>{this.props.retry}</button></div>
  : this.props.children;}
}

export function PluginPanel({entry,row,locale,visible,active,editing,registerGuard,openPrimary,size,options,returnFromDetail}:{returnFromDetail?:BuiltinProps['returnFromDetail'];size?:BuiltinProps['size'];options?:BuiltinProps['options'];openPrimary?:BuiltinProps['openPrimary'];active:boolean;registerGuard:(id:string,handler:()=>Promise<boolean>)=>()=>void;entry:ViewEntry;row:PluginRow|undefined;locale:'zh'|'en';visible:boolean;editing:boolean}){
 const identity=viewIdentity(entry),mobile='mount' in entry,mount=mobile?entry.mount:'desktop';
 const workspaceId=mobile?undefined:entry.workspaceId,panelId=mobile?undefined:entry.panelId,cardId=mobile&&entry.mount==='mobileBento'?entry.cardId:undefined;
 const [view,setView]=useState<NativeView>(),[error,setError]=useState(false),[retry,setRetry]=useState(0);
 const article=useRef<HTMLElement>(null),lease=useRef(''),zh=locale==='zh';
 const [Builtin,setBuiltin]=useState<ComponentType<BuiltinProps>>();
 const [entityChanges,setEntityChanges]=useState<readonly EntityChange[]>(),pendingChanges=useRef<readonly EntityChange[]|undefined>(undefined),[remoteRevision,setRemoteRevision]=useState(0);
 const displayedRevision=useRef(0),declaration=row?.views.find(view=>view.key===entry.viewKey);
 const showWebView=useViewPresentation(view?.kind==='web'?view.surfaceId:undefined,visible);
 const openDetail=useContext(PanelDetailNavigation);
 const gettingStarted=useContext(GettingStartedNavigation);
 const delayed=declaration?.kind==='component';
 const [shown,setShown]=useState(visible);
 useLayoutEffect(()=>{if(delayed&&visible&&!shown)setShown(true);},[delayed,visible,shown]);
 const [deferred,setDeferred]=useState(false);
 const mayOpen=mobile?active&&(!deferred||visible):!delayed||shown||visible;
 if(visible&&view)displayedRevision.current=view.contentRevision??0;
 useEffect(()=>{
  if(!Builtin||row?.issue)return;
  if(cardId&&!visible){setRemoteRevision(value=>value+1);return;}
  const domains=entry.moduleKey==='calendar'?['calendar','tasks','journal']:[entry.moduleKey];
  return subscribeEntityChanges(domains,changes=>{
   if(visible){setEntityChanges(changes);setRemoteRevision(value=>value+1);return;}
   pendingChanges.current=pendingChanges.current?[{kind:'query.changed',domain:entry.moduleKey,spaceId:changes[0].spaceId}]:changes;
  });
 },[Builtin,entry.moduleKey,visible,row?.issue]);
 useEffect(()=>{
  if(visible&&pendingChanges.current){setEntityChanges(pendingChanges.current);setRemoteRevision(value=>value+1);pendingChanges.current=undefined;}
 },[visible]);
 const available=!!view&&!!row?.enabled&&row.registered;
 const readOnly=!available||!!view?.readOnly;
 const lifecycle=useMemo<ViewLifecycle>(()=>({
  beforeRetire:handler=>registerGuard(identity,handler),
  onDetail:handler=>{
   const node=article.current;
   if(!node)return ()=>{};
   panelDetails.set(node,handler);
   return ()=>{if(panelDetails.get(node)===handler)panelDetails.delete(node);};
  },
  onCreate:handler=>{
   const node=article.current;
   if(!node)return ()=>{};
   panelCreation.set(node,handler);
   return ()=>{if(panelCreation.get(node)===handler)panelCreation.delete(node);};
  },
 }),[identity,registerGuard]);
 const showing=useRef(visible);
 showing.current=visible;
 const operation=useCallback((generation?:number):Invoke=>async(operationId,input)=>{
  const surfaceId=lease.current;
  if(!surfaceId||generation&&!showing.current)throw new OperationError('view_unavailable');
  const result=await nativeInvoke(generation?'platform.views.interact':'platform.views.invoke',{surfaceId,generation,operationId:entry.moduleKey+'/'+operationId,input});
  if(lease.current!==surfaceId)throw new OperationError('plugin_outcome_unknown');
  return result;
 },[entry.moduleKey]);
 const invoke=useMemo(()=>operation(),[operation]);
 const interact=useMemo(()=>cardId&&view?.generation?operation(view.generation):undefined,[cardId,view?.generation,operation]);
 useEffect(()=>{
  if(!mayOpen||!row?.enabled||!row.registered||row.available===false||!declaration||declaration.available===false){setView(undefined);return;}
  let mounted=true,id='';setError(false);
  let finish:(()=>void)|undefined,release:(()=>void)|undefined;
  const complete=()=>{finish?.();release?.();};
  const views=window.reeflat!.views;
  const loadBuiltin=builtinViews.get(entry.moduleKey+'/'+entry.viewKey);
  const close=async()=>{
   if(!id)return;
   const surfaceId=id;id='';
   await views.close(surfaceId);
  };
  const opened=(panelRetirements.get(identity)??Promise.resolve()).then(async()=>{
   if(cardId&&mounted)release=await reserveCardOpen();
   if(!mounted)return;
   if(cardId&&!showing.current){setDeferred(true);return;}
   setDeferred(false);
   finish=trackExtensionLoad(()=>{
    if(!mounted)return;
    mounted=false;setError(true);release?.();
    if(!cardId)isolateExtension(row,'extension_timeout');
    void close().catch(()=>{});
   });
   const loading=row.trustedBuiltin&&declaration.kind==='component'?loadBuiltin?.().catch(()=>undefined):undefined;
   const response=await views.open({viewKey:entry.viewKey,mount,...(mobile?{pluginKey:entry.moduleKey,...(cardId?{cardId}:{})}:{key:entry.moduleKey,workspaceId,panelId})});
   if(!response.ok||!response.result){
    if(mounted){
     setError(true);
     if(!cardId&&response.code==='deadline_exceeded')isolateExtension(row,'extension_timeout');
     if(!cardId&&response.code==='load_failed')isolateExtension(row,'load_failed');
    }
    return;
   }
   id=response.result.surfaceId;
   if(!mounted){await close();return;}
   if(response.result.moduleKey!==entry.moduleKey||response.result.viewKey!==entry.viewKey||response.result.mount!==mount||response.result.panelId!==panelId||response.result.workspaceId!==workspaceId||response.result.cardId!==cardId||response.result.kind==='component'&&!response.result.trustedBuiltin)throw Error('View identity changed');
   if(response.result.kind==='component'){
    const View=await loading;
    if(!mounted||!id)return;
    if(!View)throw Error('View module unavailable');
    setBuiltin(()=>View);
   }
   lease.current=id;setView(response.result);
  }).catch(async()=>{if(mounted){setError(true);if(!cardId)isolateExtension(row,'load_failed');}await close().catch(()=>{});}).finally(complete);
  const off=views.onState(state=>{if(!mounted||state.surfaceId!==id)return;if(state.state==='closed'){id='';lease.current='';setView(undefined);setError(true);}else setView(previous=>previous&&state.sessionId===previous.sessionId&&state.generation===previous.generation?state:previous);});
  return()=>{
   mounted=false;finish?.();release?.();off();lease.current='';setView(undefined);
   const retiring=opened.then(close).catch(()=>{});
   panelRetirements.set(identity,retiring);
   void retiring.then(()=>{if(panelRetirements.get(identity)===retiring)panelRetirements.delete(identity);});
  };
 },[identity,mount,workspaceId,row?.context,row?.installationId,row?.revision,row?.enabled,row?.registered,row?.available,row?.trustedBuiltin,declaration?.available,declaration?.kind,mayOpen,retry]);
 useEffect(()=>{if(view?.surfaceId)setInlineViewActivity(view.surfaceId,cardId?visible:active);},[view?.surfaceId,active,cardId,visible]);
 const unavailable=translate(zh, "workbench.unableToLoadThePanel");
 useEffect(()=>{
  if(!cardId&&active&&error)notify(unavailable,{tone:'error',duration:4500,key:'panel-load-'+identity});
 },[active,error,unavailable,identity]);
 return <article ref={article} inert={editing} aria-hidden={editing||undefined} data-rf-part="panel" data-plugin-key={entry.moduleKey} data-panel-id={panelId} data-mobile-view={mobile?identity:undefined} data-surface-id={view?.surfaceId} data-view-generation={view?.generation} data-view-geometry={view?.kind==='web'?(showWebView?'applied':'hidden'):undefined}>
  <header data-rf-part="panel-title"><span>{declaration?.title[locale]??row?.name[locale]}</span></header>
  <div data-rf-part="panel-content">
   {Builtin&&active&&!row?.enabled&&<p role="status" data-rf-part="panel-unavailable">{translate(zh, "workbench.pluginDisabledInputKept")}</p>}
   {!cardId&&Builtin&&active&&error&&!view&&<button type="button" data-rf-variant="text" onClick={()=>setRetry(value=>value+1)}>{translate(zh, "workbench.reloadPanel")}</button>}
   <PanelErrorBoundary row={cardId?undefined:row} key={row?.issue?.code} label={unavailable} retry={translate(zh, "workbench.retry")} id={identity}>
   {row?.issue?<p role="status" data-rf-part="panel-unavailable">{extensionIssueMessage(locale,row)}</p>
   :Builtin&&!(cardId&&error)?<Builtin invoke={invoke} interact={interact} returnFromDetail={returnFromDetail} openPrimary={openPrimary} size={size} options={cardId?options:undefined} locale={locale} lifecycle={lifecycle} contentRevision={displayedRevision.current+(['notes','tasks'].includes(entry.moduleKey)?0:remoteRevision)} entityChanges={entityChanges}
     available={available} readOnly={readOnly} active={active} visible={visible} mobile={mobile}
     version={(view?.surfaceId??'')+'/'+(displayedRevision.current+remoteRevision)} openDetail={(viewKey,operation,input,focus)=>openDetail(entry,viewKey,operation,input,focus)}
     gettingStarted={entry.moduleKey==='welcome'?gettingStarted:undefined}
     saveAttachment={mobileHost?saveMobileAttachment:undefined}/>
   :row?.available===false||declaration?.available===false?<p role="status">{translate(zh, "workbench.thisComponentIsUnavailableOnThisDeviceData")}</p>
   :row&&!row.enabled?<p>{row.installed===false?(translate(zh, "workbench.pluginUninstalledDataKept")):(translate(zh, "workbench.pluginDisabled"))}</p>
   :error?<p role="alert">{translate(zh, "workbench.theComponentIsUnavailable")}<button type="button" onClick={()=>setRetry(value=>value+1)}>{translate(zh, "workbench.retry")}</button></p>
   :view?.kind==='web'&&row?<BrowserPluginView key={view.surfaceId+'/'+view.generation} row={row} view={view} locale={locale} visible={showWebView} size={size} options={cardId?options:undefined} onCardFailure={()=>setError(true)}/>
   :mayOpen?<p role="status">{translate(zh, "workbench.opening")}</p>:null}
   </PanelErrorBoundary>
  </div>
 </article>;
}
