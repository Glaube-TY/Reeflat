import {View,Text,signal,computed,effect,cleanup,host,untracked,type ViewRef} from "nsh";
import {layerOpen} from "../../../../apps/ui/LayerHost";
import type {Point} from "../../../../apps/ui/layers";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {ring,type Item} from "../../../../apps/ui/ShellControls";
import {revalidation,resourceDisplay,type ResourceDisplay} from "../../../../apps/ui/shared-controls";
import {ResourceList,resourceMenu,displayActions,resourceWindow,type ResourceCursor,type ResourceRow} from "../../../../apps/ui/ResourceControls";
import {translate as message} from "../../../../apps/ui/language";
import {pickLauncherIcon,storeLauncherIcon} from "../../../../apps/ui/view-resources";
import {resourceRead,resourceObject} from "../../../../sdk/plugin/resource-client";
import {translate} from "../../i18n/messages.mts";
import {createLauncherClient,type LauncherSource,type LauncherPage,type LauncherRow} from "../client";

export function launcherSource(saved:unknown,capabilities:string[]):LauncherSource{
 if(saved==="desktop")return capabilities.includes("system.desktop.list")||capabilities.includes("system.desktop.read")?"desktop":"custom";
 if(saved==="folder")return capabilities.includes("system.resources.read")?"folder":"custom";
 if(saved==="custom")return saved;
 throw Error("invalid_launcher_source");
}
export function LauncherView(p:ViewProps){
 const invoke=(key:string,input:unknown={})=>p.session.operation(key,input),client=createLauncherClient(invoke);
 const t=(key:string)=>translate(p.locale==="zh","launcher."+key);
 const pages=resourceWindow<LauncherRow,LauncherPage>(24),scanned=signal(0);
 const icons=signal(new Map<string,number>());
 const page=pages.page,source=signal<LauncherSource>("desktop"),selected=signal(""),display=signal(resourceDisplay());
 const busy=signal(false),reading=signal(false),error=signal(""),revision=signal(0),browser=signal(false),touch=signal(host.params.touch===true);
 const rows=computed(()=>page()?.source===source()?pages.rows().map(row=>({...row,iconEpoch:icons().get(row.id)})):[]);
 function cancel(){pages.cancel();scanned.set(0);reading.set(false);controller.abort();}
 let root:ViewRef,rootFocused=false,cursor:ResourceCursor|undefined,prefs:{value:Record<string,unknown>;state:string}|undefined;
 let capabilities:string[]=[],controller=new AbortController(),live=true,deferred=false;
 const writable=()=>live&&p.available&&!p.readOnly;
 const release=p.session.protect(async()=>!busy(),()=>!busy());
 cleanup(()=>{live=false;cancel();release();});
 function settings(value:unknown){
  if(!resourceObject(value)||typeof value.state!=="string"||!resourceObject(value.value))throw Error();
  const mode=launcherSource(value.value.source??"desktop",capabilities),presentation=resourceDisplay(value.value);
  prefs={state:value.state,value:value.value};
  if(mode!==source()){selected.set("");cursor?.reset();source.set(mode);}
  display.set(presentation);
 }
 const refresh=revalidation();
 function reload(){return refresh(source(),readShortcuts);}
 async function readShortcuts(){
  if(!live||!p.available)return;
  if(busy()){deferred=true;return;}
  cancel();controller=new AbortController();
  const snapshot=controller.signal;
  reading.set(true);
  let listing=false;
  try{
   const [preferences,env]=await Promise.all(["preferences","environment"].map(key=>resourceRead(invoke,key,{},snapshot)));
   if(snapshot.aborted)return;
   if(!resourceObject(env)||!Array.isArray(env.capabilities)||!env.capabilities.every(item=>typeof item==="string"))throw Error();
   capabilities=env.capabilities;browser.set(typeof env.frontend==="string"&&env.frontend.startsWith("browser-"));
   settings(preferences);listing=true;
   const {sort,descending}=display();
   const read=client(source(),{sort,descending},scanned.set);
   if(page()?.source===source())await pages.refresh(read);else await pages.start(read);
   if(snapshot.aborted)return;
   if(pages.error())throw pages.error();
   if(!rows().some(row=>row.id===selected()))selected.set("");
  }catch{if(!snapshot.aborted)error.set(t(listing?"cannotReadShortcutsExistingSettingsAreKept":"cannotReadComponentSettings"));}
  finally{if(!snapshot.aborted)reading.set(false);}
 }
 effect(()=>{
  void p.contentRevision;
  if(!p.available){cancel();prefs=undefined;pages.reset();selected.set("");}
  else if(p.active!==false&&p.visible!==false)untracked(()=>void reload());
  else cancel();
 });
 async function work(task:()=>Promise<void>,failure="actionUnconfirmedCheckTheCurrentList"){
  if(busy()||!writable())return;
  if(reading()){cancel();deferred=true;}
  busy.set(true);error.set("");
  try{await task();}
  catch(reason){if(live)error.set(t(resourceObject(reason)&&reason.code==="system_action_pending"?"reviewThePendingSystemActionBeforeContinuing":failure));}
  finally{
   busy.set(false);
   if(deferred){deferred=false;await reload();}
  }
 }
 async function save(patch:Partial<ResourceDisplay>&{source?:LauncherSource}){
  if(!prefs||!writable())return;
  const answer=await invoke("set-preferences",{state:prefs.state,value:{...prefs.value,source:source(),...patch}});
  if(!live)return;
  settings(answer);cursor?.reset();
  if(patch.source||patch.sort||patch.descending!==undefined)deferred=true;
 }
 function choose(operation:string,mode:LauncherSource){
  return work(async()=>{
   const result=await invoke(operation);
   if(!resourceObject(result)||result.cancelled!==false)return;
   if(mode!==source())await save({source:mode});else deferred=true;
  });
 }
 function dialog(operation:string,id?:string){
  return work(async()=>{
   const answer=await invoke(operation,id?{id}:{});
   if(!resourceObject(answer)||typeof answer.requestId!=="string")throw Error();
   p.session.afterDialog(answer.requestId,confirmed=>{
    if(!live)return;
    if(confirmed&&operation==="new-link"&&source()!=="custom")void work(()=>save({source:"custom"}));
    requestAnimationFrame(()=>{
     if(!live)return;
     if(id&&(!confirmed||operation!=="delete-shortcut"))cursor?.focus(id);else root.focus();
    });
   });
  });
 }
 function action(row:ResourceRow,key="launch"){
  return work(async()=>{
   await invoke(key,{id:row.id,source:source()});
   if(key==="system-menu")deferred=true;
  });
 }
 function changeIcon(id:string,clear:boolean){
  return work(async()=>{
   const head=await p.session.operation<{revision:number;deleted:boolean}|null>("icon-file",{id});
   if(clear){
    if(!head||head.deleted)return;
    await invoke("clear-icon",{id,expectedRevision:head.revision});
   }else{
    const icon=await pickLauncherIcon();if(!icon||!writable())return;
    await storeLauncherIcon(p.session,id,icon,head?.revision??0);
   }
   icons.set(new Map(icons()).set(id,(icons().get(id)??0)+1));
  },clear?"cannotRestoreTheIconTheCurrentIconIs":"iconSaveUnconfirmedThePreviousIconIsKept");
 }
 function shortcuts(row:ResourceRow):Item[]{
  const items:Item[]=[{label:t("open"),icon:"reeflat-external-link",press:()=>action(row)}];
  if(row.kind==="local")items.push({label:t("systemContextMenu"),icon:"reeflat-device",press:()=>action(row,"system-menu")});
  items.push({label:t("editShortcut"),icon:"reeflat-rename",press:()=>dialog("edit-shortcut",row.id)},
   {label:t("chooseImageIcon"),icon:"reeflat-image",press:()=>changeIcon(row.id,false)},
   {label:t("useDefaultIcon"),icon:"reeflat-refresh",press:()=>changeIcon(row.id,true)},
   {label:t("removeShortcut"),icon:"reeflat-delete",divider:true,press:()=>dialog("delete-shortcut",row.id)});
  return items.map(item=>({...item,disabled:!writable()}));
 }
 function actions(chosen?:ResourceRow):Item[]{
  const disabled=!writable()||!prefs;
  const items=displayActions(display(),p.locale,disabled,patch=>work(()=>save(patch)));
  if(chosen)items.push({label:t("shortcutSettings"),icon:"reeflat-settings",divider:true,children:shortcuts(chosen)});
  const programs=capabilities.includes("system.programs.select");
  if(programs)items.push({label:t("addPrograms"),icon:"reeflat-launcher",divider:true,disabled,press:()=>choose("add-programs","custom")});
  items.push({label:t("addWebsite"),icon:"reeflat-link",divider:!programs,disabled,press:()=>dialog("new-link")});
  if(capabilities.includes("system.resources.select"))items.push({label:t("chooseShortcutFolder"),icon:"reeflat-files",disabled,press:()=>choose("choose-folder","folder")});
  const sources:Item[]=[];
  function option(mode:LauncherSource,label:string){
   if(launcherSource(mode,capabilities)===mode)sources.push({label:t(label),checked:source()===mode,disabled,press:()=>work(()=>save({source:mode}))});
  }
  option("desktop","desktopIcons");option("folder","folderShortcuts");
  if(sources.length){
   option("custom","myAppsAndWebsites");
   items.push({label:t("shortcutSource"),icon:"reeflat-device",divider:true,children:sources});
  }
  items.push({label:t("refresh"),icon:"reeflat-refresh",divider:!sources.length,disabled:reading(),press:()=>{error.set("");revision.set(revision()+1);void reload();}});
  return items;
 }
 async function menu(node:ViewRef,point?:Point,row?:ResourceRow){
  if(busy()||!live||layerOpen("workbench-menu"))return;
  if(row&&(source()!=="custom"||row.kind==="local")&&writable())return action(row,"system-menu");
  const position=point??(await node.measure())?.pagePosition;
  if(!position||!live||layerOpen("workbench-menu"))return;
  const custom=source()==="custom",chosen=custom?rows().find(item=>item.id===selected()):undefined;
  const items=row&&custom&&row.kind!=="local"?[...shortcuts(row),...actions()]:actions(chosen);
  resourceMenu(node,position,items,p.locale,touch());
 }
 return <View class="flex-1" ref={node=>root=node} focusable focusVisibleStyle={ring()} accessibilityLabel={t("quickLaunch")} style={{padding:6,gap:4,backgroundColor:theme().surface}}
  onTouchStartCapture={event=>{if(event.pointerType==="touch")touch.set(true);}}
  onFocus={()=>rootFocused=true} onBlur={()=>rootFocused=false}
  onLongPress={event=>{if(touch())void menu(root,event.pagePosition);}} onContextMenu={event=>void menu(root,event.pagePosition)}
  captureKeys={["shift+f10"]} onKeyDown={event=>{if(rootFocused&&(event.key==="ContextMenu"||event.key==="F10"&&event.modifiers.shift))void menu(root);}}>
  {scanned()>0&&<View class="flex-row items-center" style={{gap:8}}><Text style={{color:theme()["text-secondary"]}}>{t("loadingShortcuts")+" "+scanned()}</Text><View role="button" focusable focusVisibleStyle={ring()} class="justify-center" style={{minHeight:touch()?48:36}} onPress={cancel}><Text style={{color:theme().accent}}>{message(p.locale,"sdk.cancel")}</Text></View></View>}
  {(error()||!!pages.error())&&<Text role="alert" style={{padding:8,fontSize:14,color:theme().danger}}>{error()||t("cannotReadShortcutsExistingSettingsAreKept")}</Text>}
  <ResourceList items={rows()} viewport={pages.viewport} tree={false} fitWidth={!pages.more()&&!pages.back()} browser={browser()} touch={touch()} label={t("shortcutIcons")} selected={selected()} display={display()} busy={busy()}
   scope={JSON.stringify([source(),page()?.state,revision()])}
   select={id=>selected.set(id)} bind={value=>cursor=value} expandLabel={()=>""} activate={row=>void action(row)}
   menu={(row,node,point)=>void menu(node,point,row)} icon={(id,pixelSize)=>resourceRead(invoke,"icon",{source:source(),id,pixelSize},controller.signal)}/>
 </View>;
}
