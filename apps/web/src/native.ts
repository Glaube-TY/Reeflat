import {extensionCompatibility,type ExtensionManifest,type ExtensionIssue} from './extension-compatibility';
import type {AppearanceMode} from './appearance-mode';
import type {ApplicationLanguage,LanguagePreference,MessageKey} from '../../../packages/i18n/messages.mts';
import {OperationError} from '@reeflat/contracts';
import {mobileHost,mobileInvoke,openMobileLink} from './mobile';
import {tauriHost,tauriInvoke} from './tauri-host';
export interface NativeView {entry?:string;resources?:string[];clientCapabilities?:string[];surfaceId:string;sessionId:string;generation:number;contentRevision:number;moduleKey:string;viewKey:string;mount:'desktop'|'mobilePrimary'|'mobileBento';workspaceId?:string;panelId?:string;cardId?:string;kind:'web'|'component';trustedBuiltin:boolean;readOnly:boolean;state:'active'|'closed'}
export interface NativeNavigation {surfaceId:string;id:string;workspaceId?:string;moduleKey:string;viewKey:string;detail?:{operationKey:string;entityId:string}}
export type NativeContextMenu = {workspaceId?:string;panelId?:string;x:number;y:number;surfaceId?:string;id?:string;closed?:false;items?:{key:string;title:{en:string;zh:string};group:string;disabled:boolean}[]}|{surfaceId:string;id:string;closed:true};
export type ExtensionKind='plugin'|'theme'|'icons';
export interface PluginRow extends ExtensionManifest {pendingTrust?:boolean;rescueVersion?:string;defaultViewKey?:string;searchSources?:(import('../../../sdk/plugin/index.js').SearchSourceDeclaration&{grant:string;enabled:boolean;defaultEnabled:boolean})[];syncError?:string;available?:boolean;environments?:import('../../../sdk/plugin/index.js').EnvironmentSupport;kind:ExtensionKind;description?:{en:string;zh:string};requiredCapabilities:string[];key:string;installationId:string;revision:number;name:{en:string;zh:string};version?:string;installed:boolean;enabled:boolean;bundled:boolean;trustedBuiltin:boolean;registered:boolean;maxInstances:number|null;context:string;configurable:boolean;appearance:{entry:string;resources:string[];icons:Record<string,string>}|null;views:(import('../../../sdk/plugin/index.js').ViewDeclaration&{available?:boolean})[]}
export interface NotificationPolicy {state:string;enabled:boolean;showPreview:boolean;version:number;enabledAt:number;permissionState?:string;backgroundMode?:'exact'|'inexact'|'while-running';exactAlarmState?:'granted'|'denied'|'not-applicable';backgroundPlanExpired?:boolean}
export type StartupBehavior='restore-last'|'choose-space';
export interface WindowPreferences {minimizeToTray:boolean;startupBehavior:StartupBehavior;state:string}
export interface UIZoomPreference {value:number;state:string}
export interface LoginItemState {supported:boolean;requested:boolean;enabled:boolean}
export type NetworkProxyMode='auto'|'direct';
export type ReleaseChannel = 'stable' | 'preview';
export interface NetworkDiagnostic {purpose:string;channel?:ReleaseChannel;source:string;route:string;stage:string;elapsedMs:number}
export interface DesktopDiagnostics {version:string;tauri?:string;webview2?:string;system:string;edition?:'development'|'installed'|'portable';network?:NetworkDiagnostic}
export interface UpdatePreferences {
 state:string;channel:ReleaseChannel;frequency:'manual'|'startup'|'daily'|'weekly';skippedVersion:string;
 lastCheckedAt:Record<ReleaseChannel,number>;backoffUntil:Record<ReleaseChannel,number>
}
export type UpdateChoice=Pick<UpdatePreferences,'channel'|'frequency'|'skippedVersion'|'state'>;
export interface ApplicationUpdate {
 bootPending?:boolean;
 postUpdate?:{outcome:'verified'|'incomplete'|'safe_mode_automatic'|'safe_mode_manual';fromVersion:string;targetVersion:string};
 taskId:string;sequence:number;channel:ReleaseChannel;edition:'installed'|'portable'|'development'|'release'|'debug';
 phase:'idle'|'checking'|'available'|'current'|'ahead'|'empty'|'unavailable'|'downloading'|'verifying'|'ready'|'installing'|'handoff'|'failed'|'cancelled'|'restart_required';
 preferences:UpdatePreferences;diagnostic?:NetworkDiagnostic;code?:string;
 progress?:{receivedBytes:number;totalBytes:number|null}|null;
 offer?:{version:string;channel:ReleaseChannel;size:number;notes:string;pubDate?:string;source:'r2'|'github';installable:boolean}
}
export type UpdateRequest={action:'snapshot'|'reportBoot'|'configure'|'auto'|'check'|'download'|'cancel'|'install';preferences?:UpdateChoice;taskId?:string;channel?:ReleaseChannel;version?:string};
export interface WindowChromeState {title:string;maximized:boolean;fullscreen:boolean;focused:boolean}
export interface LocalAPIInfo {enabled:boolean;remoteEnabled:boolean;url:string;error:string;port:number}
export interface DataSpaceState {opening?:'index'|'root';current:{path:string;name:string;spaceId?:string}|null;items:{path:string;spaceId:string;name:string;openedAt:number;savedAt:string;running:boolean;recovery?:boolean}[];error:string|null}
import type {ViewConflictPrompt} from './SyncConflicts';
import type {ConflictResolution} from '../../../sdk/plugin/index.js';
export interface NativeDialogState {conflict:(ViewConflictPrompt&{id:string})|null;revision:number;items:{surfaceId:string;requestId:string;language:'zh'|'en'}[];confirmations:{id:string;title:string;message:string;confirmLabel:string;cancelLabel:string}[]}
export interface NativeNotification {surfaceId:string;requestId?:string;key:string;action:'show'|'update'|'close'|'clear';message?:string;tone?:'info'|'success'|'warning'|'error'|'progress';duration?:number}
export type ViewIconPack={key:string;installationId:string;revision:number};
export type ViewPresentationSettings={language:'zh'|'en';icons:ViewIconPack|null};
export type ViewPresentationInput=Pick<ViewPresentationSettings,'language'>|(ViewPresentationSettings&{context:string;variables:Record<string,string>});
export interface Reply<T=unknown>{id?:string;ok:boolean;result?:T;code?:string;readonly retryAfterMs?:number}
declare global {interface Window {reeflat?:{
 invoke(operationId:string,input:unknown):Promise<Reply>;
 language?:{read():Promise<Reply<ApplicationLanguage>>;write(preference:LanguagePreference):Promise<Reply<ApplicationLanguage>>;onChange(listener:(language:ApplicationLanguage)=>void):()=>void};
 appearance?:{read():Promise<Reply<AppearanceMode>>;write(mode:AppearanceMode):Promise<Reply<AppearanceMode>>;onChange(listener:(mode:AppearanceMode)=>void):()=>void};
 application?:{diagnostics():Promise<Reply<DesktopDiagnostics>>;openLogs():Promise<Reply>};
 windowControls?:{zoom():Promise<Reply<UIZoomPreference>>;configureZoom(input:UIZoomPreference):Promise<Reply<UIZoomPreference>>;onZoom(handler:(input:UIZoomPreference)=>void):()=>void;loginItem():Promise<Reply<LoginItemState>>;configureLoginItem(enabled:boolean):Promise<Reply<LoginItemState>>;settings():Promise<Reply<WindowPreferences>>;configure(input:WindowPreferences):Promise<Reply<WindowPreferences>>;state():Promise<Reply<WindowChromeState>>;action(action:'minimize'|'toggle-maximize'|'close'):Promise<Reply>;drag?():Promise<Reply>;onState(handler:(state:WindowChromeState)=>void):()=>void};
 dialogs?:{state():Promise<Reply<NativeDialogState>>;confirm(id:string,confirmed:boolean):Promise<Reply>;resolveConflict(id:string,action:ConflictResolution['action']):Promise<Reply>;call(surfaceId:string,requestId:string,action:string,input?:unknown):Promise<Reply>;onState(handler:(state:NativeDialogState)=>void):()=>void};
 notificationPolicy?:{read():Promise<Reply<NotificationPolicy>>;configure(input:Pick<NotificationPolicy,'state'|'enabled'|'showPreview'>):Promise<Reply<NotificationPolicy>>;onChange(handler:()=>void):()=>void};
 notifications?:{onActivate(handler:(token:string)=>void):()=>void;result(input:{surfaceId:string;requestId:string;ok:boolean}):Promise<Reply>;onMessage(handler:(message:NativeNotification)=>void):()=>void};
 fileAccess?:{grant(plugin:string,write:boolean):Promise<Reply>};
 clipboard?:{writeText(text:string):Promise<Reply>;copyLocalToken():Promise<Reply>};
 localApi?:{state():Promise<Reply<LocalAPIInfo>>;configure(input:{enabled?:boolean;port?:number;remoteEnabled?:boolean;rotate?:boolean}):Promise<Reply<LocalAPIInfo>>;docs():Promise<Reply>};
 dataSpaces?:{onChange?(handler:()=>void):()=>void;state():Promise<Reply<DataSpaceState>>;action(action:'open'|'create'|'forget'|'manage'|'reveal',input?:unknown):Promise<Reply<{opened?:boolean;focused?:boolean;cancelled?:boolean}>>};
 lifecycle?:{onClose(handler:()=>Promise<boolean>):()=>void};
 workbench?:{onAction(handler:(action:'edit'|'settings')=>void):()=>void};
 views:{onNavigation(handler:(state:NativeNavigation)=>void):()=>void;menuResult(input:{surfaceId:string;id:string;key?:string}):Promise<Reply>;presentation(input:ViewPresentationInput):Promise<Reply>;onContextMenu(handler:(state:NativeContextMenu)=>void):()=>void;open(input:unknown):Promise<Reply<NativeView>>;close(id:string):Promise<Reply>;onState(handler:(state:NativeView|{surfaceId:string;state:'closed';reason?:string})=>void):()=>void};
}}}
export async function nativeInvoke<T=unknown>(operationId:string,input:unknown,signal?:AbortSignal):Promise<T>{
 if(operationId==='platform.search.query'&&signal){
  if(signal.aborted)throw new OperationError('cancelled');
  const reply=await hostInvoke<T>(operationId,input,false,signal);
  if(!reply.ok)throw new OperationError(reply.code??'unknown',reply.result);
  return reply.result as T;
 }
 if(typeof window!=='undefined'&&window.reeflat){
  const reply=await window.reeflat.invoke(operationId,input);
  if(!reply.ok)throw new OperationError(reply.code??'unknown',reply.result);
  if(mobileHost&&operationId!=='platform.account.browser.start'&&reply.result&&typeof reply.result==='object'&&'state' in reply.result&&reply.result.state==='client-required'&&'uri' in reply.result&&typeof reply.result.uri==='string'){
   await openMobileLink(reply.result.uri);return {state:'requested'} as T;
  }
  return reply.result as T;
 }
 const reply=await httpInvoke<T>(operationId,input);
 if(!reply.ok)throw new OperationError(reply.code??'unknown',reply.result);
 return reply.result as T;
}

