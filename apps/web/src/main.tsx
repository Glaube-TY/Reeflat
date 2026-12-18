import {translate} from '../../../packages/i18n/messages.mts';
import {observeUpdates,useUpdate} from './updates';
import {hasUpdate} from './update-state';
import {subscribeEntityChanges} from '../../../sdk/plugin/sync.js';
import {connectEntityEvents} from './sync-events';
import {clearPluginAppIconCache} from './PluginAppIcon';
import {languageOptions, setLanguage, useLanguage, useLanguagePreference} from './language';
import {lazy,Suspense,useCallback,useEffect,useLayoutEffect,useRef,useState,type ComponentProps} from 'react';
import { createRoot } from 'react-dom/client';
import {createPortal} from 'react-dom';
import {newReeflatId,OperationError} from '@reeflat/contracts';
import { nativeInvoke, readPlugins, canAddPanel, workspaceErrorMessage, type PluginRow, type NativeNavigation } from './native';
import {CanvasPanel,initialLayout,type CurrentLayout,type GeometryChange,type LayoutControl,type LayoutSnapshot,type PanelLayout} from './Canvas';
import {geometry,sameGeometry,tilePanels} from './layout';
import {ContextMenu,ContextMenuProvider,type MenuState} from '../../../sdk/plugin/menu-react';
import {workbenchMenu} from './context-menu';
import {PanelPicker,panelTransfer} from './PanelPicker';
import {WorkspaceList,WorkspaceManager,type WorkspaceOrderScope} from './WorkspaceManager';
import {Startup} from './Startup';
import {StartupScreen} from './StartupScreen';
import {WindowSettings} from './WindowSettings';
import {setAppearanceMode,useAppearanceMode} from './appearance-mode';
import {NotificationCenterControl,NotificationSettings,type NotificationRoute} from './Notifications';
import {SettingsWindow,type SettingsTab} from './SettingsWindow';
import {SettingSelect} from './SettingSelect';
import {SettingsGroup} from './SettingsGroup';
import {SnapshotSettings} from './SnapshotSettings';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {AssistantNavigation,type AssistantBridge,type AssistantReference} from '../../../sdk/plugin/assistant-react';
import {AgentDrawer} from './AgentDrawer';
import {DialogHost,NotificationHost} from './DialogHost';
import {useModalLayer} from './overlays';
import {bindPopover,confirm,notify} from '../../../sdk/plugin/ui.js';
import {SidebarResizeHandle} from '../../../sdk/plugin/sidebar-react.js';
import type {DataSpaceState,Reply} from './native';
import './data-spaces.css';
import {appearanceModeReady,exitMobileStartup,mobileHost,mobileNotificationSourcesReady,mobileShell,mobileStartupState,retryMobileStartup,saveMobileAttachment} from './mobile';
import {setInlineViewActivity,waitForInlineViewIdle} from './browser-host';
import {waitForSearchDialog} from './mobile-search';
import {MobileWorkbench,type MobileController} from './MobileWorkbench';
import {visitSetting} from './MobileSettings';
import {useExtensionSession} from './extension-session';
import {ExtensionSettings} from './ExtensionSettings';
import {GettingStartedNavigation,PanelDetailNavigation,PanelErrorBoundary,PluginPanel,readPanelCreation,readPanelDetail,type GettingStartedAction,viewIdentity,viewSelector,type ViewEntry,type PanelEntry} from './PluginManager';
import {defaultTheme,Icon,useAppearance} from './appearance';
import {ViewPresentationContext} from './view-presentation';
import {startupEvent,startupFailed} from './startup-host';
import {extensionsSettled} from './extension-loading';
import {restoreTauriPresentation,tauriHost,tauriWorkbenchReady} from './tauri-host';
import './fonts.css';
import '../../../themes/kestrel-web/theme.css';

interface Preferences {id:string|null;revision:number;globalThemeKey:string;workspaceSidebarVisible:boolean;panelHeadersVisible:boolean}
interface WorkspaceSelection {activeWorkspaceId:string|null;selectionState:string}
interface WorkspaceSelectionReceipt extends WorkspaceSelection {workbenchState:string}
interface Workbench extends WorkspaceSelection {icons:{key:string;state:string};state:string;context:string;preferences:Preferences;workspaces:{id:string;name:string}[];panels:PanelEntry[]}
interface WorkspacePending {requestId:string;operation:'workspace'|'preferences';createdAt:number;outcome:'unknown'|'confirmed'|'rejected'}
interface WorkspaceAttempt {operationId:string;input:Record<string,unknown>;requestId?:string;rejected?:boolean}
interface WorkspaceOutcome extends WorkspacePending {input:Record<string,unknown>;result:unknown;error:string|null}
interface Change {action:'create'|'rename'|'remove'|'createPanel'|'removePanel'|'clearPanels';workspaceId:string;panelId?:string;moduleKey?:string;viewKey?:string;name?:string}
interface LayoutMove extends GeometryChange {panelId:string}
type LayoutStep=LayoutMove[];
interface LayoutHistory {past:LayoutStep[];future:LayoutStep[]}
interface LayoutBatch {
 context:string;
 items:{control:LayoutControl;before:CurrentLayout;target:PanelLayout}[];
 finish:(applied:boolean)=>void;
 rejected?:boolean;
}
const emptyLayoutHistory:LayoutHistory={past:[],future:[]};
const layoutHistoryLimit=64;
const recoveryMessages={
 retained:"workbench.aPreviousChangeNeedsAttentionYourInputWas",
 unavailable:"workbench.cannotConfirmRetainedChangesCheckState",
 unknown:"workbench.theOriginalChangeIsStillUnconfirmedYourInput",
 checked:"workbench.theOriginalResultWasCheckedYourInputIs",
 resultUnavailable:"workbench.cannotConfirmTheOriginalResultCheckAgainLater",
 next:"workbench.anotherRetainedChangeNeedsAttentionYourInputWas",
 kept:"workbench.cannotConfirmTheOriginalResultYourInputIs",
} as const;
const NetworkProxySettings=lazy(()=>import('./NetworkProxySettings'));
const AboutDiagnostics=lazy(()=>import('./AboutDiagnostics'));
const ExternalFileAccess=lazy(()=>import('./ExternalFileAccess'));
const NetworkServiceSettings=lazy(()=>import('./NetworkServiceSettings'));
const PluginAPISettings=lazy(()=>import('./PluginAPISettings').then(module=>({default:module.PluginAPISettings})));
const AccountPage=lazy(()=>import('./AccountPage'));
const SyncSettings=lazy(()=>import('./SyncSettings'));
const readWorkbench=()=>nativeInvoke<Workbench>('platform.workspaces.read',{});
function workspaceScopes(operation:string,input:Record<string,unknown>):string[] {
 if(operation==='preferences'||operation==='platform.workspaces.preferences')return ['preferences'];
 if(operation==='platform.workspaces.icons')return ['icons'];
 if(operation==='platform.workspaces.select')return [];
 if(input.action==='reorder'&&Array.isArray(input.order)&&input.order.every(id=>typeof id==='string'))return input.order;
 return [typeof input.workspaceId==='string'&&input.workspaceId?input.workspaceId:'*'];
}
function scopesOverlap(left:string[],right:string[]) {
 return left.some(first=>right.some(second=>first===second||((first==='*'||second==='*')&&!['preferences','icons'].includes(first)&&!['preferences','icons'].includes(second))));
}
function updateRowsById<T>(old:T[],next:T[],id:(row:T)=>string):T[] {
 const entries=new Map(old.map(row=>[id(row),row]));
 const updated=next.map(row=>{
  const previous=entries.get(id(row));
  return previous&&JSON.stringify(previous)===JSON.stringify(row)?previous:row;
 });
 return old.length===updated.length&&updated.every((row,index)=>row===old[index])?old:updated;
}
const AgentSettings=lazy(()=>import('./AgentSettings'));
function MobileExtensions(props:ComponentProps<typeof ExtensionSettings>){
 const [settled,setSettled]=useState(false);
 useEffect(()=>{
  const page=document.getElementById('settings-page-extensions')?.closest('[data-rf-ui=mobile-page]');
  let current=true;
  const motions=page?.getAnimations().map(motion=>motion.finished)??[];
  void Promise.allSettled(motions).then(()=>{
   if(current&&page?.isConnected)setSettled(true);
  });
  return ()=>{current=false;};
 },[]);
 return <ExtensionSettings {...props} active={props.active&&settled}/>;
}

const SettingsExtensions=mobileShell?MobileExtensions:ExtensionSettings;

