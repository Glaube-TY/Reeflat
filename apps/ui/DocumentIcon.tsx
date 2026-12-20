import {Image,View,Text,Scroll,windowSize,signal,type ViewRef} from "nsh";
import {Select} from "nsh/base";
import {documentImage} from "./document-images";
import {appearanceTokens as theme,semanticIcons} from "./native-appearance";
import {translate,type Language} from "./language";
import {layers,presentLayer} from "./LayerHost";
import {Button,ring,shellTitlebar} from "./ShellControls";
import {Field} from "./SettingsControls";
import catalog from "./generated-emoji/emoji-catalog.json";
import symbols from "./icons/catalog.json";

const groups=["all","smileys","people","components","animals","food","travel","activities","objects","symbols","flags"];
const semantic=symbols.icons.map(item=>({value:item.name,name:item.label.en,zh:item.label.zh,keywords:item.name,group:-1}));
export function iconOptions(emoji:boolean,group:string,search:string){
 const query=search.trim().toLowerCase();
 return (emoji?catalog:semantic).filter(item=>(!emoji||!group||item.group===Number(group))&&
  (!query||[item.name,item.zh,item.keywords,item.value].join(" ").toLowerCase().includes(query)));
}
export function DocumentIcon(p:{value:string|null;size?:number}){
 function source(){
  try{
   const icon=documentImage(p.value,semanticIcons());
   if(icon.kind==="emoji")return {src:"asset:"+icon.path};
   if(icon.kind==="semantic")return {src:icon.asset,tint:theme().text};
  }catch{}
  return {src:semanticIcons()["reeflat-notes"],tint:theme().text};
 }
 return <Image src={source().src} style={{width:p.size??16,height:p.size??16,tintColor:source().tint}}/>;
}
let sequence=0;
export function DocumentIconPicker(p:{label:string;locale:Language;value:string|null;disabled:boolean;touch:boolean;onSelect:(value:string|null)=>Promise<boolean>}){
 const key="document-icon-"+ ++sequence,t=(name:string)=>translate(p.locale,"sdk."+name);
 let trigger:ViewRef;
 async function open(){
  if(p.disabled||layers.snapshot().some(row=>row.key===key))return;
  const bounds=await trigger.measure();
  if(!bounds)return;
  const emoji=signal(true),group=signal(""),query=signal(""),limit=signal(96),busy=signal(false),error=signal(false);
  const options=()=>iconOptions(emoji(),group(),query());
  const width=()=>p.touch?Math.min(384,windowSize().width-24):Math.min(360,windowSize().width-64);
  const cell=()=>p.touch?44:36;
  const columns=()=>Math.max(1,Math.floor((width()-20)/(cell()+4)));
  let search:ViewRef;
  async function choose(value:string|null){
   if(busy()||p.disabled)return;
   busy.set(true);error.set(false);
   try{
    if(!await p.onSelect(value))throw Error("unconfirmed");
    busy.set(false);
    if(layers.top()?.key===key)await layers.dismiss("programmatic");
   }catch{error.set(true);}finally{busy.set(false);}
  }
  presentLayer({key,kind:"popover",placement:"anchor",titlebar:shellTitlebar(),anchor:{...bounds.pagePosition,...bounds.bounds.size,x:p.touch?(windowSize().width-width())/2:bounds.pagePosition.x},
   initialFocus:()=>search?.focus(),returnFocus:()=>trigger.focus(),beforeClose:()=>!busy(),content:()=>(
   <View style={{width:width(),padding:12,gap:8,backgroundColor:theme().surface,borderRadius:10}}>
    <View class="flex-row" style={{gap:12}}>{[true,false].map(mode=><Button label={t(mode?"emoji":"icons")} variant="ghost" height={p.touch?44:36} disabled={busy()} medium={emoji()===mode} color={emoji()===mode?theme().accent:theme()["text-muted"]} press={()=>{emoji.set(mode);limit.set(96);}}/>)}</View>
    <Field bind={node=>search=node} label={t("searchEmojiOrIcons")} value={query()} disabled={busy()} set={value=>{query.set(value);limit.set(96);}}/>
    {emoji()&&<Select trigger={<View class="flex-row items-center" style={{height:34,paddingHorizontal:10}}><Text style={{flex:1,color:theme().text}}>{t("emojiCategory."+groups[group()===""?0:Number(group())+1])}</Text><Image src={semanticIcons()["reeflat-chevron-down"]} style={{width:14,height:14,tintColor:theme().text}}/></View>} popupStyle={{backgroundColor:theme().surface,padding:6,borderRadius:8}} itemStyle={{color:theme().text,padding:6}} style={{height:36,width:width()-24,backgroundColor:theme()["input-bg"],borderRadius:6,borderColor:theme()["input-border"],borderWidth:1}} accessibilityLabel={t("emojiCategory")} items={groups.map((name,index)=>({title:t("emojiCategory."+name),value:index?String(index-1):""}))} value={group()} disabled={busy()} onChange={event=>{group.set(event.value??"");limit.set(96);}}/>}
    <Scroll style={{height:Math.min(288,Math.max(72,windowSize().height-shellTitlebar()-250))}}>
     <View class="flex-row flex-wrap" style={{gap:4}}>
      {options().slice(0,limit()).map(item=><View role="button" focusable disabled={busy()} accessibilityLabel={p.locale==="zh"?item.zh:item.name} focusVisibleStyle={ring()} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}} class="items-center justify-center" onPress={()=>void choose(item.value)}
       style={{height:cell(),width:Math.floor((width()-20)/columns())-4,borderRadius:6,backgroundColor:item.value===p.value?theme()["accent-soft"]:"transparent"}}>
       <DocumentIcon value={item.value} size={28}/>
      </View>)}
      {!options().length&&<Text style={{color:theme()["text-secondary"]}}>{t("noMatchingIcons")}</Text>}
     </View>
    </Scroll>
    <View class="flex-row" style={{gap:12,justifyContent:"space-between"}}>
     {options().length>limit()&&<Button label={t("loadMore")} color={theme()["text-muted"]} disabled={busy()} height={p.touch?44:36} variant="text" press={()=>limit.set(limit()+96)}/>}
     <Button label={t("useDefault")} color={theme()["text-muted"]} disabled={busy()} height={p.touch?44:36} variant="text" press={()=>choose(null)}/>
    </View>
    {error()&&<Text role="alert" style={{color:theme().danger}}>{t("changeUnconfirmedCheckTheSaveStatus")}</Text>}
   </View>)});
 }
 return <View role="button" focusable accessibilityLabel={p.label} ref={node=>trigger=node} disabled={p.disabled} onPress={()=>void open()} class="items-center justify-center" focusVisibleStyle={ring()} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}} style={{width:p.touch?44:33,height:p.touch?44:33,borderRadius:6}}><DocumentIcon value={p.value} size={26}/></View>;
}