const isolated=new Map<string,ExtensionIssue>();
const installation=(row:PluginRow)=>row.context+'/'+row.key+'/'+row.installationId+'/'+row.revision;
export function isolateExtension(row:PluginRow,code:'runtime_failed'|'load_failed'|'extension_timeout') {
 const id=installation(row);
 if(isolated.has(id)||row.issue)return;
 const stage=code==='runtime_failed'?'run':'load';
 isolated.set(id,{stage,code});
 window.dispatchEvent(new Event('reeflat-isolated'));
 void nativeInvoke('platform.plugins.report-failure',{key:row.key,installationId:row.installationId,revision:row.revision,stage,code}).catch(()=>{});
}

export function gateExtension(row:PluginRow):PluginRow {
 const issue=extensionCompatibility(row)??isolated.get(installation(row));
 return issue?{...row,issue,available:false,registered:false,views:row.views??[],name:row.name??{zh:row.key,en:row.key}}:row;
}

export async function readPlugins(kind?:ExtensionKind):Promise<PluginRow[]>{
 let cursor='',all:PluginRow[]=[];
 for(let page=0;page<8;page++){
  const result=await nativeInvoke<{items:PluginRow[];nextCursor:string}>('platform.plugins.list',{limit:16,...(kind?{kind}:{}),...(cursor?{cursor}:{})});
  all=all.concat(result.items);cursor=result.nextCursor;if(!cursor)return all.map(gateExtension);
 }
 throw new Error('Invalid catalog cursor');
}

