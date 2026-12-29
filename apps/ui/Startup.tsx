import {View,Text,Scroll,cleanup,host,signal,windowSize,type ViewRef} from "nsh";
import {Tooltip} from "nsh/base";
import {appearanceTokens as theme,type AppearanceSeed} from "./native-appearance";
import {Button,Icon,confirmAction,contextMenu,ring,run,shellTitlebar,type SymbolName} from "./ShellControls";
import {presentLayer,layers,focusRing} from "./LayerHost";
import {translate} from "./language";
import type {Locale} from "./workbench";
export type HostSeed=AppearanceSeed&{safeMode?:boolean;picker?:string[];spaceName?:string;origin?:string;port?:string;spacePath?:string;desktop?:boolean;browser?:boolean;coarse?:boolean;mobile?:boolean;android?:boolean};
export const titlebarHeight=34;
const controlSlot={width:46,height:titlebarHeight-1};
export function Titlebar(props:{name:string;locale:Locale;assistant?:()=>unknown;assistantBadge?:number;assistantBind?:(node:ViewRef)=>void;onDeactivate?:()=>void;fullscreen:(value:boolean)=>void}){
 const zh=()=>props.locale==="zh",max=signal(false),focused=signal(true),hoverClose=signal(false),fullscreen=signal(false);
 const color=()=>theme()[focused()?"titlebar-text":"titlebar-inactive-text"];
 let last=0,drag:{x:number;y:number}|undefined,live=true;
 const control=async(action:string)=>{
  const reply=JSON.parse(await host.call<string>("window.control",action));
  if(!live)return;
  if(!reply.focused){cancelDrag();props.onDeactivate?.();}
  max.set(reply.maximized);focused.set(reply.focused);fullscreen.set(reply.fullscreen);
  shellTitlebar.set(reply.fullscreen?0:titlebarHeight);props.fullscreen(reply.fullscreen);
 };
 function cancelDrag(){drag=undefined;last=0;}
 const poll=setInterval(()=>void control("state").catch(cancelDrag),400);
 cleanup(()=>{cancelDrag();live=false;clearInterval(poll);});
 function key(label:string,icon:SymbolName,action:string){
  const close=action==="close";
  return <View ref={node=>{if(action==="assistant")props.assistantBind?.(node);}} role="button" testID={"titlebar-"+action} focusable accessibilityLabel={label} class="items-center justify-center" style={controlSlot} focusVisibleStyle={ring()}
   hoverStyle={{backgroundColor:theme()[close?"titlebar-close-bg":"titlebar-hover-bg"]}} activeStyle={{backgroundColor:theme()["titlebar-active-bg"]}}
   onMouseEnter={()=>{if(close)hoverClose.set(true);}} onMouseLeave={()=>{if(close)hoverClose.set(false);}}
   onPress={()=>run(()=>action==="assistant"?props.assistant?.():control(action))}>
   <Icon name={icon} color={close&&hoverClose()?theme()["titlebar-close-text"]:color()} size={14}/>
    {action==="assistant"&&!!props.assistantBadge&&<Text class="absolute" style={{right:4,top:2,fontSize:10,color:theme().danger,pointerEvents:"none"}}>{Math.min(99,props.assistantBadge)}</Text>}
  </View>;
 }
 return <View class="flex-row items-center" style={{display:fullscreen()?"none":"flex",height:titlebarHeight,flexShrink:0,backgroundColor:theme()["titlebar-bg"],borderBottomWidth:1,borderColor:theme()["titlebar-border"]}}>
  <View class="flex-1 flex-row items-center" style={{paddingLeft:12,gap:8,height:controlSlot.height}}
   onBlur={cancelDrag} onTouchStart={event=>{props.onDeactivate?.();drag={x:event.pageX,y:event.pageY};}}
   onTouchMove={event=>{if(drag&&Math.hypot(event.pageX-drag.x,event.pageY-drag.y)>4){drag=undefined;last=0;run(()=>control("drag"));}}}
   onTouchCancel={cancelDrag}
   onTouchEnd={()=>{if(drag){const stamp=Date.now();if(stamp-last<450){run(()=>control("toggle-maximize"));last=0;}else last=stamp;drag=undefined;}}}>
   <Icon name="reeflat-logo" size={18} builtin color={color()}/><Text class="flex-1" style={{numberOfLines:1,textOverflow:"ellipsis",fontSize:parseFloat(theme()["titlebar-font-size"]),color:color()}}>{props.name}</Text>
  </View>
  {props.assistant&&<View style={{marginRight:8}}>{key(zh()?"AI 助理":"AI assistant","reeflat-assistant","assistant")}</View>}
  {key(zh()?"最小化":"Minimize","reeflat-minus","minimize")}
  {key(max()?(zh()?"还原":"Restore"):(zh()?"最大化":"Maximize"),max()?"reeflat-window-restore":"reeflat-window-maximize","toggle-maximize")}
  {key(zh()?"关闭窗口":"Close","reeflat-close","close")}
 </View>;
}
export function serviceRecovery(locale:Locale,retry:()=>Promise<void>,desktop:boolean){
 if(layers.top())return;
 const t=(key:string)=>translate(locale,"workbench."+key);
 const focus=focusRing();
 presentLayer({key:"service-recovery",kind:"modal",placement:"center",titlebar:desktop?shellTitlebar():0,focusables:focus.items,focusedIndex:focus.index,
  content:()=><View role="dialog" style={{width:Math.min(windowSize().width*.92,392),padding:18,gap:8,borderRadius:12,borderWidth:1,borderColor:theme().border,backgroundColor:theme()["dialog-bg"]}}>
   <Text role="alert" style={{fontSize:14,lineHeight:21,color:theme().text}}>{t("unableToLoadTheInterfacePleaseRetry")}</Text>
   <Button bind={node=>focus.register("retry",node)} focus={()=>focus.focus("retry")} label={t("retry")} press={async()=>{if(await layers.dismiss("programmatic"))await retry();}}/>
   <Button bind={node=>focus.register("cancel",node)} focus={()=>focus.focus("cancel")} variant="text" label={t("cancel")} press={()=>layers.dismiss("programmatic")}/>
  </View>});
}
export function spaceFailure(reason:unknown,locale:Locale){
 const code=reason instanceof Error?reason.message:reason,zh=locale==="zh";
 switch(code){
  case "cancelled":return "";
  case "permission_denied":return zh?"没有此文件夹的读写权限。":"You need read and write access to this folder.";
  case "directory_unavailable":return zh?"找不到此文件夹，请检查路径或设备连接。":"Folder unavailable. Check the path or drive connection.";
  case "non_empty_directory":return zh?"此文件夹非空，请选择空文件夹或已有的数据空间。":"Choose an empty folder or an existing data space.";
  default:return zh?"无法打开此文件夹，请重试或选择其他文件夹。":"Could not open this folder. Try again or choose another folder.";
 }
}
const pathParts=(path:string)=>path.split(/[\\/]/).filter(Boolean);
export function recentPath(path:string,paths:string[]){
 const parts=pathParts(path);
 const others=paths.filter(other=>other!==path).map(pathParts);
 let count=2;
 while(count<parts.length&&others.some(other=>other.slice(-count).join("/")===parts.slice(-count).join("/")))count++;
 const separator=path.includes("\\")?"\\":"/";
 return count>=parts.length?path:["…",...parts.slice(-count)].join(separator);
}
export function DataSpacePicker(props:{seed:HostSeed;locale:Locale;language:(value:Locale)=>Promise<void>}){
 const notice=signal(""),recent=signal(props.seed.picker??[]),busy=signal(false);
 const zh=()=>props.locale==="zh",t=(key:string)=>translate(props.locale,"workbench."+key);
 const narrow=()=>windowSize().width<=720;
 let languageButton:ViewRef;
 async function languages(){
  const anchor=await languageButton.measure();
  if(!anchor)return;
  const {pagePosition:{x,y},bounds:{size}}=anchor;
  contextMenu("button",{x:x+size.width-180,y:y+size.height+4},[
   {label:"简体中文",press:()=>props.language("zh")},
   {label:"English",press:()=>props.language("en")},
  ],[],props.locale,languageButton);
 }
 const choose=async(action:string)=>{
  if(busy())return;
  busy.set(true);
  try{
   notice.set("");
   await host.call("window.space",action,{timeout:0});
   if(action.startsWith("forget:"))recent.set(recent().filter(path=>path!==action.slice(7)));
  }catch(reason){
   notice.set(action.startsWith("forget:")?(zh()?"无法移除记录":"Could not remove the entry"):spaceFailure(reason,props.locale));
  }finally{busy.set(false);}
 };
 function RecentSpace(row:{path:string}){
  const hovered=signal(false),focused=signal(false);
  const title=pathParts(row.path).pop()??row.path;
  const removeLabel=()=>zh()?"从最近列表移除":"Remove from recents";
  const tooltip=(text:string)=><Tooltip style={{padding:8,borderRadius:parseFloat(theme().radius),backgroundColor:theme()["menu-bg"],maxWidth:windowSize().width*.8}}><Text style={{fontSize:13,color:theme().text}}>{text}</Text></Tooltip>;
  let entry:ViewRef;
  function remove(){
   const message=zh()?"从最近列表移除该记录？文件夹和内容会保留。":"Remove this entry from recents? Your folder and files will be kept.";
   confirmAction(props.locale,message+"\n"+row.path,t("removeFromListOnly"),()=>choose("forget:"+row.path),entry);
  }
  return <View class="flex-row items-center" onMouseEnter={()=>hovered.set(true)} onMouseLeave={()=>hovered.set(false)} style={{gap:4}}>
   <View role="button" class="flex-1 flex-row items-center" focusable ref={node=>entry=node} focusVisibleStyle={ring()} accessibilityLabel={row.path} tooltip={tooltip(row.path)}
    style={{gap:12,paddingHorizontal:12,paddingVertical:10,borderRadius:parseFloat(theme().radius),borderCurve:"continuous"}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}} activeStyle={{backgroundColor:theme()["surface-selected"]}}
    onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)} onPress={()=>run(()=>choose(row.path))}>
    <Icon name="reeflat-folder-open" color={theme().accent} size={20}/>
    <View class="flex-1" style={{gap:2}}>
     <Text style={{numberOfLines:1,textOverflow:"ellipsis",fontSize:14,lineHeight:20,fontWeight:600,color:theme().text}}>{title}</Text>
     <Text style={{fontSize:12,lineHeight:18,color:theme()["text-muted"]}}>{focused()?row.path:recentPath(row.path,recent())}</Text>
    </View>
   </View>
   <View tooltip={tooltip(removeLabel())} style={{opacity:hovered()||focused()?1:0,pointerEvents:hovered()||focused()?"auto":"none"}} focusWithinStyle={{opacity:1}}>
    <Button label={removeLabel()+" "+title} variant="icon" color={theme()["text-muted"]} size={14} icon="reeflat-close" press={remove}/>
   </View>
  </View>;
 }
 return <View class="flex-1" style={{backgroundColor:theme().canvas}}>
  <Titlebar name={props.seed.spaceName||"Reeflat"} locale={props.locale} fullscreen={()=>{}}/>
  <Scroll class="flex-1">
   <View style={{width:Math.min(1024,windowSize().width),alignSelf:"center",paddingVertical:24,paddingHorizontal:narrow()?20:40}}>
    <View class="flex-row items-center justify-end" style={{height:36}}>
     <Button width={104} variant="text" bind={node=>languageButton=node} trailingIcon="reeflat-chevron-down" size={12} label={zh()?"简体中文":"English"} press={languages}/>
    </View>
    <View style={{flexDirection:narrow()?"column":"row",marginTop:narrow()?24:Math.min(112,windowSize().height*.12),gap:narrow()?32:48}}>
     <View style={{flex:narrow()?undefined:1,alignItems:"flex-start",gap:16}}>
      <Text style={{fontSize:parseFloat(theme()["type-size-display"]),fontWeight:600,lineHeight:37,color:theme().text}}>{t("openYourWorkspace")}</Text>
      <Text style={{fontSize:14,lineHeight:20,color:theme()["text-secondary"]}}>{t("chooseALocalFolderForYourNotesPlugin")}</Text>
      {!!notice()&&<Text role="alert" style={{fontSize:14,lineHeight:21,color:theme().danger}}>{notice()}</Text>}
      <View style={{flexDirection:"row",flexWrap:"wrap",gap:10,marginTop:4}}>
       <Button label={t("createWorkspace")} height={44} width={zh()?136:undefined} variant={recent().length?undefined:"primary"} busy={busy()} press={()=>choose("create")}/>
       <Button label={t("openExistingWorkspace")} height={44} width={zh()?136:undefined} busy={busy()} press={()=>choose("open")}/>
      </View>
     </View>
     <View style={{flex:narrow()?undefined:1,gap:12}}>
      <Text style={{fontSize:parseFloat(theme()["type-size-heading"]),lineHeight:24,fontWeight:600,color:theme().text}}>{t("recentWorkspaces")}</Text>
      {!recent().length&&<Text style={{fontSize:14,color:theme()["text-muted"]}}>{t("yourOpenedWorkspacesWillAppearHere")}</Text>}
      {!!recent().length&&<View style={{padding:8,borderRadius:parseFloat(theme()["card-radius"]),borderCurve:"continuous",backgroundColor:theme().surface,boxShadow:theme()["card-shadow"]}}>
       {recent().map(path=><RecentSpace path={path}/>)}
      </View>}
     </View>
    </View>
   </View>
  </Scroll>
 </View>;
}
