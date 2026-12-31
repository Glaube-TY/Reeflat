import type {JSX} from "nsh/jsx-runtime";
import {View,Text,Scroll,signal,effect,cleanup,fontScale,type ViewRef} from "nsh";
import {PluginAppIcon} from "./PluginAppIcon";
import {DocumentIcon} from "./DocumentIcon";
import {documentPreview,type PreviewProtection} from "./DocumentPreview";
import {OperationError} from "../../packages/contracts/src/index";
import {summaryPage} from "./view-host";
import type {ViewProps} from "./PluginView";
import {Button,Commands,CommandButton,Icon,ring,run,type Item} from "./ShellControls";
import {summaryList,type SummaryItem,type SummaryPage} from "./shared-controls";
import {summaryMetrics} from "./mobile-home";
import {appearanceTokens as theme} from "./native-appearance";
import {translate,type Language} from "./language";

export function SummaryList(p:{host:ViewProps;title:string;locale:Language;empty:string;visible:boolean;scope:string;version:string;mobile:boolean;icon:string;
 load:(abort:AbortSignal)=>Promise<SummaryPage>;onOpen:(id:string)=>Promise<void>;openPrimary?:()=>Promise<void>;
 menu?:()=>Item[];renderPreview?:(row:SummaryItem,protect:PreviewProtection)=>JSX.Element;controls?:()=>JSX.Element}){
 const state=signal(0),hover=p.renderPreview?documentPreview(p.host.session,p.renderPreview):undefined;
 const dismiss=()=>hover?.dismiss()??true;
 let identity="",revision=0,controller:AbortController|undefined;
 const list=summaryList(()=>state.set(++revision),error=>error instanceof OperationError&&error.code==="conflict");
 const page=()=>{state();return list.state();};
 let observed="";
 async function reload(force=true){
  const {sessionId,generation,workspaceId,viewKey}=p.host.surface();
  const scope=JSON.stringify([sessionId,generation,workspaceId,viewKey,p.locale,p.scope]);
  const next=JSON.stringify([scope,p.version,p.host.available]);
  if(!p.visible&&p.host.available)return false;
  if(!force&&observed===next&&list.state().phase!=="failed")return true;
  observed=next;
  if(!p.host.available||scope!==identity){controller?.abort();identity=scope;}
  await list.refresh(scope,p.host.available,()=>{
   controller=new AbortController();
   const signal=controller.signal;
   return summaryPage(p.host.surface(),JSON.stringify([p.locale,p.scope,p.version]),force,()=>p.load(signal));
  });
  return !controller?.signal.aborted&&list.state().phase==="ready";
 }
 effect(()=>{void reload(false);});
 cleanup(p.host.session.summary(reload));
 cleanup(()=>{controller?.abort();list.dispose();});
 const stacked=()=>p.host.bentoSize==="S"||p.mobile&&fontScale()>1.25;
 function rowButton(row:SummaryItem){
  let node:ViewRef;
  const trigger=<View role="button" ref={value=>node=value} focusable focusVisibleStyle={ring()} accessibilityLabel={row.title}
    captureKeys={!hover||p.mobile?[]:["alt+ArrowDown"]} onKeyDown={event=>{if(hover&&!p.mobile&&!event.isComposing&&event.modifiers.alt&&event.key==="ArrowDown")void hover.inspect(row,node);}}
    onPress={()=>run(async()=>{if(await dismiss())await p.onOpen(row.id);})} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}
    class="flex-row items-center" style={{minHeight:p.mobile?summaryMetrics(fontScale()).row:32,gap:8,paddingHorizontal:p.mobile?16:8}}>
    {row.icon!==undefined&&<DocumentIcon value={row.icon}/>}
    <View class={stacked()?"flex-1":"flex-1 flex-row items-center"} style={{gap:stacked()?0:8}}>
    <Text style={{flexShrink:1,flexGrow:1,color:theme().text,fontSize:14,numberOfLines:1,textOverflow:"ellipsis"}}>{row.title}</Text>
    {row.detail&&<Text style={{color:row.due==="overdue"?theme().danger:theme()["text-secondary"],fontSize:12}}>{row.detail}</Text>}
    </View>
   </View>;
  return hover&&!p.mobile?hover.card(row,trigger):trigger;
 }
 const contents=<View class="flex-1" style={{padding:p.mobile?0:8}}>
  {p.mobile?<View class="flex-row items-center" style={{minHeight:summaryMetrics(fontScale()).heading,paddingLeft:16,paddingRight:6}}>
   <View role="button" focusable accessibilityLabel={p.title} class="flex-1 flex-row items-center" style={{gap:6,minHeight:48}} onPress={()=>run(()=>p.openPrimary?.())}>
    {p.host.app?<PluginAppIcon row={p.host.app} size={18}/>:<Icon name={p.icon} size={18}/>}<Text style={{flexShrink:1,color:theme().text,fontWeight:600,numberOfLines:2,textOverflow:"ellipsis"}}>{p.title}</Text>{!(p.host.bentoSize==="S"&&p.menu)&&<Icon name="reeflat-chevron-right" size={16}/>}
   </View>
   {p.menu&&<CommandButton size={48} items={p.menu} label={translate(p.locale,"workbench.componentMenu")} locale={p.locale} disabled={!p.host.available}/>}
  </View>:!p.host.panelHeadersVisible&&<Text style={{marginHorizontal:8,marginTop:4,marginBottom:8,fontSize:20,lineHeight:28,fontWeight:600,color:theme().text}}>{p.title}</Text>}
  <Scroll smoothWheel class="flex-1">
   {p.controls?.()}
   {page().rows.map(rowButton)}
   {page().phase==="ready"&&!page().rows.length&&<Text role="status" style={{marginHorizontal:8,marginVertical:6,color:theme()["text-muted"]}}>{p.empty}</Text>}
   {page().phase==="failed"?<Button variant="text" height={p.mobile?48:undefined} label={translate(p.locale,"sdk.retry")} press={()=>page().more?list.more():reload()}/>:
    page().more&&<Button variant="text" height={p.mobile?48:undefined} disabled={page().paging} label={p.locale==="zh"?"加载更多":"Load more"} press={list.more}/>}
  </Scroll>

 </View>;
 return p.menu&&!p.mobile?<Commands fill source="panel" locale={p.locale} items={p.menu} workspace={p.host.workspaceMenu} disabled={!p.host.available}>{contents}</Commands>:contents;
}
