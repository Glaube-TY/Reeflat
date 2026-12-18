import {translate, type MessageKey} from '../../../packages/i18n/messages.mts';
import {useContext,type ReactNode} from 'react';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {extensionCompatibility,extensionIssueMessage,type ExtensionManifest} from './extension-compatibility';
import {ExtensionTrust} from './extension-trust';
import type {PluginRow} from './native';

const platforms:Record<string,string>={windows:'Windows',linux:'Linux',darwin:'macOS',android:'Android',ios:'iOS',harmony:'HarmonyOS',docker:'Docker'};
const clients:Record<string,MessageKey>={desktop:"workbench.desktop",mobile:"workbench.mobile",'browser-desktop':"workbench.desktopBrowser",'browser-mobile':"workbench.mobileBrowser",service:"workbench.backgroundService"};

export function ExtensionCard({row,manifest=row,name,description='',icon,swatches,locale,status,issue:otherIssue,current,hidden,controls,children}:{row?:PluginRow;manifest?:ExtensionManifest;name:string;description?:string;icon:ReactNode;swatches?:readonly string[];locale:'zh'|'en';status:string;issue?:string;current?:boolean;hidden?:boolean;controls:ReactNode;children?:ReactNode}){
 const trust=useContext(ExtensionTrust);
 const zh=locale==='zh',title=(translate(zh, "workbench.details"))+name;
 const problem=manifest&&extensionCompatibility(manifest),issue=manifest&&extensionIssueMessage(locale,manifest)||otherIssue;
 const compatibility=manifest&&!problem?translate(locale,'extension.compatible',[manifest.minAppVersion]):undefined;
 const artwork=swatches?<span data-rf-part="theme-preview">{swatches.map((color,index)=><i key={index} style={{backgroundColor:color}}/>)}</span>:icon;
 return <li data-rf-ui="card" data-rf-part="extension-card" data-extension-key={manifest?.key} data-extension-stage={problem?.stage} data-extension-issue={problem?.code} data-current={current||undefined} hidden={hidden}>
  <DialogTrigger label={title} variant="ghost" options={{width:840}} content={()=> <section data-rf-part="extension-detail" aria-label={name}>
   <header><span data-rf-part="extension-icon" aria-hidden="true">{artwork}</span><h2>{name}</h2></header>
   <div data-rf-part="extension-detail-body">
    <dl data-rf-part="extension-facts">
     {row?.version&&!row.bundled&&<><dt>{translate(zh, "workbench.version")}</dt><dd>{row.version}</dd></>}
     {manifest?.minAppVersion&&<><dt>{translate(locale,'extension.minimum')}</dt><dd>Reeflat {manifest.minAppVersion}</dd></>}
     {row&&<><dt>{translate(zh, "workbench.package")}</dt><dd>{row.key}</dd></>}
     <dt>{translate(zh, "workbench.source")}</dt><dd>{row?.bundled?(translate(zh, "workbench.includedWithReeflat")):row?(translate(zh, "workbench.extensionPackage")):'Reeflat'}</dd>
     <dt>{translate(zh, "workbench.status")}</dt><dd>{status}{current&&(translate(zh, "workbench.inUse"))}</dd>
     {row?.environments?.backends&&<><dt>{translate(zh, "workbench.platforms")}</dt><dd>{row.environments.backends.map(key=>platforms[key]??key).join(' · ')}</dd></>}
     {row?.environments?.frontends&&<><dt>{translate(zh, "workbench.clients")}</dt><dd>{row.environments.frontends.map(key=>clients[key]?translate(zh, clients[key]):key).join(' · ')}</dd></>}
    </dl>
    <div data-rf-part="extension-description">
     {issue&&<p role="alert">{issue}</p>}
     {description&&<p>{description}</p>}
     {!!row?.views.length&&<><h3>{translate(zh, "workbench.components")}</h3><ul>{row.views.map(view=><li key={view.key}>{view.title[locale]}</li>)}</ul></>}
     {children}
    </div>
   </div>
  </section>}>
   <span data-rf-part="extension-icon" aria-hidden="true">{artwork}</span>
   <span data-rf-part="extension-copy"><strong>{name}</strong>{compatibility&&<span data-rf-part="extension-compatibility">{compatibility}</span>}{description&&<span data-rf-part="extension-summary">{description}</span>}</span>
  </DialogTrigger>
  {issue&&<div data-rf-part="settings-feedback"><p role="alert">{issue}</p></div>}
  <footer>{row?.pendingTrust?<button type="button" data-rf-variant="text" onClick={trust.market}>{translate(locale,'extension.pendingTrust')}</button>:<span data-rf-part="extension-status">{status}</span>}<div data-rf-part="extension-controls">{controls}</div></footer>
 </li>;
}
