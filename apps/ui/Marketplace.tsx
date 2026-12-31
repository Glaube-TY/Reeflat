import {Image,View,Text,cleanup,computed,fontScale,signal} from "nsh";
import {StreamList,streamWindow} from "./StreamList";
import {touch} from "./FormControls";
import {Button,Icon} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {closeDialog,compact,dialog,Field,Label,localTime,message,Pill,type Page} from "./SettingsControls";
import {invoke,type Names} from "./workbench";
import {MarketReadme,visitMarketLink} from "./MarketReadme";

type Listing={key:string;repository:string;health:string;installed:boolean;current:boolean;issue?:string;expectedRevision:number|null;iconSha256?:string;sha256?:string;version?:string;
 metadata?:{name:Names;description:Names;author:string;appIcon:string;readme:{default:string;zh?:string;en?:string};preview?:string;minAppVersion:string;requiredFeatures:string[]}};
type Catalog={context:string;items:Listing[];next?:string;previous?:string;checked:boolean;sequence:number;publishedAt:string;offline:boolean;preview:boolean};

export function extensionCard(slotWidth:number){
 const half=Math.floor((slotWidth-16)/2);
 return {width:half>=352*Math.max(1,fontScale())?half:"100%" as const,borderRadius:parseFloat(theme()["card-radius"]),borderCurve:"continuous" as const,borderWidth:1,borderColor:theme()["border-soft"],backgroundColor:theme().surface};
}

