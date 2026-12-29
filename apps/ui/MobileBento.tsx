import {View,Text,signal,effect,cleanup,computed,fontScale} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {translate,type Language} from "./language";
import {PluginView} from "./PluginView";
import {sameSurface,protectedView,refreshCard,type Reach,type Surface} from "./view-host";
import {Button} from "./ShellControls";
import {invoke,type Plugin} from "./workbench";
import {bentoLayout,bentoVisible,cardEntry,entries,openingQueue,mayRelease,releaseAfter,retryDelay,type HomeLayout,type Entry,type HomeCard} from "./mobile-home";

export function openSurface(entry:Entry,cardId?:string){
 return invoke<Surface>("platform.views.open",{pluginKey:entry.row.key,viewKey:entry.view.key,mount:cardId?"mobileBento":"mobilePrimary",cardId,dialogs:true});
}
export const closeSurface=({surfaceId}:Surface)=>invoke("platform.views.close",{surfaceId}).catch(()=>{});
export type Summary={visible:()=>boolean;protected:()=>boolean;refresh:()=>Promise<boolean>};
export function MobileBento(p:{layout:HomeLayout;records:Plugin[];locale:Language;active:boolean;width:number;offset:number;height:number;reach:Reach;components:()=>void;cards:Map<string,Summary>}){
 const enqueue=openingQueue(),start=signal<number|undefined>(undefined);
 function Card(props:{card:HomeCard;index:number}){
  const {card,index}=props,entry=cardEntry(card,index,p.layout,entries(p.records,true));
  const size=computed(()=>bentoLayout(card.size,p.width,p.height,fontScale()));
  const bounds=signal<{top:number;height:number}|undefined>(undefined),failed=signal(false),mounted=signal<Surface|undefined>(undefined);
  const visible=()=>p.active&&bentoVisible(start(),bounds(),p.offset,p.height);
  let surface:Surface|undefined,alive=true,opening=false,closing=false,timer:ReturnType<typeof setTimeout>;
  async function refresh(){
   if(!surface||closing)return false;
   const current=surface;
   const next=await invoke<Surface>("platform.views.describe",{surfaceId:surface.surfaceId});
   if(!alive||surface!==current||!sameSurface(current,next))return false;
   current.dialogRequestId=next.dialogRequestId;
   return !next.dialogRequestId;
  }
  const summary={visible,protected:()=>!!surface&&(!!surface.dialogRequestId||protectedView(surface)),refresh:async()=>await refresh()&&!!surface&&visible()&&await refreshCard(surface)};
  if(entry)p.cards.set(card.id,summary);
  async function mount(){
   if(!entry||!alive||!visible()||opening)return;
   if(surface){await refresh().catch(()=>false);return;}
   opening=true;
   try{
    const next=await openSurface(entry,card.id);
    if(!alive){await closeSurface(next);return;}
    surface=next;mounted.set(next);failed.set(false);
    if(!visible())schedule();
   }catch{if(alive)failed.set(true);}finally{opening=false;}
  }
  async function release(){
   if(!surface||!alive||visible())return;
   if(!await refresh().catch(()=>false)||!alive||!mayRelease(visible(),summary.protected(),Date.now()-hiddenAt)){if(alive&&!visible())schedule();return;}
   closing=true;
   const prior=surface;surface=undefined;mounted.set(undefined);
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
  return <View testID={"bento-"+card.id} onLayout={({bounds:box})=>bounds.set({top:box.origin.y,height:box.size.height})} style={{width:size().width,height:size().height,backgroundColor:theme()["mobile-home-surface"],borderWidth:1,borderColor:theme()["border-soft"],borderRadius:14,boxShadow:theme()["mobile-home-shadow"],overflow:"hidden"}}>
  {!entry?<Text role="status" style={{textAlign:"center",marginTop:14,fontSize:14,color:theme()["text-secondary"]}}>{translate(p.locale,"workbench.theComponentIsUnavailable")}</Text>:
  failed()?<Button variant="text" height={48} fontSize={12} color={theme()["text-secondary"]} label={translate(p.locale,"sdk.retry")} press={()=>enqueue(mount)}/>:
  mounted()&&<PluginView initial={mounted()} locale={p.locale} components={p.components} reach={p.reach} options={card.options} visible={visible()} active={visible()} app={entry.row} bentoSize={card.size}/>}</View>;
 }
 return <View class="flex-row flex-wrap" onLayout={event=>start.set(event.bounds.origin.y)} style={{gap:12,width:p.width}}>
 {p.layout.cards.map((card,index)=><Card card={card} index={index}/>)}
 </View>;
}
