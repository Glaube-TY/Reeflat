import {closeForm,activeRequest} from "./FormRequests";
import {View,Text,Scroll,host,signal,effect,cleanup,safeAreaInsets,keyboardFrame,lifecycle,windowSize,PanResponder,inputModality,reduceMotion,fontScale,type ViewRef} from "nsh";
import {PluginView,hasView,viewSequence} from "./PluginView";
import {sameSurface,canSwitchView,type Handoff,deliverTo,leaveViews,backWithin,type Reach,type Surface} from "./view-host";
import {appearanceTokens as theme} from "./native-appearance";
import {Icon,ring,run} from "./ShellControls";
import {bindNotificationActivation,presentNotificationCenter} from "./Notifications";
import {translate,type Language} from "./language";
import {PluginAppIcon} from "./PluginAppIcon";
import {refreshSyncAttention,syncAttention,navigationQueue,workbenchReceiver,type Receiver,readCatalog,readWorkbench,allocate,transact,invoke,type Workbench,type Plugin} from "./workbench";
import {native,type SettingsScope} from "./SettingsControls";
import {assistantDestination,shareSurface,shareWorkspace,type AssistantNavigation} from "./assistant";
import type {Reference} from "../../plugins/assistant/src/types";
import {entries,readHome,mobileHome,layoutUpdate,visit,homeWidth,columns,pullDistance,eligiblePull,refreshCards,type HomeSnapshot} from "./mobile-home";
import {MobileBento,openSurface,closeSurface,type Summary} from "./MobileBento";
import {MobileHomeEditor} from "./MobileHomeEditor";
import {Divider,Header,Tool,MobileSettings,inset} from "./MobileSettings";
import {MobileSearch} from "./MobileSearch";
import {RecoveryBadge,watchRecovery,type WorkspaceRecovery} from "./WorkspaceRecovery";
import type {NoticeRoute} from "./notification-feed";
import type {SearchRoute} from "./mobile-search";

