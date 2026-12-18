import {translate} from '../../../packages/i18n/messages.mts';
import {useId,useState,type KeyboardEvent,type ReactNode} from 'react';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {ExtensionTrust,useExtensionTrust} from './extension-trust';
import {PluginManager} from './PluginManager';
import {AppearanceManager} from './AppearanceManager';
import type {ExtensionKind,PluginRow} from './native';

export function ExtensionSettings({active,locale,theme,icons,blocked,themeLoading,iconsLoading,themeFailed,iconsFailed,rows,safeMode,refresh,safetyAction,onTheme,onIcons}:{active:boolean;locale:'zh'|'en';theme:string;icons:string;blocked:boolean;themeLoading:boolean;iconsLoading:boolean;themeFailed:boolean;iconsFailed:boolean;rows:PluginRow[];safeMode:boolean;refresh:()=>Promise<void>;safetyAction:ReactNode;onTheme:(key:string)=>Promise<boolean>;onIcons:(key:string)=>Promise<boolean>}){
 const [page,setPage]=useState<'installed'|'market'>('installed'),[kind,setKind]=useState<ExtensionKind>('plugin'),id=useId(),zh=locale==='zh';
 const pages=[{key:'installed',label:translate(zh, "settings.installed")},{key:'market',label:translate(zh, "settings.marketplace")}] as const;
 const kinds=[{key:'plugin',label:translate(zh, "settings.plugins"),icon:'reeflat-component'},{key:'theme',label:translate(zh, "settings.themes"),icon:'reeflat-theme'},{key:'icons',label:translate(zh, "settings.icons"),icon:'reeflat-icons'}] as const;
 const trust=useExtensionTrust(locale,active,safeMode,()=>setPage('market'),refresh);
 const navigate=(target:typeof page)=>{if(target==='market')trust.market();else setPage(target);};
 const move=(event:KeyboardEvent<HTMLElement>)=>{
  if(event.altKey||event.ctrlKey||event.metaKey||event.nativeEvent.isComposing)return;
  const index=pages.findIndex(item=>item.key===page),next=event.key==='ArrowRight'?(index+1)%pages.length:event.key==='ArrowLeft'?(index+pages.length-1)%pages.length:event.key==='Home'?0:event.key==='End'?pages.length-1:-1;
  if(next<0)return;event.preventDefault();navigate(pages[next].key);document.getElementById(id+'-'+pages[next].key)?.focus();
 };
 return <ExtensionTrust.Provider value={trust}><div data-rf-part="extension-settings">
  <div data-rf-part="extension-navigation">
   <div data-rf-ui="tabs" role="tablist" aria-label={translate(zh, "settings.extensionSource")} onKeyDown={move}>
    {pages.map(item=><button key={item.key} type="button" role="tab" id={id+'-'+item.key} aria-controls={id+'-'+item.key+'-page'} aria-selected={page===item.key} tabIndex={page===item.key?0:-1} onClick={()=>navigate(item.key)}>{item.label}</button>)}
   </div>
   {safetyAction}
   <div data-rf-ui="segmented" data-rf-part="settings-segmented" role="group" aria-label={translate(zh, "settings.extensionCategory")}>{kinds.map(item=><button key={item.key} type="button" aria-pressed={kind===item.key} onClick={()=>setKind(item.key)}><Icon name={item.icon}/>{item.label}</button>)}</div>
  </div>
  <section role="tabpanel" id={id+'-installed-page'} aria-labelledby={id+'-installed'} hidden={page!=='installed'}>
   <div hidden={kind!=='plugin'}><PluginManager active={active&&page==='installed'&&kind==='plugin'} locale={locale} rows={rows} safeMode={safeMode} refreshCatalog={refresh}/></div>
   {(['theme','icons'] as const).map(item=><div key={item} hidden={kind!==item}><AppearanceManager kind={item} active={active&&page==='installed'&&kind===item} locale={locale} selected={item==='theme'?theme:icons} blocked={blocked} safeMode={safeMode} loading={item==='theme'?themeLoading:iconsLoading} failed={item==='theme'?themeFailed:iconsFailed} rows={rows} refresh={refresh} onSelect={item==='theme'?onTheme:onIcons}/></div>)}
  </section>
  <section role="tabpanel" id={id+'-market-page'} aria-labelledby={id+'-market'} hidden={page!=='market'}>
   <div data-rf-part="extension-market">
    <header><h3>{translate(zh,'settings.marketplace')}</h3>
     {!safeMode&&trust.status?.value!=='trusted'&&<button type="button" disabled={trust.busy} onClick={trust.status?.value==='declined'?trust.accept:trust.market}>{translate(zh,'extension.trust')}</button>}
    </header>
    {trust.status?.value==='declined'&&!safeMode&&<p>{translate(zh,'extension.trustMessage')}</p>}
    <div data-rf-part="market-listings" aria-hidden="true">
     {[0,1,2].map(slot=><div key={slot}><Icon name={kinds.find(item=>item.key===kind)!.icon} defaultOnly/><span/></div>)}
    </div>
    <p role="status">{translate(locale,'extension.marketEmpty',[kinds.find(item=>item.key===kind)!.label])}</p>
   </div>
  </section>
 </div></ExtensionTrust.Provider>;
}
