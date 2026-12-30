import {translate} from "./language";
import {touch} from "./FormControls";
import {acceptSyncNotice,type SyncNotice} from "./workbench";
import {noticeRevision,type NoticeRoute} from "./notification-feed";
import {assistant} from "./assistant";
import {invalidatePages,pollViews,retirementChannel,controlMonitor,pendingChanges,type DomainChange,type Controls} from "./view-host";
import { effect,lifecycle,cleanup, host, mount, signal, Text, View } from "nsh";
import {LayerHost,modalActive} from "./LayerHost";
import {FeedbackHost,feedback} from "./Notifications";
import {appearanceTokens as tokens,attachAppearance,hostAppearanceStore,startupMode,windowCanvas,currentMode} from "./native-appearance";
import {themeDirectory} from "./theme-resources";
import type {ThemePackage} from "./appearance";
import {MobileWorkbench} from "./MobileWorkbench";
import {Desktop} from "./Desktop";
import {createWorkspaceRecovery} from "./WorkspaceRecovery";
import {titlebarHeight,DataSpacePicker,Titlebar,serviceRecovery,type HostSeed} from "./Startup";
import {Button,shellTitlebar} from "./ShellControls";
import {authorization,workbenchReceiver,type Receiver,acceptsTheme,readWorkbench,readCatalog,readPlugins,transact,allocate,invoke as command,type Workbench,type Plugin} from "./workbench";

type Reminder = {jobId:string, status:string, deliveryState:string, scheduleState:string, fireAt:number, payload:{title:{zh:string,en:string}}};