type Props={snapshots?:Receiver;recovery?:WorkspaceRecovery;registerNotice:(open:(route:NoticeRoute)=>Promise<void>)=>void;refreshSequence:number;appearance:SettingsScope["appearance"];seed:SettingsScope["seed"];initial:Workbench;plugins:Plugin[];locale:Language;unread:number;apply:(current:Workbench)=>void;refreshNotices:()=>Promise<void>};
function MobileLibrary(p:{records:Plugin[];locale:Language;open:(route:string)=>void;extensions:()=>void}){
 const rows=()=>[...entries(p.records).map(entry=>({row:entry.row,title:entry.view.title[p.locale],route:entry.route})),
 ...p.records.filter(row=>row.installed&&!row.issue&&row.appIcon&&row.views.some(view=>view.hosts.includes("desktopCanvas"))&&!row.views.some(view=>view.hosts.includes("mobilePage"))).map(row=>({row,title:row.name[p.locale],route:""}))];
 const style=()=>({minHeight:56,paddingHorizontal:12,gap:12});
 return <Scroll smoothWheel class="flex-1"><View style={{width:windowSize().width,paddingHorizontal:inset(13),paddingVertical:17}}>
 <View style={{borderRadius:14,backgroundColor:theme().surface,overflow:"hidden"}}>
 {rows().map(({row,route,title},i)=><View role="button" accessibilityLabel={title} accessibilityState={{disabled:!route}} focusable={!!route} focusVisibleStyle={ring()} onPress={()=>{if(route)p.open(route);}} class="flex-row items-center" style={style()}>
  {i>0&&<Divider left={60}/>}
 <PluginAppIcon row={row} size={36}/><Text style={{flex:1,fontSize:14,color:route?theme().text:theme()["text-muted"]}}>{title}</Text>
 {route?<Icon name="reeflat-chevron-right" color={theme()["text-muted"]}/>:<Text style={{fontSize:12,color:theme()["text-muted"]}}>{translate(p.locale,"workbench.unavailableOnThisDevice3")}</Text>}
 </View>)}
 <View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={translate(p.locale,"workbench.mobileExtensions")} onPress={p.extensions} class="flex-row items-center" style={style()}>
 {rows().length>0&&<Divider left={60}/>}<Icon name="reeflat-puzzle" size={20}/><Text style={{flex:1,fontSize:14,color:theme().text}}>{translate(p.locale,"workbench.mobileExtensions")}</Text><Icon name="reeflat-chevron-right" color={theme()["text-muted"]}/>
 </View></View></View></Scroll>;
}
export function MobileWorkbench(p:Props){
 const t=(key:string)=>translate(p.locale,key),safe=safeAreaInsets();
 const available=signal(false),snapshots=p.snapshots??workbenchReceiver(p.initial),current=snapshots.current,records=signal(p.plugins),home=signal<HomeSnapshot>({state:"",value:mobileHome});
 const searchMounted=signal(false),libraryMounted=signal(false);
 const trail=signal<string[]>([]),visited=viewSequence<string>(pageView),target=signal(""),issue=signal("");
 const selected=()=>trail().at(-1)??"",onHome=()=>!selected()&&lifecycle()==="active"&&!activeRequest();
 const cards=new Map<string,Summary>(),mounted=new Map<string,Surface>();
 const primary=()=>entries(records()),find=(route:string)=>primary().find(entry=>entry.route===route);
 const tabs=()=>home().value.tabs.flatMap(route=>find(route)??[]);
 const secondary=()=>!!selected()&&(!tabs().some(entry=>entry.route===selected())||trail().length>1);
 const width=()=>homeWidth(windowSize().width),count=()=>columns(width(),fontScale());
 const cellWidth=()=>Math.floor(width()*100/count())/100;
 const icons=()=>home().value.icons.flatMap(route=>find(route)??[]).slice(0,count()*2-1);
 const offset=signal(0),height=signal(windowSize().height),distance=signal(0),refreshing=signal(false),keyboard=signal(false);
 const routes=navigationQueue(),pressedTab=signal<string|undefined>(undefined);
 let tabTicket=0;
 let alive=true,request=0,round=0,release:ReturnType<typeof setTimeout>,tabBack:()=>void,bell:ViewRef,origin:ViewRef;
 const protectedCards=()=>[...cards.values()].some(card=>card.protected());
 if(p.recovery)watchRecovery({current,recovery:p.recovery,locale:()=>p.locale,mobile:true,reload});
 function apply(next:Workbench,ticket:number){
  if(!alive||next.context!==current().context||next.preferences.revision<current().preferences.revision)return;
  if(snapshots.accept(next,ticket))p.apply(next);
 }
 async function reload(){
  const ticket=snapshots.begin();
  const [workbench,rows]=await Promise.all([readWorkbench(),readCatalog()]);
  if(!alive||workbench.context!==current().context)return;
  apply(workbench,ticket);
  if(JSON.stringify(rows)!==JSON.stringify(records()))records.set(rows);
 }
 async function snapshot(){
  const ticket=++request;
  try{
   const next=await readHome();
   if(!alive||ticket!==request)return;
   const decision=layoutUpdate(home(),next,selected()==="editor"||protectedCards());
   if(decision==="deferred"){issue.set(decision);return;}
   if(decision==="apply")home.set(next);
   issue.set(next.conflict?"conflict":"");
  }catch{if(alive&&ticket===request)issue.set("loadFailed");}
 }
 const status=()=>refreshSyncAttention(current().context,p.seed.browser);
 const sync=()=>syncAttention(current().context);
 const options:Parameters<typeof MobileSettings>[0]["options"]={appearance:p.appearance,seed:p.seed,locale:()=>p.locale,current,reload,recovery:p.recovery,
  change:async fields=>{await transact(current(),"change",fields,await allocate(),p.recovery);await reload();},
  preferences:async patch=>{
   const previous=current().preferences;
   await transact(current(),"preferences",{preferences:{...previous,id:previous.id??await allocate(),...patch}},await allocate(),p.recovery);await reload();
  }};
 const deliveries=signal<{serial:number;item:Reference;workspace:string}[]>([]);
 const referenceFocus=new WeakMap<string[],()=>void>();
 let shareSerial=0,sharing=false;
 const navigation:AssistantNavigation={
  identity:()=>current().context+"/mobile",
  appearance:p.appearance,touch:()=>true,handoff:()=>deliveries().find(row=>row.workspace===shareWorkspace(current())),
  consume:value=>deliveries.set(deliveries().filter(row=>row.serial!==value)),
  async share(item){
   const destination=assistantDestination(item),route=destination.moduleKey+"/"+destination.viewKey;
   const previous=mounted.get(route),path=trail(),workspace=shareWorkspace(current());
   if(sharing||selected()!==route||!previous||!find("assistant/main"))throw Error("view_unavailable");
   const source={...previous};
   const starting=()=>alive&&path===trail()&&shareWorkspace(current())===workspace;
   sharing=true;
   try{
    if(!await leaveViews([source])||!starting())throw Error("cancelled");
    let show:(()=>void)|undefined;
    await visitRoute("assistant/main",false,{source,stage:reveal=>{show=reveal;}});
    const target=await deliverTo({moduleKey:"assistant",viewKey:"main"});
    const describe=(surface:Surface)=>invoke<Surface>("platform.views.describe",{surfaceId:surface.surfaceId});
    const [workbench,currentSource,currentTarget]=await Promise.all([readWorkbench(),describe(source),describe(target)]);
    if(!starting()||!show||shareWorkspace(workbench)!==workspace)throw Error("cancelled");
    if(!shareSurface(source,currentSource)||!shareSurface(target,currentTarget)||currentTarget.readOnly)throw Error("view_unavailable");
    show();
    deliveries.set([...deliveries().filter(row=>row.workspace===workspace),{serial:++shareSerial,item,workspace}]);
   }catch(error){
    if(error instanceof Error&&error.message==="cancelled")throw Error(t("workbench.theActionCouldNotCompleteTryAgain"));
    throw error;
   }finally{sharing=false;}
  },
  async openReference(item,restore){
   const destination=assistantDestination(item),origin=trail();
   const target=await visitRoute(destination.moduleKey+"/"+destination.viewKey,false,undefined,true);
   if(!target||trail()!==target)throw Error("cancelled");
   if(restore)referenceFocus.set(target,restore);
   try{await deliverTo(destination);}
   catch(error){
    if(alive&&trail()===target){referenceFocus.delete(target);navigate(origin);restoreReferenceFocus(origin,restore);}
    throw error;
   }
  },
  openSettings:()=>settings("agent"),
 };
 function pageView(route:string){
  return <View class="absolute" accessibilityElementsHidden={selected()!==route} style={{top:0,left:0,right:0,bottom:0,visibility:selected()===route?"visible":"hidden",pointerEvents:selected()===route?"auto":"none",backgroundColor:theme().surface}}>
 <PluginView assistant={navigation} initial={mounted.get(route)} locale={p.locale} reach={reach} components={showComponents} visible={selected()===route} active={selected()===route} returnFromDetail={async()=>{if(selected()===route&&await leaveViews([mounted.get(route)!]))finish();}}/>
 </View>;
 }
 function navigate(path:string[]){
  trail.set(path);
  if(searchMounted()!==path.includes("search"))searchMounted.set(!searchMounted());
  if(libraryMounted()!==path.includes("library"))libraryMounted.set(!libraryMounted());
 }
 function restoreReferenceFocus(path:string[],restore?:()=>void){
  if(restore)requestAnimationFrame(()=>{if(alive&&trail()===path)restore();});
 }
 function finish(){
  const previous=trail(),path=previous.slice(0,-1),restore=referenceFocus.get(previous);
  referenceFocus.delete(previous);
  navigate(path);restoreReferenceFocus(path,restore);
  if(!selected()){
   if(issue()==="deferred")void snapshot();
   requestAnimationFrame(()=>origin?.focus());
  }
 }
 function back(){
  if(activeRequest())return;
  run(()=>routes.schedule(false,async()=>{
  if(selected()==="settings"||selected()==="editor")tabBack?.();else if(mounted.has(selected())){
   const route=selected(),surface=mounted.get(route)!;
   if(!await backWithin(surface)&&await leaveViews([surface])&&selected()===route)finish();
  }else finish();
  }));
 }
 const register=(callback:()=>void)=>tabBack=callback;
 const settings=(page="")=>{target.set(page);trail.set(visit(trail(),"settings"));};
 const extensions=()=>settings("extensions");
 async function visitRoute(route:string,root=false,handoff?:Handoff,rememberOrigin=false,pure=false,permitted:()=>boolean=()=>true){
  let shown:string[]|undefined;
  await routes.schedule(pure,async (latest,obsolete)=>{
   if(!alive||!permitted())throw Error("cancelled");
   const origin=trail(),previous=mounted.get(selected());
   if(handoff&&(!previous||!sameSurface(previous,handoff.source)))throw Error("cancelled");
   if(!handoff&&previous&&route!==selected()&&!canSwitchView(previous)&&!await leaveViews([previous]))throw Error("cancelled");
   if(root&&pure&&route!==selected()&&(!route||mounted.has(route))){
    await Promise.race([obsolete,new Promise<void>(resolve=>requestAnimationFrame(()=>resolve()))]);
   }
   if(!latest()||origin!==trail()||!permitted())return;
   if(route.includes("/")&&!mounted.has(route)){
    const entry=find(route);
    if(!entry)throw Error("not_found");
    const surface=await openSurface(entry);
    if(!latest()||!alive||origin!==trail()||!permitted()){await closeSurface(surface);return;}
    mounted.set(route,surface);
    visited.append(route);
   }
   const next=root?(route?[route]:[]):rememberOrigin&&origin.at(-1)!==route?[...origin,route]:visit(origin,route);
   const show=()=>{if(alive&&origin===trail()){navigate(next);return next;}};
   if(handoff)handoff.stage(show);else shown=show();
  });
  return shown;
 }
 const reach:Reach=async(target,handoff)=>{
  if(!hasView(target))throw Error("view_unavailable");
  await visitRoute(target.moduleKey+"/"+target.viewKey,false,handoff);
  return deliverTo(target);
 };
 function open(route:string,result?:SearchRoute,root=false){
  const ticket=++tabTicket;
  pressedTab.set(root?route:undefined);
  run((async()=>{
   try{if(result)await reach(result);else await visitRoute(route,root,undefined,false,true);}
   finally{if(alive&&ticket===tabTicket)pressedTab.set(undefined);}
  })());
 }
 const showComponents=()=>open("library");
 function edit(){
  if(protectedCards()){issue.set("blocked");return;}
  if(!home().state||issue()==="loadFailed"){void snapshot();return;}
  open("editor");
 }
 const notices=(highlight?:string,permitted?:()=>boolean)=>presentNotificationCenter({locale:p.locale,trigger:bell,compact:true,navigate:openNotice,highlight,permitted});
 async function openNotice({moduleKey,viewKey,detail,center,jobId}:NoticeRoute,permitted:()=>boolean=()=>true){
  const layer=activeRequest();
  const valid=()=>alive&&permitted()&&activeRequest()===layer;
  if(!valid()||layer&&layer.key!=="notification-center"||selected()==="editor")throw Error("cancelled");
  if(center)return notices(jobId,permitted);
  if(!moduleKey||!viewKey||!hasView({moduleKey,viewKey}))throw Error("view_unavailable");
  const path=await visitRoute(moduleKey+"/"+viewKey,false,undefined,false,false,valid);
  if(!path||path!==trail()||!valid())throw Error("cancelled");
  await deliverTo({moduleKey,viewKey,detail},undefined,()=>path===trail()&&valid());
  if(layer&&valid())await closeForm();
 }
 p.registerNotice(openNotice);
 if(p.seed.android)bindNotificationActivation({
  open:openNotice,context:()=>current().context,intent:()=>tabTicket,failed:error=>run(()=>{throw error;})
 });
 function refresh(){
  if(refreshing()||!onHome()||activeRequest()||keyboardFrame().height>0)return;
  const ticket=++round,started=Date.now();
  refreshing.set(true);distance.set(38);
  function end(){if(ticket===round){round++;distance.set(0);refreshing.set(false);}}
  release=setTimeout(end,3000);
  void (async()=>{
   await Promise.allSettled([snapshot(),reload(),refreshCards([...cards.values()].filter(card=>card.visible()&&!card.protected()).map(card=>card.refresh))]);
   if(ticket!==round)return;
   await Promise.allSettled([p.refreshNotices(),status()]);
   if(ticket!==round)return;
   clearTimeout(release);release=setTimeout(end,Math.max(0,480-(Date.now()-started)));
  })();
 }
 const pullBlocked=()=>offset()>1||!onHome()||refreshing()||!!activeRequest()||keyboardFrame().height>0;
 let blocked=false;
 const reset=()=>{blocked=true;if(!refreshing())distance.set(0);};
 const pan=PanResponder.create({
  onStartShouldSetPanResponderCapture:()=>{blocked=pullBlocked();return false;},
  onMoveShouldSetPanResponderCapture:(_,g)=>{
   if(Math.abs(g.dx)>8&&Math.abs(g.dx)>=g.dy||g.numberActiveTouches!==1||g.dy< -8)blocked=true;
   return eligiblePull(g.dx,g.dy,offset(),g.numberActiveTouches,blocked);
  },
  onPanResponderMove:(_,g)=>{if(g.numberActiveTouches!==1||blocked||pullBlocked())reset();else distance.set(pullDistance(g.dy));},
  onPanResponderTerminate:reset,onPanResponderRelease:()=>{if(!blocked&&!pullBlocked()&&distance()>=56)refresh();else reset();}
 });
 const unsubscribe=host.on("back",back);
 effect(()=>{
  if(p.refreshSequence>0&&onHome()&&!refreshing()&&!protectedCards())void snapshot();
 });
 async function updateBadge(automatic=false){
  if(!p.seed.android)return;
  const reply=await native<{result?:{phase:string}}>(automatic?"update.auto":"update.snapshot");
  if(alive)available.set(["available","ready"].includes(reply.result?.phase??""));
 }
 if(p.seed.android)void updateBadge(true).catch(()=>{});
 effect(()=>{
  const guarded=!!selected()||!!activeRequest();
  void host.call("navigation.guard",guarded).catch(()=>{});
 });
 effect(()=>{
  if(lifecycle()==="active"){
   void Promise.resolve().then(()=>{if(!alive)return;void snapshot();void status();void updateBadge().catch(()=>{});});
  }else reset();
 });
 cleanup(()=>{alive=false;routes.dispose();round++;clearTimeout(release);unsubscribe();for(const surface of mounted.values())void closeSurface(surface);});
 const hidden=(show:boolean)=>show?"flex" as const:"none" as const;
 const attention=()=>!!issue();
 function Edit(){
  return <View class="flex-row items-center" role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={t("mobileHome.edit")} onPress={edit} style={{alignSelf:"center",minHeight:48,paddingHorizontal:16,marginTop:16,borderRadius:24,borderWidth:1,borderColor:theme().border,backgroundColor:theme().surface,gap:6}}>
  <Icon name="reeflat-rename" size={16} color={theme()["text-secondary"]}/><Text style={{fontSize:13,color:attention()?theme().warning:theme()["text-secondary"]}}>{t("mobileHome."+(issue()||"edit"))}</Text></View>;
 }
 const pull=()=>distance()>0,focus=()=>keyboard()&&inputModality()==="keyboard"&&!pull();
 return <View class="flex-1" captureKeys={["Escape"]} onKeyDown={event=>{if(event.key==="Escape")back();}} style={{backgroundColor:theme().canvas,paddingTop:safe().top,paddingBottom:Math.max(safe().bottom,keyboardFrame().height)}}>
 <View style={{flex:1,display:hidden(!selected())}} {...pan.panHandlers}>
 <View class="absolute" style={{top:-safe().top,left:0,right:0,height:280+safe().top,backgroundImage:"linear-gradient(180deg, "+theme()["mobile-home-mist"]+", transparent)"}}/>
 <View role="status" class="absolute flex-row items-center justify-center" style={{left:0,width:windowSize().width,top:8,zIndex:2,height:36,gap:4,pointerEvents:"none",opacity:pull()?1:0}}>
 <View style={{width:16,height:16}}>
 <View class="absolute inset-0" style={{opacity:!refreshing()&&distance()<56?1:0}}><Icon name="reeflat-chevron-down" size={16} color={theme()["text-muted"]}/></View>
 <View class="absolute inset-0" style={{opacity:!refreshing()&&distance()>=56?1:0}}><Icon name="reeflat-chevron-up" size={16} color={theme().accent}/></View>
 <View class="absolute inset-0" style={{opacity:refreshing()?1:0}}><Icon name="reeflat-refresh" size={16} color={theme().accent}/></View>
 </View>
 <Text style={{fontSize:12,color:refreshing()||distance()>=56?theme().accent:theme()["text-muted"]}}>{pull()?t("mobileHome."+(refreshing()?"refreshing":distance()>=56?"release":"pull")):""}</Text></View>
 <Scroll smoothWheel class="flex-1" onLayout={event=>height.set(event.bounds.size.height)} onScroll={event=>offset.set(event.offset.y)}>
 <View style={{width:windowSize().width,paddingHorizontal:(windowSize().width-width())/2,paddingTop:8+(reduceMotion()?0:distance()),paddingBottom:20}}>
 <View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={t("mobileHome.refresh")} onFocus={()=>keyboard.set(true)} onBlur={()=>keyboard.set(false)} onPress={refresh} class="items-center justify-center" style={{position:"absolute",top:8,left:(windowSize().width-82)/2,height:48,width:82,zIndex:2,borderRadius:6,pointerEvents:focus()?"auto":"none",opacity:focus()?1:0}}>
 <Text style={{fontSize:13,color:theme().accent}}>{t("mobileHome.refresh")}</Text></View>
 <View class="flex-row items-center" style={{height:48,marginHorizontal:-8}}>
 <View><Tool icon="reeflat-settings" dot={available()} label={t("workbench.settings")+(available()?" · "+t("settings.updateBadge"):"")} press={()=>settings()}/><RecoveryBadge current={current} recovery={p.recovery}/></View>
 <View role="button" testID="home-search" focusable focusVisibleStyle={ring()} accessibilityLabel={t("workbench.mobileSearch")} onPress={()=>open("search")} class="justify-center" style={{flex:1,height:48,marginHorizontal:count()===5?8:4,opacity:focus()||reduceMotion()&&pull()?0:1,borderRadius:20}}>
 <View class="flex-row items-center" style={{height:40,paddingHorizontal:count()===5?12:8,gap:count()===5?8:4,borderRadius:20,backgroundColor:theme()["mobile-home-surface"],borderWidth:1,borderColor:theme()["border-soft"],boxShadow:theme()["mobile-home-shadow"]}}>
 <Icon name="reeflat-search" size={20} color={theme()["text-secondary"]}/><Text style={{flex:1,numberOfLines:1,textOverflow:"ellipsis",fontSize:14,color:theme()["text-secondary"]}}>{t("workbench.mobileSearch")}</Text></View></View>
 <Tool icon="reeflat-sync" label={t("settings.section.sync")+" · "+t(sync()?"settings.syncNeedsAttention":"sync.syncStatus")} dot={sync()} press={()=>settings("sync")}/>
 <Tool icon="reeflat-bell" label={t("workbench.notifications")} bind={node=>bell=node} dot={p.unread>0} press={()=>run(()=>notices())}/>
 </View>

 {attention()&&<Edit/>}
 <View class="flex-row flex-wrap" style={{marginTop:Math.max(12,Math.min(20,windowSize().height*.025)),marginBottom:Math.max(16,Math.min(24,windowSize().height*.03)),rowGap:16}}>
 {[...icons(),undefined].map(entry=>{
  const label=()=>entry?.view.title[p.locale]??t("workbench.more");
  let node:ViewRef;
  return <View ref={ref=>node=ref} role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={label()} onPress={()=>{origin=node;open(entry?.route??"library");}} class="items-center" style={{width:cellWidth(),gap:6}}>
  {entry?<PluginAppIcon row={entry.row} size={46}/>:<View class="items-center justify-center" style={{height:46,width:46,borderRadius:14,borderWidth:1,borderColor:theme()["border-soft"],backgroundColor:theme().surface,overflow:"hidden"}}><View class="absolute inset-0" style={{backgroundColor:theme()["text-muted"],opacity:Number(theme()["mobile-home-tint"])}}/><Icon name="reeflat-more" size={22} color={theme()["text-muted"]}/></View>}
  <Text style={{width:cellWidth(),textAlign:"center",fontSize:12,lineHeight:18,fontWeight:500,color:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{label()}</Text>
  </View>;
 })}
 </View>
 {!!primary().length&&<MobileBento layout={home().value} records={records()} locale={p.locale} active={onHome()} width={width()} height={height()} offset={offset()} reach={reach} components={showComponents} cards={cards}/>}
 {!attention()&&<Edit/>}
 </View></Scroll></View>
 {secondary()&&selected()!=="settings"&&selected()!=="editor"&&selected()!=="search"&&<Header surface={selected()==="welcome/main"} locale={p.locale} title={selected()==="library"?t("workbench.mobileComponents"):find(selected())?.view.title[p.locale]??""} back={back}/>}
 {libraryMounted()&&<View style={{flex:1,display:hidden(selected()==="library")}}><MobileLibrary records={records()} locale={p.locale} open={open} extensions={extensions}/></View>}
 <View style={{flex:1,display:hidden(!!selected()&&mounted.has(selected()))}}>{visited.render()}</View>
 {searchMounted()&&<View style={{flex:1,display:hidden(selected()==="search")}}><MobileSearch records={records()} favorites={home().value.icons} locale={p.locale} visible={selected()==="search"} back={back} open={open} extensions={extensions} reload={reload}/></View>}
 {selected()==="settings"&&<MobileSettings start={target()} back={finish} register={register} options={options}/>}
 {selected()==="editor"&&<MobileHomeEditor initial={home()} locale={p.locale} records={records()} back={finish} register={register} done={next=>{request++;home.set(next);issue.set("");finish();}}/>}
 {!secondary()&&!!tabs().length&&<View testID="mobile-tabs" class="flex-row" style={{minHeight:56,backgroundColor:theme()["mobile-nav-bg"],borderTopWidth:1,borderColor:theme()["border-soft"]}}>
 {[undefined,...tabs()].map(entry=>{
  const route=entry?.route??"",label=()=>entry?.view.title[p.locale]??t("workbench.mobileHome"),color=()=>theme()[selected()===route?"mobile-nav-active-text":"mobile-nav-text"];
  return <View role="tab" accessibilityState={{selected:selected()===route}} accessibilityLabel={label()} focusable focusVisibleStyle={ring()} onTouchStart={()=>pressedTab.set(route)} onTouchCancel={()=>pressedTab.set(undefined)} onTouchEnd={()=>pressedTab.set(undefined)}
   onPress={()=>open(route,undefined,true)} class="items-center justify-center" style={{flex:1,paddingBottom:3}}>
  <View class="items-center justify-center" style={{height:28,width:48,borderRadius:14,backgroundColor:pressedTab()===route?theme()["accent-soft"]:selected()===route?theme()["mobile-nav-active-bg"]:"transparent"}}><Icon name={entry?.view.iconKey??"reeflat-grid-3x3"} color={color()} size={22}/></View>
  <Text style={{fontSize:12,lineHeight:18,color:color()}}>{label()}</Text></View>;
 })}
 </View>}
 </View>;
}