function asset(row:Listing,name:string){
 return invoke<{text?:string;image?:string}>("platform.marketplace.asset",{key:row.key,sha256:row.sha256,name});
}
type IconRequest={read:()=>ReturnType<typeof asset>;users:Set<(image:string)=>void>;active:boolean};
const icons=new Map<string,string>(),requests=new Map<string,IconRequest>();
let pending=0,bytes=0;
function displayable(image?:string){
 return image&&/^data:image\/(png|webp|jpeg);base64,/.test(image)?image:"";
}
function drain(){
 for(const [digest,job] of requests){
  if(pending>=4)return;
  if(job.active)continue;
  job.active=true;pending++;
  void job.read().then(result=>{
   const image=displayable(result.image);
   if(!image)return;
   icons.set(digest,image);bytes+=image.length;
   while(bytes>4*1024*1024||icons.size>128){
    const oldest=icons.keys().next().value!;
    bytes-=icons.get(oldest)!.length;icons.delete(oldest);
   }
   for(const show of job.users)show(image);
  }).catch(()=>{}).finally(()=>{requests.delete(digest);pending--;drain();});
 }
}
function icon(row:Listing,file:string,show:(image:string)=>void){
 const digest=row.iconSha256??row.sha256+":"+file;
 const hit=icons.get(digest);
 if(hit){icons.delete(digest);icons.set(digest,hit);show(hit);return;}
 const job=requests.get(digest)??{read:()=>asset(row,file),users:new Set<(image:string)=>void>(),active:false};
 requests.set(digest,job);job.users.add(show);
 cleanup(()=>{job.users.delete(show);if(!job.active&&!job.users.size)requests.delete(digest);});
 drain();
}
function Artwork(p:{row:Listing;preview?:boolean}){
 const row=p.row,image=signal("");
 const file=p.preview?row.metadata?.preview:row.metadata?.appIcon;
 if(file&&!p.preview)icon(row,file,value=>image.set(value));
 if(file&&p.preview){
  let active=true;
  cleanup(()=>{active=false;});
  void asset(row,file).then(value=>{if(active)image.set(displayable(value.image));}).catch(()=>{});
 }
 if(p.preview)return <>{!!image()&&<Image src={image()} style={{width:"100%",aspectRatio:16/9,maxHeight:240,objectFit:"contain"}}/>}</>;
 return <View style={{width:44,aspectRatio:1,alignItems:"center",justifyContent:"center",borderRadius:11,overflow:"hidden",backgroundColor:theme()["surface-soft"]}}>
  {image()?<Image src={image()} style={{width:44,aspectRatio:1}}/>:<Icon name="reeflat-puzzle" size={20} color={theme().accent}/>}
 </View>;
}
export function Marketplace(p:Page&{kind:string;safe:boolean;trusted:(action:()=>unknown)=>unknown;reload:()=>Promise<void>}){
 const scope=p.scope,zh=()=>scope.locale()==="zh";
 const slotWidth=signal(0);
 const list=streamWindow<Listing>(row=>row.key);
 const checking=signal(false);
 const pairs=computed(()=>{
  const items=list.rows(),columns=extensionCard(slotWidth()).width==="100%"?1:2;
  const rows:Listing[][]=[];
  for(let i=0;i<items.length;i+=columns)rows.push(items.slice(i,i+columns));
  return rows;
 });
 const query=signal(""),busy=signal(false),problem=signal(""),page=signal<Catalog|undefined>(undefined);
 let generation=0,alive=true,shown="",timer:ReturnType<typeof setTimeout>|undefined;
 cleanup(()=>{alive=false;list.cancel();generation++;clearTimeout(timer);});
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
 function catalog(refresh:boolean,search:string,cursor?:string,sequence?:number){
  const edge=cursor?{[cursor.startsWith("<")?"before":"after"]:cursor.slice(1),sequence}:{};
  return invoke<Catalog>("platform.marketplace.catalog",{kind:p.kind,query:search,refresh,...edge});
 }
 async function load(refresh:boolean,opening=false){
  const turn=++generation,search=query().trim();
  if(refresh)checking.set(true);
  problem.set("");
  try{
   const result=await catalog(refresh,search);
   if(!alive||turn!==generation){
    if(alive&&refresh&&result.sequence!==(page()?.sequence??result.sequence))void load(false);
    return;
   }
   const prior=page();
   page.set({...result,offline:result.offline||!result.checked&&!refresh&&!!prior?.offline});
   if(!refresh||prior?.sequence!==result.sequence||prior.context!==result.context||shown!==search||list.error()){
    shown=search;
    await list.refresh(async({cursor})=>{
     const part=cursor?await catalog(false,search,cursor,result.sequence):result;
     if(part.sequence!==result.sequence||part.context!==result.context)throw Error("catalog_changed");
     return {items:part.items,nextCursor:part.next?">"+part.next:null,previousCursor:part.previous?"<"+part.previous:null};
    });
   }
   if(opening&&result.checked===false&&alive&&turn===generation)void load(true);
  }catch(error){
   if(!alive||turn!==generation)return;
   problem.set(error instanceof Error&&error.message==="marketplace_unconfigured"?(zh()?"集市尚未开放":"Marketplace is not configured"):(zh()?"无法获取已验证的扩展列表":"Unable to load a verified catalog"));
  }finally{if(refresh&&alive)checking.set(false);}
 }
 void load(false,true);
 function action(row:Listing,modal=false,sequence=page()?.sequence){
  const allowed=()=>!problem()&&!list.error()&&page()?.sequence===sequence&&row.health==="healthy"&&!row.current&&!row.issue&&!p.safe&&!page()?.preview&&!page()?.offline&&!!row.sha256;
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
  return <Button variant={allowed()?"primary":"text"} disabled={!allowed()||busy()||checking()} label={page()?.sequence===sequence?label(row):zh()?"目录已更新":"Catalog updated"} press={install}/>;
 }
 function details(row:Listing){
  const sequence=page()?.sequence,m=row.metadata,body=signal<string|undefined>(undefined);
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
    {action(row,true,sequence)}
   </View>
   <View style={{flex:compact()?undefined:1,gap:12}}>
    {!!m?.preview&&<Artwork row={row} preview/>}
    {body()?<MarketReadme source={body()!}/>:<Label small text={readme&&body()===undefined?(zh()?"正在读取…":"Loading…"):(zh()?"暂无说明":"No description available")}/>}
   </View>
  </View>,undefined,()=> <Artwork row={row}/>);
 }
 const status=()=>page()?.offline?(zh()?"离线缓存":"Offline cache"):page()?.preview?(zh()?"只读预览":"Read-only preview"):zh()?"更新于":"Updated";
 return <View class="flex-1" style={{gap:14}}>
  <View class="flex-row items-center" style={{gap:12}}>
   <View class="flex-1"><Field search label={zh()?"搜索集市":"Search marketplace"} value={query()} limit={120} set={value=>{
    query.set(value);clearTimeout(timer);generation++;list.cancel();timer=setTimeout(()=>void load(false),160);
   }}/></View>
   <Button label={problem()||list.error()?(zh()?"重试":"Retry"):(zh()?"刷新":"Refresh")} disabled={busy()||checking()} press={()=>load(true)}/>
  </View>
  {!!problem()&&<Label text={problem()}/>}
  {!!list.error()&&<Label text={zh()?"无法读取目录，请重试":"Unable to read the catalog. Retry."}/>}
  {!!page()&&<>
   <Label small text={(checking()?(zh()?"正在检查更新 · ":"Checking for updates · "):"")+status()+"  "+localTime(page()?.publishedAt,scope.locale())}/>
   {!list.rows().length&&!list.busy()&&<Label text={zh()?"没有符合条件的扩展":"No matching extensions"}/>}
   <View testID="market-grid" class="flex-1" onLayout={event=>slotWidth.set(event.bounds.size.width)} style={{overflow:"hidden"}}>
    <StreamList testID="market-list" rows={pairs()} identify={pair=>pair[0]!.key} estimatedItemSize={212}
     onEnd={list.next} onStart={list.previous} onVisible={list.mark}
     render={pair=><View class="flex-row" style={{gap:16,alignItems:"stretch",paddingBottom:16}}>
    {pair.map(row=><View testID={"market-card-"+row.key} style={extensionCard(slotWidth())}>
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
     </View>}/>
   </View>
  </>}
 </View>;
}
