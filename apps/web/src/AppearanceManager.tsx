import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useRef,useState} from 'react';
import {confirm} from '../../../sdk/plugin/ui.js';
import {nativeInvoke,readPlugins,type PluginRow} from './native';
import {stopExtension} from './extension-trust';
import {PackageInstaller,type PackagePicker} from './PackageInstaller';
import {defaultTheme,Icon} from './appearance';
import {PluginAppIcon} from './PluginAppIcon';
import {ExtensionCard} from './ExtensionCard';
import {extensionCompatibility,themeShape} from './extension-compatibility';
import themeManifest from '../../../themes/kestrel-web/plugin.json' with {type:'json'};

const defaultSwatches=[
 'var(--rf-p-light-surface)',
 'var(--rf-p-dark-surface)',
 'var(--rf-p-accent)',
];

export function AppearanceManager({active,locale,selected,blocked,safeMode,loading,failed,rows,refresh,onSelect}:{active:boolean;locale:'zh'|'en';selected:string;blocked:boolean;safeMode:boolean;loading:boolean;failed:boolean;rows:PluginRow[];refresh:()=>Promise<void>;onSelect:(key:string)=>Promise<boolean>}){
 const [working,setBusy]=useState(false),[query,setQuery]=useState(''),[error,setError]=useState('');
 const installer=useRef<PackagePicker>(null),zh=locale==='zh',busy=working||blocked&&!safeMode;
 const title=translate(zh,'settings.themes'),label=translate(zh,'settings.theme');
 const defaultBlocked=!!extensionCompatibility(themeManifest);
 const selectEnabled=async(key:string,expected?:PluginRow)=>{
  const row=(await readPlugins('theme')).find(item=>item.key===key);
  if(!row?.installed||!row.enabled||!row.registered||row.available===false||row.issue||!row.appearance||expected&&(expected.context!==row.context||expected.installationId!==row.installationId))return false;
  return onSelect(key);
 };
 useEffect(()=>{if(active)void refresh().catch(()=>setError(translate(zh, "settings.cannotReadExtensionsReopenThisPage")));},[active]);
 const use=async(row?:PluginRow)=>{
  if(safeMode||busy||(row?!!row.issue:defaultBlocked))return;setBusy(true);setError('');
  try{
   if(row&&!row.enabled){await nativeInvoke('platform.plugins.enable',{key:row.key,revision:row.revision,enabled:true});await refresh();}
   if(!await (row?selectEnabled(row.key,row):onSelect(defaultTheme)))setError(translate(zh,'settings.changeUnconfirmedReopenThisPageToCheck'));
  }
  catch{setError(translate(zh, "settings.changeUnconfirmedReopenThisPageToCheck"));}
  finally{setBusy(false);}
 };
 const stop=async(row:PluginRow,uninstall:boolean)=>{
  if(busy)return;
  if(uninstall&&!await confirm({label:(translate(zh, "settings.uninstall"))+row.name[locale],message:translate(zh, "settings.settingsAreKeptTheActiveSelectionWillSwitch"),confirmLabel:translate(zh, "settings.uninstallAndKeepSettings"),cancelLabel:translate(zh, "settings.cancel"),tone:'danger'}))return;setBusy(true);setError('');
  try{if(!safeMode&&row.key===selected&&!await onSelect(defaultTheme)){setError(translate(zh,'settings.changeUnconfirmedReopenThisPageToCheck'));return;}await stopExtension(row,uninstall);await refresh();}
  catch{setError(translate(zh,uninstall?'settings.uninstallUnconfirmedReopenThisPageToCheck':'settings.changeUnconfirmedReopenThisPageToCheck'));}
  finally{setBusy(false);}
 };
 const available=rows.filter(row=>row.kind==='theme'&&row.key!==themeManifest.key&&row.installed&&(row.key+' '+row.name[locale]+' '+(row.description?.[locale]??'')).toLocaleLowerCase().includes(query.toLocaleLowerCase()));
 const state=(key:string,ready=true)=>selected===key&&ready?(translate(zh, "settings.inUse")):(translate(zh, "settings.use"));
 const usingDefault=selected===defaultTheme&&!defaultBlocked;
 const defaultName=translate(zh,'settings.reeflatDefaultSlate');
 const description=translate(zh,'settings.coolStonePaperWhiteAndSlateCobalt');
 const showDefault=(defaultName+' '+description).toLocaleLowerCase().includes(query.toLocaleLowerCase());
 return <section data-rf-part="plugin-manager" data-extension-kind="theme" aria-label={title}>
  <div data-rf-part="extension-toolbar">
   <label data-rf-part="extension-search"><Icon name="reeflat-search" size={16}/><input type="search" value={query} onChange={event=>setQuery(event.target.value)} aria-label={translate(locale, "settings.searchExtensionsByKind", [zh?label:title.toLowerCase()])} placeholder={translate(locale, "settings.searchExtensionsByKind", [zh?label:title.toLowerCase()])}/></label>
   <button type="button" disabled={busy||safeMode} onClick={()=>installer.current?.choose()}><Icon name="reeflat-upload" size={16}/>{translate(zh, "settings.installFromFile")}</button>
  </div>
  <PackageInstaller ref={installer} kind="theme" locale={locale} busy={busy} setBusy={setBusy} onInstalled={async key=>{await refresh();if(key&&!await selectEnabled(key))setError(translate(zh,'settings.changeUnconfirmedReopenThisPageToCheck'));}}/>
  {error&&<div data-rf-part="settings-feedback"><p role="alert">{error}</p></div>}
  {loading&&<p role="status">{translate(zh, "settings.loading", [label])}</p>}
  {failed&&<div data-rf-part="settings-feedback"><p role="alert">{translate(zh, "settings.theIsUnavailableUsingTheDefaultYourSelection", [label])}</p></div>}
  <ul data-rf-part="extension-grid" aria-label={title}>
   {showDefault&&<ExtensionCard manifest={themeManifest} name={defaultName} description={[themeShape(locale,themeManifest.appearance),description].join(' · ')} swatches={defaultSwatches} icon={<Icon name="reeflat-theme" defaultOnly/>} locale={locale} status={translate(zh, "settings.builtIn")} current={usingDefault} controls={<button type="button"
    data-rf-ui={usingDefault?'settings-pill':undefined} data-rf-tone={usingDefault?'info':undefined} data-rf-variant={usingDefault?'ghost':undefined}
    disabled={busy||safeMode||usingDefault||defaultBlocked} aria-pressed={usingDefault} onClick={()=>void use()}>{state(defaultTheme,!defaultBlocked)}</button>}/>}
   {available.map(row=>{
    const ready=row.enabled&&row.registered&&!row.issue&&row.available!==false,current=selected===row.key&&ready,issue=row.pendingTrust||safeMode?undefined:row.available===false?(translate(zh, "settings.unavailableHere")):row.syncError?(translate(zh, "settings.syncNeedsAttention")):undefined;
    return <ExtensionCard key={row.key} row={row} name={row.name[locale]} description={[themeShape(locale,row.appearance),row.description?.[locale]].filter(Boolean).join(' · ')} icon={<PluginAppIcon row={row} iconKey="reeflat-theme" size={24}/>} locale={locale} status={row.bundled?(translate(zh, "settings.builtIn")):row.version??''} issue={issue} current={current} controls={<>
     {!row.bundled&&<><button type="button" data-rf-variant="ghost" data-rf-size="icon" disabled={busy||safeMode} aria-label={(translate(zh, "settings.update"))+row.name[locale]} title={translate(zh, "settings.update2")} onClick={()=>installer.current?.choose(row.key)}><Icon name="reeflat-refresh"/></button>
     <button type="button" data-rf-variant="ghost" data-rf-size="icon" disabled={busy} aria-label={(translate(zh, "settings.uninstall"))+row.name[locale]} title={translate(zh, "settings.uninstall2")} onClick={()=>void stop(row,true)}><Icon name="reeflat-delete"/></button></>}
     {safeMode?<button type="button" disabled={busy||!row.enabled} onClick={()=>void stop(row,false)}>{translate(locale,row.enabled?'extension.disable':'workbench.disabled')}</button>:<button type="button"
      data-rf-ui={current?'settings-pill':undefined} data-rf-tone={current?'info':undefined} data-rf-variant={current?'ghost':undefined}
      disabled={busy||!!row.issue||row.available===false||!!row.syncError||row.enabled&&!row.registered||current} aria-label={(translate(zh, "settings.use2"))+row.name[locale]} aria-pressed={current} onClick={()=>void use(row)}>{state(row.key,ready)}</button>}
    </>}>
     {!safeMode&&row.enabled&&<button type="button" disabled={busy} onClick={()=>void stop(row,false)}>{translate(locale,'extension.disable')}</button>}
    </ExtensionCard>;
   })}
  </ul>
  {!showDefault&&!available.length&&<p data-rf-ui="empty">{translate(locale, "settings.noMatchingExtensionsByKind", [zh?label:title.toLowerCase()])}</p>}
 </section>;
}