function StartupScreen() {
  const state = signal("");
  cleanup(host.on("input.coarse",value=>touch.set(value===true)));
  const seed=signal<HostSeed>({safe:true,mode:startupMode});
  const session=signal<{current:Workbench;plugins:Plugin[]}|null>(null);
  const shared=signal<Workbench["preferences"]|undefined>(undefined);
  const recovery=createWorkspaceRecovery();
  effect(()=>{
    authorization();session();
    invalidatePages();assistant.reset();
    cleanup(()=>{invalidatePages();assistant.reset();});
  });
  let snapshots:Receiver|undefined;
  let context="",request=0,subscription="",afterSequence=0,checking=false;
  const packages=signal<ThemePackage[]>([]);
  const safe=signal(true);
  const directory=themeDirectory(rows=>packages.set(rows));
  let themeRevision="";
  function refreshDirectory(){
    void directory(context,shared()?.globalThemeKey,themeRevision,active&&!safe(),lifecycle()==="active");
  }
  function applyWorkbench(current:Workbench){
    if(!active||!acceptsTheme(context,shared()?.revision??-1,current))return;
    shared.set(current.preferences);
    refreshDirectory();
  }
  async function refreshTheme(){
    const ticket=++request;
    const current=await (snapshots?.reload(true)??readWorkbench());
    if(ticket===request)applyWorkbench(current);
  }
  let checkedAt=0;
  const monitor=controlMonitor();
  type Events={notificationRevision?:string;controlVersion?:string;themeRevision?:string;themeSafe?:boolean;syncRevision?:string;syncNotice?:SyncNotice;subscriptionId:string;sequence:number;kind:string;value?:DomainChange[];controls?:Controls[];accessGeneration?:number};
  async function updates(){
    if(checking||!context||!active)return;
    checking=true;
    const changes=pendingChanges();
    let platform=false,inspect:boolean=true;
    let reconcile=Date.now()-checkedAt>=60000,resubscribed=false;
    try{
      for(let batch=0;active&&batch<12;batch++){
        const controls:ReturnType<typeof monitor>|undefined=inspect&&subscription?monitor():undefined;
        const result:Events=subscription?await command("platform.events.next",{subscriptionId:subscription,afterSequence,waitMs:0,...(controls?{surfaceIds:controls.ids}:{})}):await command("platform.events.subscribe",{operationId:"platform.events.entities",input:{}});
        subscription=result.subscriptionId;
        if(active&&result.notificationRevision)noticeRevision.set(result.notificationRevision);
        if(active&&result.themeRevision&&typeof result.themeSafe==="boolean"&&(result.themeRevision!==themeRevision||result.themeSafe!==safe())){
          themeRevision=result.themeRevision;
          safe.set(result.themeSafe);
          refreshDirectory();
        }
        if(active&&controls&&result.controls&&result.accessGeneration!==undefined)
          inspect=controls.accept(result.controlVersion??"",result.controls,result.accessGeneration);
        if(active&&result.syncRevision&&result.syncNotice)acceptSyncNotice(context,result.syncRevision,result.syncNotice);
        afterSequence=result.sequence;
        if(result.kind==="idle"){if(inspect&&controls&&result.controls)continue;break;}
        if(result.kind==="snapshot"){reconcile=true;resubscribed=checkedAt!==0;continue;}
        for(const event of result.value??[]){
          if(event.kind==="resync"){resubscribed=true;platform=true;continue;}
          if(event.domain!=="platform")changes.add(event);
          else if(!event.type||["workspace","workspace-panel","user-preferences"].includes(event.type))platform=true;
        }
        if(!inspect&&(result.value?.length??0)<24)break;
      }
    }catch{
      const expired=subscription;
      subscription="";afterSequence=0;
      if(expired)void command("platform.events.close",{subscriptionId:expired}).catch(()=>{});
    }finally{checking=false;}
    if(!active){
      if(subscription)await command("platform.events.close",{subscriptionId:subscription});
      return;
    }
    void pollViews(changes.drain(),resubscribed);
    if(reconcile||platform){
      await refreshTheme();
      checkedAt=Date.now();
      if(seed().mobile)homeRefresh.set(homeRefresh()+1);
    }
  }
  const unread=signal(0),homeRefresh=signal(0);
  const appearance=attachAppearance({
    source:()=>seed().systemLanguage??"system",
    sharedTheme:()=>shared()?.globalThemeKey,
    safe,
    active:()=>lifecycle()==="active",
    locales:()=>[seed().systemLanguage??"zh"],
    packages,
    store:hostAppearanceStore(seed,async globalThemeKey=>{
      const current=await readWorkbench();
      const preferences={...current.preferences,id:current.preferences.id??await allocate(),globalThemeKey};
      await transact(current,"preferences",{preferences},await allocate(),recovery);
      await refreshTheme();
    }),
  });
  const language=appearance.language;
  const notices = new Map<string,number>();
  const seen = new Set<string>();
  const started = Date.now();
  let active = true;
  let disconnect:(()=>void)|undefined;
  cleanup(()=>disconnect?.());
  let initial = true;
  let notice:((route:NoticeRoute)=>Promise<void>)|undefined;
  const registerNotice=(open:(route:NoticeRoute)=>Promise<void>)=>{notice=open;};
  async function showReminder(jobId:string){
   const route=await invoke("open",{jobId});
   if(active&&notice)await notice(route);
  }
  async function signalReady(){
    const {instance,attempt}=await command<{instance:string;attempt:string}>("platform.safety.read");
    if(!active||!instance||!attempt)return;
    const beat=(stage:string)=>command<{starting:boolean;activating:boolean}>("platform.safety.heartbeat",{instance,attempt,stage});
    await beat("shell");
    async function pulse(){
      if(!active)return;
      const result=await beat("interactive");
      if(result.starting||result.activating)setTimeout(()=>void pulse().catch(()=>{}),2500);
      else if(seed().android)await host.call("application.update",JSON.stringify({action:"reportBoot"}));
    }
    await pulse();
  }
  let refresh: ReturnType<typeof setTimeout>;
  effect(()=>{
    if(!session())return;
    if(lifecycle()!=="active"){refreshDirectory();return;}
    refreshDirectory();
    const refreshViews=()=>void updates().catch(()=>{});
    void Promise.resolve().then(refreshViews);
    const timer=setInterval(refreshViews,400);
    cleanup(()=>clearInterval(timer));
  });
  effect(()=>{if(seed().android&&lifecycle()==="active")void host.call("surface.appearance",JSON.stringify({color:windowCanvas(appearance.mode()),dark:currentMode(appearance.mode())==="dark"})).catch(()=>{});});
  cleanup(()=>{active=false;if(subscription&&!checking)void command("platform.events.close",{subscriptionId:subscription}).catch(()=>{});appearance.dispose();clearTimeout(refresh);for(const toast of notices.values())feedback.close(toast);notices.clear();});

  async function invoke(operation:string,input:object) {
    const body = JSON.stringify({format:1,id:"reminder",operationId:"platform.notifications."+operation,input});
    const reply = JSON.parse(await host.call<string>("command",body));
    if (!reply.ok) throw new Error(reply.code);
    return reply.result;
  }
  async function readPending() {
    if(lifecycle()!=="active")void updates().catch(()=>{});
    try {
      const page = await invoke("list",{feed:"pending",limit:10});
      const pending = page.items as Reminder[];
      if (!active) return;
      unread.set(page.unreadCount);
      for(const [jobId,toast] of notices)if(!pending.some(item=>item.jobId===jobId)){feedback.close(toast);notices.delete(jobId);}
      for (const item of pending) {
        if (!active || seen.has(item.jobId) || item.status==="dispatching") continue;
        seen.add(item.jobId);
        if (initial || item.fireAt<started-1500 || !["unavailable","permission-denied","failed"].includes(item.status)) continue;
        const desktop=seed().desktop;
        if(desktop&&(item.status!=="failed"||item.deliveryState!=="failed"||item.scheduleState!=="planned"||lifecycle()!=="active"))continue;
        if (feedback.visible().length>=3 || !await host.call<boolean>("claimToast",item.jobId).catch(()=>false) || !active || desktop&&lifecycle()!=="active") continue;
        const toast=feedback.show(item.payload.title[language()],{key:"reminder-"+item.jobId,tone:"warning",duration:9000,
          action:{label:language()==="zh"?"查看":"View",run:()=>void showReminder(item.jobId).catch(()=>feedback.show(translate(language(),"workbench.theComponentIsUnavailable"),{tone:"error"}))}});
        notices.set(item.jobId,toast);
      }
      initial=false;
    } catch {
      for(const toast of notices.values())feedback.close(toast);
      notices.clear();
    } finally {
      if (active) refresh=setTimeout(readPending,3000);
    }
  }
  async function start(){
    state.set("");
    try{
      const value=await host.call<unknown>("ready",true);
      if(!active)return;
      const next:HostSeed=value==="zh"||value==="en"?{language:value,safe:true}:typeof value==="string"?JSON.parse(value):{safe:true};
      shellTitlebar.set(next.desktop?titlebarHeight:0);
      if(next.browser||next.android)touch.set(!!(next.android||next.coarse||next.mobile));
      seed.set(next);
      safe.set(next.safe!==false);
      if(next.picker)return;
      const packet=JSON.stringify({format:1,id:"startup",operationId:"system.status",input:{}});
      const receipt=JSON.parse(await host.call<string>("command",packet));
      if(!receipt.ok)throw Error(receipt.code);
      if(next.desktop||next.browser||next.mobile){
        const current=await readWorkbench(),plugins=next.mobile?await readCatalog():await readPlugins();
        context=current.context;
        applyWorkbench(current);
        if(active){snapshots=workbenchReceiver(current);session.set({current,plugins});void recovery.refresh(current);}
        if(active&&(next.desktop||next.browser)&&!disconnect)disconnect=retirementChannel(!!next.browser);
        if(active&&(next.desktop||next.android))requestAnimationFrame(()=>void signalReady().catch(()=>{}));
      }
      if(active)void readPending();
    }catch(reason){
      if(!active)return;
      state.set(translate(language(),"workbench.unableToLoadTheInterfacePleaseRetry"));
      if(seed().desktop||seed().browser)serviceRecovery(language(),start,!!seed().desktop);
    }
  }
  void start();
  return <View class="flex-1" style={{backgroundColor:tokens().canvas}}>
    <View class="flex-1" accessibilityState={{disabled:modalActive()}} importantForAccessibility={modalActive()?"no-hide-descendants":"auto"}>
    {seed().picker?<DataSpacePicker seed={seed()} locale={language()} language={appearance.writeLanguage}/>:
    session()?seed().mobile?<MobileWorkbench snapshots={snapshots} recovery={recovery} registerNotice={registerNotice} refreshSequence={homeRefresh()} appearance={appearance} seed={seed()} initial={session()!.current} plugins={session()!.plugins} locale={language()} unread={unread()} apply={applyWorkbench} refreshNotices={async()=>{const result=await invoke("list",{feed:"pending",limit:10});unread.set(result.unreadCount);}}/>:<Desktop snapshots={snapshots} recovery={recovery} registerNotice={registerNotice} appearance={appearance} seed={seed()} initial={session()!.current} plugins={session()!.plugins} locale={language()} unread={unread()}/>:
    <>{seed().desktop&&<Titlebar name={seed().spaceName||"Reeflat"} locale={language()} fullscreen={()=>{}}/>}
    <View class="flex-1 items-center justify-center" style={{padding:24,gap:16}}>
      <Text class="font-semibold" style={{color:tokens().text,fontSize:parseFloat(tokens()["type-size-title"])}}>Reeflat</Text>
      {!!state()&&<><Text role="alert" style={{color:tokens().danger}}>{state()}</Text><Button label={language()==="zh"?"重试":"Retry"} variant="primary" press={start}/></>}
    </View></>}
    </View>
    <LayerHost browser={seed().browser} titlebar={shellTitlebar()}/><FeedbackHost mobile={seed().mobile} locale={language()} titlebar={shellTitlebar()}/>
  </View>;
}
mount(StartupScreen);
