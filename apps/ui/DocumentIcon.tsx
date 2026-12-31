import {Image,View,Text,windowSize,signal,computed} from "nsh";
import {Button as NativeButton,Popover} from "nsh/base";
import {Select,Combobox,controlPopup} from "./FormControls";
import {documentImage} from "./document-images";
import {appearanceTokens as theme,semanticIcons} from "./native-appearance";
import {translate,type Language} from "./language";
import {Button,Icon,ring} from "./ShellControls";
import catalog from "./generated-emoji/emoji-catalog.json";
import symbols from "./icons/catalog.json";

const groups=["all","smileys","people","components","animals","food","travel","activities","objects","symbols","flags"];
const semantic=symbols.icons.map(item=>({value:item.name,name:item.label.en,zh:item.label.zh,keywords:item.name,group:-1}));
export function iconOptions(emoji:boolean,group:string,locale:Language){
 return (emoji?catalog:semantic).filter(item=>!emoji||group===""||item.group===Number(group))
  .map(item=>({value:item.value,title:locale==="zh"?item.zh:item.name,keywords:[item.name,item.zh,item.value,item.keywords]}));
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
export function DocumentIconPicker(p:{label:string;locale:Language;value:string|null;disabled:boolean;touch:boolean;onSelect:(value:string|null)=>Promise<boolean>}){
 const t=(name:string)=>translate(p.locale,"sdk."+name);
 const open=signal(false),emoji=signal(true),group=signal(""),busy=signal(false),error=signal(false);
 const options=computed(()=>open()?iconOptions(emoji(),group(),p.locale):[]);
 const size=()=>p.touch?48:36;
 const disabled=()=>busy()||p.disabled;
 async function choose(value:string|null){
  if(disabled()||!open())return;
  busy.set(true);error.set(false);
  try{
   if(await p.onSelect(value))open.set(false);else error.set(true);
  }catch{error.set(true);}finally{busy.set(false);}
 }
 return <Popover open={open()} align="start" offset={4} margin={8} closeOnEscape={!busy()} closeOnPressOutside={!busy()}
  onOpenChange={event=>{if(!busy()&&(!event.open||!p.disabled)){error.set(false);open.set(event.open);}}}
  popupStyle={{...controlPopup(),width:Math.min(360,Math.max(1,windowSize().width-16)),padding:12,gap:8}}
  trigger={<NativeButton accessibilityLabel={p.label} disabled={disabled()} class="items-center justify-center" focusVisibleStyle={ring()} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}} style={{width:size(),minHeight:size(),borderRadius:6}}>
   <DocumentIcon value={p.value} size={26}/>
  </NativeButton>}>
  <View class="flex-row items-center" style={{gap:8}}>
   {[true,false].map(mode=><Button label={t(mode?"emoji":"icons")} variant="ghost" height={size()} disabled={disabled()} selected={emoji()===mode} press={()=>emoji.set(mode)}/>)}
  </View>
  {emoji()&&<Select accessibilityLabel={t("emojiCategory")} items={groups.map((name,index)=>({title:t("emojiCategory."+name),value:index?String(index-1):""}))}
   value={group()} disabled={disabled()} onChange={event=>group.set(event.value??"")} trigger={<View class="flex-row items-center" style={{minHeight:size(),paddingHorizontal:10}}>
    <Text style={{flex:1,color:theme().text}}>{t("emojiCategory."+groups[group()===""?0:Number(group())+1])}</Text>
    <Icon name="reeflat-chevron-down" size={14}/>
   </View>}/>}
  <Combobox accessibilityLabel={t("searchEmojiOrIcons")} placeholder={t("searchEmojiOrIcons")} disabled={disabled()}
   items={options()} value={[]} autoFocus={!p.touch} onChange={({value})=>{if(value.length)void choose(value[0]);}}
   triggerButton={<View class="items-center justify-center" style={{width:size(),minHeight:size()}}><Icon name="reeflat-chevron-down" size={14}/></View>}
   empty={<Text style={{color:theme()["text-secondary"]}}>{t("noMatchingIcons")}</Text>}
   renderItem={item=><View class="flex-row items-center" style={{gap:10,minWidth:0}}>
    <DocumentIcon value={item.value} size={24}/><Text style={{flex:1,color:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{item.title}</Text>
   </View>}/>
  <Button label={t("useDefault")} disabled={disabled()} height={size()} variant="text" press={()=>choose(null)}/>
  {error()&&<Text role="alert" style={{color:theme().danger}}>{t("changeUnconfirmedCheckTheSaveStatus")}</Text>}
 </Popover>;
}
