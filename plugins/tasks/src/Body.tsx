import {View,Text,Image,signal,effect,cleanup,untracked} from "nsh";
import type {TextViewImage} from "nsh/base";
import {mergeText} from "../../../sdk/plugin/sync.js";
import {Editor} from "../../../apps/ui/markdown/Editor";
import {isWebLink} from "../../../apps/ui/markdown/references";
import {imageCache} from "../../notes/src/Resources";
import {Action,muted,type TaskContext} from "./Controls";

export function TaskBody(p:{ctx:TaskContext;id:string;disabled:boolean;bind:(flush:()=>Promise<boolean>)=>void;dirty:(dirty:boolean)=>void}){
 const c=p.ctx,t=c.t,id=p.id,api=c.api,cache=imageCache(api.assets);
 const source=signal(""),ready=signal(false),error=signal(false),reset=signal(0),resourceError=signal(false),saving=signal(false);
 let base:Awaited<ReturnType<typeof api.body>>|undefined,flight:Promise<boolean>|undefined,timer:ReturnType<typeof setTimeout>|undefined;
 let live=true,composing=false,sequence=0;
 function replace(text:string){source.set(text);p.dirty(text!==base?.text);}
 async function load(){
  if(composing||flight||api.uncertain)return;
  const token=++sequence;
  try{
   const value=await api.body(id);
   if(!live||token!==sequence||flight||composing)return;
   const merged=base?mergeText(base.text,source(),value.text):value.text;
   if(merged===null){error.set(true);return;}
   base=value;replace(merged);ready.set(true);error.set(false);
  }catch{
   if(!live||token!==sequence)return;
   error.set(true);
   if(!base)try{const saved=await api.recoverBody(id);if(saved&&live){base={...saved,text:""};replace(saved.text);ready.set(true);}}catch{}
  }
 }
 effect(()=>{c.version;untracked(()=>void load());});
 cleanup(()=>{live=false;clearTimeout(timer);cache.clear();});
 async function flush():Promise<boolean>{
  clearTimeout(timer);
  if(flight)return await flight&&await flush();
  if(composing)return false;
  if(!base||base.text===source())return !api.uncertain;
  if(p.disabled||api.uncertain||error())return false;
  const submitted=source(),before=base;
  sequence++;saving.set(true);
  flight=c.run(()=>api.saveBody(id,before,submitted)).then(saved=>{
   if(live){
    base=saved;
    if("superseded" in saved&&saved.superseded){reset.set(reset()+1);replace(saved.text);}
    else if(source()===submitted)replace(saved.text);
   }
   return true;
  }).catch(()=>{error.set(true);return false;});
  try{return await flight;}finally{flight=undefined;saving.set(false);}
 }
 p.bind(flush);
 function change(value:string){replace(value);clearTimeout(timer);timer=setTimeout(()=>void flush(),700);}
 async function check(){
  if(api.uncertain){
   const saved=await api.reconcile();
   if(saved&&typeof saved==="object"&&"text" in saved){base=saved as NonNullable<typeof base>;error.set(false);replace(source());return;}
  }
  await load();
 }
 async function open(href:string){
  try{
   if(isWebLink(href)){await api.openLink(href);return;}
   const asset=await api.assets.resolveReference(id,{href});
   await api.assets.openAsset(asset.id,asset.revision);
  }catch{resourceError.set(true);}
 }
 function image(info:TextViewImage){
  const src=signal("");
  if(!isWebLink(info.src))void api.assets.resolveReference(id,{href:info.src}).then(ref=>cache.get(ref.id,ref.revision)).then(src.set,()=>resourceError.set(true));
  return <View>{src()?<Image src={src()} accessibilityLabel={info.alt} style={{width:240,height:150,objectFit:"contain"}}/>:<Text style={{color:muted()}}>{info.alt??""}</Text>}</View>;
 }
 return <View accessibilityLabel={t("taskBody")} style={{paddingTop:4,paddingBottom:4,paddingHorizontal:c.touch?0:2,minHeight:c.compact?80:348,flexShrink:0}}>
  {ready()?<View style={{height:Math.min(640,Math.max(c.compact?72:340,source().split("\n").length*24+40))}}><Editor embedded profile="compact" touch={c.touch} options={{mode:"live",toolbar:false,placeholder:t("addADescription")}} label={t("taskMarkdownBody")} locale={c.locale} resetToken={reset()} source={source()} onChange={change} readOnly={p.disabled||error()} onCompositionChange={value=>{composing=value;if(!value)change(source());}} image={image} onLink={open}/></View>:!error()&&<Text style={{color:muted()}}>{t("loadingTasks")}</Text>}
  {saving()&&<Text style={{color:muted()}}>{t("savingDescription")}</Text>}
  {error()&&<><Text role="alert" style={{color:muted()}}>{t("descriptionSaveOrReadUnconfirmedInputKept")}</Text><Action ctx={c} label={t(api.uncertain?"checkSave":"reload")} press={check}/></>}
  {resourceError()&&<Text role="alert" style={{color:muted()}}>{t("attachmentCouldNotBeOpenedCheckThatThe")}</Text>}
 </View>;
}
