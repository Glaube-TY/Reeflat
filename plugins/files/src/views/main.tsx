import {View,Text,signal,computed,cleanup,effect,untracked,host,type ViewRef} from "nsh";
import {translate as message} from "../../../../apps/ui/language";
import {layerOpen} from "../../../../apps/ui/LayerHost";
import {Input} from "nsh/base";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {Icon,ring} from "../../../../apps/ui/ShellControls";
import {coldIndicator,resourceDisplay,type ResourceDisplay} from "../../../../apps/ui/shared-controls";
import {ResourceList,ResourceTool,resourceMenu,displayActions,sortResources,type ResourceCursor,type ResourceRow} from "../../../../apps/ui/ResourceControls";
import {resourceRead,resourceObject} from "../../../../sdk/plugin/resource-client";
import {translate} from "../../i18n/messages.mts";
import {createFilesClient,type FilesPage} from "../client";

export function loadedTree(branches:Map<string,FilesPage>,expanded:Set<string>,query:string){
 function visit(path:string,depth:number):ResourceRow[]{
  const rows:ResourceRow[]=[];
  for(const item of branches.get(path)?.items??[]){
   const folder=item.kind==="directory",open=expanded.has(item.id);
   const children=folder&&(query||open)?visit(item.id,depth+1):[];
   if(children.length||item.title.toLocaleLowerCase().includes(query))rows.push({...item,depth,expanded:folder?open||!!children.length:undefined},...children);
  }
  return rows;
 }
 return visit("",0);
}
export function FilesView(p:ViewProps){
 const invoke=(key:string,input:unknown)=>p.session.operation(key,input),client=createFilesClient(invoke);
 const t=(key:string)=>translate(p.locale==="zh","files."+key);
 const branches=signal(new Map<string,FilesPage>()),expanded=signal(new Set<string>()),parent=signal(""),query=signal(""),selected=signal("");
 const display=signal(resourceDisplay()),tree=signal(false),revision=signal(0),busy=signal(false),error=signal("");
 const width=signal(0),touch=signal(host.params.touch===true),wide=()=>width()>=540,control=()=>touch()?48:36;
 const page=computed(()=>branches().get(parent())),writable=()=>p.available&&!p.readOnly;
 const visible=computed(()=>{
  const term=query().toLocaleLowerCase();
  return tree()?loadedTree(branches(),expanded(),term):sortResources((page()?.items??[]).filter(item=>item.title.toLocaleLowerCase().includes(term)),display(),p.locale);
 });
 let filter:Pick<ViewRef,"focus">,rootFocused=false,root:ViewRef,cursor:ResourceCursor|undefined,prefs:{state:string;value:Record<string,unknown>}|undefined;
 let live=true,deferred=false,controller=new AbortController();
 const showList=computed(()=>!!page()?.bound&&(tree()||visible().length>0));
 const restore=(id:string)=>requestAnimationFrame(()=>requestAnimationFrame(()=>{if(current())cursor?.focus(id);}));
 const release=p.session.protect(async()=>!busy(),()=>!busy());
 cleanup(()=>{live=false;controller.abort();release();});
 const current=()=>live&&p.available&&!controller.signal.aborted;
 function clear(){
  branches.set(new Map());expanded.set(new Set());selected.set("");query.set("");parent.set("");revision.set(revision()+1);
 }
 function settingsValue(value:unknown){
  if(!resourceObject(value)||!resourceObject(value.value)||typeof value.state!=="string")throw Error();
  const mode=value.value.view;
  if(mode!==undefined&&mode!=="grid"&&mode!=="tree")throw Error();
  const presentation=resourceDisplay(value.value);
  prefs={state:value.state,value:value.value};display.set(presentation);tree.set(mode==="tree");
 }
 async function save(patch:Partial<ResourceDisplay>&{view?:string;parent?:string}){
  if(!prefs||!writable())return;
  const answer=await invoke("set-preferences",{state:prefs.state,value:{...prefs.value,view:tree()?"tree":"grid",parent:parent(),...patch}});
  if(current())settingsValue(answer);
 }
 async function work(task:()=>Promise<void>,message="theActionIsUnconfirmedCheckTheFolderBefore"){
  if(!current()||busy())return;
  busy.set(true);error.set("");
  try{await task();}
  catch(reason){if(current())error.set(t(resourceObject(reason)&&reason.code==="system_action_pending"?"reviewThePendingSystemActionBeforeContinuing":message));}
  finally{busy.set(false);if(deferred&&live&&p.available){deferred=false;reload();}}
 }
 const read=(path:string)=>client.all(path,controller.signal);
 async function refresh(){
  const snapshot=controller.signal;
  let path="";
  try{
   const settings=await resourceRead(invoke,"preferences",{},snapshot);
   if(!current()||snapshot.aborted)return;
   settingsValue(settings);path=typeof prefs?.value.parent==="string"?prefs.value.parent:"";
  }catch{if(!snapshot.aborted)error.set(t("cannotReadComponentSettings"));return;}
  try{
   const first=await read("");
   if(!current()||snapshot.aborted)return;
   if(first.state!==page()?.state||!first.bound)clear();
   const loaded=new Map([["",first]]);
   if(!first.bound)path="";
   for(const key of new Set([path,...branches().keys()])){
    if(!key||snapshot.aborted)continue;
    const branch=await read(key).catch(()=>null);
    if(snapshot.aborted)return;
    if(!branch){
     if(key===path){path="";error.set(t("cannotReadTheFolderExistingContentsAreKept"));}
     continue;
    }
    if(branch.state!==first.state||!branch.bound)throw Error();
    loaded.set(key,branch);
   }
   if(!current()||snapshot.aborted)return;
   parent.set(path);branches.set(loaded);revision.set(revision()+1);
   if(!visible().some(row=>row.id===selected()))selected.set("");
  }catch{if(!snapshot.aborted){clear();error.set(t("theActionIsUnconfirmedCheckTheFolderBefore"));}}
 }
 const cold=coldIndicator(()=>busy()&&!page());
 function reload(){if(busy())deferred=true;else void work(refresh);}
 effect(()=>{
  const available=p.available;void p.contentRevision;void p.active;void p.visible;
  untracked(()=>{
   if(!available){controller.abort();prefs=undefined;clear();return;}
   if(controller.signal.aborted)controller=new AbortController();
   if(p.active!==false&&p.visible!==false)reload();
  });
 });
 async function fetchBranch(path:string){
  const before=page(),signal=controller.signal;
  if(!before?.bound)return false;
  try{
   const next=await read(path);
   if(!current()||signal.aborted)return false;
   if(!next.bound||next.state!==before.state){clear();deferred=true;return false;}
   branches.set(new Map(branches()).set(path,next));return true;
  }catch{
   if(signal.aborted)return false;
   const check=await read(parent()).catch(()=>null);
   if(!current()||signal.aborted)return false;
   if(!check?.bound||check.state!==before.state){clear();error.set(t("theActionIsUnconfirmedCheckTheFolderBefore"));return false;}
   error.set(t("cannotReadTheFolderExistingContentsAreKept"));
   restore(selected());
   return false;
  }
 }
 const navigate=(path:string)=>work(async()=>{
  const cached=branches().get(path);
  if((!cached||cached.state!==page()?.state)&&!await fetchBranch(path))return;
  parent.set(path);selected.set("");query.set("");cursor?.reset();await save({parent:path});
 },"cannotSaveTheBrowsingPosition");
 const mode=(next:boolean)=>work(async()=>{
  if(writable())await save({view:next?"tree":"grid"});else tree.set(next);
  cursor?.reset();
 },"cannotSaveSettings");
 function activate(row:ResourceRow,toggle=false){
  if(row.kind!=="directory"){
   if(writable())void work(async()=>{await invoke("open",{id:row.id,state:page()?.state});});
  }else if(!tree())void navigate(row.id);
  else void work(async()=>{
   const update=new Set(expanded());
   if(row.expanded)update.delete(row.id);
   else if(branches().has(row.id)||await fetchBranch(row.id))update.add(row.id);
   if(current()){expanded.set(update);if(!toggle)restore(row.id);}
  });
 }
 function itemMenu(row:ResourceRow,node:ViewRef){
  if(!writable()){node.focus();return;}
  void work(async()=>{
   await invoke("system-menu",{id:row.id});
   if(current()){await refresh();restore(row.id);}
  });
 }
 function bind(operation:"choose"|"disconnect"){
  if(!writable())return;
  void work(async()=>{
   const result=await invoke(operation,{});
   if(!current()||operation==="choose"&&(!resourceObject(result)||result.cancelled!==false))return;
   clear();deferred=true;await save({parent:""});
  });
 }
 async function settings(node:ViewRef,point?:{x:number;y:number}){
  const box=await node.measure();if(!box||!current()||busy()||layerOpen("workbench-menu"))return;
  const blocked=busy()||!writable(),folder=page();
  resourceMenu(node,point??{x:box.pagePosition.x,y:box.pagePosition.y+(node===root?0:box.bounds.size.height+4)},[
   ...displayActions(display(),p.locale,blocked||!prefs,patch=>work(()=>save(patch),"cannotSaveSettings")),
   {label:t("chooseFolder"),icon:"reeflat-files",disabled:blocked,press:()=>bind("choose")},
   {label:t("hideShortcutsLnkUrl"),checked:folder?.hideWindowsShortcutFiles??false,disabled:blocked||!folder?.bound,press:()=>work(async()=>{
    if(!writable()||folder!==page())return;
    await invoke("options",{state:folder!.state,hideWindowsShortcutFiles:!folder!.hideWindowsShortcutFiles});clear();deferred=true;
   })},
   {label:t("disconnectFolder"),divider:true,disabled:blocked||!folder?.bound,press:()=>bind("disconnect")}
  ],p.locale,touch());
 }
 function action(label:string,press:()=>void,disabled=false){
  return <View role="button" accessibilityLabel={label} focusable disabled={disabled} onPress={press} focusVisibleStyle={ring()} class="justify-center" style={{height:touch()?44:36,opacity:disabled?.5:1}}>
   <Text style={{color:theme().accent,fontSize:12.133}}>{label}</Text>
  </View>;
 }
 return <View class="flex-1" accessibilityLabel={t("folderContents")} ref={node=>root=node} focusable focusVisibleStyle={ring()} style={{padding:6,gap:4,backgroundColor:theme().surface}}
  onTouchStartCapture={event=>{if(event.pointerType==="touch")touch.set(true);}}
  onFocus={()=>rootFocused=true} onBlur={()=>rootFocused=false} onContextMenu={event=>void settings(root,event.pagePosition)} captureKeys={["shift+f10"]} onKeyDown={event=>{if(rootFocused&&(event.key==="ContextMenu"||event.key==="F10"&&event.modifiers.shift))void settings(root);}}>
  <View onLayout={event=>width.set(event.bounds.size.width)} style={{flexDirection:wide()?"row":"column",gap:wide()?16:4,paddingHorizontal:4,paddingBottom:8,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
   <View class="flex-row items-center" style={{flex:wide()?1:undefined,gap:4,height:control()}}>
    <ResourceTool label={t("parentFolder")} icon="reeflat-parent-folder" touch={touch()} disabled={!parent()||busy()} press={()=>void navigate(parent().split("/").slice(0,-1).join("/"))}/>
    <View class="flex-row flex-1 items-center" style={{gap:4,overflow:"hidden"}}>
     {[page()?.displayName??t("folder"),...parent().split("/").filter(Boolean)].map((part,index,parts)=>
      (width()>320||index===parts.length-1)&&<View role="button" focusable accessibilityLabel={part} focusVisibleStyle={ring()} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}} onPress={()=>void navigate(parts.slice(1,index+1).join("/"))}
       class="justify-center" style={{flexShrink:1,height:control(),minWidth:touch()?48:0,paddingHorizontal:6}}>
       <Text style={{numberOfLines:1,fontSize:14,color:index===parts.length-1?theme().text:theme()["text-muted"]}}>{(index?"/ ":"")+part}</Text>
      </View>)}
    </View>
    <ResourceTool label={t("refresh")} icon="reeflat-refresh" touch={touch()} disabled={busy()} press={reload}/>
    <ResourceTool label={t("folderSettings")} icon="reeflat-settings" touch={touch()} press={node=>void settings(node)}/>
   </View>
   <View class="flex-row items-center" style={{flex:wide()?1:undefined,gap:4,height:control()}}>
    <View class="flex-row flex-1 items-center" style={{gap:6,height:control(),paddingHorizontal:10,borderWidth:1,borderRadius:6,borderColor:"transparent",backgroundColor:theme()["surface-soft"]}}
     focusWithinStyle={{borderColor:theme()["input-focus-border"],backgroundColor:theme()["input-bg"]}}>
     <Icon name="reeflat-search" size={15} color={theme()["text-muted"]}/>
     <Input ref={node=>filter=node} accessibilityLabel={t("filterFiles")} placeholder={t(tree()?"filterLoadedFolders":"filterCurrentFolder")} value={query()} onChange={event=>{query.set(event.value);cursor?.reset();}}
      style={{flex:1,height:control()-2,fontSize:14,color:theme().text,placeholderColor:theme()["text-secondary"]}}/>
     {!!query()&&<View role="button" accessibilityLabel={message(p.locale,"search.clear")} focusable focusVisibleStyle={ring()} class="items-center justify-center"
      style={{width:touch()?48:20,height:control(),marginRight:touch()?-10:0}} onPress={()=>{query.set("");cursor?.reset();filter.focus();}}>
      <Icon name="reeflat-close" size={14} color={theme().accent}/>
     </View>}
    </View>
    <ResourceTool label={t("iconView")} icon="reeflat-grid-3x3" touch={touch()} selected={!tree()} press={()=>void mode(false)}/>
    <ResourceTool label={t("folderTree")} icon="reeflat-note-tree" touch={touch()} selected={tree()} press={()=>void mode(true)}/>
   </View>
  </View>
  {error()&&<View class="flex-row items-center" style={{gap:4}}><Text role="alert" style={{fontSize:12.133,color:theme()["text-secondary"],flexShrink:1}}>{error()}</Text>{action(t("checkFolder"),reload)}</View>}
  {showList()?<ResourceList items={visible()} selected={selected()} select={selected.set} busy={busy()} touch={touch()} scope={String(revision())} label={t(tree()?"folderTree2":"folderEntries")}
   tree={tree()} display={display()} bind={value=>cursor=value} menu={itemMenu} activate={activate} expandLabel={open=>t(open?"collapse":"expand")} icon={(id,pixelSize)=>resourceRead(invoke,"icon",{id,pixelSize},controller.signal)}/>:
   <View class="items-center justify-center" style={{minHeight:56}}>
    {p.available&&page()&&!page()!.bound?action(t("chooseFolder2"),()=>bind("choose"),busy()||p.readOnly):
     <Text style={{fontSize:12.133,color:theme()["text-secondary"]}}>{!p.available?t("unavailable"):cold()?t("loading"):busy()?"":page()?t("noFilesFound"):""}</Text>}
   </View>}
 </View>;
}
