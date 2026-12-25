import {Image,View,Text,Scroll,signal,effect,cleanup,windowSize,type ViewRef} from "nsh";
import {TextView,type TextViewImage} from "nsh/base";
import {referenceTitle} from "../../../packages/markdown/src/reference-title";
import {assetDataURL} from "../../../sdk/plugin/assets-client";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {anchored} from "../../../apps/ui/DateControls";
import {Button,ring,shellTitlebar} from "../../../apps/ui/ShellControls";
import {layers,presentLayer} from "../../../apps/ui/LayerHost";
import {exportAttachment} from "../../../apps/ui/view-resources";
import type {JournalClient,Translate} from "./client";
import clip from "../../../apps/ui/journal-attachment.svg";

const imageTypes = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);
const recentImages = new WeakMap<JournalClient, Map<string, Promise<string>>>();


export function journalImage(client: JournalClient, id: string) {
 let images = recentImages.get(client);
 if (!images) {
  images = new Map();
  recentImages.set(client, images);
 }
 const cached = images.get(id);
 if (cached) {
  images.delete(id);
  images.set(id, cached);
  return cached;
 }
 const pending = client.readAttachment(id).then(file => {
  if (!imageTypes.has(file.mime)) throw Error('invalid_image');
  return assetDataURL(file.bytes, file.mime);
 });
 if (images.size >= 12) images.delete(images.keys().next().value!);
 images.set(id, pending);
 void pending.catch(() => {if (images.get(id) === pending) images.delete(id);});
 return pending;
}


export function AttachmentIcon(p:{size?:number}){
 return <Image src={clip} style={{width:p.size??18,height:p.size??18,tintColor:theme()["text-secondary"]}}/>;
}
type AssetLink={id:string;href:string;label:string;image:boolean};
export function entryPreview(body:string){
 const assets:AssetLink[]=[],images=new Map<string,string>(),files=new Set<string>();
 const document=TextView.parse(body,{html:false,math:false,alerts:false});
 function visit(value:unknown){
  if(!value||typeof value!=="object")return;
  const node=value as Record<string,unknown>;
  if(node.type==="image"||node.type==="link"){
   const id=referenceTitle(String(node.title??""))?.[2],image=node.type==="image";
   if(id){
    const label=image?String(node.alt??""):Array.isArray(node.content)?node.content.map(part=>part.text??part.code??"").join(""):"";
    if(image){images.set(id,label);node.alt="";}else files.add(id);
    assets.push({id,label,href:String(image?node.src:node.url),image});
   }
  }
  for(const child of Object.values(node))visit(child);
 }
 visit(document);
 return {assets,images:[...images].slice(0,3),attachments:files.size,text:TextView.plainText(document).trim()};
}
export function JournalImage(p:{client:JournalClient;id:string;label:string;thumb?:boolean;open?:()=>void}){
 const src=signal("");
 let active=true;
 cleanup(()=>{active=false;});
 void journalImage(p.client,p.id).then(url=>{if(active)src.set(url);},()=>{});
 return <View role={p.open?"button":undefined} focusable={!!p.open} accessibilityLabel={p.label} focusVisibleStyle={ring()} onPress={p.open}
  style={{width:p.thumb?"30%":240,maxWidth:p.thumb?112:undefined,height:p.thumb?72:150,borderRadius:6,overflow:"hidden",backgroundColor:theme()["surface-soft"]}}>
  {src()?<Image src={src()} style={{width:"100%",height:"100%",objectFit:p.thumb?"cover":"contain"}}/>:<Text style={{color:theme()["text-secondary"]}}>{p.label}</Text>}
 </View>;
}
export function journalResources(client:JournalClient,t:Translate,touch:boolean,body:()=>string){
 const assets=()=>entryPreview(body()).assets;
 function open(selected?:string){
  const links=[...new Map(assets().map(asset=>[asset.id,asset])).values()];
  let trigger:ViewRef;
  const id=signal(selected??links[0]?.id??""),saving=signal(false),error=signal(""),saved=signal(false);
  const file=signal<{id:string;revision:number;name:string;preview:string}|undefined>(undefined),size=touch?48:36;
  presentLayer({key:"journal-attachments",kind:"modal",placement:"center",titlebar:shellTitlebar(),beforeClose:()=>!saving(),content:()=>{
   let serial=0;
   cleanup(()=>serial++);
   effect(()=>{
    const ticket=++serial,asset=id();
    error.set("");file.set(undefined);saved.set(false);
    if(!asset)return;
    void client.attachment(asset).then(async meta=>{
     const result=await client.readAttachment(asset,meta.revision);
     if(serial===ticket)file.set({id:asset,revision:meta.revision,name:meta.name,preview:imageTypes.has(result.mime)?assetDataURL(result.bytes,result.mime):""});
    }).catch(()=>{if(serial===ticket)error.set(t("journal.attachmentCouldNotBeRead"));});
   });
   async function save(){
    const original=file();
    if(!original||saving())return;
    saving.set(true);saved.set(false);error.set("");
    try{saved.set(await exportAttachment(original.name,client.exportAsset(original.id,original.revision))===true);}
    catch{error.set(t("journal.attachmentCouldNotBeSaved"));}finally{saving.set(false);}
   }
   return <View role="dialog" style={{width:Math.min(476,windowSize().width-32),maxHeight:windowSize().height-84,padding:16,gap:12,borderWidth:1,borderColor:theme().border,borderRadius:10,backgroundColor:theme()["dialog-bg"]}}>
    <View class="flex-row items-center"><Text style={{flex:1,fontSize:18,fontWeight:600,color:theme().text}}>{t("journal.viewAttachments")}</Text>
     <Button label={t("journal.cancel")} variant="icon" icon="reeflat-close" height={size} width={size} press={()=>layers.dismiss("programmatic")}/></View>
    <Scroll style={{flexShrink:1}}><View style={{gap:8}}>
     {!links.length&&<Text style={{color:theme()["text-muted"]}}>{t("journal.noAttachments")}</Text>}
     {links.length>1&&<View class="flex-row items-center" style={{gap:8}}>
      <Text style={{color:theme()["text-secondary"]}}>{t("journal.attachment")}</Text>
      <Button variant="ghost" height={size} trailingIcon="reeflat-chevron-down" bind={node=>trigger=node} disabled={saving()}
       label={links.find(link=>link.id===id())?.label||t("journal.attachment")} press={()=>anchored(trigger,"journal-file",280,close=>
        links.map(link=><Button variant="ghost" height={size} label={link.label||t("journal.attachment")} selected={link.id===id()} press={()=>{id.set(link.id);close();}}/>))}/>
     </View>}
     {!!file()?.preview&&<Image src={file()!.preview} style={{height:Math.min(256,windowSize().height*.55),width:"100%",objectFit:"contain"}}/>}
    </View></Scroll>
    {!!error()&&<Text role="alert" style={{color:theme().danger}}>{error()}</Text>}
    {!!file()&&<View class="flex-row items-center"><Text style={{flex:1,color:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{file()!.name}</Text>
     <Button label={t(saved()?"journal.savedLocally":"journal.saveOriginal")} height={size} disabled={saving()} press={save}/></View>}
   </View>;
  }});
 }
 function image(info:TextViewImage){
  const id=referenceTitle(info.title??"")?.[2];
  return id?<JournalImage client={client} id={id} label={info.alt||t("journal.attachedImage")} open={()=>open(id)}/>:<Text style={{color:theme().text}}>{info.alt}</Text>;
 }
 function link(url:string){const item=assets().find(asset=>asset.href===url);if(item)open(item.id);}
 return {image,link,open};
}
