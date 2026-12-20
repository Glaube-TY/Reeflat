import {View,Text,signal,effect,cleanup} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {translate,type Language} from "./language";
import {PluginAppIcon} from "./PluginAppIcon";
import {Icon,ring,Button} from "./ShellControls";
import {invoke,type Plugin} from "./workbench";
import {cardEntry,entries,openingQueue,mayRelease,releaseAfter,retryDelay,type HomeLayout,type Entry,type HomeCard} from "./mobile-home";

async function readSummary(surfaceId:string,card:HomeCard){
 const query=(operationId:string,input:object)=>invoke<{items:{title:string}[]}>("platform.views.invoke",{surfaceId,operationId,input});
 const now=new Date(),year=now.getFullYear(),month=now.getMonth(),date=now.getDate();
 const day=[year,String(month+1).padStart(2,"0"),String(date).padStart(2,"0")].join("-");
 const result=card.view==="tasks/today"?await query("tasks/query",{collection:"today",from:new Date(year,month,date).toISOString(),until:new Date(year,month,date+1).toISOString(),day,asOf:new Date(Math.floor(now.getTime()/1000)*1000).toISOString(),sort:"due",limit:5}):
 card.view==="notes/favorites"?await query("notes/favorites-page",{sortBy:"favorited",sortOrder:"desc"}):
 card.view==="notes/recent"||card.view==="notes/topic"?await query(card.view+"-page",{offset:0,count:50,sortBy:"updated",sortOrder:"desc",...card.options}):undefined;
 if(!Array.isArray(result?.items)||result.items.length>5||result.items.some(row=>typeof row.title!=="string"))throw Error("invalid_summary");
 return result.items.map(row=>row.title);
}
export type Surface={surfaceId:string;dialogRequestId?:string;contentRevision:number};
export function openSurface(entry:Entry,cardId?:string){
 return invoke<Surface>("platform.views.open",{pluginKey:entry.row.key,viewKey:entry.view.key,mount:cardId?"mobileBento":"mobilePrimary",cardId,dialogs:true});
}
export const closeSurface=({surfaceId}:Surface)=>invoke("platform.views.close",{surfaceId}).catch(()=>{});
export type Summary={visible:()=>boolean;protected:()=>boolean;refresh:()=>Promise<boolean>};
export function MobileBento(p:{layout:HomeLayout;records:Plugin[];locale:Language;active:boolean;width:number;offset:number;height:number;open:(route:string)=>void;cards:Map<string,Summary>}){
 const enqueue=openingQueue(),start=signal(0);
 function Card(props:{card:HomeCard;index:number}){
  const {card,index}=props,entry=cardEntry(card,index,p.layout,entries(p.records,true));
  const height=card.size==="W"?190:146;
  const top=signal(0),failed=signal(false),ready=signal(false);
  const visible=()=>p.active&&start()+top()<p.offset+p.height&&start()+top()+height>p.offset;
  const lines=signal<string[]>([]),unavailable=signal(false);
  let reading=false;
  async function read(current:Surface){
   if(reading||current.dialogRequestId||!visible())return false;
   reading=true;
   try{
    const titles=await readSummary(current.surfaceId,card);
    if(!alive||current!==surface)return false;
    unavailable.set(false);lines.set(titles);return true;
   }catch{if(alive&&current===surface)unavailable.set(true);return false;}
   finally{reading=false;}
  }
  let surface:Surface|undefined,alive=true,opening=false,closing=false,timer:ReturnType<typeof setTimeout>;
  async function refresh(){
   if(!surface||closing||surface.dialogRequestId)return false;
   const current=surface;
   const next=await invoke<Surface>("platform.views.describe",{surfaceId:surface.surfaceId});
   if(alive&&surface===current)surface=next;
   if(!alive||surface!==next)return false;
   return visible()?read(next):!next.dialogRequestId&&!reading;
  }
  const summary={visible,protected:()=>!!surface?.dialogRequestId,refresh};
  if(entry)p.cards.set(card.id,summary);
  async function mount(){
   if(!entry||!alive||!visible()||opening)return;
   if(surface){await refresh().catch(()=>false);return;}
   opening=true;
   try{
    const next=await openSurface(entry,card.id);
    if(!alive){await closeSurface(next);return;}
    surface=next;ready.set(true);failed.set(false);
    if(visible())await read(next);else schedule();
   }catch{if(alive)failed.set(true);}finally{opening=false;}
  }
  async function release(){
   if(!surface||!alive||visible())return;
   if(!await refresh().catch(()=>false)||!alive||!mayRelease(visible(),summary.protected(),Date.now()-hiddenAt))return;
   closing=true;
   const prior=surface;surface=undefined;ready.set(false);
   await closeSurface(prior);closing=false;
   if(alive&&visible())schedule();
  }
  function schedule(){
   clearTimeout(timer);
   timer=visible()?setTimeout(()=>enqueue(mount),retryDelay(index)):setTimeout(()=>void release(),releaseAfter);
  }
  let showing=false,hiddenAt=0;
  effect(()=>{if(entry&&showing!==visible()){showing=!showing;if(!showing)hiddenAt=Date.now();schedule();}});
  cleanup(()=>{alive=false;clearTimeout(timer);if(p.cards.get(card.id)===summary)p.cards.delete(card.id);if(surface)void closeSurface(surface);});
  return <View onLayout={event=>top.set(event.bounds.origin.y)} style={{width:card.size==="W"||p.width<316?p.width:(p.width-12)/2,height,backgroundColor:theme()["mobile-home-surface"],borderWidth:1,borderColor:theme()["border-soft"],borderRadius:14,boxShadow:theme()["mobile-home-shadow"],overflow:"hidden"}}>
  {!entry||failed()?<Text role="status" style={{textAlign:"center",marginTop:14,fontSize:14,color:theme()["text-secondary"]}}>{translate(p.locale,"workbench.theComponentIsUnavailable")}</Text>:
  ready()&&<View focusable focusVisibleStyle={ring()} role="button" accessibilityLabel={entry.view.title[p.locale]} onPress={()=>p.open(entry.row.key+"/"+entry.view.targetViewKey)} style={{flex:1,paddingHorizontal:card.size==="S"?12:16,paddingTop:6}}>
  <View class="flex-row items-center" style={{height:44,gap:6}}><PluginAppIcon row={entry.row} size={18}/><Text style={{fontSize:14,fontWeight:600,color:theme().text}}>{entry.view.title[p.locale]}</Text><Icon name="reeflat-chevron-right" size={16} color={theme()["text-muted"]}/></View>
  {unavailable()?<View class="flex-row items-center justify-center" style={{height:48,marginTop:8}}>
  <Text style={{fontSize:12,color:theme()["text-secondary"]}}>{p.locale==="zh"?"无法读取。":"Unable to read."}</Text>
  <Button variant="text" height={48} width={44} fontSize={12} color={theme()["text-secondary"]} label={translate(p.locale,"sdk.retry")} press={()=>enqueue(mount)}/></View>:
  lines().map(title=><Text style={{color:theme().text,fontSize:14,marginTop:8,numberOfLines:1,textOverflow:"ellipsis"}}>{title}</Text>)}
  </View>}</View>;
 }
 return <View class="flex-row flex-wrap" onLayout={event=>start.set(event.bounds.origin.y)} style={{gap:12,width:p.width}}>
 {p.layout.cards.map((card,index)=><Card card={card} index={index}/>)}
 </View>;
}
