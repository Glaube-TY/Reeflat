import {Text,View,signal,cleanup,host,windowSize} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {Button} from "./ShellControls";
import {Input,Switch,Select} from "nsh/base";
import {DialogSession,DialogError,type DialogCall,type Inputs,type Prompt} from "./dialog-session";
import {protectedDraft} from "./dialog-draft";
import {focusRing,layers,presentLayer} from "./LayerHost";
import {Editor} from "./markdown/Editor";
import {translate,type Language} from "./language";
export function presentDialog(key:string,call:DialogCall,locale:Language,returnFocus?:()=>void,titlebar=0){
 let release=()=>false as boolean|Promise<boolean>;
 const ring=focusRing();
 presentLayer({key,kind:"modal",placement:"center",titlebar,returnFocus,beforeClose:()=>release(),focusables:ring.items,focusedIndex:ring.index,content:()=><Dialog call={call} locale={locale} focus={ring} close={async()=>{if(layers.top()?.key===key){release=()=>true;await layers.dismiss("programmatic");}}} protect={next=>{release=next;}}/>});
}
export function presentViewDialog(view:{surfaceId:string;dialogRequestId?:string},locale:Language,returnFocus?:()=>void,titlebar=0){
 const requestId=view.dialogRequestId;if(!requestId)return;
 const surfaceId=view.surfaceId,key="protected-dialog-"+requestId;
 if(layers.snapshot().some(item=>item.key===key))return;
 presentDialog(key,async(action,input={})=>{
  const packet={format:1,id:"protected-dialog",operationId:"platform.dialogs."+action,input:{...input,surfaceId,requestId}};
  return JSON.parse(await host.call<string>("command",JSON.stringify(packet)));
 },locale,returnFocus,titlebar);
}
function localDate(value:string){if(!value)return "";const date=new Date(value);return Number.isFinite(+date)?new Date(+date-date.getTimezoneOffset()*60000).toISOString().slice(0,-1):"";}
function utcDate(value:string){if(!value)return "";const date=new Date(value);if(!Number.isFinite(+date))return null;return localDate(date.toISOString()).startsWith(value)?date.toISOString():null;}
export function Dialog(props:{call:DialogCall;locale:Language;close:()=>Promise<void>;protect:(request:()=>boolean|Promise<boolean>)=>void;focus?:ReturnType<typeof focusRing>}){
 const session=signal<DialogSession|undefined>(undefined),input=signal<Inputs>({text:"",values:{}}),busy=signal(false),completed=signal(false),fault=signal(""),error=signal("");
 let mounted=true,choosing=false,composing=false,saving:ReturnType<typeof protectedDraft>|undefined,timer:ReturnType<typeof setTimeout>|undefined;
 const t=(key:string)=>translate(props.locale,"workbench."+key);
 const message=(code:string)=>t(code==="body_too_large"?"theInputIsTooLongShortenItAnd":code==="invalid_argument"?"checkTheInput":code==="conflict"?"theInputVersionChangedYourInputIsKept":"theOutcomeIsUnconfirmedYourInputIsKept");
 function fail(cause:unknown){if(!mounted)return;const code=cause instanceof DialogError?cause.code:"unknown";if(code!=="invalid_argument"&&code!=="body_too_large")fault.set(code);error.set(code);}
 async function acknowledge(active:DialogSession){await active.ack();if(mounted)await props.close();}
 async function check(active:DialogSession){
  if(!mounted)return;try{const next=await active.status();if(!mounted)return;
   if(next.completed){completed.set(true);if(next.code){fault.set(next.code);error.set(next.code);}else{await acknowledge(active);return;}}
   else if(next.phase!=="waiting")busy.set(true);
  }catch(cause){fail(cause);}if(mounted)timer=setTimeout(()=>void check(active),300);
 }
 void DialogSession.open(props.call).then(value=>{if(!mounted)return;saving=protectedDraft(value,fail);session.set(value);input.set(value.saved);busy.set(value.metadata.phase!=="waiting");timer=setTimeout(()=>void check(value),300);}).catch(fail);
 cleanup(()=>{mounted=false;saving?.dispose();if(timer!==undefined)clearTimeout(timer);});
 function change(next:Inputs){if(!saving||!session()||busy()||fault())return;input.set(next);error.set("");saving.change(next);}
 async function choose(confirmed:boolean){
  if(composing||choosing||busy()&&!completed()&&!fault())return false;
  const active=session();choosing=true;let accepted=false;
  try{if(!active||fault()&&!completed())return false;
   if(completed()){await acknowledge(active);return false;}
   busy.set(true);await saving!.choose(confirmed);accepted=true;return false;
  }catch(cause){fail(cause);return false;}finally{choosing=false;if(!accepted&&mounted)busy.set(false);}
 }
 props.protect(()=>choose(false));
 const prompt=()=>session()?.metadata.prompt;
 const locked=()=>!!session()?.metadata.readOnly||busy()||completed()||!!fault();
 const setField=(key:string,value:string|boolean)=>change({...input(),values:{...input().values,[key]:value}});
 const composingNow=(value:boolean)=>{composing=value;layers.composition(value);};
 const editor=(label:string,source:string,send:(value:string)=>void,profile:Prompt["editorProfile"],options:Prompt["editorOptions"])=><Editor label={label} locale={props.locale} source={source} onChange={send} onCompositionChange={composingNow} profile={profile??"compact"} options={options} readOnly={locked()||prompt()?.kind==="markdown"}/>;
 const button=(label:string,confirm:boolean,disabled=false)=><Button label={label} variant={confirm?"primary":undefined} disabled={disabled} height={40} bind={node=>props.focus?.register(label,disabled?undefined:node)} focus={()=>props.focus?.focus(label)} press={()=>choose(confirm)}/>;
 const large=()=>prompt()?.kind==="editor"||prompt()?.kind==="markdown";
 return <View role="dialog" style={{width:Math.min(large()?760:420,windowSize().width-48),height:large()?Math.min(640,windowSize().height-82):undefined,borderWidth:1,borderColor:theme().border,borderRadius:10,backgroundColor:theme()["dialog-bg"],paddingHorizontal:24,paddingTop:20,paddingBottom:16,gap:12}} focusable ref={node=>{if(node)void Promise.resolve().then(()=>{if(mounted)node.focus();});}} accessibilityLabel={prompt()?.title[props.locale]??t("opening")}>
  <Text style={{fontWeight:600,fontSize:20.53,lineHeight:29,color:theme().text}}>{prompt()?.title[props.locale]??t("opening")}</Text>{prompt()?.message&&<Text>{prompt()?.message?.[props.locale]}</Text>}
  {prompt()?.kind==="editor"&&prompt()?.documentTitle!==undefined&&<Input ref={node=>props.focus?.register("title",node)} onFocus={()=>props.focus?.focus("title")} accessibilityLabel={t("title")} readonly={locked()} maxLength={512} value={String(input().values.title??prompt()?.documentTitle??"")} onChange={event=>setField("title",event.value)}/>}
  {(prompt()?.kind==="editor"||prompt()?.kind==="markdown")&&editor(t("markdownContent"),input().text,value=>change({...input(),text:value}),prompt()?.editorProfile,prompt()?.editorOptions)}
  {prompt()?.fields?.map(field=><View><Text>{field.label[props.locale]}</Text>
  {field.kind==="markdown"?editor(field.label[props.locale],String(input().values[field.key]??""),value=>setField(field.key,value),field.editorProfile,field.editorOptions):
   field.kind==="toggle"?<Switch disabled={locked()} checked={input().values[field.key]===true} onChange={event=>setField(field.key,event.checked)}/>:
   field.kind==="choice"?<Select accessibilityLabel={field.label[props.locale]} style={{height:40,borderWidth:1,borderColor:theme()["input-border"],borderRadius:6,backgroundColor:theme()["input-bg"]}}
    trigger={<View class="flex-row items-center" style={{paddingHorizontal:12,height:38}}><Text style={{flex:1,color:theme().text}}>{field.choices?.find(choice=>choice.key===input().values[field.key])?.label[props.locale]??field.label[props.locale]}</Text><Text style={{color:theme()["text-secondary"]}}>⌄</Text></View>}
    popupStyle={{padding:6,backgroundColor:theme().surface,borderRadius:8}} itemStyle={{color:theme().text,padding:8}} disabled={locked()} value={String(input().values[field.key]??"")} items={field.choices?.map(choice=>({value:choice.key,title:choice.label[props.locale]}))} onChange={event=>{if(event.value!==null)setField(field.key,event.value);}}/>:
   <Input ref={node=>props.focus?.register(field.key,node)} onFocus={()=>props.focus?.focus(field.key)} style={{height:40,paddingHorizontal:10,borderWidth:1,borderColor:theme()["input-border"],borderRadius:6,backgroundColor:theme()["input-bg"],color:theme().text}} readonly={locked()} accessibilityLabel={field.label[props.locale]} maxLength={field.kind==="number"?32:512} value={field.kind==="dateTime"?localDate(String(input().values[field.key]??"")):String(input().values[field.key]??"")} onCompositionChange={event=>composingNow(event.composing)} onChange={event=>{const value=field.kind==="dateTime"?utcDate(event.value):event.value;if(value===null)error.set("invalid_argument");else setField(field.key,value);}}/>}
  </View>)}
  {!!error()&&<Text role="alert">{message(error())}</Text>}
  <View class="flex-row justify-end" style={{paddingTop:16,borderTopWidth:1,borderColor:theme()["border-soft"],marginTop:4,gap:8}}>{!!fault()?button(t("closeAndKeepInput"),false,!completed()):<>{prompt()?.kind!=="alert"&&button(t("cancel"),false,!session()||busy())}{button(t("ok"),true,!session()||busy())}</>}</View>
 </View>;
}
