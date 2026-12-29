import {PluginAppIcon} from "./PluginAppIcon";
import {Marketplace,extensionCard} from "./Marketplace";
import {touch} from "./FormControls";
import {openCollections} from "./ExtensionUse";
import {View,signal,windowSize,cleanup} from "nsh";
import {Button,Icon,confirmAction} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {defaultTheme} from "./appearance";
import {compact,Group,Label,Pill,Row,Field,Segments,Toggle,SettingSwitch,SettingSelect,guarded,closeDialog,dialog,message,native,type Page,type SettingsScope} from "./SettingsControls";
import {allocate,invoke,type Names} from "./workbench";

type AccessPlugin={key:string;name:Names;installationId:string;installationRevision:number;enabled:boolean;external:boolean};
type Access={context:string;state:string;enabled:boolean;disabledOperations:string[];platformOperations:string[];plugins:AccessPlugin[]};
type Operation={key:string;safety:string;description:string};
export function PluginAPI(props:Page&{summary?:boolean}){
 const scope=props.scope;
 const t=message(scope),query=signal(""),filter=signal(0);
 const gridWidth=signal(0);
 const risk=(value:string)=>value==="read"?t("settings.apiRead"):value==="routine"?(scope.locale()==="zh"?"常规":t("settings.apiRoutine")):(scope.locale()==="zh"?"高影响":t("settings.apiHighImpact"));
 const api=guarded<Access>(scope,props.summary?"agent-access":"api",()=>invoke("platform.plugins.api-access.read"),{context:"",state:"",enabled:false,disabledOperations:[],platformOperations:[],plugins:[]});
 const rows=()=>api.value().plugins.filter(row=>(!filter()||!row.enabled)&&(row.name[scope.locale()]+row.key).toLowerCase().includes(query().trim().toLowerCase()));
 function configure(enabled:boolean,plugin?:AccessPlugin,operation?:string){
  if(api.disabled())return;
  const previous=api.value(),{context,state}=previous;
  if(operation){
   const entry=plugin?plugin.installationId+"/"+operation:operation;
   const key=plugin?"disabledOperations":"platformOperations";
   const selected=previous[key].filter(value=>value!==entry);
   if(plugin?!enabled:enabled)selected.push(entry);
   api.value.set({...previous,[key]:selected});
  }else if(plugin){
   api.value.set({...previous,plugins:previous.plugins.map(item=>item.installationId===plugin.installationId?{...item,enabled}:item)});
  }else api.value.set({...previous,enabled});
  return api.write(()=>invoke("platform.plugins.api-access.configure",{context,state,enabled,...(plugin?{key:plugin.key,installationId:plugin.installationId,installationRevision:plugin.installationRevision}:{}),...(operation?{operation}:{})}));
 }
 async function operationAccess(plugin?:AccessPlugin){
  const operations=await invoke<Operation[]>("platform.plugins.api-access.operations",plugin?{key:plugin.key}:{});
  const search=signal("");
  const allowed=(key:string)=>plugin?!api.value().disabledOperations.includes(plugin.installationId+"/"+key):api.value().platformOperations.includes(key);
  dialog(scope,"operation-access",plugin?.name[scope.locale()]??t("settings.softwareOperations"),540,()=> <>
   <Field search label={t("settings.searchOperations")} value={search()} set={search.set}/>
   {operations.filter(op=>(op.key+op.description).toLowerCase().includes(search().trim().toLowerCase())).map((op,index)=><Toggle inset first={!index} title={op.key} warning={op.safety==="read"||op.safety==="routine"?undefined:risk(op.safety)} detail={op.safety==="read"||op.safety==="routine"?[risk(op.safety),op.description].filter(Boolean).join(" · "):op.description} checked={allowed(op.key)} disabled={api.disabled()||!api.value().enabled||plugin?.enabled===false} change={enabled=>configure(enabled,plugin,op.key)}/>)}
   {api.feedback()}
  </>);
 }
 if(props.summary)return <>
  <Row agent title={t("settings.pluginApiAccess")} inlineDetail={api.value().state?t("settings.open",api.value().enabled?api.value().plugins.filter(row=>row.enabled).length:0,api.value().plugins.length):undefined}>
   <Button variant="text" height={scope.seed.mobile||scope.seed.android||compact()?44:36} label={t("settings.manageAccess")} trailingIcon="reeflat-chevron-right" size={14} press={()=>scope.select("api")}/>
  </Row>
  {!!api.value().state&&<Row agent title={t("settings.softwareOperations")}><Button variant="text" height={scope.seed.mobile||scope.seed.android||compact()?44:36} label={t("settings.manageAccess")} size={14} trailingIcon="reeflat-chevron-right" press={()=>operationAccess()}/></Row>}
  {api.feedback()}
 </>;
 return <Group title={t("settings.pluginApiAccess")}>
  <Row first title={t("settings.softwareOperations")}><Button variant="text" label={t("settings.manageAccess")} trailingIcon="reeflat-chevron-right" press={()=>operationAccess()}/></Row>
  <Toggle title={t("settings.allowPluginApiCalls")} checked={api.value().enabled} disabled={api.disabled()} change={enabled=>configure(enabled)}/>
  {api.feedback()}
  {!!api.value().plugins.length&&<>
   <Row><Field search stretch label={t("settings.searchPlugins")} value={query()} set={query.set}/><Label small text={t("settings.open",api.value().plugins.filter(row=>row.enabled).length,api.value().plugins.length)}/><Segments selected={filter()} change={filter.set} options={[t("settings.all"),t("settings.off2")]}/></Row>
   <View class="flex-row flex-wrap" onLayout={event=>gridWidth.set(event.bounds.size.width)} style={{paddingHorizontal:12,paddingBottom:12,gap:12}}>
   {rows().map((row,index)=><View class="flex-row items-center" style={{width:gridWidth()>520&&!(index%2===0&&index===rows().length-1)?(gridWidth()-36)/2:"100%",gap:8,padding:8}}>
    <View class="flex-1"><Label medium text={row.name[scope.locale()]}/></View>
    <Button variant="icon" icon="reeflat-settings" label={t("settings.operationAccess")+" · "+row.name[scope.locale()]} disabled={api.disabled()} press={()=>operationAccess(row)}/>
    <SettingSwitch title={row.name[scope.locale()]} checked={row.enabled} disabled={!api.value().enabled||api.disabled()} change={enabled=>configure(enabled,row)}/>
   </View>)}
   </View>
  </>}
 </Group>;
}

