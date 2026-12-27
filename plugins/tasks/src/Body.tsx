import {View,Text,Image,signal,effect,cleanup,untracked} from "nsh";
import type {TextViewImage} from "nsh/base";
import {mergeText} from "../../../sdk/plugin/sync.js";
import {TextMergeReview} from "../../../apps/ui/markdown/MergeReview";
import {Editor} from "../../../apps/ui/markdown/Editor";
import {isWebLink} from "../../../apps/ui/markdown/references";
import {imageCache} from "../../notes/src/Resources";
import {Action,muted,type TaskContext} from "./Controls";

export function TaskBody(p:{ctx:TaskContext;id:string;disabled:boolean;bind:(flush:()=>Promise<boolean>)=>void;dirty:(dirty:boolean)=>void}){
 const c=p.ctx,t=c.t,id=p.id,api=c.api,cache=imageCache(api.assets);
 const source=signal(""),ready=signal(false),error=signal(false),tooLarge=signal(false),resourceError=signal(false),saving=signal(false);
 let base:Awaited<ReturnType<typeof api.body>>|undefined,flight:Promise<boolean>|undefined,timer:ReturnType<typeof setTimeout>|undefined;
 type Body=NonNullable<typeof base>;
 const review=signal<{before:string;local:string;latest:Body}|undefined>(undefined);
 let live=true,composing=false,sequence=0,local="",pending:Body|undefined,submittedText:string|undefined;
 function protect(){p.dirty(composing||!!review()||!!base&&local!==base.text);}
 function replace(text:string){local=text;source.set(text);protect();}
 function adopt(text:string){
  if(!pending||pending.text!==text||review())return;
  base=pending;pending=undefined;replace(text);
 }
 function diverge(text:string){
  if(!base||!pending)return;
  const latest=pending,before=base.text;
  pending=undefined;
  if(latest.fileId===base.fileId&&mergeText(before,text,latest.text)===text){base=latest;change(text);return;}
  clearTimeout(timer);local=text;review.set({before,local:text,latest});protect();
 }
 function receive(value:Body,changedWhileSaving=false){
  error.set(false);
  if(!base){base=value;replace(value.text);ready.set(true);return;}
  pending=value;
  if(local!==base.text||changedWhileSaving){diverge(local);return;}
  if(local===value.text)adopt(local);else source.set(value.text);
 }
 async function load(){
  if(composing||flight||review()||api.uncertain)return;
  const token=++sequence;
  try{
   const value=await api.body(id);
   if(!live||token!==sequence||flight||review()||composing)return;
   receive(value);
  }catch{
   if(!live||token!==sequence)return;
   error.set(true);
   if(!base)try{const saved=await api.recoverBody(id);if(saved&&live){submittedText=saved.text;base={...saved,text:""};replace(saved.text);ready.set(true);}}catch{}
  }
 }
 effect(()=>{c.version;untracked(()=>void load());});
 cleanup(()=>{live=false;clearTimeout(timer);cache.clear();});
 async function flush():Promise<boolean>{
  clearTimeout(timer);
  if(flight)return await flight&&await flush();
  if(composing||review())return false;
  if(!base||base.text===local)return !api.uncertain;
  if(p.disabled||api.uncertain||error()||pending)return false;
  if(local.length>1048576||new TextEncoder().encode(local).length>1048576){tooLarge.set(true);return false;}
  const submitted=local,before=base;submittedText=submitted;
  sequence++;saving.set(true);
  flight=c.run(()=>api.saveBody(id,before,submitted)).then(saved=>{
   if(!live)return true;
   submittedText=undefined;
   if(saved.text!==submitted||"superseded" in saved&&saved.superseded){receive(saved,local!==submitted);return false;}
   base=saved;protect();return submitted===local;
  }).catch(()=>{error.set(true);return false;});
  try{return await flight;}finally{flight=undefined;saving.set(false);}
 }
 p.bind(flush);
 function change(value:string){tooLarge.set(false);replace(value);clearTimeout(timer);if(!composing)timer=setTimeout(()=>void flush(),700);}
 async function check(){
  if(api.uncertain){
   const saved=await api.reconcile();
   if(saved&&typeof saved==="object"&&"text" in saved){const value=saved as Body;
    if(value.text===submittedText&&!("superseded" in saved&&saved.superseded)){base=value;error.set(false);protect();}
    else receive(value,local!==submittedText);
    submittedText=undefined;return;}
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
  {review()?<View style={{height:340}}><TextMergeReview base={review()!.before} local={review()!.local} remote={review()!.latest.text} locale={c.locale} sides={{local:t("unsaved"),remote:t("loadSavedValues")}} canApply={!p.disabled}
    onApply={async text=>{const choice=review();if(!choice)return;base=choice.latest;change(text);review.set(undefined);protect();}}/></View>:ready()?<View style={{height:Math.min(640,Math.max(c.compact?72:340,source().split("\n",25).length*24+40))}}><Editor embedded profile="compact" touch={c.touch} options={{mode:"live",toolbar:false,placeholder:t("addADescription")}} label={t("taskMarkdownBody")} locale={c.locale} resetToken={id} onAdopt={adopt} onDiverge={diverge} source={source()} onChange={change} readOnly={p.disabled||error()} onCompositionChange={value=>{composing=value;protect();if(!value&&base&&base.text!==local&&!pending)change(local);}} image={image} onLink={open}/></View>:!error()&&<Text style={{color:muted()}}>{t("loadingTasks")}</Text>}
  {tooLarge()&&<Text role="alert" style={{color:muted()}}>{t("shortenDescription")}</Text>}
  {saving()&&<Text style={{color:muted()}}>{t("savingDescription")}</Text>}
  {error()&&<><Text role="alert" style={{color:muted()}}>{t("descriptionSaveOrReadUnconfirmedInputKept")}</Text><Action ctx={c} label={t(api.uncertain?"checkSave":"reload")} press={check}/></>}
  {resourceError()&&<Text role="alert" style={{color:muted()}}>{t("attachmentCouldNotBeOpenedCheckThatThe")}</Text>}
 </View>;
}
