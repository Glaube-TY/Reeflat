import {Image,View,Text,cleanup,fontScale,signal} from "nsh";
import {touch} from "./FormControls";
import {Button,Icon} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {closeDialog,compact,dialog,Field,Label,localTime,message,Pill,type Page} from "./SettingsControls";
import {invoke,type Names} from "./workbench";
import {MarketReadme,visitMarketLink} from "./MarketReadme";

type Listing={key:string;repository:string;health:string;installed:boolean;current:boolean;issue?:string;expectedRevision:number|null;sha256?:string;version?:string;
 metadata?:{name:Names;description:Names;author:string;appIcon:string;readme:{default:string;zh?:string;en?:string};preview?:string;minAppVersion:string;requiredFeatures:string[]}};
type Catalog={context:string;items:Listing[];next?:string;sequence:number;publishedAt:string;offline:boolean;preview:boolean};

export function extensionCard(slotWidth:number){
 const half=Math.floor((slotWidth-16)/2);
 return {width:half>=352*Math.max(1,fontScale())?half:"100%" as const,borderRadius:parseFloat(theme()["card-radius"]),borderCurve:"continuous" as const,borderWidth:1,borderColor:theme()["border-soft"],backgroundColor:theme().surface};
}

function asset(row:Listing,name:string){
 return invoke<{text?:string;image?:string}>("platform.marketplace.asset",{key:row.key,sha256:row.sha256,name});
}
function Artwork(p:{row:Listing;preview?:boolean}){
 const row=p.row,image=signal("");
 const file=p.preview?row.metadata?.preview:row.metadata?.appIcon;
 let active=true;
 cleanup(()=>{active=false;});
 if(file)void asset(row,file).then(value=>{
  if(active&&value.image&&/^data:image\/(png|webp|jpeg);base64,/.test(value.image))image.set(value.image);
 }).catch(()=>{});
 if(p.preview)return <>{!!image()&&<Image src={image()} style={{width:"100%",height:180}}/>}</>;
 return <View style={{width:44,height:44,alignItems:"center",justifyContent:"center",borderRadius:11,overflow:"hidden",backgroundColor:theme()["surface-soft"]}}>
  {image()?<Image src={image()} style={{width:44,height:44}}/>:<Icon name="reeflat-puzzle" size={20} color={theme().accent}/>}
 </View>;
}
export function Marketplace(p:Page&{kind:string;safe:boolean;trusted:(action:()=>unknown)=>unknown;reload:()=>Promise<void>}){
 const scope=p.scope,zh=()=>scope.locale()==="zh";
 const slotWidth=signal(0);
 const query=signal(""),busy=signal(false),problem=signal(""),page=signal<Catalog|undefined>(undefined);
 let generation=0,alive=true,timer:ReturnType<typeof setTimeout>|undefined;
 cleanup(()=>{alive=false;generation++;clearTimeout(timer);});
 const name=(row:Listing)=>row.metadata?.name[scope.locale()]||row.key;
 const health=(row:Listing)=>({
  healthy:zh()?"正常":"Healthy",stale:zh()?"暂未更新":"Stale",unavailable:zh()?"来源不可用":"Unavailable",
  quarantined:zh()?"已隔离":"Quarantined",revoked:zh()?"已撤销":"Revoked"
 }[row.health]??(zh()?"不可用":"Unavailable"));
 const label=(row:Listing)=>{
  if(row.health!=="healthy")return health(row);
  if(row.current)return zh()?"已安装":"Installed";
  if(row.issue)return zh()?"不兼容":"Incompatible";
  if(p.safe)return zh()?"安全模式只读":"Safe mode";
  if(page()?.preview||page()?.offline)return zh()?"只读":"Read only";
  return row.installed?(zh()?"更新至 ":"Update to ")+row.version:zh()?"安装":"Install";
 };
 async function load(refresh:boolean,more=false){
  const turn=++generation;
  const previous=page();
  busy.set(true);problem.set("");
  try{
   const result=await invoke<Catalog>("platform.marketplace.catalog",{kind:p.kind,query:query().trim(),refresh,...(more?{after:previous!.next,sequence:previous!.sequence}:{})});
   if(!alive||turn!==generation)return;
   page.set({...result,items:more?[...previous!.items,...result.items]:result.items,offline:result.offline||!refresh&&!!previous?.offline});
  }catch(error){
   if(!alive||turn!==generation)return;
   page.set(undefined);
   problem.set(error instanceof Error&&error.message==="marketplace_unconfigured"?(zh()?"集市尚未开放":"Marketplace is not configured"):(zh()?"无法获取已验证的扩展列表":"Unable to load a verified catalog"));
  }finally{if(alive&&turn===generation)busy.set(false);}
 }
 void load(true);
 function action(row:Listing,modal=false){
  const allowed=()=>row.health==="healthy"&&!row.current&&!row.issue&&!p.safe&&!page()?.preview&&!page()?.offline&&!!row.sha256;
  async function install(){
   const current=page();
   if(!current||busy()||!allowed())return;
   if(modal)await closeDialog();
   await p.trusted(async()=>{
    if(!alive||!allowed()||busy()||current!==page())return;
    busy.set(true);
    try{
     await invoke("platform.marketplace.install",{context:current.context,key:row.key,sha256:row.sha256,expectedRevision:row.expectedRevision});
     await p.reload();
     await load(false);
    }catch(error){
     page.set(undefined);
     const code=error instanceof Error?error.message:"";
     problem.set(code==="market_package_quota"?message(scope)("extension.marketQuota"):code==="entry_script_too_large"?message(scope)("extension.scriptTooLarge"):zh()?"安装结果未确认，请刷新核对":"Refresh to check the installation");
    }finally{busy.set(false);}
   });
  }
  return <Button variant={allowed()?"primary":"text"} disabled={!allowed()||busy()} label={label(row)} press={install}/>;
 }
 function details(row:Listing){
  const m=row.metadata,body=signal<string|undefined>(undefined);
  const readme=m?.readme[scope.locale()]??m?.readme.default;
  if(readme)void asset(row,readme).then(result=>body.set(result.text??"")).catch(()=>body.set(""));
  const repository="https://github.com/"+row.repository;
  dialog(scope,"market-detail",name(row),820,()=> <View style={{flexDirection:compact()?"column":"row",gap:24}}>
   <View style={{width:compact()?"100%":206,gap:10}}>
    <Label bold text={row.key}/>
    {!!m&&<>
     <Label text={m!.author+" · "+row.version}/>
     <Label small text={"Reeflat ≥ "+m!.minAppVersion}/>
     {!!m!.requiredFeatures?.length&&<Label small text={m!.requiredFeatures.join(" · ")}/>}
    </>}
    <View role="link" focusable accessibilityLabel={row.repository} onPress={()=>visitMarketLink(repository)} style={{minHeight:touch()?48:undefined,justifyContent:"center"}} focusVisibleStyle={{outlineWidth:1,outlineColor:theme().accent}}>
     <Label color={theme().accent} text={row.repository}/>
    </View>
    <Label small text={(zh()?"集市 · ":"Marketplace · ")+health(row)}/>
    {action(row,true)}
   </View>
   <View style={{flex:compact()?undefined:1,gap:12}}>
    {!!m?.preview&&<Artwork row={row} preview/>}
    {body()?<MarketReadme source={body()!}/>:<Label small text={readme&&body()===undefined?(zh()?"正在读取…":"Loading…"):(zh()?"暂无说明":"No description available")}/>}
   </View>
  </View>,undefined,()=> <Artwork row={row}/>);
 }
 const status=()=>page()?.offline?(zh()?"离线缓存":"Offline cache"):page()?.preview?(zh()?"只读预览":"Read-only preview"):zh()?"更新于":"Updated";
 return <View style={{gap:14}}>
  <View class="flex-row items-center" style={{gap:12}}>
   <View class="flex-1"><Field search label={zh()?"搜索集市":"Search marketplace"} value={query()} limit={120} set={value=>{
    query.set(value);clearTimeout(timer);generation++;timer=setTimeout(()=>void load(false),160);
   }}/></View>
   <Button label={problem()?(zh()?"重试":"Retry"):(zh()?"刷新":"Refresh")} disabled={busy()} press={()=>load(true)}/>
  </View>
  {!!problem()&&<Label text={problem()}/>}
  {!!page()&&<>
   <Label small text={status()+"  "+localTime(page()?.publishedAt,scope.locale())}/>
   {!page()!.items.length&&!busy()&&<Label text={zh()?"没有符合条件的扩展":"No matching extensions"}/>}
   <View testID="market-grid" class="flex-row flex-wrap" onLayout={event=>slotWidth.set(event.bounds.size.width)} style={{gap:16,alignItems:"stretch"}}>
    {page()!.items.map(row=><View testID={"market-card-"+row.key} style={extensionCard(slotWidth())}>
     <View class="flex-row" role="button" focusable accessibilityLabel={name(row)} onPress={()=>details(row)} focusVisibleStyle={{outlineWidth:1,outlineColor:theme().accent}} style={{padding:16,gap:12,flexGrow:1}}>
      <Artwork row={row}/>
      <View class="flex-1" style={{gap:6}}>
       <Text style={{fontWeight:600,fontSize:15,color:theme().text}}>{name(row)}</Text>
       <Label small text={row.metadata?row.metadata.author+" · "+row.version:row.repository}/>
       <Text style={{lineHeight:19,fontSize:13,color:theme()["text-secondary"]}}>{row.metadata?.description[scope.locale()]??health(row)}</Text>
      </View>
     </View>
     <View class="flex-row flex-wrap items-center justify-between" style={{paddingVertical:8,paddingHorizontal:14,gap:8,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
      <Pill flat warning={row.health!=="healthy"} text={health(row)}/>
      {!!row.metadata&&<Label small text={"≥ "+row.metadata.minAppVersion}/>}
      {action(row)}
     </View>
    </View>)}
   </View>
   {!!page()?.next&&<Button disabled={busy()} label={zh()?"加载更多":"Load more"} press={()=>load(false,true)}/>}
  </>}
 </View>;
}