const workspaceErrors:Record<string,MessageKey>={
 insufficient_storage:"workbench.insufficientStorage",
 workspace_upgrade_failed:"workbench.workspaceUpgradeFailed",
 workspace_identity_lost:"workbench.workspaceIdentityLost",
 workspace_group_unproven:"workbench.workspaceGroupUnproven",
 workspace_name_conflict:"workbench.workspaceNameConflict",
 workspace_changed:"workbench.workspaceChanged",
 unsupported_format:"workbench.workspaceFormatUnsupported",
 workspace_incomplete:"workbench.workspaceIncomplete",
 protected_path:"workbench.chooseADataFolderOutsideTheApplicationAnd",
 unsafe_path:"workbench.thisLocationCannotBeOpenedSafelyChooseA",
 root_in_use:"workbench.anotherApplicationInstanceIsUsingThisWorkspaceClose",
 workspace_unavailable:"workbench.cannotOpenThisWorkspaceCheckTheFolderPermissions",
 index_unavailable:"workbench.cannotReadTheWorkspaceListCheckAccessTo",
};
export function workspaceErrorMessage(code?:string):MessageKey {
 return workspaceErrors[code??'workspace_unavailable']??"workbench.theActionCouldNotCompleteTryAgain";
}

export function canAddPanel(row:PluginRow|undefined,panels:{moduleKey:string;viewKey:string}[],viewKey:string):boolean {
 if(!row?.installed||!row.enabled||!row.registered||row.available===false)return false;const view=row.views.find(view=>view.key===viewKey);if(!view||view.available===false||!view.hosts.includes('desktopCanvas'))return false;const owned=panels.filter(panel=>panel.moduleKey===row.key);return (row.maxInstances===null||owned.length<row.maxInstances)&&(view.maxInstances===null||owned.filter(panel=>panel.viewKey===viewKey).length<view.maxInstances);
}