function App({space}:{space?:DataSpaceState}) {
 useLayoutEffect(()=>clearPluginAppIconCache,[]);
 const updateAvailable=hasUpdate(useUpdate());
 const modalOpen=useModalLayer();
 const locale=useLanguage(),languagePreference=useLanguagePreference(),[settings,setSettings]=useState(false),[layoutEditing,setLayoutEditing]=useState(false),[visitedSettings,setVisitedSettings]=useState<ReadonlySet<SettingsTab>>(()=>new Set());
 const [settingsPath,setSettingsPath]=useState<(SettingsTab|null)[]>([mobileShell?null:'general']);
 const settingsTab=settingsPath.at(-1)??null;
 const setSettingsTab=(tab:SettingsTab|null)=>{
  if(mobileShell&&settings&&tab&&document.querySelector('[data-rf-settings-pending]')){
   notify(translate(locale,'workbench.resolveUnsavedPanelInputFirst'),{key:'mobile-protected'});
   return;
  }
  setSettingsPath(path=>mobileShell&&settings?visitSetting(path,tab):[tab]);
 };
 const [aboutVisited,setAboutVisited]=useState(false);
 useEffect(()=>{
  if(!mobileShell&&settings&&settingsTab&&['sync','api','network'].includes(settingsTab))setVisitedSettings(previous=>previous.has(settingsTab)?previous:new Set([...previous,settingsTab]));
  if(!settings)setAboutVisited(false);
  else if(settingsTab==='about')setAboutVisited(true);
 },[settings,settingsTab]);
 const [workbench,setWorkbench]=useState<Workbench>(),[workspaceId,setWorkspaceId]=useState('');
 const workbenchRef=useRef<Workbench|undefined>(undefined);
 useLayoutEffect(()=>{
  if(mobileShell){setSettings(false);setSettingsPath([null]);setVisitedSettings(new Set());}
 },[workbench?.context]);
 const [menu,setMenu]=useState<MenuState>(),[managing,setManaging]=useState(false),[editTarget,setEditTarget]=useState(''),[initializingPanel,setInitializingPanel]=useState(''),[recoveryUnavailable,setRecoveryUnavailable]=useState(false),[workspaceChecked,setWorkspaceChecked]=useState(false),[snap,setSnap]=useState(true),[selectedPanel,setSelectedPanel]=useState(''),[layoutInteracting,setLayoutInteracting]=useState('');
 const menuRef=useRef<MenuState|undefined>(undefined);
 const closeMenu=useCallback((dismissed=true)=>{const previous=menuRef.current;menuRef.current=undefined;setMenu(undefined);if(dismissed)previous?.onDismiss?.();},[]);
 const showMenu=useCallback((next:MenuState)=>{menuRef.current?.onDismiss?.();menuRef.current=next;setMenu(next);},[]);
 const board=useRef<HTMLDivElement>(null),sidebar=useRef<HTMLElement>(null),panelPalette=useRef<HTMLElement>(null);
 const restoredTauriPresentation=useRef(false),tauriPanel=useRef('');
 tauriPanel.current=selectedPanel;
 const [workspacePane,setWorkspacePane]=useState(false);
 const sidebarEntry=useRef<HTMLButtonElement>(null),sidebarHideTimer=useRef<ReturnType<typeof setTimeout>>(undefined);
 const shell=useRef<HTMLDivElement>(null),[compact,setCompact]=useState(false);
 const sidebarHidden=compact||workbench?.preferences.workspaceSidebarVisible===false;
 useEffect(()=>{if(sidebarHidden&&sidebar.current)return bindPopover(sidebar.current,{returnFocus:false,contains:target=>target instanceof Node&&!!sidebarEntry.current?.contains(target)});},[sidebarHidden]);
 const hideSidebar=()=>{clearTimeout(sidebarHideTimer.current);if(sidebar.current?.matches(':popover-open'))sidebar.current.hidePopover();};
 const revealSidebar=(focus=false)=>{
  clearTimeout(sidebarHideTimer.current);
  if(!sidebarHidden||managing||layoutInteracting)return;
  if(sidebar.current&&!sidebar.current.matches(':popover-open'))sidebar.current.showPopover();
  if(focus)sidebar.current?.focus({preventScroll:true});
 };
 const leaveSidebar=()=>{clearTimeout(sidebarHideTimer.current);sidebarHideTimer.current=setTimeout(()=>{if(!sidebar.current?.querySelector('[data-rf-ui=sidebar-resize][data-dragging]')&&!sidebar.current?.matches(':hover')&&!sidebarEntry.current?.matches(':hover')&&!sidebar.current?.contains(document.activeElement))hideSidebar();},220);};
 useEffect(()=>{if(!sidebarHidden)setWorkspacePane(false);window.addEventListener('blur',hideSidebar);return()=>{clearTimeout(sidebarHideTimer.current);window.removeEventListener('blur',hideSidebar);};},[sidebarHidden]);
 const [preferenceDraft,setPreferenceDraft]=useState<Partial<Preferences>>({}),[iconDraft,setIconDraft]=useState<string>();
 const [recovering,setRecovering]=useState(true);
 const [startupAttempt,setStartupAttempt]=useState(0),[shutdownPending,setShutdownPending]=useState(false),[startupSlow,setStartupSlow]=useState(false);
 const [retrying,setRetrying]=useState(false);
 useEffect(()=>{
  if(!mobileHost||!recovering||workbench)return;
  let active=true;
  const slow=setTimeout(()=>setStartupSlow(true),5000);
  const check=async()=>{
   try{
    const {phase}=await mobileStartupState();
    if(!active)return;
    const waiting=phase==='CLOSING'||phase==='WAITING';
    setShutdownPending(waiting);
    if(waiting)timer=setTimeout(check,400);
   }catch{if(active)setShutdownPending(false);}
  };
  let timer=setTimeout(check,300);
  return()=>{active=false;clearTimeout(timer);clearTimeout(slow);};
 },[startupAttempt,recovering,workbench]);
 useLayoutEffect(()=>{const node=shell.current;if(!node)return;const observer=new ResizeObserver(([entry])=>setCompact(entry.contentRect.width<=600));observer.observe(node);return()=>observer.disconnect();},[!!workbench,recovering]);
 useEffect(()=>{if(workbench&&!recovering)return observeUpdates();},[!!workbench,recovering]);
 const [error,setError]=useState(''),[busy,setBusy]=useState(false),[name,setName]=useState(''),[editing,setEditing]=useState<'create'|'rename'|'remove'>();
 // shortcut: device-local selection/layout intents still need M6 recovery; Shared requests are retained by Go.
 const pending=useRef<WorkspaceAttempt|undefined>(undefined),devicePending=useRef<WorkspaceAttempt|undefined>(undefined),opening=useRef(false),nameInput=useRef<HTMLInputElement>(null);
 const retained=useRef<WorkspaceOutcome[]>([]),[retainedRequests,setRetainedRequests]=useState<WorkspaceOutcome[]>([]);
 const acceptRecovery=(requests:WorkspaceOutcome[])=>{retained.current=requests;setRetainedRequests(requests);};
 const workspaceFlight=useRef<Promise<boolean>|undefined>(undefined),sidebarFlight=useRef(Promise.resolve());
 const editScope=useRef<WorkspaceOrderScope|undefined>(undefined),managerReturnFocus=useRef<HTMLElement|null>(null),composingName=useRef(false);
 const pendingLayout=useRef<LayoutBatch|undefined>(undefined),[layoutUnconfirmed,setLayoutUnconfirmed]=useState(false);
 const blockedScope=(scopes:string[])=>scopes.length>0&&(recovering||recoveryUnavailable||retainedRequests.some(report=>scopesOverlap(workspaceScopes(report.operation,report.input),scopes))||!!devicePending.current&&scopesOverlap(workspaceScopes(devicePending.current.operationId,devicePending.current.input),scopes));
 const workspaceWriteBlocked=(id:string)=>blockedScope([id||'*'])||layoutUnconfirmed&&pendingLayout.current?.items[0]?.before.workspaceId===id;
 const mutationsBlocked=workspaceWriteBlocked(workspaceId),preferencesBlocked=blockedScope(['preferences']),iconsBlocked=blockedScope(['icons']);
 const editBlocked=workspaceWriteBlocked(editTarget);
 const inlineEditing=editing==='create'||editing==='rename',navigationBlocked=(busy||recovering)&&!workspaceFlight.current;
 const zh=locale==='zh';
 const guards=useRef(new Map<string,Set<()=>Promise<boolean>>>()),visited=useRef(new Set<string>());
 const [retirementBlocked,setRetirementBlocked]=useState(false);
 const [layoutHistory,setLayoutHistory]=useState<LayoutHistory>(emptyLayoutHistory),[layoutWrites,setLayoutWrites]=useState(0);
 const layoutWorkspace=useRef(''),layoutControls=useRef(new Map<string,LayoutControl>());
 const layoutBusy=!!layoutInteracting||layoutWrites>0;
 useLayoutEffect(()=>{
  layoutWorkspace.current=layoutEditing?workspaceId:'';
  setLayoutHistory(emptyLayoutHistory);
 },[layoutEditing,workspaceId]);
 const registerLayout=useCallback((id:string,control:LayoutControl)=>{
  layoutControls.current.set(id,control);
  return()=>{layoutControls.current.delete(id);};
 },[]);
 const onLayoutWrite=useCallback((delta:1|-1)=>setLayoutWrites(count=>count+delta),[]);
 const rememberLayout=useCallback((scope:string,step:LayoutStep)=>{
  if(layoutWorkspace.current!==scope)return;
  setLayoutHistory(history=>({past:[...history.past.slice(1-layoutHistoryLimit),step],future:[]}));
 },[]);
 const onGeometryCommit=useCallback((entry:PanelEntry,change:GeometryChange)=>{
  rememberLayout(entry.workspaceId,[{panelId:entry.panelId,...change}]);
 },[rememberLayout]);
 // Retain visited panels so navigation keeps their input and view connection.
 useEffect(()=>{if(workspaceId)visited.current.add(workspaceId);},[workspaceId]);
 const registerGuard=useCallback((id:string,handler:()=>Promise<boolean>)=>{let handlers=guards.current.get(id);if(!handlers){handlers=new Set();guards.current.set(id,handlers);}handlers.add(handler);return()=>{handlers.delete(handler);if(!handlers.size)guards.current.delete(id);};},[]);
 const prepareRetire=async(ids:string[])=>{
  for(const id of ids)for(const handler of [...guards.current.get(id)??[]]){try{if(await handler()===false){setRetirementBlocked(true);return false;}}catch{setRetirementBlocked(true);return false;}}
  setRetirementBlocked(false);return true;
 };
 const prepareSwitch=(ids:string[])=>prepareRetire(ids.filter(id=>!workbenchRef.current?.panels.some(panel=>panel.panelId===id)));
 const prepareClose=async()=>{
  if(mobileHost&&(recovering||!workbenchRef.current))return false;
  const naming=inlineEditing&&!!editScope.current;if(naming&&!await finishWorkspaceName())return false;
  if(!naming&&busy||opening.current||pendingLayout.current||devicePending.current||!naming&&editing&&name.trim()) {setRetirementBlocked(true);return false;}
  await sidebarFlight.current;return prepareRetire(Array.from(guards.current.keys()));
 };
 useEffect(()=>window.reeflat?.lifecycle?.onClose(prepareClose),[busy,editing,name,recovering]);
 const extensions=useExtensionSession(recovering?undefined:workbench?.context,locale,prepareClose);
 const {records}=extensions,safeMode=extensions.safety?.safeMode===true;
 useEffect(()=>{
  if(mobileHost&&extensions.ready)void mobileNotificationSourcesReady().catch(()=>notify(translate(locale,'workbench.notificationTargetUnavailable'),{key:'reminder-target-unavailable'}));
 },[extensions.ready]);
 useEffect(()=>{
  if(!workbench?.context)return;let active=true,touched=false;
  void nativeInvoke<{widths:Record<string,number>}>('platform.ui.sidebars.read',{}).then(value=>{if(active&&!touched)for(const [key,width]of Object.entries(value.widths))document.documentElement.style.setProperty('--rf-'+key+'-width',width+'px');}).catch(()=>{});
  const save=(event:Event)=>{const {key,width}=(event as CustomEvent<{key:string;width:number}>).detail;touched=true;sidebarFlight.current=sidebarFlight.current.then(async()=>{const previous=await nativeInvoke<{state:string}>('platform.ui.sidebars.read',{});await nativeInvoke('platform.ui.sidebars.write',{key,width,state:previous.state});}).catch(()=>{if(active)notify(translate(zh, "workbench.sidebarWidthIsUnconfirmedReopenToCheck"),{tone:'error'});});};
  document.documentElement.addEventListener('reeflat-sidebar-width',save);return()=>{active=false;document.documentElement.removeEventListener('reeflat-sidebar-width',save);};
 },[workbench?.context,locale]);
 const themeKey=safeMode?defaultTheme:workbench?.preferences.globalThemeKey??defaultTheme;
 const {mode:appearanceMode,effectiveMode}=useAppearanceMode();
 const appearance=useAppearance(records,themeKey,safeMode?defaultTheme:workbench?.icons.key??defaultTheme,effectiveMode,workbench?.context,locale);
 const announced=useRef('');
 useEffect(()=>{
  if(!recovering&&!workbench&&error)startupFailed();
 },[recovering,!!workbench,error]);
 useEffect(()=>{
  const state=extensions.safety;
  if(recovering||!workbench||!extensions.ready||!state||state.stage!=='ready'||announced.current===state.instance||appearance.loading||appearance.iconsLoading)return;
  const reveal=()=>{
   if(!extensionsSettled()){timer=setTimeout(reveal,50);return;}
   if(tauriHost&&board.current&&!restoredTauriPresentation.current){
    restoredTauriPresentation.current=true;
    restoreTauriPresentation(board.current,setSelectedPanel);
   }
   performance.mark('reeflat:workbench-rendered');
   if(tauriHost)tauriWorkbenchReady(()=>board.current?{panel:tauriPanel.current||null,x:board.current.scrollLeft,y:board.current.scrollTop}:undefined);
   announced.current=state.instance;
   void startupEvent('ready',state).catch(startupFailed);
  };
  let timer=setTimeout(reveal,0);
  return()=>clearTimeout(timer);
 },[recovering,workbench?.context,extensions.ready,extensions.safety,appearance.loading,appearance.iconsLoading]);
 const accept=useCallback((value:Workbench)=>{
  const previous=workbenchRef.current;
  if(previous&&previous.context!==value.context)clearPluginAppIconCache();
  if(previous?.context===value.context)value={...value,workspaces:updateRowsById(previous.workspaces,value.workspaces,row=>row.id),panels:updateRowsById(previous.panels,value.panels,row=>row.panelId)};
  workbenchRef.current=value;setWorkbench(value);setWorkspaceId(current=>value.activeWorkspaceId??(value.workspaces.some(row=>row.id===current)?current:value.workspaces[0]?.id??''));
 },[]);
 const loadRecovery=async(value:Workbench):Promise<WorkspaceOutcome[]>=>{
  const requests=await nativeInvoke<WorkspacePending[]>('platform.workspaces.pending',{context:value.context});
  if(!Array.isArray(requests)||requests.length>128)throw Error('Invalid retained requests');
  const byId=new Map(retained.current.map(report=>[report.requestId,report]));
  for(const request of requests){
   const report=await nativeInvoke<WorkspaceOutcome|null>('platform.workspaces.outcome',{context:value.context,requestId:request.requestId}).catch(()=>null);
   if(report?.requestId!==request.requestId||!['workspace','preferences'].includes(report.operation)||!['confirmed','rejected','unknown'].includes(report.outcome)){
    if(!byId.has(request.requestId))byId.set(request.requestId,{...request,outcome:'unknown',input:{},result:null,error:null});
    continue;
   }
   if(report.outcome==='confirmed'){
    byId.delete(report.requestId);
    await nativeInvoke('platform.workspaces.forget',{context:value.context,requestId:report.requestId}).catch(()=>{});
   }else byId.set(report.requestId,report);
  }
  return [...byId.values()];
 };
 const [remoteWorkspace,setRemoteWorkspace]=useState(0),appliedWorkspace=useRef(0);
 useEffect(()=>subscribeEntityChanges(['platform'],changes=>{
  if(changes.some(change=>change.kind==='query.changed'||['workspace','workspace-panel','user-preferences'].includes(change.type)))setRemoteWorkspace(value=>value+1);
 }),[]);
 useLayoutEffect(()=>workbench?.context?connectEntityEvents():undefined,[workbench?.context]);
 useEffect(()=>{
  if(recovering||busy||layoutBusy||editing||remoteWorkspace===appliedWorkspace.current)return;
  const before=workbenchRef.current;
  let active=true;
  void readWorkbench().then(latest=>{
   if(!active||!before||before.context!==latest.context||opening.current)return;
   if(workbenchRef.current===before){appliedWorkspace.current=remoteWorkspace;accept(latest);}
   else setRemoteWorkspace(value=>value+1);
  }).catch(()=>{});
  return()=>{active=false;};
 },[remoteWorkspace,recovering,busy,layoutBusy,editing,accept]);
 useEffect(()=>{let current=true;performance.mark('reeflat:workbench-request');
  const layoutRead=readWorkbench().then(async layout=>{
   performance.mark('reeflat:workbench-read');if(!current)return;accept(layout);
   performance.mark('reeflat:recovery-start');
   try{const reports=await loadRecovery(layout);if(current)acceptRecovery(reports);}
   catch{if(current){setRecoveryUnavailable(true);setError('unavailable');}}
   finally{performance.mark('reeflat:recovery-read');}
  });
  void layoutRead.catch(reason=>{
   if(!current)return;
   performance.mark('reeflat:startup-failed');setWorkspaceChecked(false);
   setError(mobileHost?translate(locale,reason?.code==='workspace_close_unconfirmed'?'workbench.shutdownUnconfirmed':workspaceErrorMessage(reason?.code)):'unavailable');
  }).finally(()=>{
   if(current)setRecovering(false);
  });return()=>{current=false;};},[startupAttempt]);

 useEffect(()=>{if(inlineEditing){nameInput.current?.focus({preventScroll:true});nameInput.current?.select();nameInput.current?.scrollIntoView({block:'nearest'});}},[editing,editTarget]);
 const check=async()=>{
  if(opening.current)return;opening.current=true;setBusy(true);
  try{
   const latest=await readWorkbench(),reports=await loadRecovery(latest);accept(latest);acceptRecovery(reports);
   setRecoveryUnavailable(false);setWorkspaceChecked(!!devicePending.current);setError(devicePending.current?'checked':'');
  }catch{setWorkspaceChecked(false);setError('resultUnavailable');}
  finally{opening.current=false;setBusy(false);}
 };
 const adoptWorkspaceState=async(report?:WorkspaceOutcome)=>{
  if(opening.current||!report&&!workspaceChecked)return;opening.current=true;setBusy(true);
  try{
   const latest=await readWorkbench();
   if(report){
    const original=await nativeInvoke<WorkspaceOutcome|null>('platform.workspaces.outcome',{context:latest.context,requestId:report.requestId});
    if(original?.outcome==='unknown'||!original&&report.outcome!=='rejected')throw Error('Unconfirmed original request');
    if(original)await nativeInvoke('platform.workspaces.forget',{context:latest.context,requestId:report.requestId});
    acceptRecovery(retained.current.filter(item=>item.requestId!==report.requestId));
   }else{
    devicePending.current=undefined;setWorkspaceChecked(false);setIconDraft(undefined);
   }
   if(!retained.current.some(item=>scopesOverlap(workspaceScopes(item.operation,item.input),[editTarget]))){
    editScope.current=undefined;setEditing(undefined);setName('');
   }
   if(!retained.current.some(item=>item.operation==='preferences'))setPreferenceDraft({});
   accept(latest);setError('');
  }catch{setWorkspaceChecked(false);setError('kept');}
  finally{opening.current=false;setBusy(false);}
 };
 const write=async(operationId:string,build:(latest:Workbench)=>unknown,snapshot?:Workbench)=>{
  let attempt:WorkspaceAttempt|undefined;
  try{
   const latest=snapshot??await readWorkbench();if(workbench&&latest.context!==workbench.context)throw Error('Host changed');
   const built=build(latest);if(!built||typeof built!=='object'||Array.isArray(built))throw Error('Invalid workspace input');
   const requestId=operationId==='platform.workspaces.change'||operationId==='platform.workspaces.preferences'?newReeflatId():undefined;
   const input:Record<string,unknown>={...built as Record<string,unknown>,...(requestId?{requestId}:{})};if(blockedScope(workspaceScopes(operationId,input)))throw Error('Unconfirmed workspace intent');
   attempt={operationId,input,requestId};pending.current=attempt;setWorkspaceChecked(false);
   let result:unknown;
   try{result=await nativeInvoke(operationId,input);}catch(error){
    if(pending.current&&error instanceof OperationError&&['conflict','forbidden','invalid_argument','capability_unavailable','body_too_large'].includes(error.code))pending.current.rejected=true;
    throw error;
   }
   let next:Workbench,refreshLayout=false;
   if(operationId==='platform.workspaces.select'){
    const saved=result as WorkspaceSelectionReceipt;
    if(!saved||saved.activeWorkspaceId!==input.workspaceId||typeof saved.selectionState!=='string'||!/^[a-f0-9]{64}$/.test(saved.selectionState)||
       typeof saved.workbenchState!=='string'||!/^[a-f0-9]{64}$/.test(saved.workbenchState))throw Error('Invalid workspace selection');
    next={...latest,activeWorkspaceId:saved.activeWorkspaceId,selectionState:saved.selectionState};
    refreshLayout=saved.workbenchState!==latest.state;
   }else if(operationId==='platform.workspaces.change'&&snapshot===latest&&input.action==='create'&&input.state===latest.state&&workbenchRef.current===latest){
    const saved=result as {workspaceId?:string;state?:string};
    if(!saved||typeof saved.workspaceId!=='string'||saved.workspaceId!==input.workspaceId||!saved.state||!/^[a-f0-9]{64}$/.test(saved.state)||typeof input.name!=='string')throw Error('Invalid workspace creation');
    next={...latest,state:saved.state,workspaces:[...latest.workspaces,{id:saved.workspaceId,name:input.name.trim()}]};
   }else{
    next=await readWorkbench();if(next.context!==latest.context)throw Error('Host changed');
   }
   accept(next);pending.current=undefined;
   if(refreshLayout)window.setTimeout(()=>{
    if(workbenchRef.current!==next||pending.current||opening.current)return;
    void readWorkbench().then(fresh=>{
     if(workbenchRef.current===next&&!pending.current&&!opening.current&&fresh.context===next.context&&fresh.selectionState===next.selectionState)accept(fresh);
    }).catch(()=>{});
   },250);
   if(requestId)void nativeInvoke('platform.workspaces.forget',{context:latest.context,requestId}).catch(()=>{});
   return next;
  }catch(error){
   if(!attempt)throw error;
   if(operationId==='platform.workspaces.select'){
    const attempted=attempt.input;
    pending.current=undefined;
    const fresh=await readWorkbench().catch(()=>undefined);
    if(fresh&&fresh.context===attempted?.context){
     accept(fresh);
     if(fresh.activeWorkspaceId===attempted?.workspaceId)return fresh;
    }
    notify(translate(zh, "workbench.couldNotSwitchWorkspaceTryAgain"),{tone:'error'});
    throw error;
   }
   if(snapshot&&error instanceof OperationError&&['conflict','not_found'].includes(error.code)){
    const fresh=await readWorkbench().catch(()=>undefined);
    if(fresh?.context===snapshot.context){
     const rejected=pending.current;
     accept(fresh);pending.current=undefined;
     if(rejected?.input.action==='create')editScope.current={context:fresh.context,state:fresh.state};
     if(rejected?.requestId&&(rejected.input.action==='create'||rejected.input.action==='clearPanels'))void nativeInvoke('platform.workspaces.forget',{context:fresh.context,requestId:rejected.requestId}).catch(()=>{});
     notify(translate(zh, "workbench.workspacesChangedSelectAgain"),{tone:'info'});throw error;
    }
   }
   pending.current=undefined;
   if(attempt.requestId){
    const operation=operationId==='platform.workspaces.change'?'workspace':'preferences';
    const original=operation==='workspace'?attempt.input:attempt.input.preferences as Record<string,unknown>;
    acceptRecovery([...retained.current,{requestId:attempt.requestId,operation,createdAt:Date.now(),input:original,result:null,error:null,outcome:attempt.rejected?'rejected':'unknown'}]);
   }else{
    devicePending.current=attempt;
    setWorkspaceChecked(false);setError(translate(zh,"workbench.changeUnconfirmedInputKeptCheckStateBeforeChoosing"));
   }
   throw error;
  }
 };
 const change=(input:Change,snapshot?:Workbench)=>write('platform.workspaces.change',latest=>({...input,state:latest.state,context:latest.context}),snapshot);
 const select=async(id:string)=>{
  const snapshot=workbenchRef.current,currentId=snapshot?.activeWorkspaceId??workspaceId;
  if(snapshot?.activeWorkspaceId===id)return snapshot;
  if(id!==currentId&&!await prepareSwitch(snapshot?.panels.filter(panel=>panel.workspaceId===currentId).map(panel=>panel.panelId)??[]))throw Error('protected_input');
  return write('platform.workspaces.select',latest=>({workspaceId:id,selectionState:latest.selectionState,context:latest.context}),snapshot);
 };
 const selectWorkspace=async(id:string)=>{
  if(!await finishWorkspaceName())return;
  if(opening.current)return;opening.current=true;setBusy(true);
  const previous=workspaceId;
  setWorkspaceId(id);
  try{await select(id);setSettings(false);setManaging(false);if(sidebar.current?.matches(':popover-open'))sidebar.current.hidePopover();}
  catch{setWorkspaceId(workbenchRef.current?.activeWorkspaceId??previous);}
  finally{opening.current=false;setBusy(false);}
 };
 const savePreferences=async(patch:Partial<Pick<Preferences,'workspaceSidebarVisible'|'panelHeadersVisible'|'globalThemeKey'>>)=>{
  if(preferencesBlocked||!await finishWorkspaceName())return false;
  if(opening.current)return false;opening.current=true;setBusy(true);
  setPreferenceDraft(patch);
  try{await write('platform.workspaces.preferences',latest=>({context:latest.context,preferences:{...latest.preferences,...patch,id:latest.preferences.id??newReeflatId()}}));setPreferenceDraft({});return true;}catch{return false;}finally{opening.current=false;setBusy(false);}
 };
 const saveIcons=async(key:string)=>{
  if(iconsBlocked||!await finishWorkspaceName()||opening.current)return false;opening.current=true;setBusy(true);setIconDraft(key);
  try{await write('platform.workspaces.icons',latest=>({context:latest.context,state:latest.icons.state,key}));setIconDraft(undefined);return true;}catch{return false;}finally{opening.current=false;setBusy(false);}
 };
 const addPanel=async(row:PluginRow,viewKey:string,position?:{x:number;y:number},copy?:PanelLayout)=>{
  if(mobileShell)throw Error('navigation_unavailable');
  if(opening.current)return;opening.current=true;setBusy(true);
  try{
   if(!canAddPanel(row,workbench?.panels.filter(panel=>panel.workspaceId===workspaceId)??[],viewKey))throw Error('Panel limit or binding changed');
   const copyZ=copy?Math.max(0,...Array.from(document.querySelectorAll<HTMLElement>('[data-rf-part=canvas-panel]')).filter(node=>!node.hidden).map(node=>Number(node.dataset.z)||0)):0;if(copyZ>=Number.MAX_SAFE_INTEGER)throw Error('Panel layer limit');
   let id=workspaceId;
   if(!id){id=newReeflatId();await change({action:'create',workspaceId:id,name:translate(zh, "workbench.workspace")});await select(id);}
   const panelId=newReeflatId();
   {
    setInitializingPanel(panelId);await change({action:'createPanel',workspaceId:id,panelId,moduleKey:row.key,viewKey});
    const state=await nativeInvoke<{layoutState:string}>('platform.workspaces.layout.read',{workspaceId:id,panelId});
    const declaration=row.views.find(view=>view.key===viewKey),layout=copy?{...copy,x:Math.min(1-copy.width,copy.x+.03),y:Math.min(1-copy.height,copy.y+.03),zIndex:copyZ+1,locked:false}:initialLayout(workbench?.panels.filter(panel=>panel.workspaceId===id).length??0,declaration?.preferredWidth,declaration?.preferredHeight);
    if(position){layout.x=Math.min(1-layout.width,Math.max(0,position.x));layout.y=Math.min(1-layout.height,Math.max(0,position.y));}
    await write('platform.workspaces.layout.write',latest=>({context:latest.context,workspaceId:id,panelId,layoutState:state.layoutState,layout}));
   }
   setSettings(false);panelPalette.current?.hidePopover();return panelId;
  }catch(error){setError(translate(zh, "workbench.panelAdditionUnconfirmedCheckWorkspaceState"));throw error;}finally{setInitializingPanel('');opening.current=false;setBusy(false);}
 };
 const mobileController=useRef<MobileController|null>(null);
 const findDetailPanel=(moduleKey:string,viewKey:string,origin:string)=>{
  const candidates=workbenchRef.current?.panels.filter(panel=>panel.moduleKey===moduleKey&&panel.viewKey===viewKey&&!panel.conflicted)??[];
  return candidates.find(panel=>panel.workspaceId===origin)??candidates[0];
 };
 const mobilePrimary=(moduleKey:string,viewKey:string)=>({moduleKey,viewKey,mount:'mobilePrimary' as const});
 const reachView=async(target:ViewEntry,focus:boolean,handoff=false,entity?:string)=>{
  let visit:Awaited<ReturnType<MobileController['select']>>|undefined;
  if('mount' in target){
   const controller=mobileController.current;
   if(!controller)throw Error('navigation_unavailable');
   visit=await controller.select(viewIdentity(target),handoff,entity);
  }else if(target.workspaceId!==workspaceId){
   await selectWorkspace(target.workspaceId);
   if(workbenchRef.current?.activeWorkspaceId!==target.workspaceId)throw Error('navigation_unavailable');
  }
  const selector=viewSelector(target)+'[data-surface-id]';
  const deadline=performance.now()+3000;
  do{
   const node=document.querySelector<HTMLElement>(selector),surfaceId=node?.dataset.surfaceId,generation=Number(node?.dataset.viewGeneration);
   const detail=node&&focus?readPanelDetail(node):undefined;
   if((!visit||visit.active())&&surfaceId&&Number.isSafeInteger(generation)&&node?.getClientRects().length&&!node.closest('[inert],[hidden]')&&(!focus||detail)){
    const canvasPanel=node.closest<HTMLElement>('[data-rf-part=canvas-panel]');
    canvasPanel?.scrollIntoView({block:'nearest'});
    canvasPanel?.focus({preventScroll:true});
    return {node,surfaceId,generation,detail,visit};
   }
   await new Promise(resolve=>window.setTimeout(resolve,25));
  }while(performance.now()<deadline);
  visit?.restore();
  throw Error('navigation_unavailable');
 };
 const dialogRequest=(result:unknown)=>result&&typeof result==='object'&&'requestId' in result&&typeof result.requestId==='string'?result.requestId:undefined;
 const confirmPanelDialog=async(surfaceId:string,result:unknown)=>{
  const requestId=dialogRequest(result);
  if(requestId)await waitForSearchDialog(surfaceId,requestId,()=>setInlineViewActivity(surfaceId,true));
 };
 const showPanelDetail=async(target:ViewEntry,operation:string,input:{id:string},focus:boolean,handoff=false)=>{
  const destination=await reachView(target,focus,handoff,focus?input.id:undefined),{node,surfaceId,generation,detail,visit}=destination;
  try{
   const result=await nativeInvoke<unknown>('platform.views.invoke',{surfaceId,operationId:target.moduleKey+'/'+operation,input});
   if(visit&&!visit.active()||!node.isConnected||node.dataset.surfaceId!==surfaceId||Number(node.dataset.viewGeneration)!==generation||!node.getClientRects().length)throw Error(mobileHost&&dialogRequest(result)?'dialog_unavailable':'navigation_unavailable');
   if(!detail){
    if(visit&&dialogRequest(result)){
     try{await confirmPanelDialog(surfaceId,result);}
     catch{throw Error('dialog_unavailable');}
     visit.restore();
    }
    return {destination,result};
   }
   if((result as {id?:string}|null)?.id!==input.id||readPanelDetail(node)!==detail)throw Error('navigation_unavailable');
   return {destination,result:await detail(operation,input)};
  }catch(cause){visit?.restore();throw cause;}
 };
 const navigationBusy=useRef<boolean|string>(false),navigationHandler=useRef<(request:NativeNavigation)=>Promise<void>>(async()=>{});
 navigationHandler.current=async request=>{
  const complete=(input:{panelId:string}|{targetSurfaceId:string;targetGeneration:number}|{failed:true})=>nativeInvoke('platform.views.navigation.complete',{surfaceId:request.surfaceId,requestId:request.id,...input});
  if(navigationBusy.current===request.id)return;
  if(navigationBusy.current||opening.current||busy||!mobileShell&&mutationsBlocked||settings||managing||layoutEditing||workspacePane||!mobileShell&&request.workspaceId!==workspaceId){await complete({failed:true}).catch(()=>{});return;}
  navigationBusy.current=request.id;
  const originController=mobileController.current;
  let rollback:(()=>void)|undefined;
  try {
   if(mobileShell){
    const origin=document.querySelector<HTMLElement>('[data-mobile-view][data-surface-id="'+CSS.escape(request.surfaceId)+'"]');
    if(!origin?.getClientRects().length||origin.closest('[hidden],[inert]'))throw Error('navigation_unavailable');
    const target=mobilePrimary(request.moduleKey,request.viewKey);
    await nativeInvoke('platform.views.navigation.claim',{surfaceId:request.surfaceId,requestId:request.id});
    const destination=request.detail?(await showPanelDetail(target,request.detail.operationKey,{id:request.detail.entityId},true,true)).destination:await reachView(target,false,true);
    rollback=destination.visit?.restore;
    if(destination.node.dataset.surfaceId!==destination.surfaceId||Number(destination.node.dataset.viewGeneration)!==destination.generation)throw Error('navigation_unavailable');
    await complete({targetSurfaceId:destination.surfaceId,targetGeneration:destination.generation});
    return;
   }
   if(request.detail){
    const target=findDetailPanel(request.moduleKey,request.viewKey,workspaceId);
    if(!target){
     notify(translate(zh, "workbench.addTheMainNotesPanelFirst"),{tone:'info',key:'summary-main-required'});
     await complete({failed:true});
     return;
    }
    await nativeInvoke('platform.views.navigation.claim',{surfaceId:request.surfaceId,requestId:request.id});
    await showPanelDetail(target,request.detail.operationKey,{id:request.detail.entityId},true);
    await complete({panelId:target.panelId});
    return;
   }
   await nativeInvoke('platform.views.navigation.claim',{surfaceId:request.surfaceId,requestId:request.id});
   const latest=await readWorkbench(),rows=await readPlugins();
   if(latest.context!==workbench?.context||latest.activeWorkspaceId!==request.workspaceId)throw Error('Navigation context changed');
   const row=rows.find(row=>row.key===request.moduleKey&&row.enabled&&row.registered);
   if(!row||!row.views.some(view=>view.key===request.viewKey))throw Error('Provider View unavailable');
   let panel=latest.panels.find(panel=>panel.workspaceId===request.workspaceId&&panel.moduleKey===request.moduleKey&&panel.viewKey===request.viewKey);
   if(!panel){await addPanel(row,request.viewKey);const saved=await readWorkbench();panel=saved.panels.find(panel=>panel.workspaceId===request.workspaceId&&panel.moduleKey===request.moduleKey&&panel.viewKey===request.viewKey);}
   if(!panel)throw Error('Panel was not retained');
   await complete({panelId:panel.panelId});
   const panelId=panel.panelId;
   requestAnimationFrame(()=>{const node=document.querySelector<HTMLElement>('[data-rf-part=canvas-panel][data-panel-id="'+panelId+'"]');node?.scrollIntoView({block:'nearest'});node?.focus({preventScroll:true});});
  }catch{rollback?.();await complete({failed:true}).catch(()=>{});}
  finally{
   if(mobileShell){
    await Promise.race([waitForInlineViewIdle(request.surfaceId),new Promise(resolve=>setTimeout(resolve,8000))]);
    originController?.finishNavigation();
   }
   navigationBusy.current=false;
  }
 };
 useEffect(()=>window.reeflat!.views.onNavigation(request=>{void navigationHandler.current(request);}),[]);
 const openPanelDetail=async(entry:ViewEntry,viewKey:string,operation:string,input:{id:string},focus=false)=>{
  if(navigationBusy.current||opening.current||busy||!mobileShell&&mutationsBlocked||settings||managing||layoutEditing||modalOpen)throw Error('navigation_unavailable');
  const target='mount' in entry?mobilePrimary(entry.moduleKey,viewKey):findDetailPanel(entry.moduleKey,viewKey,entry.workspaceId);
  if(!target)throw Error('main_view_required');
  navigationBusy.current=true;
  try{return (await showPanelDetail(target,operation,input,focus)).result;}
  finally{navigationBusy.current=false;}
 };
 const navigateNotification=async(route:NotificationRoute)=>{
  if(!route.moduleKey||!route.viewKey||!route.detail||navigationBusy.current||opening.current||busy||!mobileShell&&mutationsBlocked||settings||managing||layoutEditing||modalOpen)throw Error('navigation_unavailable');
  const {moduleKey,viewKey,detail}=route;
  navigationBusy.current=true;
  try{
   let target:ViewEntry|undefined=mobileShell?mobilePrimary(moduleKey,viewKey):findDetailPanel(moduleKey,viewKey,workspaceId);
   if(!target&&!mobileShell){
    const row=records.find(record=>record.key===moduleKey);
    if(!row)throw Error('component_unavailable');
    const panelId=await addPanel(row,viewKey);
    target=(await readWorkbench()).panels.find(panel=>panel.panelId===panelId);
   }
   if(!target)throw Error('navigation_unavailable');
   await showPanelDetail(target,detail.operationKey,{id:detail.entityId},false);
  }finally{navigationBusy.current=false;}
 };
 const removePanel=async(panel:PanelEntry)=>{
  if(!layoutEditing||opening.current)return;opening.current=true;setBusy(true);
  try{
   if(!await prepareRetire([panel.panelId]))return;
   await change({action:'removePanel',workspaceId:panel.workspaceId,panelId:panel.panelId});
   const keep=(step:LayoutStep)=>step.every(item=>item.panelId!==panel.panelId);
   setLayoutHistory(history=>({past:history.past.filter(keep),future:history.future.filter(keep)}));
  }finally{opening.current=false;setBusy(false);}
 };
 const finishLayoutBatch=(batch:LayoutBatch,saved:(LayoutSnapshot|null)[],applied:boolean)=>{
  for(let index=0;index<batch.items.length;index++){
   const {control}=batch.items[index],snapshot=saved[index];
   if(snapshot)control.accept(snapshot);
   else control.preview(undefined);
  }
  pendingLayout.current=undefined;setLayoutUnconfirmed(false);
  batch.finish(applied);
  if(!applied)notify(translate(zh, "workbench.layoutWasNotAppliedShowingTheSavedLayout"),{tone:'error',duration:4500});
 };
 const rereadLayoutBatch=async(batch:LayoutBatch)=>{
  try{
   const saved=await Promise.all(batch.items.map(async({control})=>{
    try{return await control.read();}
    catch(error){if(error instanceof OperationError&&error.code==='not_found')return null;throw error;}
   }));
   if(saved.some(value=>!value)){
    const latest=await readWorkbench();
    if(latest.context!==batch.context||saved.some((value,index)=>!value&&latest.panels.some(panel=>panel.panelId===batch.items[index].before.panelId)))throw Error('Layout membership changed');
    accept(latest);
   }
   const applied=!batch.rejected&&saved.every((snapshot,index)=>{
    const layout=snapshot?.layout,target=batch.items[index].target;
    return !!layout&&sameGeometry(layout,target)&&layout.zIndex===target.zIndex&&layout.locked===target.locked&&layout.viewConfigJson===target.viewConfigJson;
   });
   finishLayoutBatch(batch,saved,applied);
  }catch{setLayoutUnconfirmed(true);}
 };
 const checkLayoutBatch=async()=>{
  const batch=pendingLayout.current;
  if(!batch||opening.current)return;
  opening.current=true;setBusy(true);
  try{await rereadLayoutBatch(batch);}
  finally{opening.current=false;setBusy(false);}
 };
 const saveLayoutBatch=async(step:LayoutStep,complete:boolean,finish:LayoutBatch['finish'])=>{
  const current=workbenchRef.current,items:LayoutBatch['items']=[];
  if(!current||opening.current||mutationsBlocked)return;
  for(const move of step){
   const control=layoutControls.current.get(move.panelId),before=control?.current();
   if(!control||!before||before.workspaceId!==workspaceId||before.layout.locked||!sameGeometry(before.layout,move.before)){
    notify(translate(zh, "workbench.panelLayoutsChangedCheckThemAndTryAgain"),{tone:'error',duration:4500});finish(false);return;
   }
   items.push({control,before,target:{...before.layout,...move.after}});
  }
  opening.current=true;setBusy(true);
  const batch:LayoutBatch={context:current.context,items,finish};
  pendingLayout.current=batch;
  for(const item of items)item.control.preview(item.target);
  try{
   const states=await nativeInvoke<Record<string,string>>('platform.workspaces.layout.batch',{
    context:current.context,workspaceId,complete,updates:items.map(({before,target})=>({
     panelId:before.panelId,layoutState:before.layoutState,...geometry(target),initialZIndex:target.zIndex,
    })),
   });
   const saved=items.map(({before,target})=>{
    const layoutState=states?.[before.panelId];
    if(typeof layoutState!=='string'||!/^[0-9a-f]{64}$/.test(layoutState))throw Error('Invalid layout receipt');
    return {...before,layout:target,layoutState};
   });
   finishLayoutBatch(batch,saved,true);
  }catch(error){
   batch.rejected=error instanceof OperationError&&['conflict','forbidden','invalid_argument','body_too_large'].includes(error.code);
   await rereadLayoutBatch(batch);
  }finally{opening.current=false;setBusy(false);}
 };
 const arrangeLayout=async()=>{
  if(!layoutEditing||opening.current||busy||mutationsBlocked||layoutBusy)return;
  const bounds=board.current?.getBoundingClientRect();
  const panels=workbenchRef.current?.panels.filter(panel=>panel.workspaceId===workspaceId);
  if(!bounds||!panels?.length)return;
  const layouts=new Map<string,PanelLayout>();
  for(const panel of panels){
   const current=layoutControls.current.get(panel.panelId)?.current();
   if(!current){
    notify(translate(zh, "workbench.resolvePendingPanelLayoutsFirst"),{tone:'warning',duration:4500});return;
   }
   if(current.layout.locked){
    notify(translate(zh, "workbench.unlockPanelsBeforeUsingSmartLayout"),{tone:'info',duration:4500});return;
   }
   layouts.set(panel.panelId,current.layout);
  }
  const placements=tilePanels([...layouts].map(([panelId,layout])=>({panelId,geometry:layout})),bounds);
  if(!placements){
   notify(translate(zh, "workbench.notEnoughCanvasSpaceEnlargeTheWindowAnd"),{tone:'info',duration:4500});return;
  }
  const step=placements.map(({panelId,geometry:after})=>({panelId,before:geometry(layouts.get(panelId)!),after}));
  if(step.some(move=>!sameGeometry(move.before,move.after)))await saveLayoutBatch(step,true,applied=>{if(applied)rememberLayout(workspaceId,step);});
 };
 const replayLayout=async(undo:boolean)=>{
  if(!layoutEditing||opening.current||busy||mutationsBlocked||layoutBusy)return;
  const {past,future}=layoutHistory,step=(undo?past:future).at(-1);
  if(!step)return;
  const complete=(applied:boolean)=>setLayoutHistory(!applied?emptyLayoutHistory:
   undo?{past:past.slice(0,-1),future:[...future,step]}:{past:[...past,step],future:future.slice(0,-1)});
  const moves=undo?step.map(move=>({...move,before:move.after,after:move.before})):step;
  if(moves.length>1){await saveLayoutBatch(moves,false,complete);return;}
  const move=moves[0];
  opening.current=true;
  try{
   const replayed=layoutControls.current.get(move.panelId)?.replay(move);
   setBusy(true);
   const applied=!!await replayed;
   complete(applied);
   if(!applied)notify(translate(zh, "workbench.couldNotApplyLayoutHistoryCheckThePanel"),{tone:'error'});
  }finally{opening.current=false;setBusy(false);}
 };
 const clearPanels=async()=>{
  if(!layoutEditing||opening.current||busy||mutationsBlocked||layoutBusy)return;
  const snapshot=workbenchRef.current;
  const target=snapshot?.workspaces.find(row=>row.id===workspaceId);
  const ids=snapshot?.panels.filter(panel=>panel.workspaceId===workspaceId).map(panel=>panel.panelId);
  if(!snapshot||!target||!ids?.length)return;
  opening.current=true;
  try{
   if(!await confirm({
    tone:'danger',label:translate(zh, "workbench.clearWorkbench2"),
    message:translate(zh, "workbench.removeAllPanelsFromPluginsAndTheirData", [target.name, ids.length]),
    confirmLabel:translate(zh, "workbench.clearWorkbench"),
   }))return;
   setBusy(true);
   if(!await prepareRetire(ids))return;
   await change({action:'clearPanels',workspaceId},snapshot);
   setSelectedPanel('');setLayoutHistory(emptyLayoutHistory);
  }catch{
   // The workspace writer provides the original request's recovery and conflict feedback.
  }finally{opening.current=false;setBusy(false);}
 };
 const submitWorkspace=(value=name):Promise<boolean>=>{
  if(workspaceFlight.current)return workspaceFlight.current;
  if(opening.current||!editing||!editScope.current||composingName.current||editBlocked||pending.current)return Promise.resolve(false);
  if(inlineEditing&&!value.trim()){closeManager();return Promise.resolve(true);}
  opening.current=true;setBusy(true);setName(value);
  workspaceFlight.current=(async()=>{
   try{
    if(editing==='remove'&&!await prepareRetire(workbench?.panels.filter(panel=>panel.workspaceId===editTarget).map(panel=>panel.panelId)??[]))return false;
    const input={action:editing,workspaceId:editTarget,...(editing==='remove'?{}:{name:value}),...editScope.current};
    await write('platform.workspaces.change',()=>input,editing==='create'?workbenchRef.current:undefined);
    editScope.current=undefined;setEditing(undefined);setName('');setManaging(false);
    if(editing==='create')await select(editTarget);
    return true;
   }catch{return false;}finally{opening.current=false;setBusy(false);}
  })().finally(()=>{workspaceFlight.current=undefined;});
  return workspaceFlight.current;
 };
 const finishWorkspaceName=()=>inlineEditing&&editScope.current&&!editBlocked?submitWorkspace(nameInput.current?.value??name):Promise.resolve(true);
 const reorderWorkspaces=async(order:string[],scope:WorkspaceOrderScope)=>{
  if(opening.current)return;opening.current=true;setBusy(true);
  try{await write('platform.workspaces.change',()=>({action:'reorder',workspaceId:'',order,...scope}));}finally{opening.current=false;setBusy(false);}
 };
 const openManager=async(mode?:'create'|'rename'|'remove',row?:{id:string;name:string},trigger:HTMLElement|null=document.activeElement instanceof HTMLElement?document.activeElement:null)=>{
  if(mode&&!await finishWorkspaceName())return;
  if(opening.current||!workbench)return;
  if(!mode&&inlineEditing){setManaging(false);if(sidebarHidden&&!sidebar.current?.matches(':popover-open'))sidebar.current?.showPopover();requestAnimationFrame(()=>nameInput.current?.focus({preventScroll:true}));return;}
  if(!managing)managerReturnFocus.current=trigger;
  if(mode==='remove'||editing==='remove')hideSidebar();setManaging(mode==='remove'||editing==='remove');setSettings(false);
  if(editing==='remove'||mode&&workspaceWriteBlocked(row?.id??'')&&mode!=='create')return;
  opening.current=true;setBusy(true);
  try{
   const latest=mode==='create'?(workbenchRef.current??workbench):await readWorkbench();if(latest.context!==workbench.context)throw Error('Host changed');
   accept(latest);const target=row?latest.workspaces.find(item=>item.id===row.id):undefined;
   if(row&&!target)throw Error('Workspace changed');
   setEditTarget(mode==='create'?newReeflatId():target?.id??latest.activeWorkspaceId??workspaceId);
   if(mode){editScope.current={state:latest.state,context:latest.context};setName(mode==='create'?'':target?.name??'');setEditing(mode);if(mode!=='remove'&&sidebarHidden&&!sidebar.current?.matches(':popover-open'))sidebar.current?.showPopover();}
  }catch{setWorkspaceChecked(false);setError(translate(zh, "workbench.cannotConfirmWorkspacesCheckState"));}
  finally{opening.current=false;setBusy(false);}
 };
 const closeManager=()=>{if(busy||opening.current||workspaceFlight.current)return;setManaging(false);if(!editBlocked&&!pending.current){editScope.current=undefined;setEditing(undefined);setName('');setRetirementBlocked(false);}};
 const toggleSettings=async()=>{if(pendingLayout.current||!await finishWorkspaceName())return;hideSidebar();setManaging(false);if(mobileShell&&!settings)setSettingsTab(null);setSettings(value=>!value);};
 const toggleSidebar=async()=>{if(!await finishWorkspaceName())return;hideSidebar();if(compact){sidebarEntry.current?.focus({preventScroll:true});return;}await savePreferences({workspaceSidebarVisible:sidebarHidden});if(!sidebarHidden)sidebarEntry.current?.focus({preventScroll:true});};
 const toggleLayoutEditing=async(next=!layoutEditing)=>{if(opening.current||next&&mutationsBlocked||pendingLayout.current?.items[0]?.before.workspaceId===workspaceId||!await finishWorkspaceName()||!await prepareRetire(workbench?.panels.filter(panel=>panel.workspaceId===workspaceId).map(panel=>panel.panelId)??[]))return;setSelectedPanel('');setLayoutEditing(next);};
 const gettingStarted=async(action:GettingStartedAction)=>{
  if(opening.current||busy||!mobileShell&&mutationsBlocked||navigationBusy.current)return;
  if(action==='components'){
   if(mobileShell)await mobileController.current?.showComponents();
   else{
    await toggleLayoutEditing(true);
    requestAnimationFrame(()=>document.querySelector<HTMLButtonElement>('[data-rf-part=add-panel-launcher]')?.click());
   }
   return;
  }
  const row=records.find(row=>row.key===action&&row.enabled&&row.registered);
  if(!row)throw Error('component_unavailable');
  navigationBusy.current=true;
  try{
   let selector:string;
   if(mobileShell){
    const target=mobilePrimary(action,'main');
    await reachView(target,false);
    selector=viewSelector(target);
   }else{
    const known=workbenchRef.current?.panels.find(panel=>panel.moduleKey===action&&panel.viewKey==='main'&&panel.workspaceId===workspaceId);
    const id=known?.panelId??await addPanel(row,'main');
    if(!id)throw Error('component_unavailable');
    selector='[data-rf-part=panel][data-panel-id="'+CSS.escape(id)+'"]';
   }
   const deadline=performance.now()+5000;
   do{
    const panel=document.querySelector<HTMLElement>(selector),create=panel&&readPanelCreation(panel);
    if(panel&&create&&panel.getClientRects().length){
     panel.scrollIntoView({block:'nearest'});
     await create();
     return;
    }
    await new Promise(resolve=>window.setTimeout(resolve,25));
   }while(performance.now()<deadline);
   throw Error('component_unavailable');
  }finally{navigationBusy.current=false;}
 };
 const nativeWorkbenchAction=useRef<(action:'edit'|'settings')=>void>(()=>{});
 nativeWorkbenchAction.current=action=>{if(action==='edit')void toggleLayoutEditing(true);else void toggleSettings();};
 useEffect(()=>window.reeflat?.workbench?.onAction(action=>nativeWorkbenchAction.current(action)),[]);
 const closeOwnedMenu=useCallback((owned:MenuState)=>{if(menuRef.current===owned)closeMenu();},[closeMenu]);
 const contributeMenu=(next:MenuState)=>{
  const inWorkbench=(next.workbenchActions??!!next.returnFocus?.closest('[data-rf-part=workbench]'))&&!mobileShell&&!modalOpen&&!settings&&!managing;
  const merged=inWorkbench?workbenchMenu(next,[{key:'$edit-page',label:layoutEditing?(translate(zh, "workbench.finishEditing")):(translate(zh, "workbench.editWorkbench")),disabled:navigationBlocked||!workbench||!layoutEditing&&mutationsBlocked,run:()=>{void toggleLayoutEditing();}},{key:'$settings',label:translate(zh, "workbench.workbenchSettings"),disabled:navigationBlocked||!workbench,run:()=>{void toggleSettings();}}],translate(zh, "workbench.more")):next;
  showMenu(merged);return merged;
 };
 const contextMenus={open:contributeMenu,close:closeOwnedMenu};
 const contextual=(x:number,y:number,kind:'sidebar'|'canvas',workspace=workspaceId,origin?:HTMLElement|null)=>{
  const target=origin??(document.activeElement instanceof HTMLElement?document.activeElement:null);
  const row=workbench?.workspaces.find(row=>row.id===workspace),disabled=navigationBlocked||!workbench;
  const actions=kind==='sidebar'?[
   {label:translate(zh, "workbench.newWorkspace"),disabled,run:()=>openManager('create',undefined,target)},
   ...(row?[{label:translate(zh, "workbench.rename"),disabled:disabled||workspaceWriteBlocked(row.id),run:()=>openManager('rename',row,target)},{label:translate(zh, "workbench.removeWorkspace"),disabled:disabled||workspaceWriteBlocked(row.id),run:()=>openManager('remove',row,target)}]:[]),
  ]:[];
  contributeMenu({x,y,label:kind==='sidebar'?(translate(zh, "workbench.workspaceActions")):(translate(zh, "workbench.canvasActions")),actions,returnFocus:target});
 };
 useEffect(()=>window.reeflat?.views.onContextMenu(event=>{
  if(event.closed){if(menuRef.current?.sourceSurfaceId===event.surfaceId&&menuRef.current.sourceMenuId===event.id)closeMenu(false);return;}
  const finish=(key?:string)=>window.reeflat!.views.menuResult({surfaceId:event.surfaceId!,id:event.id!,...(key?{key}:{})});
  if(!mobileShell&&event.workspaceId!==workspaceId||settings||managing||layoutEditing){if(event.id)void finish();return;}
  const panel=!mobileShell&&workbench?.panels.find(panel=>panel.panelId===event.panelId&&panel.workspaceId===event.workspaceId);
  const element=panel?document.querySelector<HTMLElement>('[data-rf-part=canvas-panel][data-panel-id="'+panel.panelId+'"]'):mobileShell&&event.surfaceId?document.querySelector<HTMLElement>('[data-mobile-view][data-surface-id="'+CSS.escape(event.surfaceId)+'"]'):null;
  if(mobileShell&&(!element?.getClientRects().length||element.closest('[inert],[hidden]'))){if(event.id)void finish();return;}
  if(event.id&&event.surfaceId&&event.items){
   if(!element){void finish();return;}
   contributeMenu({x:event.x,y:event.y,label:translate(zh, "workbench.contentActions"),sourceSurfaceId:event.surfaceId,sourceMenuId:event.id,returnFocus:element,onDismiss:()=>void finish(),actions:[...event.items.map(item=>({key:item.key,label:item.title[locale],disabled:item.disabled,group:item.group,run:()=>{void finish(item.key).catch(()=>{});}}))]});
  }else element?.dispatchEvent(new MouseEvent('contextmenu',{clientX:event.x,clientY:event.y,bubbles:true,cancelable:true}));
 }),[workspaceId,settings,managing,layoutEditing,workbench,locale,zh,closeMenu,showMenu,contributeMenu]);
 useEffect(()=>{closeMenu();},[settings,layoutEditing,workspaceId,managing]);
 useEffect(()=>{if(retirementBlocked)notify(translate(zh, "workbench.resolveUnsavedPanelInputFirst"),{tone:'warning',duration:4500,key:'protected-panel-input'});},[retirementBlocked,zh]);
 useEffect(()=>{
  if(appearance.failed||appearance.iconsFailed)notify(translate(zh, "workbench.themeOrIconsUnavailableShowingDefaultAppearance"),{tone:'error',duration:4500,key:'appearance-load'});
 },[appearance.failed,appearance.iconsFailed,zh]);
 useEffect(()=>{
  if(appearance.presentationFailed)notify(translate(zh, "workbench.panelAppearanceDidNotUpdate"),{tone:'error',duration:4500,key:'appearance-view'});
 },[appearance.presentationFailed,zh]);
 const workspaceError=Object.hasOwn(recoveryMessages,error)?translate(locale,recoveryMessages[error as keyof typeof recoveryMessages]):error;
 const workspaceFeedback=error&&<div role="alert" data-rf-part="workspace-error">{workspaceError}{!managing&&(editing||['platform.workspaces.preferences','platform.workspaces.icons'].includes(pending.current?.operationId??''))&&<button type="button" disabled={busy} onClick={()=>{if(editing)void openManager();else{if(mobileShell)setSettingsTab(pending.current?.operationId==='platform.workspaces.icons'||preferenceDraft.globalThemeKey?'extensions':'general');setSettings(true);}}}>{translate(zh, "workbench.viewRetainedInput")}</button>}<button type="button" disabled={busy} onClick={()=>void check()}>{translate(zh, "workbench.checkState2")}</button>{workspaceChecked&&<button type="button" disabled={busy} onClick={()=>void adoptWorkspaceState()}>{translate(zh, "workbench.useSavedWorkspaceState")}</button>}</div>;
 const recoveryFeedback=(preferences:boolean)=>retainedRequests.filter(report=>(report.operation==='preferences')===preferences).map(report=>{
  const id=typeof report.input.workspaceId==='string'?report.input.workspaceId:'';
  const label=workbench?.workspaces.find(row=>row.id===id)?.name??(typeof report.input.name==='string'?report.input.name:translate(zh,preferences?'workbench.settings':'workbench.workspaces'));
  return <div key={report.requestId} role="status" data-rf-part="workspace-error" data-workspace-pending={id}><strong>{label}</strong> {translate(zh,report.outcome==='unknown'?recoveryMessages.unknown:recoveryMessages.checked)}
   <button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void check()}>{translate(zh,"workbench.checkState2")}</button>
   {report.outcome!=='unknown'&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>void adoptWorkspaceState(report)}>{translate(zh,"workbench.useSavedWorkspaceState")}</button>}
  </div>;
 });
 const workspaceName=inlineEditing&&<form data-rf-part="workspace-name" aria-busy={!!workspaceFlight.current} onSubmit={event=>{event.preventDefault();if(name.trim())void submitWorkspace();}}>
  <input ref={nameInput} aria-label={translate(zh, "workbench.workspaceName")} placeholder={translate(zh, "workbench.workspaceName")} readOnly={busy||editBlocked} value={name} maxLength={1024} autoComplete="off" onChange={event=>setName(event.target.value)} onBlur={event=>{if(!composingName.current)void submitWorkspace(event.currentTarget.value);}} onCompositionStart={()=>{composingName.current=true;}} onCompositionEnd={event=>{composingName.current=false;if(document.activeElement!==event.currentTarget)void submitWorkspace(event.currentTarget.value);}} onKeyDown={event=>{if(event.nativeEvent.isComposing||composingName.current||event.keyCode===229)return;if(event.key==='Enter'){event.preventDefault();if(event.currentTarget.value.trim())void submitWorkspace(event.currentTarget.value);}else if(event.key==='Escape'){event.preventDefault();event.stopPropagation();if(!busy){closeManager();requestAnimationFrame(()=>{const target=managerReturnFocus.current;const fallback=sidebar.current?.querySelector<HTMLElement>('[data-rf-part=workspace-list]');(target?.isConnected&&target.getClientRects().length?target:fallback)?.focus({preventScroll:true});});}}}}/>
 </form>;
 const workspaceForm=editing==='remove'&&<form data-rf-part="workspace-edit" onSubmit={event=>{event.preventDefault();void submitWorkspace();}}>
  <p>{translate(zh, "workbench.removingTheWorkspaceClosesItsPanelsBusinessData")}</p>
  <button type="submit" disabled={busy||editBlocked}>{translate(zh, "workbench.ok")}</button><button type="button" disabled={busy} onClick={closeManager}>{translate(zh, "workbench.cancel")}</button>
 </form>;
 const appearanceOptions=[{value:'system',label:translate(zh, "workbench.system")},{value:'light',label:translate(zh, "workbench.light")},{value:'dark',label:translate(zh, "workbench.dark")}] as const;
 const agentDrawer=useRef<DialogControl>(null),[agentAttachment,setAgentAttachment]=useState<{serial:number;reference:AssistantReference}>();
 const [assistantHandoff,setAssistantHandoff]=useState(0),[assistantPending,setAssistantPending]=useState(0);
 const [assistantConfigEpoch,setAssistantConfigEpoch]=useState(0),[mobileAgentContext,setMobileAgentContext]=useState<typeof agentAttachment>();
 const assistantSerial=useRef(0);
 const assistantRequest=useCallback(<Result,>(operation:string,input:Record<string,unknown>={})=>nativeInvoke<Result>('platform.agent.'+operation,input),[]);
 const updateAssistantBadge=useCallback(()=>{void assistantRequest<{transport?:string}[]>('confirmations.list').then(plans=>setAssistantPending(plans.filter(plan=>!plan.transport).length)).catch(()=>{});},[assistantRequest]);
 const assistant=records.find(row=>row.key==='assistant'&&row.enabled&&row.registered&&row.available!==false);
 const assistantReady=!!assistant;
 useEffect(()=>{if(assistantReady)updateAssistantBadge();},[assistantReady,updateAssistantBadge]);
 useEffect(()=>{
  if(!assistantHandoff||modalOpen||busy||!assistantReady)return;
  setAssistantHandoff(0);
  if(mobileShell){
   setMobileAgentContext(agentAttachment);
   void reachView(mobilePrimary('assistant','main'),false).catch(()=>notify(translate(locale,'workbench.theComponentIsUnavailable'),{tone:'error'}));
   return;
  }
  agentDrawer.current?.open();
 },[assistantHandoff,modalOpen,busy,assistantReady,agentAttachment,workspaceId]);
 useEffect(()=>{
  if(mobileShell||!assistantReady||modalOpen||settings||busy)return;
  const shortcut=(event:KeyboardEvent)=>{
   if(event.isComposing||event.keyCode===229||event.defaultPrevented||event.repeat||!event.altKey||event.ctrlKey||event.metaKey||event.shiftKey||event.code!=='KeyA')return;
   event.preventDefault();agentDrawer.current?.open();
  };
  window.addEventListener('keydown',shortcut);
  return()=>window.removeEventListener('keydown',shortcut);
 },[assistantReady,modalOpen,settings,busy]);
 const registerAssistantDraftGuard=useCallback((check:()=>Promise<boolean>)=>registerGuard(mobileShell?'assistant/main':'assistant-draft',check),[registerGuard]);
 const assistantBridge:AssistantBridge={
  attachment:mobileAgentContext,configurationEpoch:assistantConfigEpoch,configurationChanged:()=>setAssistantConfigEpoch(epoch=>epoch+1),
  request:assistantRequest,
  share:reference=>{const serial=++assistantSerial.current;setAgentAttachment({serial,reference});setAssistantHandoff(serial);},
  openReference:async reference=>{
   const entry=mobileShell?mobilePrimary(reference.pluginKey,'main'):findDetailPanel(reference.pluginKey,'main',workspaceId);
   if(!entry)throw Error('main_view_required');
   agentDrawer.current?.close();
   const operations:Record<string,string>={notes:'open-source-note',tasks:'open-task',journal:'open-source-entry',capsules:'open-source-capsule'};
   const operation=operations[reference.pluginKey];
   if(!operation)throw Error('navigation_unavailable');
   await openPanelDetail(entry,'main',operation,{id:reference.entityId},reference.pluginKey!=='tasks');
  },
  openSettings:()=>{agentDrawer.current?.close();setSettingsTab('agent');setSettings(true);},
  openPanel:async()=>{
   const row=records.find(item=>item.key==='assistant'&&item.enabled&&item.registered);
   if(!row)throw Error('component_unavailable');
   agentDrawer.current?.close();
   if(mobileShell){await reachView(mobilePrimary('assistant','main'),false);return;}
   const existing=findDetailPanel('assistant','main',workspaceId);
   if(existing)await select(existing.workspaceId);
   else await addPanel(row,'main');
  },
  changed:updateAssistantBadge,
  registerDraftGuard:registerAssistantDraftGuard,
  saveAttachment:mobileHost?saveMobileAttachment:undefined,
 };
 const titlebarActions=mobileShell?null:document.querySelector<HTMLElement>('[data-rf-part=titlebar-actions]');
 const assistantBoundary={row:assistant,label:translate(zh,'workbench.unableToLoadThePanel'),retry:translate(zh,'workbench.retry')};
 const assistantDrawer=assistantReady&&<PanelErrorBoundary {...assistantBoundary} id="assistant-drawer"><AgentDrawer locale={locale} control={agentDrawer} attachment={agentAttachment} count={assistantPending} hidden={mobileShell} disabled={modalOpen||settings}/></PanelErrorBoundary>;
 const openExtensions=()=>{setSettingsTab('extensions');setSettings(true);};
 const safetyAction=<button type="button" data-rf-action={safeMode?'exit-safe-mode':'enter-safe-mode'} data-rf-variant="text" disabled={busy||extensions.changing||!extensions.safety} onClick={()=>void extensions.change()}>{translate(locale,safeMode?'extension.exit':'extension.enter')}</button>;
 const safetyBanner=safeMode?<section data-rf-part="safe-mode" role="status">
  <strong>{translate(locale,'extension.safeMode')}</strong>
  <span>{translate(locale,extensions.safety?.forced?'extension.forced':extensions.safety?.automatic?'extension.automatic':'extension.manual')}</span>
  <button type="button" data-rf-action="inspect-extensions" onClick={openExtensions}>{translate(locale,'extension.manage')}</button>{safetyAction}
 </section>:null;
 const extensionError=extensions.failed&&<div role="alert" data-rf-part="workspace-error">{translate(locale,'extension.sessionFailed')} <button type="button" onClick={extensions.retry}>{translate(locale,'workbench.retry')}</button>{!safeMode&&extensions.safety&&safetyAction}</div>;
 const renderSection=(key:SettingsTab)=>!mobileShell||settingsTab===key;
 const settingsContent=<>
     {renderSection('agent')&&<section role={mobileShell?'region':'tabpanel'} id="settings-page-agent" aria-labelledby={!mobileShell||settingsTab==='agent'?'settings-tab-agent':undefined} tabIndex={0} data-rf-part="settings-page" hidden={settingsTab!=='agent'}>{settingsTab==='agent'&&(assistantReady?<PanelErrorBoundary {...assistantBoundary} id="assistant-settings"><Suspense fallback={mobileShell?<p role="status">{translate(zh,"settings.loading2")}</p>:null}><AgentSettings locale={locale} active={settings} onManageAPIs={()=>setSettingsTab('api')}/></Suspense></PanelErrorBoundary>:<div data-rf-ui="empty"><p>{translate(zh,'workbench.theComponentIsUnavailable')}</p><button type="button" onClick={openExtensions}>{translate(locale,'extension.manage')}</button></div>)}</section>}
     {renderSection('general')&&<section role={mobileShell?'region':'tabpanel'} id="settings-page-general" aria-labelledby={!mobileShell||settingsTab==='general'?'settings-tab-general':undefined} tabIndex={0} data-rf-part="settings-page" hidden={settingsTab!=='general'}>
      <div data-rf-part="settings-groups">
       <SettingsGroup title={translate(zh, "workbench.appearanceAndLanguage")}>
        <SettingSelect id="language" label={translate(zh, "workbench.language")} value={languagePreference} options={languageOptions(locale)} onChange={setLanguage}/>
        {mobileShell?<SettingSelect id="appearance-mode" label={translate(zh, "workbench.appearance")} value={appearanceMode} options={appearanceOptions} onChange={setAppearanceMode}/>:
         <div data-rf-part="setting-row">
          <span id="appearance-mode-label">{translate(zh, "workbench.appearance")}</span>
          <div data-rf-part="settings-segmented" data-rf-ui="segmented" role="group" aria-labelledby="appearance-mode-label">
           {appearanceOptions.map(({value,label})=><button key={value} type="button" data-rf-size="sm" aria-pressed={appearanceMode===value} onClick={()=>setAppearanceMode(value)}>{label}</button>)}
          </div>
         </div>}
       </SettingsGroup>
       {window.reeflat?.windowControls&&<SettingsGroup title={translate(locale,'settings.windowAndStartup')}>
        <WindowSettings locale={locale} active={settings&&settingsTab==='general'}/>
       </SettingsGroup>}
       <SettingsGroup title={translate(locale,'workbench.notifications')}>
        <NotificationSettings locale={locale} active={settings&&settingsTab==='general'}/>
       </SettingsGroup>
       {!mobileShell&&<SettingsGroup title={translate(zh, "workbench.workbenchDisplay")}>
        <label data-rf-part="setting-toggle"><span>{translate(zh, "workbench.showWorkspaceSidebar")}</span><input type="checkbox" role="switch" checked={preferenceDraft.workspaceSidebarVisible??workbench?.preferences.workspaceSidebarVisible??true} disabled={busy||!workbench||preferencesBlocked} onChange={event=>void savePreferences({workspaceSidebarVisible:event.target.checked})}/></label>
        <label data-rf-part="setting-toggle"><span>{translate(zh, "workbench.showPanelHeaders")}</span><input type="checkbox" role="switch" checked={preferenceDraft.panelHeadersVisible??workbench?.preferences.panelHeadersVisible??true} disabled={busy||!workbench||preferencesBlocked} onChange={event=>void savePreferences({panelHeadersVisible:event.target.checked})}/></label>
        {workbench?.preferences.panelHeadersVisible===false&&<div data-rf-part="setting-row"><span>{translate(zh, "workbench.panelsInThisWorkspace")}</span><div data-rf-part="settings-actions"><DialogTrigger label={translate(zh, "workbench.manageWorkspacePanels")} options={{width:560}} content={<section data-rf-part="settings-editor" data-rf-settings-editor><h3>{translate(zh, "workbench.panelsInThisWorkspace")}</h3><section data-rf-part="panel-management" aria-label={translate(zh, "workbench.panels")}>{workbench.panels.filter(panel=>panel.workspaceId===workspaceId).map(panel=>{const row=records.find(row=>row.key===panel.moduleKey),title=row?.views.find(view=>view.key===panel.viewKey)?.title[locale]??row?.name[locale]??panel.moduleKey;return <div key={panel.panelId}><span>{title}</span><button type="button" disabled={busy||mutationsBlocked} onClick={()=>void removePanel(panel).catch(()=>{})}>{(translate(zh, "workbench.remove"))+title}</button></div>;})}</section></section>}>{translate(zh, "workbench.manage")}</DialogTrigger></div></div>}
       </SettingsGroup>}
       {settings&&settingsTab==='general'&&(tauriHost||mobileHost)&&<Suspense fallback={null}><NetworkProxySettings locale={locale}/></Suspense>}
      </div>
     </section>}
     {renderSection('data')&&<section role={mobileShell?'region':'tabpanel'} id="settings-page-data" aria-labelledby={!mobileShell||settingsTab==='data'?'settings-tab-data':undefined} tabIndex={0} data-rf-part="settings-page" hidden={settingsTab!=='data'}>
      <div data-rf-part="settings-groups">
       <SettingsGroup title={translate(zh, "workbench.dataWorkspace")}>
        <div data-rf-part="setting-row" data-rf-layout="data-workspace">
         <div data-rf-part="setting-copy">
          <strong>{translate(zh, "workbench.currentDataWorkspace")}</strong>
          {space?.current?<p data-rf-part="setting-path">{space.current.path}</p>:<p role={window.reeflat?.dataSpaces?'status':undefined}>{window.reeflat?.dataSpaces?(translate(zh, "workbench.loadingDataWorkspace")):(mobileHost?(translate(zh, "workbench.theCurrentDataWorkspaceIsStoredOnThis")):(translate(zh, "workbench.theCurrentDataWorkspaceIsManagedByThe")))}</p>}
         </div>
         {space?.current&&<div data-rf-part="settings-actions">
          <button type="button" onClick={()=>void window.reeflat?.dataSpaces?.action('reveal')}>{translate(zh, "workbench.showInFileManager")}</button>
          <button type="button" onClick={()=>void window.reeflat?.dataSpaces?.action('manage').then(reply=>{if(!reply.ok)notify(translate(zh,workspaceErrorMessage(reply.code)),{tone:'error'});})}>{translate(zh, "workbench.openAnotherWorkspace")}</button>
         </div>}
        </div>
       </SettingsGroup>
       {settings&&settingsTab==='data'&&workbench&&<SnapshotSettings key={workbench.context} context={workbench.context} locale={locale}/>}
      </div>
     </section>}
     {renderSection('extensions')&&<section role={mobileShell?'region':'tabpanel'} id="settings-page-extensions" aria-labelledby={!mobileShell||settingsTab==='extensions'?'settings-tab-extensions':undefined} tabIndex={0} data-rf-part="settings-page" hidden={settingsTab!=='extensions'}><div data-rf-part="settings-content">
      {extensions.ready?<SettingsExtensions active={settings&&settingsTab==='extensions'} locale={locale} theme={preferenceDraft.globalThemeKey??themeKey} icons={iconDraft??workbench?.icons.key??defaultTheme} blocked={busy||!workbench||preferencesBlocked||iconsBlocked} themeLoading={appearance.loading} iconsLoading={appearance.iconsLoading} themeFailed={appearance.failed} iconsFailed={appearance.iconsFailed} rows={records} safeMode={safeMode} refresh={extensions.refresh} safetyAction={safetyAction} onTheme={key=>savePreferences({globalThemeKey:key})} onIcons={saveIcons}/>:extensionError||<p role="status">{translate(locale,'settings.loadingExtensions')}</p>}
     </div></section>}
     {renderSection('account')&&<section role={mobileShell?'region':'tabpanel'} id="settings-page-account" aria-labelledby={!mobileShell||settingsTab==='account'?'settings-tab-account':undefined} tabIndex={0} data-rf-part="settings-page" hidden={settingsTab!=='account'}><div data-rf-part="settings-content">
      {settings&&settingsTab==='account'&&workbench&&<Suspense fallback={<p role="status">{translate(zh,'settings.loading2')}</p>}><AccountPage key={workbench.context} context={workbench.context} locale={locale} onLocal={()=>setSettings(false)}/></Suspense>}
     </div></section>}
     {renderSection('sync')&&<section role={mobileShell?'region':'tabpanel'} id="settings-page-sync" aria-labelledby={!mobileShell||settingsTab==='sync'?'settings-tab-sync':undefined} tabIndex={0} data-rf-part="settings-page" hidden={settingsTab!=='sync'}><div data-rf-part="settings-content">
      {(mobileShell||visitedSettings.has('sync'))&&workbench&&<Suspense fallback={<p role="status">{translate(zh, "workbench.loadingAccountAndDevices")}</p>}><SyncSettings onOpenAccount={()=>setSettingsTab('account')} records={records} key={workbench.context} context={workbench.context} locale={locale} active={settings&&settingsTab==='sync'}/></Suspense>}
     </div></section>}
     {renderSection('files')&&<section role={mobileShell?'region':'tabpanel'} id="settings-page-files" aria-labelledby={!mobileShell||settingsTab==='files'?'settings-tab-files':undefined} tabIndex={0} data-rf-part="settings-page" hidden={settingsTab!=='files'}><div data-rf-part="settings-content">
      <Suspense fallback={<p role="status">{translate(zh, "workbench.readingFileAccess")}</p>}><ExternalFileAccess records={records} locale={locale} active={settings&&settingsTab==='files'}/></Suspense>
     </div></section>}
     {renderSection('network')&&<section role={mobileShell?'region':'tabpanel'} id="settings-page-network" aria-labelledby={!mobileShell||settingsTab==='network'?'settings-tab-network':undefined} tabIndex={0} data-rf-part="settings-page" hidden={settingsTab!=='network'}><div data-rf-part="settings-content">
      {(mobileShell||visitedSettings.has('network'))&&<Suspense fallback={<p role="status">{translate(zh,"settings.loading2")}</p>}><NetworkServiceSettings context={workbench?.context} locale={locale} active={settings&&settingsTab==='network'}/></Suspense>}
     </div></section>}
     {renderSection('api')&&<section role={mobileShell?'region':'tabpanel'} id="settings-page-api" aria-labelledby={!mobileShell||settingsTab==='api'?'settings-tab-api':undefined} tabIndex={0} data-rf-part="settings-page" hidden={settingsTab!=='api'}><div data-rf-part="settings-content">
      {(mobileShell||visitedSettings.has('api'))&&<Suspense fallback={<p role="status">{translate(zh, "workbench.readingApiSettings")}</p>}><div data-rf-part="settings-groups"><PluginAPISettings locale={locale} active={settings&&settingsTab==='api'} onManageAssistant={()=>setSettingsTab('agent')}/></div></Suspense>}
     </div></section>}
     {renderSection('about')&&<section role={mobileShell?'region':'tabpanel'} id="settings-page-about" aria-labelledby={!mobileShell||settingsTab==='about'?'settings-tab-about':undefined} tabIndex={0} data-rf-part="settings-page" hidden={settingsTab!=='about'}>
      {settings&&(aboutVisited||settingsTab==='about')&&<Suspense fallback={mobileShell?<p role="status">{translate(zh,"settings.loading2")}</p>:null}><AboutDiagnostics locale={locale} preference={languagePreference}/></Suspense>}
     </section>}
    </>;
 const settingsWindow=!mobileShell&&<SettingsWindow open={settings} locale={locale} tab={settingsTab??'general'} onTabChange={setSettingsTab} onClose={()=>setSettings(false)} feedback={<>{workspaceFeedback}{recoveryFeedback(true)}</>}>{settingsContent}</SettingsWindow>;
 if(mobileHost&&!workbench){
  const retry=async()=>{
   if(retrying)return;
   setRetrying(true);
   try{
    const {phase}=await retryMobileStartup();
    if(recovering){setShutdownPending(phase==='CLOSING'||phase==='WAITING');return;}
    setError('');setShutdownPending(false);setStartupSlow(false);setRecovering(true);setStartupAttempt(value=>value+1);
   }catch{setError(translate(locale,'workbench.theActionCouldNotCompleteTryAgain'));}
   finally{setRetrying(false);}
  };
  return <StartupScreen busy={recovering}>
   {recovering&&<p role="status">{translate(locale,shutdownPending?'workbench.finishingShutdown':startupSlow?'workbench.openingSlow':'workbench.readingWorkspace')}</p>}
   {workspaceError&&<p role="alert">{workspaceError}</p>}
   {(!recovering||startupSlow)&&<><button type="button" data-rf-variant="primary" disabled={retrying} onClick={()=>void retry()}>{translate(locale,'workbench.retry')}</button>
    <button type="button" onClick={()=>void exitMobileStartup().catch(()=>setError(translate(locale,'workbench.departureFailed')))}>{translate(locale,'workbench.exitApp')}</button></>}
  </StartupScreen>;
 }
 if(recovering&&!workbench)return <StartupScreen><p role="status">{translate(zh, "workbench.readingWorkspace")}</p></StartupScreen>;
 if(mobileShell&&!workbench&&error)return <StartupScreen busy={false}><p role="alert">{workspaceError}</p></StartupScreen>;
 const emptyShell=workbench?.panels.length===0&&!records.some(row=>row.kind==='plugin'&&row.registered&&row.enabled);
 if(mobileShell&&workbench)return <AssistantNavigation value={assistantBridge}><PanelDetailNavigation value={openPanelDetail}><GettingStartedNavigation value={gettingStarted}><ViewPresentationContext value={appearance.viewPresentation}><ContextMenuProvider value={contextMenus}><MobileWorkbench key={workbench.context} context={workbench.context} catalogFailed={extensions.failed} refresh={extensions.refresh} onSearchResult={async route=>{
  if(navigationBusy.current||opening.current||busy||settings||modalOpen)throw Error('navigation_unavailable');
  navigationBusy.current=true;
  try{
   await showPanelDetail(mobilePrimary(route.moduleKey,route.viewKey),route.detail.operationKey,{id:route.detail.entityId},!!route.focus);
  }
  finally{navigationBusy.current=false;}
 }} notifications={<NotificationCenterControl key={workbench.context} locale={locale} ready={!!workbench} navigate={navigateNotification} reveal={async()=>mobileController.current?.showHome()} compact/>} records={records} locale={locale} blocked={busy||recovering} modalOpen={modalOpen} settingsOpen={settings} onSettingsChange={setSettings} settingsPath={settingsPath} settingsPending={!!pending.current||!!devicePending.current} onSettingsTab={setSettingsTab} settingsContent={settingsContent} settingsFeedback={<>{workspaceFeedback}{recoveryFeedback(true)}</>} controller={mobileController} registerGuard={registerGuard} beforeChange={prepareRetire} onSettings={()=>void toggleSettings()} onExtensions={openExtensions} onSync={()=>{setSettingsTab('sync');setSettings(true);}} onOpen={async(moduleKey,viewKey)=>{await reachView(mobilePrimary(moduleKey,viewKey),false);}} feedback={<>{safetyBanner}{extensionError}{workspaceFeedback}{recoveryFeedback(false)}</>}/>{menu&&<ContextMenu menu={menu} onClose={closeMenu}/>}{assistantDrawer}<DialogHost/><NotificationHost/></ContextMenuProvider></ViewPresentationContext></GettingStartedNavigation></PanelDetailNavigation></AssistantNavigation>;
 return <AssistantNavigation value={assistantBridge}><PanelDetailNavigation value={openPanelDetail}><GettingStartedNavigation value={gettingStarted}><ViewPresentationContext value={appearance.viewPresentation}><ContextMenuProvider value={contextMenus}>{assistantReady&&titlebarActions&&createPortal(assistantDrawer,titlebarActions)}<div ref={shell} data-compact={compact} data-layout-editing={layoutEditing||undefined} onContextMenu={event=>{if(event.defaultPrevented||modalOpen||settings||managing)return;event.preventDefault();contextual(event.clientX,event.clientY,'canvas',workspaceId,event.target as HTMLElement);}} data-rf-part="workbench" data-sidebar={sidebarHidden?'hidden':'shown'} data-panel-headers={workbench?.preferences.panelHeadersVisible===false?'hidden':'shown'}>
  {sidebarHidden&&<button ref={sidebarEntry} type="button" data-rf-part="workspaces-entry" aria-label={translate(zh, "workbench.openSidebar")} aria-expanded={workspacePane} aria-controls="workspace-sidebar" onPointerEnter={event=>{if(event.pointerType==='mouse'&&event.buttons===0)revealSidebar();}} onPointerLeave={leaveSidebar} onClick={()=>revealSidebar(true)}><Icon name="reeflat-sidebar-expand"/></button>}
  <aside ref={sidebar} id="workspace-sidebar" popover={sidebarHidden?'manual':undefined} onToggle={event=>setWorkspacePane(event.currentTarget.matches(':popover-open'))} onPointerEnter={()=>revealSidebar()} onPointerLeave={leaveSidebar} onBlur={event=>{if(!event.currentTarget.contains(event.relatedTarget))leaveSidebar();}} tabIndex={-1} aria-label={translate(zh, "workbench.workspaceSidebar")} data-rf-part="workspace-sidebar" onContextMenu={event=>{event.preventDefault();const id=(event.target as HTMLElement).closest<HTMLElement>('[data-workspace-id]')?.dataset.workspaceId;const floating=event.currentTarget.matches(':popover-open');if(floating)event.currentTarget.hidePopover();contextual(event.clientX,event.clientY,'sidebar',id??'',floating?document.querySelector<HTMLElement>('[data-rf-part=workspaces-entry]'):(event.target as HTMLElement).closest<HTMLElement>('button')??event.currentTarget);}}>
   {!titlebarActions&&assistantReady&&<div data-rf-part="browser-workspace-tools">{assistantDrawer}</div>}
   {workbench&&<WorkspaceList workspaces={workbench.workspaces} scope={{state:workbench.state,context:workbench.context}} locale={locale} disabled={navigationBlocked} reorderBlocked={blockedScope(workbench.workspaces.map(row=>row.id))} currentId={workspaceId} edit={inlineEditing?{id:editTarget,content:workspaceName}:undefined} onSelect={id=>void selectWorkspace(id)} onReorder={reorderWorkspaces}/>}
   <div data-rf-part="sidebar-footer" role="group" aria-label={translate(zh, "workbench.sidebarTools")}>
    <button type="button" data-update-available={updateAvailable||undefined} aria-label={translate(locale,'workbench.settings')+(updateAvailable?' · '+translate(locale,'settings.updateBadge'):'')} title={translate(zh, "workbench.settings")} aria-haspopup="dialog" aria-controls="settings-window" aria-expanded={settings} onClick={()=>void toggleSettings()}><Icon name="reeflat-settings"/></button>
    <NotificationCenterControl key={workbench?.context} locale={locale} ready={!!workbench} navigate={navigateNotification}/>
    <button type="button" data-rf-part="workspace-create" disabled={navigationBlocked||!workbench} aria-label={translate(zh, "workbench.newWorkspace")} title={translate(zh, "workbench.newWorkspace")} onClick={event=>void openManager('create',undefined,event.currentTarget)}><Icon name="reeflat-add"/></button>
    <button type="button" data-rf-part="sidebar-toggle" disabled={navigationBlocked||!workbench||preferencesBlocked} aria-label={sidebarHidden?(translate(zh, "workbench.pinSidebar")):(translate(zh, "workbench.collapseSidebar"))} title={sidebarHidden?(translate(zh, "workbench.pinSidebar")):(translate(zh, "workbench.collapseSidebar"))} onClick={()=>void toggleSidebar()}><Icon name={sidebarHidden?"reeflat-sidebar-expand":"reeflat-sidebar-collapse"}/></button>
   </div>
   <SidebarResizeHandle name="workspace-sidebar" label={translate(zh, "workbench.resizeWorkspaceSidebar")} min={120} max={480}/>
  </aside>
  <main data-rf-part="workspace">
   <div data-rf-part="workspace-body">
    {!managing&&!settings&&<>{safetyBanner}{extensionError}{workspaceFeedback}{recoveryFeedback(false)}</>}
    {layoutUnconfirmed&&<div role="alert" data-rf-part="workspace-error">
     {translate(zh, "workbench.theLayoutChangeIsUnconfirmed")} <button type="button" disabled={busy} onClick={()=>void checkLayoutBatch()}>{translate(zh, "workbench.checkLayout2")}</button>
    </div>}
    {managing&&editing==='remove'&&workbench&&<WorkspaceManager title={(translate(zh, "workbench.removeWorkspace2"))+(workbench.workspaces.find(row=>row.id===editTarget)?.name??'')} locale={locale} busy={busy} blocked={editBlocked} returnFocus={managerReturnFocus.current} onClose={closeManager}>{workspaceFeedback}{workspaceForm}</WorkspaceManager>}

    <div data-rf-part="canvas" data-has-panels={workbench?.panels.some(panel=>panel.workspaceId===workspaceId)?'true':'false'}>
     <div ref={board} data-rf-part="plugin-canvas" data-rf-ui={emptyShell?'empty':undefined} tabIndex={0} aria-label={translate(zh, "workbench.panelCanvas")} onContextMenu={event=>{if(event.defaultPrevented)return;event.preventDefault();setSelectedPanel('');contextual(event.clientX,event.clientY,'canvas',workspaceId,event.currentTarget);}} onDragOver={event=>{if(layoutEditing&&event.dataTransfer.types.includes(panelTransfer)){event.preventDefault();event.dataTransfer.dropEffect='copy';}}} onDrop={event=>{if(!layoutEditing||busy)return;event.preventDefault();try{const item=JSON.parse(event.dataTransfer.getData(panelTransfer));const row=records.find(row=>row.key===item.key&&row.enabled&&row.registered);if(!row||!row.views.some(view=>view.key===item.viewKey))return;const rect=event.currentTarget.getBoundingClientRect();void addPanel(row,item.viewKey,{x:(event.clientX-rect.left)/rect.width,y:(event.clientY-rect.top)/rect.height}).catch(()=>{});}catch{}}}>
      {emptyShell&&<><Icon name="reeflat-component" size={32}/><p>{translate(zh, "workbench.noPanelsAvailable")}</p><button type="button" data-rf-variant="primary" disabled={navigationBlocked} onClick={openExtensions}>{translate(zh, "workbench.extensionsAndManagement")}</button></>}
      {workbench?.panels.filter(panel=>panel.workspaceId===workspaceId||visited.current.has(panel.workspaceId)).map((panel,index)=><CanvasPanel label={records.find(row=>row.key===panel.moduleKey)?.views.find(view=>view.key===panel.viewKey)?.title[locale]??(translate(zh, "workbench.panel"))} registerGuard={registerGuard} registerLayout={registerLayout} onGeometryCommit={onGeometryCommit} onLayoutWrite={onLayoutWrite} key={panel.panelId} hidden={panel.workspaceId!==workspaceId} entry={panel} context={workbench.context} index={index} editing={layoutEditing&&panel.workspaceId===workspaceId} locale={locale} ready={initializingPanel!==panel.panelId} blocked={busy||workspaceWriteBlocked(panel.workspaceId)} canDuplicate={canAddPanel(records.find(row=>row.key===panel.moduleKey),workbench.panels.filter(row=>row.workspaceId===panel.workspaceId),panel.viewKey)} selected={selectedPanel===panel.panelId} snap={snap} onSelect={()=>setSelectedPanel(panel.panelId)} onInteracting={active=>setLayoutInteracting(current=>active?panel.panelId:current===panel.panelId?'':current)} onMenu={contributeMenu} onRemove={()=>removePanel(panel)} onDuplicate={layout=>{const row=records.find(row=>row.key===panel.moduleKey);return row?addPanel(row,panel.viewKey,undefined,layout).then(()=>{}):Promise.reject(Error('Missing module'));}}>{()=>safeMode&&!records.some(row=>row.key===panel.moduleKey&&row.bundled)?<p role="status">{translate(zh,'extension.paused')}</p>:<PluginPanel editing={layoutEditing} active={panel.workspaceId===workspaceId} registerGuard={registerGuard} entry={panel} row={records.find(row=>row.key===panel.moduleKey)} locale={locale} visible={panel.workspaceId===workspaceId&&!modalOpen&&!settings&&!managing&&!layoutEditing&&!menu}/>}</CanvasPanel>)}</div>
    </div>
    {settingsWindow}
   </div>
   {menu&&<ContextMenu menu={menu} onClose={closeMenu}/>}
   <DialogHost/><NotificationHost/>
  </main>
  <PanelPicker snap={snap} setSnap={setSnap} interacting={layoutBusy}
   canUndo={!!layoutHistory.past.length} canRedo={!!layoutHistory.future.length} onUndo={()=>void replayLayout(true)} onRedo={()=>void replayLayout(false)} onArrange={()=>void arrangeLayout()} onClear={()=>void clearPanels()} palette={panelPalette} active={!settings&&!managing&&layoutEditing} records={records} panels={workbench?.panels.filter(panel=>panel.workspaceId===workspaceId)??[]} locale={locale} busy={busy||mutationsBlocked} onAdd={(row,viewKey)=>addPanel(row,viewKey).then(()=>{})} onFinish={()=>void toggleLayoutEditing(false)}/>
 </div></ContextMenuProvider></ViewPresentationContext></GettingStartedNavigation></PanelDetailNavigation></AssistantNavigation>;
}
export async function mountWorkbench(initialSpace?:Promise<Reply<DataSpaceState>|undefined>){
 await appearanceModeReady;
 createRoot(document.getElementById('root')!).render(<Startup initialSpace={initialSpace}>{space=><App key={space?.current?.path} space={space}/>}</Startup>);
}
