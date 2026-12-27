import {View,Text,signal,type ViewRef} from "nsh";
import {Input} from "../../../apps/ui/FormControls";
import {Button,confirmAction} from "../../../apps/ui/ShellControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {allocate,pickAttachments,InsufficientSpace} from "../../../apps/ui/view-resources";
import {AssetImportError,type ImportIdentity,type ImportFile} from "../../../sdk/plugin/assets-client";
import {isRejected,type CapsuleClient,type CaptureInput,type Locale} from "./client";
import {attachmentLimit,fitsBody,isSourceUrl} from "./limits";

export type Context={client:CapsuleClient;locale:Locale;t:(key:string,...args:(number|string)[])=>string;touch:boolean;readOnly:boolean;active:boolean};
type Attachment={file:ImportFile;assetId?:string;transfer?:ImportIdentity};
export const card=()=>({borderWidth:1,borderColor:theme()["border-soft"],borderRadius:10,backgroundColor:theme().surface});
export const small=()=>({fontSize:12,color:theme()["text-muted"],flexShrink:1});
export const field=(height:number)=>({height,fontSize:14,color:theme().text,placeholderColor:theme()["text-secondary"],paddingHorizontal:10,borderRadius:6,borderWidth:1,borderColor:theme()["input-border"],backgroundColor:theme()["input-bg"]});
export const toolbar=()=>({backgroundColor:theme().surface,paddingHorizontal:12,paddingVertical:8,gap:4,borderBottomWidth:1,borderColor:theme()["border-soft"]});
export const discard=(ctx:Context,message:string,label:string)=>new Promise<boolean>(resolve=>confirmAction(ctx.locale,message,label,()=>resolve(true),undefined,()=>resolve(false)));
export function captureSource(text:string,url:string){
 const sourceUrl=url.trim()||(isSourceUrl(text.trim())?text.trim():"");
 return {body:isSourceUrl(sourceUrl)&&text.trim()===sourceUrl?"":text,sourceUrl};
}
export function capture(ctx:Context,narrow:()=>boolean,locked:()=>boolean,onSaved:()=>void){
 const {client,t}=ctx,body=signal(""),url=signal(""),focused=signal(false),urlFocused=signal(false),showUrl=signal(false),files=signal<Attachment[]>([]);
 const busy=signal(false),attempt=signal<CaptureInput|null>(null),composing=signal(false),error=signal("");
 const source=()=>captureSource(body(),url()),hasInput=()=>!!(body().trim()||url().trim()||files().length);
 const valid=()=>fitsBody(body())&&(!source().sourceUrl||isSourceUrl(source().sourceUrl));
 const blocked=()=>ctx.readOnly||locked()||busy(),disabled=()=>blocked()||!!attempt();
 const expanded=()=>!!(focused()||body()||url()||showUrl()||files().length||error()||composing()||busy()||attempt());
 const size=()=>ctx.touch?44:36;
 let input:ViewRef;
 function reset(){body.set("");url.set("");files.set([]);showUrl.set(false);error.set("");}
 async function leave(){
  if(busy()||attempt()||composing())return false;
  if(!hasInput())return true;
  if(!await discard(ctx,t("discardThisCapture")+" "+t("thisMaterialHasNotBeenSaved"),t("discard")))return false;
  reset();return true;
 }
 function add(list:ImportFile[],invalid=false){
  if(disabled())return;
  if(invalid||list.some(file=>!file.size)||list.length+files().length>attachmentLimit){error.set(t("upTo8Attachments1MibEach"));return;}
  files.set([...files(),...list.map(file=>({file}))]);error.set("");
 }
 async function pick(){
  if(disabled())return;
  busy.set(true);
  try{const list=await pickAttachments(ctx.locale);busy.set(false);add(list);}
  catch(reason){error.set(reason instanceof InsufficientSpace?reason.message:t("upTo8Attachments1MibEach"));}finally{busy.set(false);}
 }
 async function save(){
  if(blocked()||composing()||!attempt()&&(!hasInput()||!valid()))return;
  busy.set(true);error.set("");
  try{
   let result;
   const pending=attempt();
   if(pending)result=await client.captureOutcome(pending);
   else{
    for(const item of files()){
     if(item.assetId)continue;
     try{item.assetId=(await client.importAsset(item.file,item.transfer)).assetId;}
     catch(cause){if(cause instanceof AssetImportError)item.transfer=cause.identity;throw cause;}
    }
    const [capsuleId,materialId,requestId]=await Promise.all([allocate(),allocate(),allocate()]);
    const request={capsuleId,materialId,requestId,...source(),source:"component",assetIds:[...new Set(files().map(item=>item.assetId!))]};
    attempt.set(request);
    result=await client.capture(request).catch(cause=>{
     if(isRejected(cause)){attempt.set(null);throw cause;}
     return client.captureOutcome(request);
    });
   }
   if(result.status!=="confirmed"){
    if(result.status==="rejected")attempt.set(null);
    throw Error("unconfirmed");
   }
   attempt.set(null);reset();onSaved();
  }catch{error.set(t(attempt()?"captureUnconfirmedYourInputIsKept":"captureIncompleteYourInputIsKept"));}
  finally{busy.set(false);}
 }
 function render(){
  return <View style={{...card(),width:"100%",gap:4,paddingHorizontal:8,paddingVertical:4,borderColor:focused()||urlFocused()?theme().accent:theme()["border-soft"]}}
   captureKeys={composing()?[]:["mod+Enter"]} onKeyDown={event=>{if(event.key==="Enter"&&!event.repeat&&!event.isComposing&&(event.modifiers.control||event.modifiers.platform))void save();}}
   onFileDrop={event=>{
    const list=event.files.flatMap(item=>item.status==="read"&&item.file&&(!item.size||item.size===item.file.size)?[item.file]:[]);
    if(!list.length&&event.uris.length){error.set(t("addAttachments"));return;}
    add(list,list.length!==event.files.length);
   }}>
   <Input variant="joined" ref={node=>input=node} accessibilityLabel={t("ideaOrExcerpt")} value={body()} placeholder={t("writeAnIdeaOrPasteAnExcerpt")} multiline readonly={disabled()}
    onFocus={()=>focused.set(true)} onBlur={()=>setTimeout(()=>focused.set(false),160)} onCompositionChange={event=>composing.set(event.composing)}
    onChange={event=>{body.set(event.value);error.set("");}}
    pasteMaxSize={1048576} onPaste={event=>{
     const {files,uris,tooLarge}=event;
     if(!files.length&&uris.length){error.set(t("addAttachments"));return;}
     if(files.length||tooLarge.length)add(files,!!tooLarge.length);
    }}
    style={{color:theme().text,placeholderColor:theme()["text-secondary"],padding:4,width:"100%",height:expanded()?72:size(),fontSize:14}}/>
   {expanded()&&<>
    {showUrl()&&<Input value={url()} onFocus={()=>urlFocused.set(true)} onBlur={()=>urlFocused.set(false)} readonly={disabled()} accessibilityLabel={t("sourceUrl")} placeholder={t("sourceUrl")} onChange={e=>{url.set(e.value);error.set("");}} onCompositionChange={e=>composing.set(e.composing)} style={{...field(size()),borderColor:urlFocused()?theme().accent:theme()["input-border"]}}/>}
    {files().map(({file},i)=><View class="flex-row items-center"><Text style={{flex:1,color:theme().text,numberOfLines:1,textOverflow:"ellipsis"}}>{file.name}</Text>
     <Button label={t("remove")+file.name} variant="icon" icon="reeflat-close" width={size()} height={size()} disabled={disabled()} press={()=>files.set(files().filter((_,index)=>i!==index))}/>
    </View>)}
    <View class="flex-row items-center" style={{gap:4}}>
     <Button label={t("addAttachments")} variant="icon" icon="reeflat-files" width={size()} height={size()} disabled={disabled()} press={pick}/>
     <Button label={t("sourceUrl")} variant="icon" icon="reeflat-link" width={size()} height={size()} disabled={disabled()} selected={showUrl()} press={()=>showUrl.set(!showUrl())}/>
     <View style={{flex:1}}/>{!ctx.touch&&!narrow()&&<Text style={small()}>{t("captureShortcut")}</Text>}
     <Button label={t(attempt()?"checkResult":"capture")} variant="primary" height={size()} disabled={blocked()||composing()||!attempt()&&(!valid()||!hasInput())} press={save}/>
    </View>
   </>}
   {(!valid()||!!error())&&<Text role="alert" style={{...small(),color:theme().danger}}>{error()||t(!fitsBody(body())?"splitThisExcerptIntoShorterCaptures":"enterAnHttpOrHttpsUrl")}</Text>}
  </View>;
 }
 return {render,leave,dirty:()=>hasInput()||busy()||composing()||!!attempt(),focus:()=>input?.focus()};
}