const clientHeader='X-Reeflat-View-Client';
let viewClient:Promise<string>|undefined;
function accessHeaders():Record<string,string>{
 const token=window.sessionStorage.getItem('reeflat_session_token');
 return token?{Authorization:`Bearer ${token}`}:{};
}
async function createViewClient(){
 const reply=await fetch('/api/views/client',{method:'POST',headers:accessHeaders()});
 const client=reply.headers.get(clientHeader);
 if(!reply.ok||!client)throw new OperationError(reply.status===401?'unauthorized':'view_unavailable');
 return client;
}
export async function closeBrowserViews(){
 const opening=viewClient;
 viewClient=undefined;
 if(!opening)return;
 const client=await opening;
 await fetch('/api/views/client',{method:'DELETE',keepalive:true,headers:{...accessHeaders(),[clientHeader]:client}});
}
export async function httpInvoke<T=unknown>(operationId:string,input:unknown,keepalive=false,renew=true,signal?:AbortSignal):Promise<Reply<T>>{
 const request=input&&typeof input==='object'?input:null;
 const opening=operationId.startsWith('platform.search.')||operationId==='platform.views.open'&&request&&'mount' in request&&(request.mount==='mobilePrimary'||request.mount==='mobileBento');
 if(opening)viewClient??=createViewClient();
 const bound=request&&('surfaceId' in request||opening)?viewClient:undefined;
 const headers={'Content-Type':'application/json',...accessHeaders()} as Record<string,string>;
 if(bound){
  try{headers[clientHeader]=await bound;}
  catch{if(viewClient===bound)viewClient=undefined;return {ok:false,code:'view_unavailable'};}
 }
 const res=await fetch('/api/broker',{method:'POST',signal,keepalive:keepalive||operationId==='platform.events.close',headers,body:JSON.stringify({format:1,id:crypto.randomUUID(),operationId,input})});
 if(bound&&res.status===410){
  if(viewClient===bound)viewClient=undefined;
  if(opening&&renew)return httpInvoke<T>(operationId,input,keepalive,false,signal);
  return {ok:false,code:'view_unavailable'};
 }
 if(!res.ok){
  const codes:Record<number,string>={401:'unauthorized',403:'forbidden',429:'busy',503:'service_unavailable'};
  if(res.status===401&&headers.Authorization&&headers.Authorization===accessHeaders().Authorization)window.dispatchEvent(new Event('reeflat-session-expired'));
  const retry=res.headers.get('Retry-After')?.trim()??'';
  const delay=/^\d+$/.test(retry)?Number(retry)*1000:/^[a-z]{3}/i.test(retry)?Date.parse(retry)-Date.now():NaN;
  return {ok:false,code:codes[res.status]??'capability_unavailable',...(!Number.isNaN(delay)?{retryAfterMs:Math.max(0,Math.min(30000,delay))}:{})};
 }
 return await res.json() as Reply<T>;
}

export async function hostInvoke<T=unknown>(operationId:string,input:unknown,keepalive=false,signal?:AbortSignal):Promise<Reply<T>>{
 if(tauriHost)return tauriInvoke<T>(operationId,input,signal);
 const reply=await (mobileHost?mobileInvoke<T>(operationId,input,signal):httpInvoke<T>(operationId,input,keepalive,true,signal));
 return reply;
}