interface Extension {hasCollections?:boolean;calendarSource?:boolean;environments?:{backends?:string[];frontends?:string[]};views?:{title?:Names;kind:string;key:string}[];key:string;name:Names;description?:Names;appIcon?:string;version:string;minAppVersion:string;kind:string;context:string;installationId:string;revision:number;rescueVersion?:string;registered?:boolean;pendingTrust?:boolean;enabled:boolean;installed:boolean;available?:boolean;issue?:string;syncError?:string;bundled:boolean;configurable?:boolean}
const target=(row:Extension)=>({key:row.key,context:row.context,installationId:row.installationId,installationRevision:row.revision});
type Values=Record<string,string|number|boolean>;
type Snapshot={revision:number;requestId:string|null;values:Values};
type Configuration={fields:{key:string;kind:string;label:Names;options?:{label:Names;value:number}[]}[];snapshot:Snapshot};
async function configure(scope:SettingsScope,row:Extension){
 const t=message(scope),read=()=>invoke<Configuration>("platform.plugins.configuration.read",target(row));
 let config=await read(),timer:ReturnType<typeof setTimeout>|undefined,revision=0;
 const values=signal(config.snapshot.values),dirty=signal(false),blocked=signal(false),busy=signal(false),checked=signal<Configuration|null>(null);
 async function save(){
  if(!dirty()||busy()||blocked())return;
  const generation=revision;
  const fields={...values()};
  for(const field of config.fields)if(field.kind==="number"){
   const raw=String(fields[field.key]);
   if(!raw.trim()||!Number.isFinite(Number(raw))||field.options&&!field.options.some(option=>option.value===Number(raw))){blocked.set(true);return;}
   fields[field.key]=Number(raw);
  }
  busy.set(true);
  try{
   const requestId=await allocate();
   const snapshot=await invoke<Snapshot>("platform.plugins.configuration.write",{...target(row),revision:config.snapshot.revision,requestId,values:fields});
   if(snapshot.requestId!==requestId||snapshot.revision!==config.snapshot.revision+1||Object.keys(fields).some(key=>snapshot.values[key]!==fields[key]))throw Error("unknown");
   config={...config,snapshot};
   if(revision===generation)dirty.set(false);
  }catch{blocked.set(true);}
  finally{busy.set(false);if(revision!==generation)schedule();}
 }
 function schedule(){clearTimeout(timer);timer=setTimeout(()=>void save(),350);}
 function change(key:string,value:string|number|boolean){
  revision++;dirty.set(true);values.set({...values(),[key]:value});schedule();
 }
 const discard=()=>{clearTimeout(timer);dirty.set(false);return closeDialog();};
 dialog(scope,"plugin-configuration",row.name[scope.locale()],560,()=> <>
  {config.fields.map(field=>field.kind==="toggle"?<Toggle inset first title={field.label[scope.locale()]} checked={!!values()[field.key]} change={value=>change(field.key,value)}/>:
  field.options?<SettingSelect first title={field.label[scope.locale()]} locale={scope.locale()} options={field.options.map(option=>option.label[scope.locale()])}
    selected={field.options.findIndex(option=>option.value===values()[field.key])} change={index=>change(field.key,field.options![index].value)}/>:
  <Row inset first stack title={field.label[scope.locale()]}><Field label={field.label[scope.locale()]} value={String(values()[field.key]??"")} set={value=>change(field.key,value)}/></Row>)}
  {blocked()&&<><Label danger text={t("settings.settingsDidNotSaveCheckTheFields")}/><Button label={t("settings.checkState")} press={async()=>checked.set(await read())}/>
   {!!checked()&&<Button label={t("settings.useCurrentState")} press={()=>{config=checked()!;values.set(config.snapshot.values);dirty.set(false);blocked.set(false);checked.set(null);}}/>}</>}
  {dirty()&&<Button variant="text" label={scope.locale()==="zh"?"放弃修改":"Discard changes"} disabled={busy()} press={discard}/>}
 </>,()=>!dirty()&&!busy());
}
function ExternalFileAccess(props:Page&{row:Extension}){
 const scope=props.scope,row=props.row;
 const zh=()=>scope.locale()==="zh",pluginKey=row.key;
 const grants=guarded<{id:string;directory:{path:string};write:boolean}[]>(scope,"grants",()=>invoke("platform.storage.invoke",{pluginKey,operationId:"files.grants.list",input:{}}),[]);
 const choose=(purpose:string,replace?:string)=>grants.write(()=>invoke("platform.storage.choose",{pluginKey,installationId:row.installationId,revision:row.revision,purpose,replace}));
 return <>
  {grants.value().map(entry=><Row inset title={entry.directory.path}>
   <Button label={zh()?"更换目录":"Replace folder"} press={()=>choose(entry.write?"export":"import",entry.id)}/>
   <Button label={zh()?"断开":"Disconnect"} press={()=>grants.write(()=>invoke("platform.storage.revoke",{pluginKey,id:entry.id}))}/>
  </Row>)}
  <View class="flex-row" style={{gap:8}}>
   <Button label={zh()?"授权导入目录":"Allow import folder"} press={()=>choose("import")}/>
   <Button label={zh()?"授权导出目录":"Allow export folder"} press={()=>choose("export")}/>
  </View>{grants.feedback()}
 </>;
}

