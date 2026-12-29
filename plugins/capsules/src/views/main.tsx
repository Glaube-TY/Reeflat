import {View,Scroll,Text,signal,effect,cleanup,untracked,type ViewRef} from "nsh";
import {revalidation,coldIndicator} from "../../../../apps/ui/shared-controls";
import {Input} from "../../../../apps/ui/FormControls";
import {translate} from "../../i18n/messages.mts";
import {Button,Icon,ring} from "../../../../apps/ui/ShellControls";
import {controlColors} from "../../../../apps/ui/control-colors";
import {Segments} from "../../../../apps/ui/SettingsControls";
import {SidebarSeparator} from "../../../../apps/ui/SharedControls";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {editorProtection} from "../../../../apps/ui/view-host";
import {sideWidth,exportAttachment} from "../../../../apps/ui/view-resources";
import {months,timeLabel,blend} from "../../../../apps/ui/date-grid";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {capture,card,toolbar,field,small,type Context} from "../Capture";
import {reviewSession,type ReviewStart} from "../Review";
import {capsuleClient,type Capsule,type Material} from "../client";
import {selectionLimit} from "../limits";

const domain=(url:string|null)=>url?.replace(/^https?:\/\/([^/?#]+).*$/i,"$1");
function stamp(value:string,zh:boolean){
 const d=new Date(value),year=d.getFullYear(),prefix=year===new Date().getFullYear()?"":String(year);
 const time=timeLabel(d.getHours()*60+d.getMinutes());
 return zh?(prefix?prefix+"年":"")+(d.getMonth()+1)+"月"+d.getDate()+"日 "+time:
  months[d.getMonth()]+" "+d.getDate()+(prefix?", "+prefix:"")+" at "+String(d.getHours()%12||12).padStart(2,"0")+time.slice(2)+(d.getHours()<12?" AM":" PM");
}
export function CapsulesView(p:ViewProps){
 const client=capsuleClient(p.session.operation),touch=p.surface().mount!=="desktop",bar=touch?48:36;
 const t=(key:string,...args:(number|string)[])=>translate(p.locale,"capsules."+key,args);
 const ctx:Context={client,t,touch,get locale(){return p.locale;},get active(){return p.available&&p.visible!==false;},get readOnly(){return p.readOnly||!p.available;}};
 const width=signal(0),sidebar=sideWidth("capsules-sidebar",400,340,560,.52,width),query=signal(""),archived=signal(false),selecting=signal(false);
 const marked=signal<Capsule[]>([]),detail=signal<Material|undefined>(undefined),review=signal<ReturnType<typeof reviewSession>|undefined>(undefined);
 const page=signal<Awaited<ReturnType<typeof client.list>>|undefined>(undefined),reading=signal(false),paging=signal(false),saving=signal(false);
 const error=signal(""),notice=signal(""),failed=signal(false),protect=editorProtection(),inspecting=()=>!!detail()||!!review(),wide=()=>width()>688;
 const rows=()=>page()?.items,selectable=()=>!archived()&&(selecting()||rows()?.some(row=>!row.reviewId));
 const source=(value?:string)=>value==="component"?t("componentCapture"):value;
 const matches=()=>rows()?.filter(row=>[row.preview,row.source,source(row.source),domain(row.sourceUrl),row.sourceTitle].some(s=>s?.toLowerCase().includes(query().trim().toLowerCase())));
 let sequence=0,request=0,origin="",filter:ViewRef,timer:ReturnType<typeof setTimeout>;
 const message=(text:string,failure=false)=>{clearTimeout(timer);failed.set(failure);notice.set(text);timer=setTimeout(()=>notice.set(""),3000);};
 const archivePage=(archived:boolean)=>p.session.projection<Awaited<ReturnType<typeof client.list>>>("capsules",String(archived));
 const enqueue=revalidation(),cold=coldIndicator(()=>!rows()&&!error());
 function load(more=false){
  const mode=archived();
  return enqueue(String(mode),async()=>{if(mode===archived())await fetchPage(more);});
 }
 async function fetchPage(more:boolean){
  if(!ctx.active||more&&(paging()||!page()?.nextCursor))return;
  const mirror=archivePage(archived());
  const ticket=++sequence,prior=more?page():undefined;
  error.set("");paging.set(more);
  try{
   const result=await client.list(archived(),prior?.nextCursor??undefined);
   while(!more&&sequence===ticket&&result.nextCursor&&result.items.length<(page()?.items.length??0)){
    const next=await client.list(archived(),result.nextCursor);
    result.items.push(...next.items);result.nextCursor=next.nextCursor;
    if(!next.items.length)break;
   }
   if(sequence===ticket){
    const next={...result,items:[...prior?.items??[],...result.items]};
    page.set(next);mirror.save(next);
   }
  }catch(cause){
   if(sequence!==ticket)return;
   if(more&&(cause as {code:string}).code==="conflict"){void load();return;}
   error.set(t(more?"unableToLoadMoreMaterial":"unableToLoadMaterial"));
  }finally{if(ticket===sequence)paging.set(false);}
 }
 const quick=capture(ctx,()=>width()<=600,()=>!!review(),()=>{message(t("captured"));void load();});
 effect(()=>{p.contentRevision;archived();if(!p.available){sequence++;page.set(undefined);detail.set(undefined);return;}if(ctx.active)untracked(()=>void load());else sequence++;});
 effect(()=>protect(quick.dirty()||!!review()?.dirty()));
 cleanup(()=>{sequence++;request++;protect(false);clearTimeout(timer);});
 function selection(enable=false){selecting.set(enable);marked.set([]);}
 function tab(index:number){
  if(review()||!!index===archived())return;
  request++;reading.set(false);selection();detail.set(undefined);page.set(archivePage(!!index).peek());archived.set(!!index);
 }
 async function inspect(id:string){
  const ticket=++request;
  reading.set(true);error.set("");
  try{
   const item=await client.read(id);
   if(ticket!==request)return false;
   if(JSON.stringify(detail())!==JSON.stringify(item))detail.set(item);
   return true;
  }catch{if(ticket===request)error.set(t("unableToReadTheOriginalMaterial"));return false;}
  finally{if(ticket===request)reading.set(false);}
 }
 async function back(){
  if(review()){if(await review()!.leave())review.set(undefined);return true;}
  if(selecting()){selection();return true;}
  if(!detail()&&!reading())return false;
  if(origin&&detail()?.capsuleId===origin&&p.returnFromDetail){await p.returnFromDetail();if(!p.active)origin="";return true;}
  request++;reading.set(false);detail.set(undefined);error.set("");return true;
 }
 async function leave(){
  if(!await quick.leave())return false;
  const draft=review();
  if(!draft){protect(quick.dirty());return !quick.dirty();}
  if(!await draft.leave()||review()!==draft)return false;
  if(draft.dirty())review.set(undefined);
  protect(quick.dirty());
  return !quick.dirty();
 }
 p.session.bind(async target=>{
  if(target.create){if(!await leave())throw Error("cancelled");review.set(undefined);selection();detail.set(undefined);tab(0);quick.focus();return;}
  if(!target.detail)return;
  const {operationKey,entityId}=target.detail;
  if(operationKey!=="open-source-capsule"||!await leave())throw Error("navigation_unavailable");
  await clientSource(entityId);
  if(!await inspect(entityId))throw Error("not_found");
  origin=entityId;review.set(undefined);
 },leave,back,()=>!quick.dirty()&&!review());
 async function clientSource(id:string){
  try{await p.session.operation("open-source-capsule",{id});}
  catch(cause){error.set(t("unableToReadTheOriginalMaterial"));throw cause;}
 }
 async function organize(items:Capsule[]){
  if(ctx.readOnly||reading()||!items.length||review())return;
  const ticket=++request;
  reading.set(true);error.set("");
  try{
   let draft:ReviewStart;
   if(items[0].reviewId){
    const saved=await client.review(items[0].reviewId);
    if(!saved||saved.status==="archived")throw Error("conflict");
    draft={items:saved.items,title:saved.title,body:saved.body,saved};
   }else{
    const originals=await Promise.all(items.map(item=>client.read(item.capsuleId)));
    if(originals.some(item=>item.archivedAt||item.reviewId))throw Error("conflict");
    const body=originals.map(item=>[item.body.trim(),item.sourceUrl?"<"+item.sourceUrl+">":"",
     item.attachments.length?t("attachments")+item.attachments.map(asset=>asset.name).join("、"):""].filter(Boolean).join("\n\n")).join("\n\n---\n\n");
    draft={items:originals,originals,title:"",body};
   }
   if(ticket===request)review.set(reviewSession(ctx,draft,back,()=>{
    review.set(undefined);detail.set(undefined);selection();page.set(undefined);archived.set(true);message(t("archived"));
   }));
  }catch{if(ticket===request){marked.set([]);message(t("theMaterialChangedSelectItAgain"));void load();}}
  finally{if(ticket===request)reading.set(false);}
 }
 async function openNote(item:Capsule){
  try{await client.openNote(item.capsuleId);}
  catch(cause){message(t(["plugin_ui_unavailable","not_found"].includes((cause as {code:string}).code)?"addTheMainNotesViewToOpenThe":"unableToOpenTheDestinationNote"));}
 }
 async function download(asset:Material["attachments"][number]){
  if(saving())return;
  saving.set(true);
  try{await exportAttachment(asset.name,client.exportAsset(asset.assetId));}
  catch{message(t("unableToReadTheAttachment"));}finally{saving.set(false);}
 }
 function detailBody(item:Material){
  return <View class="flex-1">
   <View class="flex-row items-center" style={toolbar()}>
    <Button icon="reeflat-chevron-left" variant="icon" width={bar} height={bar} label={t("back")} press={back}/>
    <Text style={{color:theme().text,flex:1,fontWeight:600}}>{t("originalMaterial")}</Text>
    {!!p.assistant&&p.available&&<Button variant="icon" width={bar} height={bar} icon="reeflat-assistant" label={t("shareWithAssistant")} press={()=>p.assistant?.share({pluginKey:"capsules",entityId:item.capsuleId,title:(item.preview||item.sourceTitle||t("inspirationCapsule")).slice(0,80)})}/>}
    {!item.archivedAt?<Button variant="primary" height={bar} label={t(item.reviewId?"viewDraft":"organize")} disabled={ctx.readOnly||reading()} press={()=>organize([item])}/>:
     !!item.noteId&&<Button variant="primary" height={bar} label={t("openNote")} disabled={ctx.readOnly} press={()=>openNote(item)}/>}
   </View>
   <Scroll style={{flex:1}}><View style={{padding:16,gap:12}}>
    {!!error()&&<Text role="alert" style={{color:theme().danger}}>{error()}</Text>}
    <Text style={small()}>{stamp(item.createdAt,p.locale==="zh")+"  "+(source(item.source)??"")}</Text>
    {!!item.sourceUrl&&<View class="flex-row items-center" role="link" focusable focusVisibleStyle={ring()} accessibilityLabel={item.sourceUrl!} style={{gap:5,minHeight:touch?44:24}}
     onPress={()=>void client.openLink(item.sourceUrl!).catch(()=>message(t("unableToOpenTheSourcePage"),true))}>
     <Icon name="reeflat-link" size={14} color={theme()["text-secondary"]}/><Text style={{color:theme()["text-secondary"],fontSize:12.13,flexShrink:1,numberOfLines:1,textOverflow:"ellipsis"}}>{item.sourceTitle||item.sourceUrl}</Text>
    </View>}
    {!!item.body&&<Text style={{color:theme().text,fontSize:14,lineHeight:24.5}}>{item.body}</Text>}
    <View>{item.attachments.map(asset=><View class="flex-row items-center" style={{gap:5,minHeight:touch?44:26}} role="button" accessibilityLabel={asset.name} focusable focusVisibleStyle={ring()} disabled={saving()} onPress={()=>void download(asset)}>
     <Icon name="reeflat-files" size={14} color={theme()["text-secondary"]}/><Text style={{color:theme()["text-secondary"],fontSize:12.13,flexShrink:1,numberOfLines:1,textOverflow:"ellipsis"}}>{asset.name}</Text>
    </View>)}</View>
   </View></Scroll>
  </View>;
 }
 const gridWidth=signal(0);
 function tile(item:Capsule,cell:number){
  const fill=()=>controlColors(theme()).accentFill;
  const selected=()=>marked().some(row=>row.capsuleId===item.capsuleId),active=()=>selecting()?selected():detail()?.capsuleId===item.capsuleId;
  const description=domain(item.sourceUrl)||item.sourceTitle,extra=item.source!=="component"&&item.source;
  function press(){
   if(review())return;
   if(!selecting())return void inspect(item.capsuleId);
   if(selected())marked.set(marked().filter(row=>row.capsuleId!==item.capsuleId));
   else if(!item.reviewId&&marked().length<selectionLimit)marked.set([...marked(),item]);
  }
  return <View style={{...card(),width:cell,borderColor:active()?blend(theme().accent,theme().surface,.5):theme()["border-soft"]}} hoverStyle={{borderColor:theme().border}}>
   <View role={selecting()?"checkbox":"button"} focusable accessibilityLabel={item.preview} accessibilityState={{checked:selected()}} focusVisibleStyle={ring()} onPress={press}
    disabled={!!review()||selecting()&&(!!item.reviewId||!selected()&&marked().length>=selectionLimit)}
    style={{padding:12,paddingRight:selecting()?36:12,gap:8,flex:1,minHeight:48}}>
    {selecting()&&<View class="absolute items-center justify-center" style={{right:12,top:12,width:15,height:15,borderRadius:3,borderCurve:"continuous",borderWidth:1,borderColor:item.reviewId?theme().border:theme()["text-muted"],backgroundColor:selected()?fill().background:"transparent"}}>
     {selected()&&<Icon name="reeflat-check" size={13} color={fill().color}/>}</View>}
    <Text style={{fontSize:14,lineHeight:23,color:theme().text,numberOfLines:4,textOverflow:"ellipsis"}}>{item.preview}</Text>
    {!!(description||extra||item.attachmentCount)&&<View class="flex-row items-center" style={{gap:4,flexWrap:"wrap"}}>
     {!!extra&&<Text style={small()}>{extra}</Text>}
     {!!description&&<><Icon name="reeflat-link" size={13} color={small().color}/><Text style={small()}>{description}</Text></>}
     {item.attachmentCount>0&&<><Icon name="reeflat-files" size={13} color={small().color}/><Text style={small()}>{t("files",item.attachmentCount)}</Text></>}
    </View>}
   </View>
   <View class="flex-row items-center justify-between" style={{paddingHorizontal:12,gap:4,borderTopWidth:1,borderColor:theme()["border-soft"],minHeight:touch?44:28}}>
    <Text style={small()}>{stamp(item.archivedAt??item.createdAt,p.locale==="zh")}</Text>
    {!selecting()&&(!archived()||!!item.noteId)&&<Button variant="text" height={touch?44:28} width={touch?68:undefined} fontSize={13} color={item.reviewId&&!archived()?theme().accent:theme()["text-secondary"]} disabledColor={item.reviewId&&!archived()&&review()?blend(theme().accent,theme().surface,.64):undefined}
     label={t(archived()?"openNote":item.reviewId?"resume":"organize")} disabled={!!review()||ctx.readOnly||reading()}
     press={()=>{if(archived())return openNote(item);detail.set(undefined);return organize([item]);}}/>}
   </View>
  </View>;
 }
 function grid(){
  const space=gridWidth(),minimum=wide()&&inspecting()?220:260,cols=width()<=600?1:Math.max(1,Math.floor((space+12)/(minimum+12)));
  return matches()?.map(item=>tile(item,Math.floor((space+12)/cols)-12));
 }
 return <View class="flex-1 flex-row" style={{backgroundColor:theme().surface,overflow:"hidden"}} onLayout={event=>width.set(event.bounds.size.width)}>
  <View class="flex-1">
   <View class="flex-row items-center" style={{...toolbar(),flexWrap:"wrap"}}>
    <Segments plain touch={touch} options={[t("inbox"),t("archived")]} selected={archived()?1:0} change={tab} disabled={!!review()}/>
    <View class="flex-row items-center" style={{marginLeft:"auto",gap:4}}>
     <View class="flex-row items-center" style={{...field(bar),width:Math.min(154,Math.max(112,width()*.22)),gap:4,paddingHorizontal:6}}>
      <Icon name="reeflat-search" size={14} color={small().color}/>
      <Input variant="joined" ref={node=>filter=node} accessibilityLabel={t("filterMaterial")} value={query()} disabled={!!review()} placeholder={t("filterMaterial")} maxLength={160}
       onChange={e=>query.set(e.value)} style={{flex:1,height:bar}}/>
      {!!query()&&<Button variant="icon" width={touch?48:26} height={bar} label={t("clearFilter")} icon="reeflat-close" press={()=>{query.set("");filter.focus();}}/>}
     </View>
     {selectable()&&<Button variant="ghost" height={bar} selected={selecting()} label={t(selecting()?"exitSelection":"selectMultiple")} disabled={!!review()||!selecting()&&(ctx.readOnly||reading())}
      press={()=>{selection(!selecting());detail.set(undefined);}}/>}
    </View>
   </View>
   <Scroll style={{flex:1,backgroundColor:theme().canvas}}><View style={{padding:12}}><View style={{maxWidth:980,width:"100%",alignSelf:"center",gap:12}}>
    <View style={{width:"100%",display:archived()||selecting()?"none":"flex"}}>{quick.render()}</View>
    {selecting()&&<View class="flex-row items-center" style={{...card(),gap:4,paddingVertical:4,paddingHorizontal:12,flexWrap:"wrap"}}>
     <Text style={{flex:1,color:theme().text}}>{t("selectedCount",marked().length)}</Text>
     <Button variant="text" height={bar} width={touch?48:40} disabled={!marked().length||!!review()} label={t("clearSelection")} press={()=>marked.set([])}/>
     <Button variant="primary" height={bar} disabled={!marked().length||!!review()||reading()||ctx.readOnly} label={t("mergeOrganize",marked().length)} press={()=>organize(marked())}/>
    </View>}
    {!!error()&&<View class="flex-row items-center"><Text style={{color:theme().danger}}>{error()}</Text><Button variant="text" label={t("retry")} height={bar} press={()=>load()}/></View>}
    {(cold()||matches()?.length===0)&&<Text role="status" style={{color:small().color,textAlign:"center",padding:20}}>{t(!rows()?"loading":query().trim()?"noFilterMatches":archived()?"noArchivedMaterial":"inboxIsEmpty")}</Text>}
    <View class="flex-row" style={{flexWrap:"wrap",gap:12}} onLayout={event=>gridWidth.set(event.bounds.size.width)}>{grid()}</View>
    {!!page()?.nextCursor&&<Button variant="text" height={bar} label={t("moreMaterial")} disabled={paging()||!!review()} press={()=>load(true)}/>}
   </View></View></Scroll>
  </View>
  {inspecting()&&<View style={{position:wide()?"relative":"absolute",top:0,bottom:0,right:0,width:wide()?sidebar.width():width(),backgroundColor:theme().surface,borderLeftWidth:wide()?1:0,borderColor:theme()["border-soft"]}}>
   {review()?review()!.render():detail()&&detailBody(detail()!)}
   {wide()&&<View class="absolute" style={{left:-4,top:0,bottom:0,width:8,flexDirection:"row"}}><SidebarSeparator name="capsules-sidebar" edge="start" container={width()} width={sidebar.width()} min={340} max={560} onResize={sidebar.resize} onCommit={sidebar.commit}/></View>}
  </View>}
  {!!notice()&&<View role={failed()?"alert":"status"} class="absolute flex-row items-center" style={{top:62,right:16,paddingHorizontal:12,paddingVertical:failed()?4:12,gap:8,maxWidth:300,...card(),backgroundColor:failed()?theme()["danger-soft"]:theme().surface,borderColor:failed()?theme().danger:theme().border}}>
   <Text style={{flexShrink:1,color:failed()?theme().danger:theme().text}}>{notice()}</Text>
   {failed()&&<Button variant="icon" icon="reeflat-close" size={14} height={bar} width={bar} color={theme().danger} label={p.locale==="zh"?"关闭":"Close"} press={()=>notice.set("")}/>}
  </View>}
 </View>;
}
