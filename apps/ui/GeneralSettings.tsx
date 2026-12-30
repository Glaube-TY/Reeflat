import {View,signal,effect,lifecycle} from "nsh";
import {Button,confirmAction} from "./ShellControls";
import {Group,Warning,localTime,Label,Row,Segments,SettingSelect,Toggle,dialog,closeDialog,guarded,message,native,type Page} from "./SettingsControls";
import {invoke} from "./workbench";
import {RecoveryEntry} from "./WorkspaceRecovery";
import {formatCapacity} from "./view-resources";

interface WindowPreferences {minimizeToTray:boolean;startupBehavior:string;state:string;login:{supported:boolean}}
const zoomLevels=[80,90,100,110,125,150];
function WindowSettings(props:Page){
 const scope=props.scope;
 const t=message(scope);
 const window=guarded(scope,"window",()=>native<WindowPreferences>("window.preferences"),{minimizeToTray:false,startupBehavior:"restore-last",state:"",login:{supported:false}});
 const zoom=guarded(scope,"zoom",()=>native<{value:number;state:string}>("window.zoom"),{value:100,state:""});
 const configure=(patch:Partial<WindowPreferences>)=>window.write(()=>native("window.preferences",{state:window.value().state,minimizeToTray:window.value().minimizeToTray,startupBehavior:window.value().startupBehavior,...patch}));
 return <Group title={t("settings.windowAndStartup")}>
  <Toggle first title={t("settings.minimizeToTray")} checked={window.value().minimizeToTray} disabled={window.disabled()} change={minimizeToTray=>configure({minimizeToTray})}/>
  <SettingSelect locale={scope.locale()} title={t("settings.startupBehavior")} options={[t("settings.startupRestore"),t("settings.startupChoose")]} selected={Number(window.value().startupBehavior==="choose-space")} disabled={window.disabled()} change={index=>configure({startupBehavior:index?"choose-space":"restore-last"})}/>
  <SettingSelect locale={scope.locale()} title={t("settings.uiZoom")} options={zoomLevels.map(level=>level+"%")} selected={zoomLevels.indexOf(zoom.value().value)} disabled={zoom.disabled()} change={index=>zoom.write(()=>native("window.zoom",{state:zoom.value().state,value:zoomLevels[index]}))}/>
  {window.feedback()}{zoom.feedback()}
 </Group>;
}
function ProxySettings(props:Page){
 const scope=props.scope;
 const t=message(scope),proxy=guarded(scope,"proxy",()=>native<string>("network.proxy.read"),"auto");
 return <Group title={t("settings.outboundNetwork")}>
  <SettingSelect first locale={scope.locale()} title={t("settings.networkProxyMode")} disabled={proxy.disabled()} selected={Number(proxy.value()==="direct")} options={[t("settings.proxyAuto"),t("settings.proxyDirect")]} change={index=>proxy.write(()=>native("network.proxy.write",{mode:index?"direct":"auto"}))}/>
  {proxy.feedback()}
 </Group>;
}
function ReminderPermissions(props:Page){
 const t=message(props.scope);
 const status=signal<{granted:boolean;exactAlarmState:string;backgroundPlanExpired?:boolean}|undefined>(undefined);
 effect(()=>{
  if(lifecycle()==="active")void native<{granted:boolean;exactAlarmState:string;backgroundPlanExpired?:boolean}>("notification.permission").then(status.set).catch(()=>status.set(undefined));
 });
 return <View style={{gap:8,padding:12}}>
 <Label small text={t(status()?.granted?"workbench.notificationGranted":"workbench.notificationChannelDisabled")}/>
 {status()?.backgroundPlanExpired&&<Label small text={t("workbench.notificationAlarmPlanExpired")}/>}
 <Button variant="text" label={t("workbench.notificationSystemSettings")} press={()=>native("notification.settings")}/>
 <Label small text={t(status()?.exactAlarmState==="granted"?"workbench.notificationExactAlarmGranted":"workbench.notificationExactAlarmDenied")}/>
 {status()?.exactAlarmState==="denied"&&<Button variant="text" label={t("workbench.notificationExactAlarmSettings")} press={()=>native("alarm.settings")}/>}
 </View>;
}
export function General(props:Page){
 const scope=props.scope;
 const t=message(scope),appearance=scope.appearance;
 const notifications=guarded(scope,"notifications",()=>invoke<{enabled:boolean;showPreview:boolean;state:string}>("platform.notifications.settings"),{enabled:false,showPreview:false,state:""});
 const notify=(key:string,enabled:boolean)=>notifications.write(()=>{
  const previous=notifications.value();
  return invoke("platform.notifications.configure",{enabled:previous.enabled,showPreview:previous.showPreview,state:previous.state,[key]:enabled});
 });
 const preferences=guarded(scope,"display",async()=>scope.current().preferences,scope.current().preferences);
 const panels=()=>scope.current().panels.filter(panel=>panel.workspaceId===scope.current().activeWorkspaceId);
 const manage=()=>dialog(scope,"manage-panels",t("workbench.manageWorkspacePanels"),560,()=> <>{panels().map(panel=>
  <Row inset title={panel.moduleKey+" · "+panel.viewKey}><Button variant="text" label={t("settings.remove")} press={()=>confirmAction(scope.locale(),t("workbench.removePanel")+" · "+panel.moduleKey,t("settings.remove"),()=>scope.change({action:"removePanel",workspaceId:panel.workspaceId,panelId:panel.panelId}))}/></Row>)}</>);
 return <>
 <RecoveryEntry scope={scope}/>
 <Group title={t("workbench.appearanceAndLanguage")}>
  <SettingSelect first locale={scope.locale()} title={t("workbench.language")} options={[t("settings.languageFollowSystem"),"简体中文","English"]} selected={["system","zh","en"].indexOf(appearance.preference())} change={index=>appearance.writeLanguage((["system","zh","en"] as const)[index])}/>
  {scope.seed.mobile?<SettingSelect locale={scope.locale()} title={t("workbench.appearance")} options={[t("settings.languageFollowSystem"),t("workbench.light"),t("workbench.dark")]} selected={["system","light","dark"].indexOf(appearance.mode())} change={index=>appearance.writeMode((["system","light","dark"] as const)[index])}/>:<Row title={t("workbench.appearance")}><Segments options={[t("settings.languageFollowSystem"),t("workbench.light"),t("workbench.dark")]} selected={["system","light","dark"].indexOf(appearance.mode())} change={index=>appearance.writeMode((["system","light","dark"] as const)[index])}/></Row>}
 </Group>
 {scope.seed.desktop&&<WindowSettings scope={scope}/>}
 <Group title={t("workbench.notifications")}>
  <Toggle first title={t("workbench.reminders")} checked={notifications.value().enabled} disabled={notifications.disabled()} change={value=>notify("enabled",value)}/>
  <Toggle title={t("workbench.notificationPreview")} checked={notifications.value().showPreview} disabled={notifications.disabled()||!notifications.value().enabled} change={value=>notify("showPreview",value)}/>
  {notifications.feedback()}
  {scope.seed.android&&<ReminderPermissions scope={scope}/>}
 </Group>
 {!scope.seed.mobile&&<Group title={t("workbench.workbenchDisplay")}>
  <Toggle first title={t("workbench.showWorkspaceSidebar")} disabled={preferences.disabled()} checked={preferences.value().workspaceSidebarVisible} change={workspaceSidebarVisible=>preferences.write(()=>scope.preferences({workspaceSidebarVisible}))}/>
  <Toggle title={t("workbench.showPanelHeaders")} disabled={preferences.disabled()} checked={preferences.value().panelHeadersVisible} change={panelHeadersVisible=>preferences.write(()=>scope.preferences({panelHeadersVisible}))}/>
  {!preferences.value().panelHeadersVisible&&<Row title={t("workbench.panelsInThisWorkspace")}><Button variant="text" label={t("workbench.manageWorkspacePanels")} press={manage}/></Row>}
  {preferences.feedback()}
 </Group>}
 {(scope.seed.desktop||scope.seed.android)&&<ProxySettings scope={scope}/>}
 </>;
}
interface Snapshot {id:string;kind:string;createdAt:number}
interface SnapshotList {items:Snapshot[];offline:boolean;lastFailure:number;snapshotsSupported:boolean}
type SpaceReport={complete:boolean;candidates:number;reclaimableBytes:string;removed:number;removedBytes:string;skipped:number;oldestSeconds:number;finishedAt:number;reason:string};
function SpaceMaintenance(props:Page){
 const scope=props.scope;
 const t=message(scope),context=scope.current().context;
 const report=signal<(SpaceReport&{reclaimed:boolean})|null>(null);
 const running=signal(false),failed=signal(false);
 const canClean=()=>!!report()?.complete&&!report()?.reclaimed&&Number(report()?.reclaimableBytes)>0;
 async function inspect(reclaim:boolean){
  if(running()||scope.current().context!==context||reclaim&&!canClean())return;
  running.set(true);failed.set(false);report.set(null);
  if(reclaim)scope.writing.add("space-maintenance");
  try{
   const result=await invoke<SpaceReport>("platform.backup.maintenance",{context,reclaim});
   if(scope.current().context===context)report.set({...result,reclaimed:reclaim});
  }catch{failed.set(true);}
  finally{running.set(false);if(reclaim)scope.writing.delete("space-maintenance");}
 }
 const clean=()=>confirmAction(scope.locale(),t("settings.confirmSpaceCleanup"),t("settings.confirmCleanup"),()=>inspect(true));
 const summary=(result:SpaceReport&{reclaimed:boolean})=><View style={{gap:4}}>
  {result.complete&&!result.reclaimed&&<Label text={t("settings.cleanupEstimate",result.candidates,formatCapacity(result.reclaimableBytes))}/>}
  {result.reclaimed&&(result.complete||result.removed>0)&&<Label text={t("settings.cleanupRemoved",result.removed,formatCapacity(result.removedBytes))}/>}
  {!result.complete&&<Warning text={t("settings.cleanupUnverified")}/>}
  {result.skipped>0&&<Label small text={t("settings.cleanupSkipped",result.skipped)}/>}
  {!!result.reason&&<Label small text={t(result.reason==="busy"?"settings.cleanupBusy":"settings.cleanupUncertain")}/>}
  {result.oldestSeconds>0&&<Label small text={t("settings.cleanupAge",result.oldestSeconds<86400?t("settings.cleanupToday"):t("settings.cleanupDays",Math.floor(result.oldestSeconds/86400)))}/>}
  {result.finishedAt>0&&<Label small text={t("settings.cleanupFinished",localTime(result.finishedAt,scope.locale()))}/>}
 </View>;
 return <Row title={t("settings.localStorage")} stack>
  {report()&&summary(report()!)}
  {failed()&&<Warning text={t("settings.cleanupFailed")}/>}
  <View class="flex-row flex-wrap" style={{gap:8}}>
   <Button height={44} label={t(running()?"settings.cleanupWorking":"settings.analyzeSpace")} disabled={running()} press={()=>inspect(false)}/>
   {canClean()&&<Button height={44} label={t("settings.cleanSpace")} press={clean}/>}
  </View>
 </Row>;
}
export function DataSpace(props:Page){
 const scope=props.scope;
 const t=message(scope),context=scope.current().context;
 const snapshots=guarded<SnapshotList>(scope,"snapshots",()=>invoke("platform.backup.snapshots",{context}),{items:[],offline:false,lastFailure:0,snapshotsSupported:true});
 const description=(item:Snapshot)=>t(item.kind==="hot"?"settings.snapshotHot":"settings.snapshotCold")+" · "+localTime(item.createdAt*1000,scope.locale(),true);
 function recover(item:Snapshot){
  const busy=signal(false),result=signal(""),failed=signal(false);
  async function restore(){
   if(busy()||failed())return;
   busy.set(true);
   try{result.set((await invoke<{targetDir:string}>("platform.backup.recover",{context,id:item.id,createdAt:item.createdAt})).targetDir);}
   catch{failed.set(true);}
   finally{busy.set(false);}
  }
  dialog(scope,"recover-snapshot",t("settings.snapshotQuestion"),480,()=> <>
   <Label bold text={description(item)}/><Warning text={t("settings.snapshotGap")}/><Label text={t("settings.snapshotSeparate")}/>
   {result()?<Label text={t("settings.snapshotDone")+" · "+result()}/>:failed()?<Label danger text={t("settings.snapshotFailure")}/>:<View class="flex-row justify-end" style={{gap:8}}><Button disabled={busy()} label={t("workbench.cancel")} press={closeDialog}/><Button variant="primary" label={t(busy()?"settings.snapshotRestoring":"settings.snapshotConfirm")} disabled={busy()} press={restore}/></View>}
  </>,()=>!busy());
 }
 return <>
  <Group title={t("workbench.dataWorkspace")}>
   <Row bold first title={t("workbench.currentDataWorkspace")} detail={scope.seed.spacePath??scope.seed.spaceName}>
    {scope.seed.desktop&&<View class="flex-row flex-wrap" style={{gap:8}}>
     <Button label={t("workbench.showInFileManager")} press={()=>native("spaces.reveal")}/>
     <Button label={t("workbench.openAnotherWorkspace")} press={()=>native("spaces.manage")}/>
    </View>}
   </Row>
   <SpaceMaintenance scope={scope}/>
  </Group>
  <Group title={t("settings.snapshotTitle")}>
   <Row first title={t(snapshots.value().snapshotsSupported?"settings.snapshotSchedule":"settings.snapshotLegacy")} detail={t("settings.snapshotRetention")}>
    <Button label={t("workbench.refresh")} press={snapshots.refresh}/>
   </Row>
   {snapshots.value().offline&&<Row title={t("settings.snapshotOffline")}/>}
   {snapshots.value().lastFailure>0&&<Row title={t("settings.snapshotDelayed")}/>}
   {snapshots.value().items.map(item=><Row bold title={description(item)}><Button label={t("settings.snapshotRestore")} press={()=>recover(item)}/></Row>)}
   {!snapshots.disabled()&&!snapshots.value().items.length&&<View style={{paddingHorizontal:20,paddingBottom:12}}><Label small text={t("settings.snapshotEmpty")}/></View>}
   {snapshots.feedback()}
  </Group>
 </>;
}
