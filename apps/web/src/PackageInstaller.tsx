import {translate, type MessageKey} from '../../../packages/i18n/messages.mts';
import {useContext,useEffect,useId,useImperativeHandle,useRef,useState,type Ref} from 'react';
import {extensionIssueMessage,type ExtensionManifest} from './extension-compatibility';
import {OperationError} from '@reeflat/contracts';
import {ExtensionTrust} from './extension-trust';
import {nativeInvoke,type ExtensionKind} from './native';
const messages={
 unsupported:"extension.unsupportedFormat",
 invalid:"workbench.cannotValidateThisPackageCheckTheFileAnd",
 changed:"workbench.extensionStateChangedThePackageIsKeptCheck",
 unconfirmed:"workbench.installationIsUnconfirmedThePackageIsKeptCheck",
 installed:"workbench.installed",
 confirmed:"workbench.installationStateConfirmed",
 notSelected:"workbench.thisPackageIsNotSelectedThePackageIs",
 unavailable:"workbench.cannotConfirmTheCurrentStateThePackageIs",
} as const;
export interface PackagePicker {choose(key?:string):void}
interface Inspection extends ExtensionManifest {kind:ExtensionKind;key:string;name:{en:string;zh:string};version:string;digest:string;requiredCapabilities:string[];activationAvailable:boolean;expectedRevision:number|null;selected:boolean;installed:boolean;context:string}
interface Selection {packageBase64:string;inspection:Inspection;blocked:boolean;requestId?:string}
function readPackage(file:File):Promise<string>{return new Promise((resolve,reject)=>{
 const reader=new FileReader();reader.onerror=()=>reject(Error('unreadable'));
 reader.onload=()=>{const value=reader.result;if(typeof value!=='string'||!value.includes(';base64,'))reject(Error('unreadable'));else resolve(value.slice(value.indexOf(';base64,')+8));};
 reader.readAsDataURL(file);
});}
export function PackageInstaller({ref,locale,onInstalled,beforeReplace,busy,setBusy,kind='plugin'}:{ref:Ref<PackagePicker>;locale:'zh'|'en';onInstalled:(enabledKey?:string)=>Promise<void>;beforeReplace?:((key:string)=>Promise<boolean>)|null;busy:boolean;setBusy:(busy:boolean)=>void;kind?:ExtensionKind}){
 const trust=useContext(ExtensionTrust);
 const picker=useRef<HTMLInputElement>(null),target=useRef(''),sequence=useRef(0),title=useRef<HTMLHeadingElement>(null);
 const [selection,setSelection]=useState<Selection>(),[message,setMessage]=useState<keyof typeof messages|''>('');
 const zh=locale==='zh',reviewId=useId(),suffix='.zip',label=kind==='plugin'?(translate(zh, "workbench.pluginPackage")):kind==='theme'?(translate(zh, "workbench.themePackage")):(translate(zh, "workbench.iconPackage"));
 useImperativeHandle(ref,()=>({choose(key=''){if(busy)return;target.current=key;picker.current?.click();}}),[busy]);
 useEffect(()=>{if(selection)title.current?.focus();},[selection?.inspection.digest]);
 const select=async(file:File|undefined)=>{
  if(!file)return;const current=++sequence.current,key=target.current;setBusy(true);setMessage('');setSelection(undefined);
  try{
   if(!file.name.toLowerCase().endsWith(suffix)||file.size<=0||file.size>4*1024*1024)throw Error('invalid');
   const packageBase64=await readPackage(file);
   const inspection=await nativeInvoke<Inspection>('platform.plugins.inspect',{kind,packageBase64,...(key?{key}:{})});
   if(inspection.kind!==kind)throw Error('Invalid extension kind');
   if(current===sequence.current)setSelection({packageBase64,inspection,blocked:false});
  }catch(error){
   if(current===sequence.current)setMessage(error instanceof OperationError&&error.code==='unsupported_plugin_declaration'?'unsupported':'invalid');
  }
  finally{if(current===sequence.current)setBusy(false);}
 };
 const issue=selection&&extensionIssueMessage(locale,selection.inspection);
 const install=async(enable=false)=>{
  if(!selection||busy||selection.blocked||issue)return;setBusy(true);setMessage('');
  const {inspection,packageBase64}=selection;
  try{
   if(!await trust.install(inspection.context))return;
   if(inspection.installed&&beforeReplace&&!await beforeReplace(inspection.key))return;
   const reply=await window.reeflat!.invoke('platform.plugins.install',{kind,enable,packageBase64,key:inspection.key,context:inspection.context,...(inspection.expectedRevision===null?{}:{expectedRevision:inspection.expectedRevision})});
   if(!reply.ok){setSelection({...selection,blocked:true,requestId:reply.id});setMessage(reply.code==='conflict'?'changed':'unconfirmed');return;}
   setSelection(undefined);await onInstalled(enable?inspection.key:undefined);setMessage('installed');
  }catch{setSelection({...selection,blocked:true});setMessage('unconfirmed');}
  finally{setBusy(false);}
 };
 const observe=async()=>{
  if(!selection||busy)return;setBusy(true);
  try{
   const {inspection,packageBase64}=selection;
   const actual=await nativeInvoke<Inspection>('platform.plugins.inspect',{kind,packageBase64,key:inspection.key,context:inspection.context});
   if(actual.selected){setSelection(undefined);await onInstalled();setMessage('confirmed');}
   else setMessage('notSelected');
  }catch{setMessage('unavailable');}
  finally{setBusy(false);}
 };
 const capabilities:Record<string,MessageKey>={
  'files.own.read':"workbench.readPluginFiles",'files.own.write':"workbench.changePluginFiles",
  'files.own.search':"workbench.searchPluginFiles",'ui.dialog':"workbench.interactiveDialogs",
  'api.changes.publish':"workbench.publishDataChanges",'jobs.own':"workbench.backgroundJobs",
 };
 return <div data-rf-part="package-installer">
  <input type="file" hidden ref={picker} accept={suffix} aria-label={label} onChange={event=>{const file=event.target.files?.[0];event.target.value='';void select(file);}}/>
  {(message||busy)&&<p role="status">{message?translate(zh,messages[message]):(translate(zh, "workbench.processing"))}</p>}
  {selection&&<section aria-labelledby={reviewId} data-rf-part="package-review"><h3 id={reviewId} tabIndex={-1} ref={title}>{selection.inspection.name[locale]} <span>{selection.inspection.version}</span></h3>
   {issue?<p role="alert">{issue}</p>:<p>{translate(locale,'extension.compatible',[selection.inspection.minAppVersion])}</p>}
   {!!selection.inspection.requiredCapabilities?.length&&<ul aria-label={translate(zh, "workbench.requestedCapabilities")}>{selection.inspection.requiredCapabilities.map(key=><li key={key}>{translate(zh,capabilities[key]??"workbench.capabilityNotCurrentlySupported")}</li>)}</ul>}
   {!issue&&!selection.inspection.activationAvailable&&<p>{translate(zh, "workbench.thisBuildCannotEnableThisExtension")}</p>}
   <div>
    {!selection.inspection.installed&&<button type="button" disabled={busy||selection.blocked||!!issue||!selection.inspection.activationAvailable} onClick={()=>void install(true)}>{translate(locale,'extension.installEnable')}</button>}
    <button type="button" data-rf-variant={selection.inspection.installed?undefined:'ghost'} disabled={busy||selection.blocked||!!issue} onClick={()=>void install()}>{selection.inspection.installed?translate(zh,kind==='plugin'?'workbench.updateAndDisable':'workbench.update'):translate(locale,'extension.installOnly')}</button>
    {selection.blocked&&<button type="button" disabled={busy} onClick={()=>void observe()}>{translate(zh, "workbench.checkInstallationState")}</button>}
    <button type="button" disabled={busy} onClick={()=>{sequence.current++;setSelection(undefined);setMessage('');}}>{translate(zh, "workbench.cancel")}</button></div>
  </section>}
 </div>;
}