export function installationOptions(inspected:{installed:boolean;activationAvailable:boolean;expectedRevision?:number}){
 return {...(inspected.expectedRevision==null?{}:{expectedRevision:inspected.expectedRevision}),...(inspected.installed?{}:{enable:inspected.activationAvailable})};
}
async function catalog(scope:SettingsScope){
 const safety=await invoke<{safeMode:boolean}>("platform.safety.read");
 const rows:Extension[]=[];
 for(const kind of ["plugin","theme"]){
  let cursor="";
  do{
   const batch=await invoke<{items:Extension[];nextCursor:string}>("platform.plugins.list",{kind,limit:16,...(cursor?{cursor}:{})});
   rows.push(...batch.items.filter(item=>item.installed));
   cursor=batch.nextCursor;
  }while(cursor);
 }
 const sync=await invoke<{pendingRequests:string[];issues:Record<string,string>;pendingSelections?:Record<string,string>}>("platform.plugins.sync-status").catch(reason=>{
  if(!scope.seed.browser||!["forbidden","not_found","capability_unavailable"].includes(reason instanceof Error?reason.message:""))throw reason;
 });
 return {rows,safe:safety.safeMode,pending:!!sync&&(!!sync.pendingRequests.length||!!Object.keys(sync.issues).length||!!Object.keys(sync.pendingSelections??{}).length)};
}
export function Extensions(props:Page){
 const scope=props.scope;
 const slotWidth=signal(0);
 const t=message(scope),zh=()=>scope.locale()==="zh",page=signal(0),kind=signal(0),query=signal("");
 const list=guarded(scope,"extensions",()=>catalog(scope),{rows:[],safe:!!scope.seed.safeMode,pending:false});
 const safe=()=>list.value().safe;
 type Trust={context:string;state:string;value:string;affected:{key:string;name:Names;version:string}[]};
 const trust=guarded<Trust>(scope,"trust",()=>invoke("platform.extensions.trust.status"),{context:"",state:"",value:"unset",affected:[]});
 const name=(row:Extension)=>row.name[scope.locale()]||row.key;
 const rows=()=>list.value().rows.filter(row=>!(row.bundled&&row.key==="kestrel-web")&&row.kind===(kind()?"theme":"plugin")&&(name(row)+row.key).toLowerCase().includes(query().trim().toLowerCase()));
 async function changeTrust(snapshot:Trust,value:string){
  const {context,state}=snapshot;
  await trust.write(()=>invoke("platform.extensions.trust.set",{context,state,value}));
  if(trust.disabled()||trust.value().value!==value)return false;
  await list.refresh();
  return true;
 }
 async function trusted(action:()=>unknown){
  if(safe()||trust.disabled())return;
  await trust.refresh();
  if(safe()||trust.disabled())return;
  const snapshot=trust.value();
  if(snapshot.value==="trusted")return action();
  const decide=async(value:string)=>{
   if(!await changeTrust(snapshot,value))return;
   await closeDialog();
   if(value==="trusted")await action();
  };
  dialog(scope,"trust-extension",t("extension.trustTitle"),480,()=> <>
   <Label text={t("extension.trustMessage")}/>
   {snapshot.affected.length>0&&<Label bold text={zh()?"本机将尝试运行以下扩展":"This device will try to run these extensions"}/>}
   {snapshot.affected.map(row=><Label text={(row.name[scope.locale()]||row.key)+" · "+row.key+" · "+row.version}/>)}
   <View class="flex-row justify-end" style={{gap:8}}>
    <Button disabled={trust.disabled()} label={t("extension.decline")} press={()=>snapshot.value==="unset"?decide("declined"):closeDialog()}/>
    <Button disabled={trust.disabled()} variant="primary" label={zh()?"确认信任":"Confirm trust"} press={()=>decide("trusted")}/>
   </View>{trust.feedback()}
  </>);
 }
 type InstallPlan=Extension&{ticket:string;expectedRevision?:number;activationAvailable:boolean};
 const inspecting=signal(false),packageIssue=signal("");
 let mounted=true;
 cleanup(()=>{mounted=false;});
 async function install(){
  if(inspecting())return;
  inspecting.set(true);packageIssue.set("");
  const selected=kind();
  const current=()=>mounted&&scope.active()==="extensions"&&selected===kind()&&page()===0&&!safe();
  try{
   const staged=await native<false|{ticket:string;error?:string}>("extension.upload");
   if(!staged||!current())return;
   if(!staged.ticket||staged.error)throw Error(staged.error||"invalid_plugin_package");
   const category=selected?"theme":"plugin";
   const inspected=await invoke<InstallPlan>("platform.plugins.inspect",{ticket:staged.ticket,kind:category});
   if(!current())return;
   if(!inspected.ticket)throw Error("invalid_plugin_package");
   offer(inspected,category);
  }catch(error){
   const code=error instanceof Error?error.message:"";
   if(code!=="cancelled"&&current())packageIssue.set(code==="entry_script_too_large"?t("extension.scriptTooLarge"):code==="insufficient_storage"?t("settings.updateStorage"):code==="forbidden"?t("extension.verifyAgain"):t("extension.invalidPackage"));
  }finally{inspecting.set(false);}
 }
 function offer(inspected:InstallPlan,kind:string){
  const {key,context,ticket}=inspected;
  const apply=()=>list.write(()=>invoke("platform.plugins.install",{ticket,kind,key,context,...installationOptions(inspected)}));
  dialog(scope,"install-extension",name(inspected),480,()=> <>
   <Label text={inspected.version+" · Reeflat ≥ "+inspected.minAppVersion}/>
   <Label small text={inspected.issue||t("extension.trustMessage")}/>
   <Button disabled={!!inspected.issue} label={inspected.installed?(zh()?"更新":"Update"):(zh()?"安装":"Install")} variant="primary" press={async()=>{
    await closeDialog();
    if(inspected.installed)confirmAction(scope.locale(),name(inspected)+" · "+inspected.version,zh()?"更新":"Update",apply);else await apply();
   }}/>
  </>);
 }
 function toggle(row:Extension,uninstall=false){
  const update=()=>list.write(async()=>{
   const {context,key,rescueVersion,revision}=row;
   if(row.enabled&&scope.appearance.theme()===key)await scope.appearance.writeTheme(defaultTheme);
   if(rescueVersion&&(row.enabled||uninstall))await invoke("platform.extensions.rescue",{context,key,version:rescueVersion,uninstall});
   else if(uninstall)await invoke("platform.plugins.uninstall",{key,revision});
   else await invoke("platform.plugins.enable",{key,revision,enabled:!row.enabled});
   await scope.reload();
  });
  if(row.enabled||uninstall)confirmAction(scope.locale(),name(row)+" · "+t("workbench.viewsAndBackgroundWorkWillStopFilesSettings"),uninstall?t("settings.uninstallAndKeepSettings"):(zh()?"停用":"Disable"),update);
  else if(row.bundled)return update();else return trusted(update);
 }
 function issue(row:Extension){
  const code=row.syncError||row.issue;
  if(code==="revoked_marketplace_release")return zh()?"集市已撤销此版本，数据仍保留":"Release revoked. Stored records are preserved.";
  if(code==="unsupported_extension_selection")return zh()?"扩展选择格式过新，请更新 Reeflat":"Update Reeflat to read this extension selection";
  if(code==="extension_origin_conflict"||code==="unverified_marketplace_release")return zh()?"未能验证扩展来源":"Extension source unverified";
  if(row.pendingTrust&&row.enabled)return safe()?t("extension.isolated"):t("extension.pendingTrust");
  return code?(zh()?"本机未运行":"Not running on this device")+" · "+code:"";
 }
 const open=(row:Extension)=>!row.bundled&&row.hasCollections&&row.registered&&!safe()&&<Button variant="text" label={zh()?"使用":"Open"} press={()=>openCollections(scope,name(row),target(row))}/>;
 function details(row:Extension){
  const platforms:Record<string,string>={windows:"Windows",linux:"Linux",darwin:"macOS",android:"Android",ios:"iOS",harmony:"HarmonyOS",docker:"Docker"};
  const clients:Record<string,string>={desktop:"desktop",mobile:"mobile","browser-desktop":"desktopBrowser","browser-mobile":"mobileBrowser",service:"backgroundService"};
  const facts=[
   [t("extension.minimum"),"Reeflat "+row.minAppVersion],[t("workbench.package"),row.key],
   [t("workbench.source"),row.bundled?t("workbench.includedWithReeflat"):row.version],
   [t("workbench.status"),issue(row)||(row.registered?t("settings.inUse"):t("settings.off2"))],
   [t("workbench.platforms"),row.environments?.backends?.map(key=>platforms[key]??key).join(" · ")],
   [t("workbench.clients"),row.environments?.frontends?.map(key=>clients[key]?t("workbench."+clients[key]):key).join(" · ")]
  ];
  const views=row.views?.filter(view=>view.kind==="component")??[];
  dialog(scope,"extension-detail",name(row),840,()=> <>
   <View style={{flexDirection:windowSize().width<760?"column":"row",gap:24}}>
    <View style={{width:windowSize().width<760?"100%":288,gap:12}}>
     {facts.filter(([,value])=>value).map(([label,value])=><View class="flex-row" style={{gap:10}}>
      <View style={{width:80}}><Label small text={label!}/></View><View class="flex-1 flex-row flex-wrap">{value!.split(" · ").map((part,index,parts)=><Label text={part+(index+1<parts.length?" · ":"")}/>)}</View>
     </View>)}
    </View>
    <View style={{flexShrink:1,gap:12}}>
     <Label text={row.description?.[scope.locale()]??row.key}/>
     {!!views.length&&<Label bold text={t("workbench.components")}/>}
     {views.map(view=><View style={{paddingLeft:12}}><Label text={"•  "+(view.title?.[scope.locale()]??view.key)}/></View>)}
    </View>
   </View>
   {scope.seed.desktop&&row.key==="files"&&<ExternalFileAccess scope={scope} row={row}/>}
   {row.calendarSource&&<Label text={zh()?"启用后，可在日历中查看此扩展的日程。":"Enable this extension to see its events in Calendar."}/>}
   {!row.bundled&&row.kind==="plugin"&&!row.hasCollections&&!row.calendarSource&&!row.configurable&&<Label text={zh()?"此扩展通过 API 或后台集成供其他扩展使用":"Other extensions use this extension through its API or background integrations."}/>}
   <View class="flex-row flex-wrap" style={{gap:8}}>
    {open(row)}
    {row.kind==="theme"&&row.registered&&useTheme(row.key)}
    {row.configurable&&<Button disabled={!row.registered||safe()&&!row.bundled} label={zh()?"配置":"Configure"} press={()=>configure(scope,row)}/>}
   </View>
  </>,undefined,()=>row.kind==="theme"&&!row.appIcon?swatch():<PluginAppIcon row={row}/>);
 }
 const builtIn=()=>list.value().rows.find(row=>row.bundled&&row.key==="kestrel-web"&&row.enabled)?.key??defaultTheme;
 const selected=(key:string)=>scope.appearance.theme()===key||key===builtIn()&&scope.appearance.theme()===defaultTheme;
 const useTheme=(key:string)=>selected(key)?<Pill accent text={t("settings.inUse")}/>:<Button fontSize={12} label={(zh()?"使用":"Use")} variant="text" disabled={list.disabled()||safe()&&key!==builtIn()} press={()=>list.write(async()=>{await scope.appearance.writeTheme(key);await scope.reload();})}/>;
 const swatch=()=> <View class="flex-row" style={{gap:2,padding:8,width:44,height:44,alignItems:"center",backgroundColor:theme()["surface-soft"],borderRadius:10}}>{[theme().surface,theme().text,theme().accent].map(color=><View style={{width:9,height:9,borderRadius:5,borderWidth:1,borderColor:theme()["border-soft"],backgroundColor:color}}/>)}</View>;
 const card=()=>extensionCard(rows().length+Number(!!kind()&&fits())>1?slotWidth():0);
 const cardHeader=()=>({paddingHorizontal:20,paddingVertical:16,minHeight:106,flexGrow:1,gap:16});
 const market=(kind:string)=><Marketplace scope={scope} kind={kind} safe={safe()} trusted={trusted} reload={async()=>{await list.refresh();await scope.reload();}}/>;
 const footer=()=>({paddingHorizontal:16,paddingVertical:8,flexWrap:"wrap" as const,gap:8,borderTopWidth:1,borderColor:theme()["border-soft"]});
 const searchLabel=()=>kind()?(zh()?"搜索主题":"Search themes"):t("settings.searchPlugins");
 const fits=()=>!query().trim()||t("settings.reeflatDefaultSlate").includes(query().trim());
 const compatible=(version?:string)=>t("extension.compatible",version||"0.0.1");
 return <View style={{gap:16}}>
  <View class="flex-row flex-wrap items-center justify-between" style={{borderBottomWidth:1,borderColor:theme()["border-soft"],paddingBottom:8,gap:8}}>
   <View class="flex-row" role="tablist">
    {[t("settings.installed"),t("settings.marketplace")].map((label,index)=><View role="tab" focusable accessibilityLabel={label} accessibilityState={{selected:page()===index}} focusVisibleStyle={{outlineWidth:1,outlineColor:theme().accent}} class="items-center justify-center" style={{minHeight:touch()?48:40,paddingHorizontal:12,borderBottomWidth:2,borderColor:page()===index?theme().accent:"transparent"}} onPress={()=>{
     page.set(index);
    }}><Label bold={page()===index} color={page()===index?theme().text:theme()["text-secondary"]} text={label}/></View>)}
   </View>
   {(scope.seed.desktop||scope.seed.android)&&<Button variant="ghost" color={theme()["text-secondary"]} fontSize={12} label={t(safe()?"extension.exit":"extension.enter")} disabled={list.disabled()} press={()=>{
    const next=!safe();
    confirmAction(scope.locale(),t(next?"extension.confirmEnter":"extension.confirmExit"),t(next?"extension.enter":"extension.exit"),()=>native("lifecycle.startup",{safe:next}));
   }}/>}
   <Segments icons={["reeflat-puzzle","reeflat-theme"]} options={[t("settings.plugins"),t("settings.themes")]} selected={kind()} change={index=>{kind.set(index);query.set("");packageIssue.set("");}}/>
  </View>
  {list.feedback()}{trust.feedback()}
  <View class="flex-row flex-wrap items-center justify-between" style={{gap:8}}>
   <Label bold text={zh()?"本机第三方扩展":"Third-party extensions on this device"}/>
   {trust.value().value==="trusted"?<Button disabled={trust.disabled()} label={zh()?"暂停运行":"Pause"} press={()=>{
    const snapshot=trust.value();
    confirmAction(scope.locale(),zh()?"仅暂停本机的全部第三方扩展。保留数据和空间启用状态。":"Pause all third-party extensions on this device? Data and workspace choices stay intact.",zh()?"确认暂停":"Confirm pause",async()=>{await changeTrust(snapshot,"paused");});
   }}/>:<Button disabled={safe()||trust.disabled()} label={trust.value().value==="paused"?(zh()?"恢复运行":"Resume"):t("extension.trust")} press={()=>trusted(()=>{})}/>}
  </View>
  {page()?(kind()?market("theme"):market("plugin")):<>
   {list.value().pending&&<Label danger text={t("workbench.extensionSyncOrAnOriginalInstallRequestNeeds")}/>}
   <View style={{flexDirection:scope.seed.mobile?"column":"row",alignItems:scope.seed.mobile?"flex-start":"center",gap:12,marginBottom:8}}>
    <View style={{flex:scope.seed.mobile?undefined:1,width:scope.seed.mobile?"100%":undefined}}><Field search label={searchLabel()} value={query()} set={query.set}/></View>
    <Button icon="reeflat-upload" label={t("settings.installFromFile")} busy={inspecting()} disabled={safe()||list.disabled()||inspecting()} press={()=>trusted(install)}/>
   </View>
   {!!packageIssue()&&<Label danger text={packageIssue()}/>}
   <View testID="extensions-grid" class="flex-row flex-wrap" onLayout={event=>slotWidth.set(event.bounds.size.width)} style={{gap:16,alignItems:"stretch"}}>
    {!!kind()&&fits()&&<View style={card()}>
     <View class="flex-row" style={cardHeader()}>{swatch()}<View class="flex-1" style={{gap:8}}><Label bold text={t("settings.reeflatDefaultSlate")}/><Label small text={compatible()}/><Label small text={t("settings.themeWithIcons")+(zh()?"，":", ")+t("settings.coolStonePaperWhiteAndSlateCobalt")}/></View></View>
     <View class="flex-row items-center justify-between" style={footer()}><Label small text={t("workbench.builtIn2")}/>{useTheme(builtIn())}</View>
    </View>}
    {rows().map(row=><View testID={"extension-card-"+row.key} style={card()}>
     <View role="button" focusable accessibilityLabel={name(row)} onPress={()=>details(row)} class="flex-row" style={cardHeader()}>
      {kind()&&!row.appIcon?swatch():<PluginAppIcon row={row}/>}
      <View class="flex-1" style={{gap:8}}>
       <Label bold text={name(row)}/><Label small text={issue(row)||compatible(row.minAppVersion)}/>
       {!!row.description&&<Label small text={row.description![scope.locale()]}/>}
      </View>
     </View>
     <View class="flex-row items-center" style={footer()}>
      <View style={{flexGrow:1}}><Label small text={row.bundled?t("workbench.builtIn2"):row.version}/></View>
      {!!kind()&&row.registered&&useTheme(row.key)}
      {open(row)}
      {row.configurable&&<Button variant="text" label={zh()?"配置":"Configure"} disabled={!row.registered||safe()&&!row.bundled} press={()=>configure(scope,row)}/>}
      <SettingSwitch title={name(row)} disabled={list.disabled()||!row.enabled&&(!!row.issue||(row.bundled?row.available===false:safe()))} checked={row.enabled} change={()=>toggle(row)}/>
      {!row.bundled&&<Button variant="text" label={zh()?"卸载":"Uninstall"} press={()=>toggle(row,true)}/>}
     </View>
    </View>)}
   </View>
  </>}
 </View>;
}
